use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::process::exit;

use store::dump::{DumpRecord, SnapshotReader};

enum Mode {
    Stats,
    Verify,
    Ndjson,
}

fn usage() {
    eprintln!(
        "usage: freaky-export <file.felakv> [--stats | --verify | --export ndjson]\n\
         \n\
         --stats            print header + a summary (default)\n\
         --verify           validate structure + checksum; exit 0 if ok, 1 if corrupt\n\
         --export ndjson    stream one JSON object per key to stdout"
    );
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mut file: Option<String> = None;
    let mut mode = Mode::Stats;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--stats" => mode = Mode::Stats,
            "--verify" => mode = Mode::Verify,
            "--export" => {
                i += 1;
                match args.get(i).map(String::as_str) {
                    Some("ndjson") => mode = Mode::Ndjson,
                    other => {
                        eprintln!(
                            "freaky-export: --export supports only 'ndjson' (got {:?})",
                            other.unwrap_or("nothing")
                        );
                        exit(2);
                    }
                }
            }
            "-h" | "--help" => {
                usage();
                return;
            }
            s if !s.starts_with('-') && file.is_none() => file = Some(s.to_string()),
            other => {
                eprintln!("freaky-export: unexpected argument '{other}'");
                usage();
                exit(2);
            }
        }
        i += 1;
    }
    let Some(path) = file else {
        usage();
        exit(2);
    };
    if let Err(e) = run(&path, mode) {
        eprintln!("freaky-export: {e}");
        exit(1);
    }
}

fn open(path: &str) -> io::Result<SnapshotReader<File>> {
    SnapshotReader::open(File::open(path)?)
}

fn run(path: &str, mode: Mode) -> io::Result<()> {
    match mode {
        Mode::Verify => {
            let mut rd = open(path)?;
            let mut n = 0u64;

            while rd.next_record()?.is_some() {
                n += 1;
            }
            println!("OK: {path} is a valid .felakv snapshot ({n} records, checksum verified)");
            Ok(())
        }
        Mode::Stats => {
            let mut rd = open(path)?;
            let h = rd.header.clone();
            let (mut count, mut value_bytes, mut with_ttl, mut scored) = (0u64, 0u64, 0u64, 0u64);
            while let Some(r) = rd.next_record()? {
                count += 1;
                value_bytes += r.value.len() as u64;
                if r.expire_at.is_some() {
                    with_ttl += 1;
                }
                if !r.content_score.is_nan() {
                    scored += 1;
                }
            }
            println!("file:            {path}");
            println!("format_version:  {}", h.version);
            println!("created_ms:      {}", h.created_ms);
            println!("budget_bytes:    {}", h.budget_bytes);
            println!("shard_count:     {}", h.shard_count);
            println!("records:         {count}");
            println!("value_bytes:     {value_bytes}");
            println!("with_ttl:        {with_ttl}");
            println!("no_ttl:          {}", count - with_ttl);
            println!("content_scored:  {scored}");
            Ok(())
        }
        Mode::Ndjson => {
            let mut rd = open(path)?;
            let stdout = io::stdout();
            let mut out = BufWriter::new(stdout.lock());
            while let Some(r) = rd.next_record()? {
                out.write_all(ndjson_line(&r).as_bytes())?;
                out.write_all(b"\n")?;
            }
            out.flush()
        }
    }
}

fn ndjson_line(r: &DumpRecord) -> String {
    let mut s = String::from("{");
    push_bytes_field(&mut s, "key", &r.key);
    s.push(',');
    push_bytes_field(&mut s, "value", &r.value);
    s.push_str(&format!(
        ",\"expire_at_ms\":{}",
        r.expire_at
            .map(|v| v.to_string())
            .unwrap_or_else(|| "null".into())
    ));
    s.push_str(&format!(",\"last_access\":{}", r.last_access));
    s.push_str(&format!(",\"keep_score\":{}", json_f32(r.keep_score)));
    s.push_str(&format!(",\"content_score\":{}", json_f32(r.content_score)));
    s.push_str(&format!(",\"freq\":{}", r.freq));
    s.push('}');
    s
}

fn push_bytes_field(s: &mut String, name: &str, bytes: &[u8]) {
    match std::str::from_utf8(bytes) {
        Ok(text) => {
            s.push_str(&format!("\"{name}\":"));
            s.push_str(&json_string(text));
        }
        Err(_) => {
            s.push_str(&format!("\"{name}_b64\":\"{}\"", base64(bytes)));
        }
    }
}

fn json_f32(v: f32) -> String {
    if v.is_finite() {
        format!("{v}")
    } else {
        "null".into()
    }
}

fn json_string(s: &str) -> String {
    let mut o = String::with_capacity(s.len() + 2);
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(T[((n >> 18) & 63) as usize] as char);
        out.push(T[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            T[((n >> 6) & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            T[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}
