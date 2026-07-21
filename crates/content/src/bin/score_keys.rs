use content::ContentModel;

struct Args {
    felaw: String,
    keybytes: String,
    valbytes: Option<String>,
    out: String,
}

fn parse_args() -> Args {
    let mut felaw: Option<String> = None;
    let mut keybytes: Option<String> = None;
    let mut valbytes: Option<String> = None;
    let mut out: Option<String> = None;

    let mut it = std::env::args().skip(1);
    while let Some(flag) = it.next() {
        let mut val = || {
            it.next()
                .unwrap_or_else(|| panic!("missing value for {flag}"))
        };
        match flag.as_str() {
            "--felaw" => felaw = Some(val()),
            "--keybytes" => keybytes = Some(val()),
            "--valbytes" => valbytes = Some(val()),
            "--out" => out = Some(val()),
            other => panic!("unknown flag {other}"),
        }
    }

    Args {
        felaw: felaw.expect("--felaw is required"),
        keybytes: keybytes.expect("--keybytes is required"),
        valbytes,
        out: out.expect("--out is required"),
    }
}

fn split_lines(bytes: &[u8]) -> Vec<&[u8]> {
    let mut lines: Vec<&[u8]> = bytes.split(|&b| b == b'\n').collect();
    if let Some(&last) = lines.last() {
        if last.is_empty() {
            lines.pop();
        }
    }

    lines
        .into_iter()
        .map(|l| {
            if l.last() == Some(&b'\r') {
                &l[..l.len() - 1]
            } else {
                l
            }
        })
        .collect()
}

fn main() {
    let a = parse_args();

    let felaw_bytes = std::fs::read(&a.felaw)
        .unwrap_or_else(|e| panic!("failed to read --felaw {}: {e}", a.felaw));
    let model = ContentModel::load(&felaw_bytes).expect("load .felaw model");

    let key_bytes = std::fs::read(&a.keybytes)
        .unwrap_or_else(|e| panic!("failed to read --keybytes {}: {e}", a.keybytes));
    let keys = split_lines(&key_bytes);

    let val_bytes = a
        .valbytes
        .as_ref()
        .map(|p| std::fs::read(p).unwrap_or_else(|e| panic!("failed to read --valbytes {p}: {e}")));
    let vals: Option<Vec<&[u8]>> = val_bytes.as_ref().map(|b| split_lines(b));

    if let Some(v) = &vals {
        assert_eq!(
            keys.len(),
            v.len(),
            "keybytes ({} lines) and valbytes ({} lines) must have the same length",
            keys.len(),
            v.len()
        );
    }

    let empty: &[u8] = b"";
    let n = keys.len();
    let mut out = Vec::with_capacity(n * 4);
    let mut min = f32::INFINITY;
    let mut max = f32::NEG_INFINITY;

    for i in 0..n {
        let value = match &vals {
            Some(v) => v[i],
            None => empty,
        };
        let score = model.score(keys[i], value);
        if score < min {
            min = score;
        }
        if score > max {
            max = score;
        }
        out.extend_from_slice(&score.to_le_bytes());
    }

    std::fs::write(&a.out, &out).unwrap_or_else(|e| panic!("failed to write --out {}: {e}", a.out));

    println!("scored {n} ids -> {}", a.out);
    if n > 0 {
        println!("min={min:.6} max={max:.6}");
    } else {
        println!("min=NA max=NA (empty input)");
    }
}
