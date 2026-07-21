use std::fs;
use std::path::PathBuf;

use content::ContentModel;

struct FixtureEntry {
    bytes: [u8; 128],
    z: f64,
}

fn parse_fixture(json: &str) -> Vec<FixtureEntry> {
    let mut entries = Vec::new();
    let fixture_key = "\"fixture\"";
    let fixture_start = json
        .find(fixture_key)
        .expect("parity.json missing 'fixture' key");
    let after_key = &json[fixture_start + fixture_key.len()..];
    let arr_start = after_key
        .find('[')
        .expect("'fixture' value must be an array");
    let body = &after_key[arr_start + 1..];

    let mut rest = body;
    while let Some(obj_start) = rest.find('{') {
        if let Some(close_bracket) = rest.find(']') {
            if close_bracket < obj_start {
                break;
            }
        }
        let after_obj_start = &rest[obj_start + 1..];
        let obj_end = after_obj_start
            .find('}')
            .expect("unterminated fixture object");
        let obj_body = &after_obj_start[..obj_end];

        let bytes_key = "\"bytes\"";
        let bpos = obj_body
            .find(bytes_key)
            .expect("fixture entry missing 'bytes'");
        let bafter = &obj_body[bpos + bytes_key.len()..];
        let bracket_start = bafter.find('[').expect("'bytes' value must be an array");
        let bracket_end = bafter.find(']').expect("unterminated 'bytes' array");
        let list_str = &bafter[bracket_start + 1..bracket_end];
        let mut bytes = [0u8; 128];
        for (i, tok) in list_str
            .split(',')
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .enumerate()
        {
            bytes[i] = tok.parse::<u16>().expect("byte value parse") as u8;
        }

        let z_key = "\"z\"";
        let zpos = obj_body.find(z_key).expect("fixture entry missing 'z'");
        let zafter = &obj_body[zpos + z_key.len()..];
        let colon = zafter.find(':').expect("':' after 'z' key");
        let after_colon = &zafter[colon + 1..];
        let end = after_colon.find([',', '}']).unwrap_or(after_colon.len());
        let z: f64 = after_colon[..end].trim().parse().expect("z value parse");

        entries.push(FixtureEntry { bytes, z });
        rest = &after_obj_start[obj_end + 1..];
    }
    entries
}

#[test]
fn rust_forward_matches_python_reference() {
    let mut felaw_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    felaw_path.push("../../artifacts/content.felaw");
    let mut parity_path = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    parity_path.push("../../artifacts/parity.json");

    let felaw_bytes = match fs::read(&felaw_path) {
        Ok(b) => b,
        Err(_) => {
            println!(
                "SKIP: {} not found; parity fixture unavailable",
                felaw_path.display()
            );
            return;
        }
    };
    let parity_json = match fs::read_to_string(&parity_path) {
        Ok(s) => s,
        Err(_) => {
            println!(
                "SKIP: {} not found; parity fixture unavailable",
                parity_path.display()
            );
            return;
        }
    };

    let model = ContentModel::load(&felaw_bytes).expect("load content.felaw");
    let fixture = parse_fixture(&parity_json);
    assert!(!fixture.is_empty(), "parity fixture must not be empty");

    let mut max_abs_diff = 0.0_f64;
    let mut rust_zs = Vec::with_capacity(fixture.len());
    let mut py_zs = Vec::with_capacity(fixture.len());

    for entry in &fixture {
        let rust_z = model.score_input(&entry.bytes) as f64;
        let diff = (rust_z - entry.z).abs();
        if diff > max_abs_diff {
            max_abs_diff = diff;
        }
        rust_zs.push(rust_z);
        py_zs.push(entry.z);
    }

    println!(
        "max abs z diff over {} fixtures: {max_abs_diff}",
        fixture.len()
    );
    assert!(
        max_abs_diff < 0.02,
        "max abs z diff {max_abs_diff} exceeds 0.02 tolerance"
    );

    let mut rust_order: Vec<usize> = (0..rust_zs.len()).collect();
    rust_order.sort_by(|&a, &b| rust_zs[a].partial_cmp(&rust_zs[b]).unwrap());
    let mut py_order: Vec<usize> = (0..py_zs.len()).collect();
    py_order.sort_by(|&a, &b| py_zs[a].partial_cmp(&py_zs[b]).unwrap());
    assert_eq!(
        rust_order, py_order,
        "rank ordering of z-scores must match Python exactly"
    );
}
