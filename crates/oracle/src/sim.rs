use crate::rng::xorshift;
use std::collections::HashMap;

const AGE_EVERY: usize = 10_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Policy {
    Lru,
    Fifo,
    Lfu,
    Random,
    Belady,
    Hybrid,
    TinyLfu,
}

struct State {
    rec: HashMap<u32, u64>,
    adm: HashMap<u32, u64>,
    nu: HashMap<u32, u64>,
    gfreq: HashMap<u32, u64>,
    rng: u64,
}

pub fn simulate(seq: &[u32], k: usize, policy: Policy, nxt: &[u64], recent_frac: f64) -> f64 {
    assert!(k >= 1, "cache size K must be >= 1");
    let mut s = State {
        rec: HashMap::new(),
        adm: HashMap::new(),
        nu: HashMap::new(),
        gfreq: HashMap::new(),
        rng: 0x9E37_79B9_7F4A_7C15,
    };
    let w = ((recent_frac * k as f64) as usize).max(1);
    let mut hits: u64 = 0;
    let mut tot: u64 = 0;

    for (i, &v) in seq.iter().enumerate() {
        let seen_before = s.gfreq.contains_key(&v);
        let cached = s.rec.contains_key(&v);
        if seen_before {
            tot += 1;
            if cached {
                hits += 1;
            }
        }

        s.rec.insert(v, i as u64);
        s.adm.entry(v).or_insert(i as u64);
        s.nu.insert(v, nxt[i]);
        *s.gfreq.entry(v).or_insert(0) += 1;

        if s.rec.len() > k {
            let drop = pick_victim(policy, &mut s, w);
            s.rec.remove(&drop);
            s.adm.remove(&drop);
            s.nu.remove(&drop);
        }

        if (i + 1) % AGE_EVERY == 0 {
            for f in s.gfreq.values_mut() {
                *f >>= 1;
            }
        }
    }
    hits as f64 / tot.max(1) as f64
}

fn pick_victim(policy: Policy, s: &mut State, w: usize) -> u32 {
    match policy {
        Policy::Lru => argmin(&s.rec),
        Policy::Fifo => argmin(&s.adm),
        Policy::Random => {
            let mut keys: Vec<u32> = s.rec.keys().copied().collect();
            keys.sort_unstable();
            let idx = (xorshift(&mut s.rng) as usize) % keys.len();
            keys[idx]
        }
        Policy::Belady => argmax(&s.nu),
        Policy::Lfu => lfu_victim(s),
        Policy::Hybrid => hybrid_victim(s, w),
        Policy::TinyLfu => tinylfu_victim(s),
    }
}

fn lfu_victim(s: &State) -> u32 {
    let mut best: Option<(u32, u64)> = None;
    for &kk in s.rec.keys() {
        let f = s.gfreq[&kk];
        match best {
            None => best = Some((kk, f)),
            Some((bk, bf)) if f < bf || (f == bf && kk < bk) => best = Some((kk, f)),
            _ => {}
        }
    }
    best.expect("cache non-empty at eviction").0
}

fn hybrid_victim(s: &State, w: usize) -> u32 {
    let mut by_rec: Vec<(u32, u64)> = s.rec.iter().map(|(&kk, &t)| (kk, t)).collect();
    by_rec.sort_by_key(|&(_, t)| std::cmp::Reverse(t));
    let protected: std::collections::HashSet<u32> =
        by_rec.iter().take(w).map(|&(kk, _)| kk).collect();

    let mut best: Option<(u32, u64)> = None;
    for &kk in s.rec.keys() {
        if protected.contains(&kk) {
            continue;
        }
        let d = s.nu[&kk];
        match best {
            None => best = Some((kk, d)),
            Some((_, bd)) if d > bd => best = Some((kk, d)),
            _ => {}
        }
    }
    match best {
        Some((kk, _)) => kk,
        None => argmin(&s.rec),
    }
}

fn tinylfu_victim(s: &State) -> u32 {
    let lru = argmin(&s.rec);
    let newest = argmax(&s.rec);
    if newest != lru && s.gfreq[&newest] < s.gfreq[&lru] {
        newest
    } else {
        lru
    }
}

