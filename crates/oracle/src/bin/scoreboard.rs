use oracle::{
    load_u16_trace, load_u32_trace, next_use, simulate, simulate_freaky, simulate_freaky_content,
    synthetic_trace, FreakyMode, Policy,
};

const POLICIES: &[(&str, Policy)] = &[
    ("lru", Policy::Lru),
    ("fifo", Policy::Fifo),
    ("lfu", Policy::Lfu),
    ("random", Policy::Random),
    ("tinylfu", Policy::TinyLfu),
    ("hybrid", Policy::Hybrid),
    ("belady", Policy::Belady),
];

struct Args {
    trace: Option<String>,
    n: usize,
    keys: usize,
    zipf: f64,
    period: usize,
    seed: u64,
    ks: Vec<usize>,
    out: String,
    u32_mode: bool,
    cscore: Option<String>,
    cw: f64,
}

fn parse_args() -> Args {
    let mut a = Args {
        trace: None,
        n: 200_000,
        keys: 2_000,
        zipf: 1.0,
        period: 5_000,
        seed: 1,
        ks: vec![64, 128, 256, 512, 1024],
        out: "scoreboard.json".to_string(),
        u32_mode: false,
        cscore: None,
        cw: 0.5,
    };
    let mut it = std::env::args().skip(1);
    while let Some(flag) = it.next() {
        let mut val = || it.next().expect("missing value for flag");
        match flag.as_str() {
            "--trace" => a.trace = Some(val()),
            "--n" => a.n = val().parse().expect("n"),
            "--keys" => a.keys = val().parse().expect("keys"),
            "--zipf" => a.zipf = val().parse().expect("zipf"),
            "--period" => a.period = val().parse().expect("period"),
            "--seed" => a.seed = val().parse().expect("seed"),
            "--ks" => a.ks = val().split(',').map(|s| s.parse().expect("ks")).collect(),
            "--out" => a.out = val(),
            "--u32" => a.u32_mode = true,
            "--cscore" => a.cscore = Some(val()),
            "--cw" => a.cw = val().parse().expect("cw"),
            other => panic!("unknown flag {other}"),
        }
    }
    a
}

fn load_cscore(path: &str) -> Vec<f32> {
    let bytes =
        std::fs::read(path).unwrap_or_else(|e| panic!("failed to read --cscore {path}: {e}"));
    assert!(
        bytes.len().is_multiple_of(4),
        "--cscore file length must be a multiple of 4 bytes, got {}",
        bytes.len()
    );
    let n = bytes.len() / 4;
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let b = [
            bytes[4 * i],
            bytes[4 * i + 1],
            bytes[4 * i + 2],
            bytes[4 * i + 3],
        ];
        out.push(f32::from_le_bytes(b));
    }
    out
}

fn json_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

