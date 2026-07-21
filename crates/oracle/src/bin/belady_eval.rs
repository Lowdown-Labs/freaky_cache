use oracle::{
    load_u32_trace, next_use, simulate, simulate_belady_learned, simulate_freaky, synthetic_trace,
    FreakyMode, Policy,
};

const N: usize = 150_000;
const LRS: &[f64] = &[0.003, 0.01, 0.03];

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

fn main() {
    let traces = load_traces();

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
        let killgate = |x: f64| {
            if gap.abs() > 1e-9 {
                (x - tinylfu) / gap
            } else {
                0.0
            }
        };

        let hazard = simulate_freaky(&t.seq, t.k, FreakyMode::HazardOnly);
        let hazard_kg = killgate(hazard);

        println!(
            "tinylfu = {:.2}%   belady = {:.2}%   (tinylfu->belady gap = {:.2} pts)",
            100.0 * tinylfu,
            100.0 * belady,
            100.0 * gap
        );
        println!(
            "hazard(Off)          hit% = {:.2}%   killgate = {:.3}",
            100.0 * hazard,
            hazard_kg
        );

        let mut best: Option<(f64, f64, f64)> = None;
        for &lr in LRS {
            let hit = simulate_belady_learned(&t.seq, t.k, lr);
            let kg = killgate(hit);
            println!(
                "belady_learned lr={:<6}  hit% = {:.2}%   killgate = {:.3}",
                lr,
                100.0 * hit,
                kg
            );
            match best {
                None => best = Some((lr, hit, kg)),
                Some((_, _, bkg)) if kg > bkg => best = Some((lr, hit, kg)),
                _ => {}
            }
        }
        let (best_lr, best_hit, best_kg) = best.expect("LRS non-empty");
        println!(
            "-> BEST belady_learned: lr={} hit%={:.2}% killgate={:.3}   (belady = {:.2}% hit%)",
            best_lr,
            100.0 * best_hit,
            best_kg,
            100.0 * belady
        );

        let weights = final_weights(&t.seq, t.k, best_lr);
        println!(
            "   learned weights @ lr={} (init=[0, 1, -1, 0, 0]): [{:.4}, {:.4}, {:.4}, {:.4}, {:.4}]",
            best_lr, weights[0], weights[1], weights[2], weights[3], weights[4]
        );

        println!(
            "SUMMARY {}: tinylfu={:.2}% hazard={:.2}%(kg={:.3}) belady_learned_best={:.2}%(kg={:.3}, lr={}) belady={:.2}%",
            t.name,
            100.0 * tinylfu,
            100.0 * hazard,
            hazard_kg,
            100.0 * best_hit,
            best_kg,
            best_lr,
            100.0 * belady
        );
    }
}

fn final_weights(seq: &[u32], k: usize, lr: f64) -> Vec<f64> {
    use std::collections::HashMap;
    let mut bl = oracle::BeladyLearner::new(lr);
    let mut rec: HashMap<u32, u64> = HashMap::new();

    for (i, &v) in seq.iter().enumerate() {
        bl.observe(v, i as u64);
        rec.insert(v, i as u64);

        if rec.len() > k {
            let mut worst: Option<(u32, f64, u64)> = None;
            for (&kk, &r) in rec.iter() {
                let s = bl.keep_score(kk);
                match worst {
                    None => worst = Some((kk, s, r)),
                    Some((_, bs, br)) if s < bs || (s == bs && r < br) => worst = Some((kk, s, r)),
                    _ => {}
                }
            }
            if let Some((victim, _, _)) = worst {
                rec.remove(&victim);
            }
        }
    }
    bl.weights().to_vec()
}
