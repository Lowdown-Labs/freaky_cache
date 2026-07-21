use oracle::{next_use, simulate, Policy};

fn trace(n: usize, num_keys: u32) -> Vec<u32> {
    let mut state = 0xDEAD_BEEF_CAFE_1234u64;
    (0..n)
        .map(|_| {
            state ^= state >> 12;
            state ^= state << 25;
            state ^= state >> 27;
            let r = state.wrapping_mul(0x2545F4914F6CDD1D);

            let a = (r % num_keys as u64) as u32;
            let b = (r >> 20) as u32 % num_keys;
            a.min(b)
        })
        .collect()
}

#[test]
fn belady_dominates_every_policy_at_every_k() {
    let seq = trace(5_000, 200);
    let nxt = next_use(&seq);
    let others = [
        Policy::Lru,
        Policy::Fifo,
        Policy::Lfu,
        Policy::Random,
        Policy::Hybrid,
        Policy::TinyLfu,
    ];
    for &k in &[4usize, 8, 16, 32, 64, 128] {
        let belady = simulate(&seq, k, Policy::Belady, &nxt, 0.5);
        for &p in &others {
            let hr = simulate(&seq, k, p, &nxt, 0.5);
            assert!(
                belady + 1e-9 >= hr,
                "Belady must be the ceiling: K={k} {p:?}={hr} > belady={belady}"
            );
        }
    }
}

#[test]
fn belady_is_ceiling_on_long_trace_with_aging_active() {
    let seq = trace(25_000, 400);
    let nxt = next_use(&seq);
    let others = [
        Policy::Lru,
        Policy::Fifo,
        Policy::Lfu,
        Policy::Random,
        Policy::Hybrid,
        Policy::TinyLfu,
    ];
    for &k in &[8usize, 32, 128, 512] {
        let belady = simulate(&seq, k, Policy::Belady, &nxt, 0.5);
        for &p in &others {
            let hr = simulate(&seq, k, p, &nxt, 0.5);
            assert!(
                belady + 1e-9 >= hr,
                "Belady must be the ceiling under aging: K={k} {p:?}={hr} > belady={belady}"
            );
        }
    }
}
