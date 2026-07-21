#![forbid(unsafe_code)]

const MAGIC: [u8; 8] = *b"FELAW1\0\0";
const INPUT_LEN: usize = 128;
const CONV_K: usize = 5;
const CONV_HALF_K: isize = 2;

struct ConvLayer {
    weight: Vec<f32>,
    bias: Vec<f32>,
}

pub struct ContentModel {
    d: usize,
    out_mean: f32,
    out_std: f32,
    emb: Vec<f32>,
    convs: Vec<ConvLayer>,
    l1_weight: Vec<f32>,
    l1_bias: Vec<f32>,
    l2_weight: Vec<f32>,
    l2_bias: f32,
}

struct Cursor<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Cursor { buf, pos: 0 }
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        if self.pos + n > self.buf.len() {
            return Err(format!(
                "unexpected end of .felaw blob: need {n} bytes at offset {}, only {} available",
                self.pos,
                self.buf.len() - self.pos
            ));
        }
        let s = &self.buf[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }

    fn u32(&mut self) -> Result<u32, String> {
        let s = self.take(4)?;
        Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }

    fn f32(&mut self) -> Result<f32, String> {
        let s = self.take(4)?;
        Ok(f32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }

    fn i8_vec(&mut self, n: usize) -> Result<Vec<i8>, String> {
        let s = self.take(n)?;
        Ok(s.iter().map(|&b| b as i8).collect())
    }

    fn f32_vec(&mut self, n: usize) -> Result<Vec<f32>, String> {
        let mut out = Vec::with_capacity(n);
        for _ in 0..n {
            out.push(self.f32()?);
        }
        Ok(out)
    }
}

impl ContentModel {
    pub fn load(bytes: &[u8]) -> Result<ContentModel, String> {
        let mut cur = Cursor::new(bytes);

        let magic = cur.take(8)?;
        if magic != MAGIC {
            return Err(format!("bad magic: expected {MAGIC:?}, got {magic:?}"));
        }

        let d = cur.u32()? as usize;
        let depth = cur.u32()? as usize;
        let l = cur.u32()? as usize;
        if l != INPUT_LEN {
            return Err(format!(
                "unsupported sequence length L={l}, expected {INPUT_LEN}"
            ));
        }

        let out_mean = cur.f32()?;
        let out_std = cur.f32()?;

        let emb_scale = cur.f32()?;
        let emb_q = cur.i8_vec(256 * d)?;
        let emb: Vec<f32> = emb_q.iter().map(|&q| q as f32 * emb_scale).collect();

        let mut convs = Vec::with_capacity(depth);
        for _ in 0..depth {
            let conv_scale = cur.f32()?;
            let conv_q = cur.i8_vec(d * d * CONV_K)?;
            let weight: Vec<f32> = conv_q.iter().map(|&q| q as f32 * conv_scale).collect();
            let bias = cur.f32_vec(d)?;
            convs.push(ConvLayer { weight, bias });
        }

        let l1_scale = cur.f32()?;
        let l1_q = cur.i8_vec(d * d)?;
        let l1_weight: Vec<f32> = l1_q.iter().map(|&q| q as f32 * l1_scale).collect();
        let l1_bias = cur.f32_vec(d)?;

        let l2_scale = cur.f32()?;
        let l2_q = cur.i8_vec(d)?;
        let l2_weight: Vec<f32> = l2_q.iter().map(|&q| q as f32 * l2_scale).collect();
        let l2_bias_vec = cur.f32_vec(1)?;
        let l2_bias = l2_bias_vec[0];

        Ok(ContentModel {
            d,
            out_mean,
            out_std,
            emb,
            convs,
            l1_weight,
            l1_bias,
            l2_weight,
            l2_bias,
        })
    }

