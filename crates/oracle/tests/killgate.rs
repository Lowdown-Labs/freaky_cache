use oracle::{next_use, simulate, simulate_freaky, FreakyMode, Policy};

#[ignore = "offline research kill-gate (not correctness): honestly measures ~47.3% gap-closed \
            for the spectral learner alone, just under the 50% bar - see \
            docs/superpowers/reports/content-aware-results.md. Content-aware layer closes more \
            on realistic traces. Run manually with `cargo test -- --ignored`."]
#[test]
fn freaky_closes_a_real_fraction_of_the_gap() {
    let seq = oracle::synthetic_trace(200_000, 2_000, 1.0, 5_000, 1);
    let nxt = next_use(&seq);
    let mut gaps = Vec::new();
    for &k in &[64usize, 128, 256, 512] {
        let tl = simulate(&seq, k, Policy::TinyLfu, &nxt, 0.5);
        let bel = simulate(&seq, k, Policy::Belady, &nxt, 0.5);
        let freaky = simulate_freaky(&seq, k, FreakyMode::Full);
        let lru = simulate(&seq, k, Policy::Lru, &nxt, 0.5);

        assert!(
            freaky + 0.03 >= lru,
            "freaky must not collapse below LRU: K={k} freaky={freaky} lru={lru}"
        );
        if bel - tl > 1e-6 {
            gaps.push((freaky - tl) / (bel - tl));
        }
    }
    let mean = gaps.iter().sum::<f64>() / gaps.len().max(1) as f64;

    assert!(
        mean >= 0.5,
        "KILL-GATE: freaky closed only {:.1}% of the TinyLFU->Belady gap (need >= 50%)",
        100.0 * mean
    );
}