fn main() {
    let a = parse_args();
    let seq = match &a.trace {
        Some(path) => {
            let t = if a.u32_mode {
                load_u32_trace(path, a.n).expect("load trace")
            } else {
                load_u16_trace(path, a.n).expect("load trace")
            };
            println!("loaded {} tokens from {path}", t.len());
            if t.len() == a.n {
                println!("note: loaded exactly --n={} tokens; the file may contain more (pass a larger --n to use all)", a.n);
            }
            t
        }
        None => {
            let t = synthetic_trace(a.n, a.keys, a.zipf, a.period, a.seed);
            println!(
                "synthetic trace: n={} keys={} zipf={} period={} seed={}",
                t.len(),
                a.keys,
                a.zipf,
                a.period,
                a.seed
            );
            t
        }
    };

    let nxt = next_use(&seq);

    let cscore: Option<Vec<f32>> = a.cscore.as_ref().map(|p| {
        let v = load_cscore(p);
        println!("loaded {} content scores from {p} (cw={})", v.len(), a.cw);
        v
    });

    print!("{:>8}", "K");
    for (name, _) in POLICIES {
        print!("{:>10}", name);
    }
    print!("{:>10}{:>10}", "freaky_hz", "freaky");
    if cscore.is_some() {
        print!("{:>10}", "freaky+ct");
    }
    print!(
        "{:>14}{:>14}{:>10}",
        "cache_gain", "tinylfu_gap", "killgate"
    );
    if cscore.is_some() {
        print!("{:>10}", "kg_cont");
    }
    println!();

    let mut json = String::from("{\n  \"n_tokens\": ");
    json.push_str(&seq.len().to_string());
    json.push_str(",\n  \"coverage\": {\n");

    let mut killgates: Vec<f64> = Vec::new();

    for (ki, &k) in a.ks.iter().enumerate() {
        let mut row: Vec<(&str, f64)> = Vec::new();
        for (name, pol) in POLICIES {
            row.push((name, simulate(&seq, k, *pol, &nxt, 0.5)));
        }
        let get = |name: &str| row.iter().find(|(n, _)| *n == name).unwrap().1;
        let cache_gain = get("belady") - get("lru");
        let tinylfu_gap = get("belady") - get("tinylfu");

        let freaky_hz = simulate_freaky(&seq, k, FreakyMode::HazardOnly);
        let freaky = simulate_freaky(&seq, k, FreakyMode::Full);
        let tl = get("tinylfu");
        let bel = get("belady");
        let gap = bel - tl;
        let killgate = if gap.abs() > 1e-9 {
            (freaky - tl) / gap
        } else {
            0.0
        };
        killgates.push(killgate);

        let freaky_cont = cscore
            .as_ref()
            .map(|cs| simulate_freaky_content(&seq, k, cs, a.cw));
        let killgate_cont = freaky_cont.map(|fc| {
            if gap.abs() > 1e-9 {
                (fc - tl) / gap
            } else {
                0.0
            }
        });

        print!("{k:>8}");
        for (_, hr) in &row {
            print!("{:>9.1}%", 100.0 * hr);
        }
        print!("{:>9.1}%{:>9.1}%", 100.0 * freaky_hz, 100.0 * freaky);
        if let Some(fc) = freaky_cont {
            print!("{:>9.1}%", 100.0 * fc);
        }
        print!(
            "{:>13.1}%{:>13.1}%{:>9.2}",
            100.0 * cache_gain,
            100.0 * tinylfu_gap,
            killgate
        );
        if let Some(kgc) = killgate_cont {
            print!("{:>9.2}", kgc);
        }
        println!();

        json.push_str(&format!("    \"{k}\": {{"));
        for (name, hr) in &row {
            json.push_str(&format!("\"{}\": {:.6}, ", json_escape(name), hr));
        }
        json.push_str(&format!(
            "\"freaky_hz\": {freaky_hz:.6}, \"freaky\": {freaky:.6}, \
             \"_cache_gain\": {cache_gain:.6}, \"_tinylfu_gap\": {tinylfu_gap:.6}, \
             \"_killgate_frac\": {killgate:.6}"
        ));
        if let Some(fc) = freaky_cont {
            json.push_str(&format!(", \"freaky_cont\": {fc:.6}"));
        }
        if let Some(kgc) = killgate_cont {
            json.push_str(&format!(", \"_killgate_cont_frac\": {kgc:.6}"));
        }
        json.push('}');
        json.push_str(if ki + 1 < a.ks.len() { ",\n" } else { "\n" });
    }
    json.push_str("  }\n}\n");

    std::fs::write(&a.out, &json).expect("write json");
    println!("\nwrote {}", a.out);
    println!(
        "money metric: cache_gain = belady - lru (headroom a smart cache buys);\n\
         tinylfu_gap = belady - tinylfu (the gap the FREAKY learner must close in M3)."
    );

    let mean_killgate = killgates.iter().sum::<f64>() / killgates.len().max(1) as f64;
    let verdict = if mean_killgate >= 0.5 {
        "PASS: freaky closes >= half the TinyLFU->Belady gap - the ML layer is justified."
    } else {
        "BELOW GATE: freaky closes < half the gap on this trace - per spec the ML layer would not ship as-is."
    };
    println!(
        "\nKILL-GATE mean gap-closed = {:.1}%  -> {}",
        100.0 * mean_killgate,
        verdict
    );
}