    pub fn score(&self, key: &[u8], value: &[u8]) -> f32 {
        let mut buf = [0u8; INPUT_LEN];
        let key_n = key.len().min(64);
        buf[..key_n].copy_from_slice(&key[..key_n]);

        let val_n = value.len().min(63);
        buf[65..65 + val_n].copy_from_slice(&value[..val_n]);
        self.score_input(&buf)
    }

    pub fn score_input(&self, input: &[u8; INPUT_LEN]) -> f32 {
        let d = self.d;

        let mut h = vec![0f32; d * INPUT_LEN];
        for p in 0..INPUT_LEN {
            let byte = input[p] as usize;
            for c in 0..d {
                h[c * INPUT_LEN + p] = self.emb[byte * d + c];
            }
        }

        for conv in &self.convs {
            let mut out = vec![0f32; d * INPUT_LEN];
            for o in 0..d {
                let bias_o = conv.bias[o];
                for p in 0..INPUT_LEN {
                    let mut acc = bias_o;
                    for i in 0..d {
                        let h_row = i * INPUT_LEN;
                        let w_row = o * d * CONV_K + i * CONV_K;
                        for k in 0..CONV_K {
                            let src_p = p as isize + k as isize - CONV_HALF_K;
                            if src_p < 0 || src_p >= INPUT_LEN as isize {
                                continue;
                            }
                            acc += conv.weight[w_row + k] * h[h_row + src_p as usize];
                        }
                    }
                    out[o * INPUT_LEN + p] = acc.max(0.0);
                }
            }
            h = out;
        }

        let mut mp = vec![0f32; d];
        let inv_len = 1.0f32 / INPUT_LEN as f32;
        for (c, mp_c) in mp.iter_mut().enumerate() {
            let row = c * INPUT_LEN;
            let sum: f32 = h[row..row + INPUT_LEN].iter().sum();
            *mp_c = sum * inv_len;
        }

        let mut y1 = vec![0f32; d];
        for (j, y1_j) in y1.iter_mut().enumerate() {
            let mut acc = self.l1_bias[j];
            let w_row = j * d;
            for (i, &mp_i) in mp.iter().enumerate() {
                acc += self.l1_weight[w_row + i] * mp_i;
            }
            *y1_j = acc;
        }

        let mut g = vec![0f32; d];
        for j in 0..d {
            let x = y1[j] as f64;
            let gelu = 0.5 * x * (1.0 + erf(x / std::f64::consts::SQRT_2));
            g[j] = gelu as f32;
        }

        let mut raw = self.l2_bias;
        for (w, gj) in self.l2_weight.iter().zip(g.iter()) {
            raw += w * gj;
        }

        (raw - self.out_mean) / self.out_std
    }
}

pub const DEFAULT_MODEL_BYTES: &[u8] = include_bytes!("../assets/content.felaw");

pub fn default_model() -> ContentModel {
    ContentModel::load(DEFAULT_MODEL_BYTES)
        .expect("embedded default content model must parse (checked by tests)")
}

fn erf(x: f64) -> f64 {
    let t = 1.0 / (1.0 + 0.3275911 * x.abs());
    let y = 1.0
        - (((((1.061405429 * t - 1.453152027) * t) + 1.421413741) * t - 0.284496736) * t
            + 0.254829592)
            * t
            * (-x * x).exp();
    if x < 0.0 {
        -y
    } else {
        y
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_default_model_parses_and_scores() {
        let m = default_model();
        let s = m.score(b"user:12345:profile", b"{\"name\":\"a\"}");
        assert!(
            s.is_finite(),
            "embedded model produced non-finite score: {s}"
        );
    }

    #[test]
    fn embedded_bytes_match_canonical_artifact() {
        let canonical = concat!(env!("CARGO_MANIFEST_DIR"), "/../../artifacts/content.felaw");

        if let Ok(disk) = std::fs::read(canonical) {
            assert_eq!(
                DEFAULT_MODEL_BYTES, disk,
                "embedded model drifted from artifacts/content.felaw - re-copy after retraining"
            );
        }
    }
}
