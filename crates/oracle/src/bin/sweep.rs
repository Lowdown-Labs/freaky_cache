use oracle::{
    load_u32_trace, next_use, simulate, simulate_freaky_cfg, synthetic_trace, LearnerConfig,
    Policy, SpectralMode,
};

const N: usize = 150_000;

struct Trace {
    name: &'static str,
    seq: Vec<u32>,
    k: usize,
}

fn load_traces() -> Vec<Trace> {
    let mut traces = Vec::new();

    traces.push(Trace {
        name: "sweep",
        seq: synthetic_trace(N, 2_000, 1.0, 5_000, 1),
        k: 128,
    });

    match load_u32_trace("/tmp/consumer.u32.bin", N) {
        Ok(seq) => traces.push(Trace {
            name: "consumer",
            seq,
            k: 256,
        }),
        Err(e) => println!("note: skipping trace 'consumer' - {e} (/tmp/consumer.u32.bin)"),
    }

    match load_u32_trace("/tmp/real_msr.u32.bin", N) {
        Ok(seq) => traces.push(Trace {
            name: "msr",
            seq,
            k: 256,
        }),
        Err(e) => println!("note: skipping trace 'msr' - {e} (/tmp/real_msr.u32.bin)"),
    }

    match load_u32_trace("/tmp/burst.u32.bin", N) {
        Ok(seq) => traces.push(Trace {
            name: "burst",
            seq,
            k: 256,
        }),
        Err(e) => println!("note: skipping trace 'burst' - {e} (/tmp/burst.u32.bin)"),
    }

    traces
}

struct ConfigRow {
    label: String,
    cfg: LearnerConfig,
}

fn config_grid() -> Vec<ConfigRow> {
    let mut rows = Vec::new();

    rows.push(ConfigRow {
        label: "off/hazard-only".to_string(),
        cfg: LearnerConfig {
            mode: SpectralMode::Off,
            forecast_weight: 1.0,
            horizon_frac: 0.0,
            warmup_buckets: 64,
            bucket_size: 256,
        },
    });

    for &(w, hf, warm) in &[(1.0, 0.0, 64usize), (1.0, 0.25, 128), (4.0, 0.25, 128)] {
        rows.push(ConfigRow {
            label: format!("raw/w={w}/hf={hf}/warm={warm}"),
            cfg: LearnerConfig {
                mode: SpectralMode::Raw,
                forecast_weight: w,
                horizon_frac: hf,
                warmup_buckets: warm,
                bucket_size: 256,
            },
        });
    }

    for &w in &[2.0, 4.0, 8.0, 16.0] {
        for &hf in &[0.25, 0.5] {
            rows.push(ConfigRow {
                label: format!("anticipation/w={w}/hf={hf}/warm=128"),
                cfg: LearnerConfig {
                    mode: SpectralMode::Anticipation,
                    forecast_weight: w,
                    horizon_frac: hf,
                    warmup_buckets: 128,
                    bucket_size: 256,
                },
            });
        }
    }

    for &(w, hf) in &[(4.0, 0.25), (8.0, 0.5)] {
        rows.push(ConfigRow {
            label: format!("anticipation/w={w}/hf={hf}/warm=64"),
            cfg: LearnerConfig {
                mode: SpectralMode::Anticipation,
                forecast_weight: w,
                horizon_frac: hf,
                warmup_buckets: 64,
                bucket_size: 256,
            },
        });
    }

    for &w in &[1.0, 2.0, 4.0, 8.0] {
        rows.push(ConfigRow {
            label: format!("cycleahead/w={w}/warm=128"),
            cfg: LearnerConfig {
                mode: SpectralMode::CycleAhead,
                forecast_weight: w,
                horizon_frac: 0.25,
                warmup_buckets: 128,
                bucket_size: 256,
            },
        });
    }

    rows
}

fn mode_str(m: SpectralMode) -> &'static str {
    match m {
        SpectralMode::Off => "off",
        SpectralMode::Raw => "raw",
        SpectralMode::Anticipation => "anticipation",
        SpectralMode::CycleAhead => "cycleahead",
    }
}

fn main() {
    let traces = load_traces();
    let grid = config_grid();

    for t in &traces {
        println!(
            "\n==================== trace: {} (n={}, K={}) ====================",
            t.name,
            t.seq.len(),
            t.k
        );
        let nxt = next_use(&t.seq);
        let tinylfu = simulate(&t.seq, t.k, Policy::TinyLfu, &nxt, 0.5);
        let belady = simulate(&t.seq, t.k, Policy::Belady, &nxt, 0.5);
        let gap = belady - tinylfu;
        println!(
            "tinylfu = {:.2}%   belady = {:.2}%   (tinylfu->belady gap = {:.2} pts)",
            100.0 * tinylfu,
            100.0 * belady,
            100.0 * gap
        );

        let mut results: Vec<(String, SpectralMode, f64, f64, usize, f64, f64)> = Vec::new();
        for row in &grid {
            let freaky = simulate_freaky_cfg(&t.seq, t.k, row.cfg);
            let killgate = if gap.abs() > 1e-9 {
                (freaky - tinylfu) / gap
            } else {
                0.0
            };
            results.push((
                row.label.clone(),
                row.cfg.mode,
                row.cfg.forecast_weight,
                row.cfg.horizon_frac,
                row.cfg.warmup_buckets,
                freaky,
                killgate,
            ));
        }

        results.sort_by(|a, b| b.6.partial_cmp(&a.6).unwrap_or(std::cmp::Ordering::Equal));

        println!(
            "{:<34}{:>8}{:>10}{:>10}{:>8}{:>12}{:>10}  marker",
            "config", "mode", "weight", "horizon", "warm", "freaky_hit%", "killgate"
        );
        for (i, (label, mode, weight, horizon_frac, warm, freaky, killgate)) in
            results.iter().enumerate()
        {
            let marker = if *mode == SpectralMode::Off {
                "<-- OFF (hazard-only baseline)"
            } else if i == 0 {
                "<-- BEST"
            } else {
                ""
            };
            println!(
                "{:<34}{:>8}{:>10.1}{:>10.2}{:>8}{:>11.2}%{:>10.3}  {}",
                label,
                mode_str(*mode),
                weight,
                horizon_frac,
                warm,
                100.0 * freaky,
                killgate,
                marker
            );
        }
    }
}
