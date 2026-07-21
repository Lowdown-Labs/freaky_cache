fn fnv1a(bytes: &[u8]) -> u64 {
    const OFFSET_BASIS: u64 = 0xcbf29ce484222325;
    const PRIME: u64 = 0x100000001b3;
    let mut hash = OFFSET_BASIS;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(PRIME);
    }
    hash
}

fn mix64(mut x: u64) -> u64 {
    x ^= x >> 33;
    x = x.wrapping_mul(0xff51afd7ed558ccd);
    x ^= x >> 33;
    x = x.wrapping_mul(0xc4ceb9fe1a85ec53);
    x ^= x >> 33;
    x
}

fn hash_bytes(bytes: &[u8]) -> u64 {
    mix64(fnv1a(bytes))
}

pub struct Ring {
    vnodes: Vec<(u64, usize)>,
}

impl Ring {
    pub fn new(num_nodes: usize, vnodes_per_node: usize) -> Ring {
        let mut vnodes = Vec::with_capacity(num_nodes * vnodes_per_node);
        for node_idx in 0..num_nodes {
            for v in 0..vnodes_per_node {
                let label = format!("{node_idx}-{v}");
                let hash = hash_bytes(label.as_bytes());
                vnodes.push((hash, node_idx));
            }
        }
        vnodes.sort_unstable_by_key(|&(h, _)| h);
        Ring { vnodes }
    }

    pub fn node_for(&self, key: &[u8]) -> usize {
        assert!(!self.vnodes.is_empty(), "ring has no nodes");
        let key_hash = hash_bytes(key);

        let idx = self.vnodes.partition_point(|&(h, _)| h < key_hash);
        let idx = if idx == self.vnodes.len() { 0 } else { idx };
        self.vnodes[idx].1
    }

    pub fn num_nodes(&self) -> usize {
        self.vnodes
            .iter()
            .map(|&(_, n)| n)
            .max()
            .map(|m| m + 1)
            .unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_key_always_maps_to_same_node() {
        let ring = Ring::new(5, 160);
        let node1 = ring.node_for(b"hello");
        let node2 = ring.node_for(b"hello");
        assert_eq!(node1, node2);
    }

    #[test]
    fn distribution_is_roughly_even_across_8_nodes() {
        let ring = Ring::new(8, 160);
        let mut counts = [0u32; 8];
        let total = 100_000;
        for i in 0..total {
            let key = format!("key-{i}");
            let node = ring.node_for(key.as_bytes());
            counts[node] += 1;
        }
        for (node, &count) in counts.iter().enumerate() {
            let pct = count as f64 / total as f64 * 100.0;
            assert!(
                (8.0..=17.0).contains(&pct),
                "node {node} got {pct:.2}% of keys, expected roughly 8-17%"
            );
        }
    }

    #[test]
    fn adding_a_node_only_reshuffles_a_small_fraction_of_keys() {
        let n = 8;
        let ring_n = Ring::new(n, 160);
        let ring_n_plus_1 = Ring::new(n + 1, 160);

        let total = 100_000;
        let mut moved = 0;
        for i in 0..total {
            let key = format!("reshuffle-key-{i}");
            let before = ring_n.node_for(key.as_bytes());
            let after = ring_n_plus_1.node_for(key.as_bytes());
            if before != after {
                moved += 1;
            }
        }
        let fraction_moved = moved as f64 / total as f64;

        let bound = 2.0 / n as f64;
        assert!(
            fraction_moved < bound,
            "fraction moved {fraction_moved:.4} exceeds bound {bound:.4}"
        );
    }

    #[test]
    fn single_node_gets_every_key() {
        let ring = Ring::new(1, 160);
        for i in 0..1000 {
            let key = format!("k-{i}");
            assert_eq!(ring.node_for(key.as_bytes()), 0);
        }
    }

    #[test]
    fn fnv1a_is_deterministic() {
        assert_eq!(fnv1a(b"abc"), fnv1a(b"abc"));
        assert_ne!(fnv1a(b"abc"), fnv1a(b"abd"));
    }

    #[test]
    fn num_nodes_reports_node_count() {
        assert_eq!(Ring::new(5, 160).num_nodes(), 5);
        assert_eq!(Ring::new(1, 160).num_nodes(), 1);
    }
}
