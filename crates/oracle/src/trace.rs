use crate::rng::unit;

pub fn synthetic_trace(
    n: usize,
    num_keys: usize,
    zipf_s: f64,
    period: usize,
    seed: u64,
) -> Vec<u32> {
    assert!(num_keys >= 1);

    let mut cdf = vec![0.0f64; num_keys];
    let mut acc = 0.0;
    let norm: f64 = (0..num_keys)
        .map(|j| 1.0 / (j as f64 + 1.0).powf(zipf_s))
        .sum();
    for (j, cdf_j) in cdf.iter_mut().enumerate().take(num_keys) {
        acc += 1.0 / (j as f64 + 1.0).powf(zipf_s) / norm;
        *cdf_j = acc;
    }

    let mut state = seed | 1;
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let u = unit(&mut state);
        let mut lo = 0usize;
        let mut hi = num_keys - 1;
        while lo < hi {
            let mid = (lo + hi) / 2;
            if cdf[mid] < u {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        let rank = lo;

        let shift = if period > 0 {
            let phase = (i as f64) * std::f64::consts::TAU / (period as f64);
            ((num_keys as f64) * 0.25 * (1.0 + phase.sin())) as usize
        } else {
            0
        };
        out.push(((rank + shift) % num_keys) as u32);
    }
    out
}

pub fn load_u16_trace(path: &str, max_tokens: usize) -> std::io::Result<Vec<u32>> {
    let bytes = std::fs::read(path)?;
    let n = (bytes.len() / 2).min(max_tokens);
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let lo = bytes[2 * i] as u16;
        let hi = bytes[2 * i + 1] as u16;
        out.push((lo | (hi << 8)) as u32);
    }
    Ok(out)
}

pub fn load_u32_trace(path: &str, max_tokens: usize) -> std::io::Result<Vec<u32>> {
    let bytes = std::fs::read(path)?;
    let n = (bytes.len() / 4).min(max_tokens);
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let b = [
            bytes[4 * i],
            bytes[4 * i + 1],
            bytes[4 * i + 2],
            bytes[4 * i + 3],
        ];
        out.push(u32::from_le_bytes(b));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synthetic_is_deterministic_and_bounded() {
        let a = synthetic_trace(1000, 50, 1.0, 100, 42);
        let b = synthetic_trace(1000, 50, 1.0, 100, 42);
        assert_eq!(a, b, "same seed -> identical trace");
        assert_eq!(a.len(), 1000);
        assert!(a.iter().all(|&k| (k as usize) < 50), "keys within range");
    }

    #[test]
    fn zipf_makes_some_keys_much_hotter() {
        let t = synthetic_trace(20_000, 100, 1.2, 0, 7);
        let mut counts = vec![0u32; 100];
        for &k in &t {
            counts[k as usize] += 1;
        }
        let max = *counts.iter().max().unwrap();
        let min = *counts.iter().min().unwrap();
        assert!(max > min * 3, "zipf skew expected: max={max} min={min}");
    }

    #[test]
    fn belady_beats_lru_on_periodic_trace() {
        use crate::{next_use, simulate, Policy};
        let t = synthetic_trace(10_000, 500, 1.0, 800, 99);
        let nxt = next_use(&t);
        let belady = simulate(&t, 64, Policy::Belady, &nxt, 0.5);
        let lru = simulate(&t, 64, Policy::Lru, &nxt, 0.5);
        assert!(
            belady > lru,
            "structured trace must give Belady headroom: belady={belady} lru={lru}"
        );
    }

    #[test]
    fn loads_little_endian_u16_capped() {
        let bytes: [u8; 6] = [0x01, 0x00, 0x02, 0x01, 0x03, 0x00];
        let dir = std::env::temp_dir();
        let path = dir.join("freaky_oracle_test_trace.bin");
        std::fs::write(&path, bytes).unwrap();

        let all = load_u16_trace(path.to_str().unwrap(), 1000).unwrap();
        assert_eq!(all, vec![1u32, 258, 3]);

        let capped = load_u16_trace(path.to_str().unwrap(), 2).unwrap();
        assert_eq!(capped, vec![1u32, 258]);

        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn missing_file_is_err() {
        assert!(load_u16_trace("/nonexistent/path/nope.bin", 10).is_err());
    }

    #[test]
    fn loads_little_endian_u32_capped() {
        let bytes: [u8; 12] = [
            0x01, 0x00, 0x00, 0x00, 0x70, 0x11, 0x01, 0x00, 0x03, 0x00, 0x00, 0x00,
        ];
        let dir = std::env::temp_dir();
        let path = dir.join("freaky_oracle_test_trace_u32.bin");
        std::fs::write(&path, bytes).unwrap();

        let all = load_u32_trace(path.to_str().unwrap(), 1000).unwrap();
        assert_eq!(all, vec![1u32, 70000, 3]);

        let capped = load_u32_trace(path.to_str().unwrap(), 2).unwrap();
        assert_eq!(capped, vec![1u32, 70000]);

        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn missing_file_u32_is_err() {
        assert!(load_u32_trace("/nonexistent/path/nope.bin", 10).is_err());
    }
}
