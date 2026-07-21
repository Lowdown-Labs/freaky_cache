pub struct CountMinSketch {
    width: usize,
    depth: usize,
    counters: Vec<u32>,
    seeds: Vec<u64>,
}

impl CountMinSketch {
    pub fn new(width: usize, depth: usize) -> Self {
        let seeds = (0..depth)
            .map(|i| 0x9E3779B97F4A7C15u64.wrapping_mul(i as u64 + 1))
            .collect();
        CountMinSketch {
            width,
            depth,
            counters: vec![0; width * depth],
            seeds,
        }
    }

    fn index(&self, row: usize, key_hash: u64) -> usize {
        let h = key_hash ^ self.seeds[row];
        let mixed = h.wrapping_mul(0xff51afd7ed558ccd);
        row * self.width + (mixed as usize % self.width)
    }

    pub fn increment(&mut self, key_hash: u64) {
        for row in 0..self.depth {
            let idx = self.index(row, key_hash);
            self.counters[idx] = self.counters[idx].saturating_add(1);
        }
    }

    pub fn estimate(&self, key_hash: u64) -> u32 {
        (0..self.depth)
            .map(|row| self.counters[self.index(row, key_hash)])
            .min()
            .unwrap_or(0)
    }

    pub fn reset_halve(&mut self) {
        for c in &mut self.counters {
            *c >>= 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_increase_and_estimate_is_lower_bound_ish() {
        let mut s = CountMinSketch::new(64, 4);
        for _ in 0..5 {
            s.increment(12345);
        }
        assert!(
            s.estimate(12345) >= 5,
            "estimate never underscores true count"
        );
        assert_eq!(
            s.estimate(99999),
            0,
            "unseen key estimates 0 in a sparse sketch"
        );
    }

    #[test]
    fn halving_ages_counts() {
        let mut s = CountMinSketch::new(64, 4);
        for _ in 0..8 {
            s.increment(7);
        }
        s.reset_halve();
        assert_eq!(s.estimate(7), 4, "halving divides counts by 2");
    }
}
