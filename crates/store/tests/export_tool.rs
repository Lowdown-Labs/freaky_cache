use std::io::Write;
use std::process::Command;

use bytes::Bytes;
use store::dump::{write_snapshot, DumpHeader, DumpRecord, FORMAT_VERSION};

fn write_sample(path: &std::path::Path) {
    let header = DumpHeader {
        version: FORMAT_VERSION,
        created_ms: 1_700_000_000_000,
        budget_bytes: 1 << 20,
        shard_count: 2,
    };
    let records = vec![
        DumpRecord {
            key: b"user:1".to_vec().into_boxed_slice(),
            value: Bytes::from_static(b"{\"n\":1}"),
            expire_at: Some(1_700_000_030_000),
            last_access: 10,
            keep_score: 2.5,
            content_score: 1.25,
            freq: 8,
        },
        DumpRecord {
            key: b"blob".to_vec().into_boxed_slice(),
            value: Bytes::from_static(&[0xff, 0xfe, 0x00]),
            expire_at: None,
            last_access: 3,
            keep_score: 0.1,
            content_score: f32::NAN,
            freq: 1,
        },
    ];
    let mut f = std::fs::File::create(path).unwrap();
    let mut buf = Vec::new();
    write_snapshot(&header, &records, &mut buf).unwrap();
    f.write_all(&buf).unwrap();
}

fn tmp(name: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!(
        "freaky_export_{}_{name}.felakv",
        std::process::id()
    ))
}

const BIN: &str = env!("CARGO_BIN_EXE_freaky-export");

#[test]
fn verify_ok_on_good_snapshot() {
    let path = tmp("verify");
    write_sample(&path);
    let out = Command::new(BIN)
        .arg(&path)
        .arg("--verify")
        .output()
        .unwrap();
    assert!(out.status.success(), "verify should exit 0 on a good file");
    assert!(String::from_utf8_lossy(&out.stdout).contains("valid"));
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn verify_fails_on_corrupt_snapshot() {
    let path = tmp("corrupt");
    write_sample(&path);

    let mut data = std::fs::read(&path).unwrap();
    let mid = data.len() / 2;
    data[mid] ^= 0xff;
    std::fs::write(&path, &data).unwrap();
    let out = Command::new(BIN)
        .arg(&path)
        .arg("--verify")
        .output()
        .unwrap();
    assert!(
        !out.status.success(),
        "verify must exit non-zero on corruption"
    );
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn stats_reports_counts() {
    let path = tmp("stats");
    write_sample(&path);
    let out = Command::new(BIN)
        .arg(&path)
        .arg("--stats")
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    assert!(s.contains("records:         2"), "stats output was: {s}");
    assert!(
        s.contains("content_scored:  1"),
        "one scored, one NaN; was: {s}"
    );
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn export_ndjson_emits_json_lines() {
    let path = tmp("ndjson");
    write_sample(&path);
    let out = Command::new(BIN)
        .arg(&path)
        .arg("--export")
        .arg("ndjson")
        .output()
        .unwrap();
    assert!(out.status.success());
    let s = String::from_utf8_lossy(&out.stdout);
    let lines: Vec<&str> = s.lines().collect();
    assert_eq!(lines.len(), 2, "one line per record");
    assert!(
        lines[0].contains("\"key\":\"user:1\""),
        "line was: {}",
        lines[0]
    );
    assert!(lines[0].contains("\"content_score\":1.25"));

    assert!(lines[1].contains("value_b64"), "line was: {}", lines[1]);
    assert!(
        lines[1].contains("\"content_score\":null"),
        "line was: {}",
        lines[1]
    );
    std::fs::remove_file(&path).unwrap();
}