fn argmin(m: &HashMap<u32, u64>) -> u32 {
    let mut best: Option<(u32, u64)> = None;
    for (&kk, &val) in m {
        match best {
            None => best = Some((kk, val)),
            Some((bk, bv)) if val < bv || (val == bv && kk < bk) => best = Some((kk, val)),
            _ => {}
        }
    }
    best.expect("cache non-empty at eviction").0
}

fn argmax(m: &HashMap<u32, u64>) -> u32 {
    let mut best: Option<(u32, u64)> = None;
    for (&kk, &val) in m {
        match best {
            None => best = Some((kk, val)),
            Some((bk, bv)) if val > bv || (val == bv && kk < bk) => best = Some((kk, val)),
            _ => {}
        }
    }
    best.expect("cache non-empty at eviction").0
}

use learner::Learner;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FreakyMode {
    HazardOnly,
    Full,
}

pub fn simulate_freaky(seq: &[u32], k: usize, mode: FreakyMode) -> f64 {
    let mut learner = match mode {
        FreakyMode::HazardOnly => Learner::new_hazard_only(),
        FreakyMode::Full => Learner::new(),
    };
    let mut rec: HashMap<u32, u64> = HashMap::new();
    let mut seen: std::collections::HashSet<u32> = std::collections::HashSet::new();
    let mut hits: u64 = 0;
    let mut tot: u64 = 0;

    for (i, &v) in seq.iter().enumerate() {
        let cached = rec.contains_key(&v);
        if seen.contains(&v) {
            tot += 1;
            if cached {
                hits += 1;
            }
        }
        seen.insert(v);
        learner.observe(v, i as u64);
        rec.insert(v, i as u64);

        if rec.len() > k {
            let mut worst: Option<(u32, f64, u64)> = None;
            for (&kk, &r) in rec.iter() {
                let s = learner.keep_score(kk);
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
    hits as f64 / tot.max(1) as f64
}

pub fn simulate_freaky_cfg(seq: &[u32], k: usize, cfg: learner::LearnerConfig) -> f64 {
    let mut learner = Learner::with_config(cfg);
    let mut rec: HashMap<u32, u64> = HashMap::new();
    let mut seen: std::collections::HashSet<u32> = std::collections::HashSet::new();
    let mut hits: u64 = 0;
    let mut tot: u64 = 0;

    for (i, &v) in seq.iter().enumerate() {
        let cached = rec.contains_key(&v);
        if seen.contains(&v) {
            tot += 1;
            if cached {
                hits += 1;
            }
        }
        seen.insert(v);
        learner.observe(v, i as u64);
        rec.insert(v, i as u64);

        if rec.len() > k {
            let mut worst: Option<(u32, f64, u64)> = None;
            for (&kk, &r) in rec.iter() {
                let s = learner.keep_score(kk);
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
    hits as f64 / tot.max(1) as f64
}

pub fn simulate_belady_learned(seq: &[u32], k: usize, lr: f64) -> f64 {
    let mut bl = learner::BeladyLearner::new(lr);
    let mut rec: HashMap<u32, u64> = HashMap::new();
    let mut seen: std::collections::HashSet<u32> = std::collections::HashSet::new();
    let mut hits: u64 = 0;
    let mut tot: u64 = 0;

    for (i, &v) in seq.iter().enumerate() {
        let cached = rec.contains_key(&v);
        if seen.contains(&v) {
            tot += 1;
            if cached {
                hits += 1;
            }
        }
        seen.insert(v);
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
    hits as f64 / tot.max(1) as f64
}

pub fn simulate_freaky_content(seq: &[u32], k: usize, cscore: &[f32], cw: f64) -> f64 {
    let mut learner = Learner::new();
    let mut rec: HashMap<u32, u64> = HashMap::new();
    let mut seen: std::collections::HashSet<u32> = std::collections::HashSet::new();
    let mut cnt: HashMap<u32, u64> = HashMap::new();
    let mut hits: u64 = 0;
    let mut tot: u64 = 0;

    let content_of = |kk: u32| -> f64 { cscore.get(kk as usize).copied().unwrap_or(0.0) as f64 };

    for (i, &v) in seq.iter().enumerate() {
        let cached = rec.contains_key(&v);
        if seen.contains(&v) {
            tot += 1;
            if cached {
                hits += 1;
            }
        }
        seen.insert(v);
        learner.observe(v, i as u64);
        rec.insert(v, i as u64);
        *cnt.entry(v).or_insert(0) += 1;

        if rec.len() > k {
            let mut worst: Option<(u32, f64, u64)> = None;
            for (&kk, &r) in rec.iter() {
                let base = learner.keep_score(kk);
                let score = if cw == 0.0 {
                    base
                } else {
                    let c = cnt.get(&kk).copied().unwrap_or(1);
                    let gate = (-((c.saturating_sub(1)) as f64) / 3.0).exp();
                    base + cw * gate * content_of(kk)
                };
                match worst {
                    None => worst = Some((kk, score, r)),
                    Some((_, bs, br)) if score < bs || (score == bs && r < br) => {
                        worst = Some((kk, score, r))
                    }
                    _ => {}
                }
            }
            if let Some((victim, _, _)) = worst {
                rec.remove(&victim);
            }
        }
    }
    hits as f64 / tot.max(1) as f64
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::next_use;

    #[test]
    fn lru_hit_rate_on_tiny_trace() {
        let seq: Vec<u32> = (0..30).map(|i| (i % 3) as u32).collect();
        let nxt = next_use(&seq);
        let hr = simulate(&seq, 2, Policy::Lru, &nxt, 0.5);
        assert!(hr < 0.2, "LRU thrashes a 3-cycle at K=2, got {hr}");
    }

    #[test]
    fn full_cache_never_misses_after_warmup() {
        let seq: Vec<u32> = (0..30).map(|i| (i % 3) as u32).collect();
        let nxt = next_use(&seq);
        for p in [Policy::Lru, Policy::Fifo, Policy::Random] {
            let hr = simulate(&seq, 3, p, &nxt, 0.5);
            assert!(
                hr > 0.99,
                "{p:?} with K>=workingset must hit ~always, got {hr}"
            );
        }
    }

    #[test]
    fn hit_rate_is_a_fraction() {
        let seq: Vec<u32> = (0..100).map(|i| (i % 7) as u32).collect();
        let nxt = next_use(&seq);
        let hr = simulate(&seq, 4, Policy::Lru, &nxt, 0.5);
        assert!((0.0..=1.0).contains(&hr));
    }

    #[test]
    fn lfu_keeps_the_hot_key() {
        let mut seq: Vec<u32> = Vec::new();
        for j in 1..=9u32 {
            seq.push(0);
            seq.push(j);
        }
        seq.push(0);
        let nxt = next_use(&seq);
        let hr_lfu = simulate(&seq, 2, Policy::Lfu, &nxt, 0.5);
        let hr_lru = simulate(&seq, 2, Policy::Lru, &nxt, 0.5);
        assert!(
            hr_lfu >= hr_lru,
            "LFU should retain the hot key at least as well as LRU"
        );
    }

    #[test]
    fn belady_is_optimal_on_cycle() {
        let seq: Vec<u32> = (0..60).map(|i| (i % 4) as u32).collect();
        let nxt = next_use(&seq);
        let hr_belady = simulate(&seq, 3, Policy::Belady, &nxt, 0.5);
        let hr_lru = simulate(&seq, 3, Policy::Lru, &nxt, 0.5);
        assert!(
            hr_belady >= hr_lru,
            "Belady >= LRU, got belady={hr_belady} lru={hr_lru}"
        );
        assert!(hr_belady > 0.0);
    }

    #[test]
    fn hybrid_runs_and_is_bounded() {
        let seq: Vec<u32> = (0..200).map(|i| ((i * 7) % 13) as u32).collect();
        let nxt = next_use(&seq);
        let hr = simulate(&seq, 5, Policy::Hybrid, &nxt, 0.5);
        assert!((0.0..=1.0).contains(&hr));
    }

    #[test]
    fn tinylfu_protects_hot_key_from_scans() {
        let mut seq: Vec<u32> = Vec::new();
        for scan in 0..60u32 {
            seq.push(0);
            seq.push(1000 + 2 * scan);
            seq.push(1000 + 2 * scan + 1);
        }
        seq.push(0);
        let nxt = next_use(&seq);
        let hr_tinylfu = simulate(&seq, 2, Policy::TinyLfu, &nxt, 0.5);
        let hr_lru = simulate(&seq, 2, Policy::Lru, &nxt, 0.5);
        assert!(
            hr_tinylfu > hr_lru + 0.5,
            "TinyLFU should vastly outperform LRU here: tinylfu={hr_tinylfu} lru={hr_lru}"
        );
    }

    #[test]
    fn policies_are_deterministic_run_to_run() {
        let seq: Vec<u32> = (0..3000).map(|i| ((i * 7 + i / 11) % 60) as u32).collect();
        let nxt = next_use(&seq);
        for p in [
            Policy::Lru,
            Policy::Fifo,
            Policy::Lfu,
            Policy::Random,
            Policy::Belady,
            Policy::Hybrid,
            Policy::TinyLfu,
        ] {
            let a = simulate(&seq, 8, p, &nxt, 0.5);
            let b = simulate(&seq, 8, p, &nxt, 0.5);
            assert_eq!(a, b, "{p:?} must be deterministic run-to-run");
        }
    }

    #[test]
    fn freaky_hazard_beats_or_matches_lru() {
        let seq: Vec<u32> = (0..8000)
            .map(|i| {
                let r = (i * 2654435761u64 as usize) as u64;
                ((r % 300).min((r >> 16) % 300)) as u32
            })
            .collect();
        let nxt = next_use(&seq);
        let lru = simulate(&seq, 32, Policy::Lru, &nxt, 0.5);
        let fh = simulate_freaky(&seq, 32, FreakyMode::HazardOnly);
        assert!(
            fh + 1e-9 >= lru - 0.02,
            "hazard should be competitive with LRU: fh={fh} lru={lru}"
        );
    }

    #[test]
    fn freaky_full_beats_lru_on_sweeping_trace() {
        let seq = crate::synthetic_trace(60_000, 800, 1.0, 3_000, 7);
        let nxt = next_use(&seq);
        let lru = simulate(&seq, 64, Policy::Lru, &nxt, 0.5);
        let freaky = simulate_freaky(&seq, 64, FreakyMode::Full);
        assert!(
            freaky > lru,
            "freaky(full) should beat LRU on a sweeping trace: freaky={freaky} lru={lru}"
        );
    }

    fn content_trace_and_scores() -> (Vec<u32>, Vec<f32>) {
        let h: u32 = 50;
        let mut seq: Vec<u32> = vec![h];
        for f in 1..=30u32 {
            seq.push(f);
        }
        seq.push(h);

        let mut cscore = vec![-1.0f32; (h as usize) + 1];
        cscore[h as usize] = 5.0;
        (seq, cscore)
    }

    #[test]
    fn freaky_content_keeps_genuinely_reused_key_and_never_worse_at_cw_zero() {
        let (seq, cscore) = content_trace_and_scores();
        const K: usize = 4;

        let base = simulate_freaky(&seq, K, FreakyMode::Full);
        let content = simulate_freaky_content(&seq, K, &cscore, 1.0);

        assert!(
            content >= base,
            "freaky+content must never underperform plain freaky: content={content} base={base}"
        );
        assert!(
            content > base,
            "freaky+content should keep the genuinely-reused key H that hazard-only evicts: \
             content={content} base={base}"
        );

        let cw_zero = simulate_freaky_content(&seq, K, &cscore, 0.0);
        assert_eq!(cw_zero, base, "cw=0 must reduce exactly to simulate_freaky");
    }
}
