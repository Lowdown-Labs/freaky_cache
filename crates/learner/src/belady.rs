use crate::regressor::ReuseRegressor;
use std::collections::HashMap;

const EWMA_ALPHA: f64 = 0.3;

struct KeyRec {
    last_tick: u64,
    first_tick: u64,
    count: u64,
    ewma_gap: f64,
    last_feat: Vec<f64>,
}

pub struct BeladyLearner {
    reg: ReuseRegressor,
    ticks: u64,
    stats: HashMap<u32, KeyRec>,
}

impl BeladyLearner {
    fn feature_vec(dt: f64, count: u64, age: f64, ewma_gap: f64) -> Vec<f64> {
        vec![
            1.0,
            (1.0 + dt.max(0.0)).ln(),
            (1.0 + count as f64).ln(),
            (1.0 + age.max(0.0)).ln(),
            (1.0 + ewma_gap.max(0.0)).ln(),
        ]
    }

    pub fn new(lr: f64) -> Self {
        BeladyLearner {
            reg: ReuseRegressor::new(lr),
            ticks: 0,
            stats: HashMap::new(),
        }
    }

    pub fn new_default() -> Self {
        Self::new(0.01)
    }

    pub fn features(&self, k: u32, tick: u64) -> Vec<f64> {
        match self.stats.get(&k) {
            Some(st) => {
                let dt = tick.saturating_sub(st.last_tick) as f64;
                let age = tick.saturating_sub(st.first_tick) as f64;
                Self::feature_vec(dt, st.count, age, st.ewma_gap)
            }
            None => Self::feature_vec(0.0, 0, 0.0, 0.0),
        }
    }

    pub fn observe(&mut self, k: u32, tick: u64) {
        if let Some(st) = self.stats.get(&k) {
            let gap = tick.saturating_sub(st.last_tick) as f64;
            let label = (1.0 + gap).ln();
            let feat = st.last_feat.clone();
            self.reg.update(&feat, label);
        }

        let entry = self.stats.entry(k).or_insert_with(|| KeyRec {
            last_tick: tick,
            first_tick: tick,
            count: 0,
            ewma_gap: 0.0,
            last_feat: Vec::new(),
        });

        if entry.count > 0 {
            let gap = tick.saturating_sub(entry.last_tick) as f64;
            entry.ewma_gap = EWMA_ALPHA * gap + (1.0 - EWMA_ALPHA) * entry.ewma_gap;
        }
        entry.count += 1;
        entry.last_tick = tick;

        let age = tick.saturating_sub(entry.first_tick) as f64;
        entry.last_feat = Self::feature_vec(0.0, entry.count, age, entry.ewma_gap);

        self.ticks += 1;
    }

    pub fn keep_score(&self, k: u32) -> f64 {
        if !self.stats.contains_key(&k) {
            return f64::NEG_INFINITY;
        }
        let x = self.features(k, self.ticks);
        -self.reg.predict(&x)
    }

    pub fn weights(&self) -> &[f64] {
        &self.reg.w
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_key_scores_neg_infinity() {
        let bl = BeladyLearner::new_default();
        assert_eq!(bl.keep_score(999), f64::NEG_INFINITY);
    }

    #[test]
    fn hot_key_outranks_unseen_key() {
        let mut bl = BeladyLearner::new_default();
        for t in 0..500u64 {
            bl.observe(1, t);
        }
        assert!(bl.keep_score(1) > bl.keep_score(424242));
    }

    #[test]
    fn learns_short_reuse_distance_on_a_tight_cycle() {
        let mut bl = BeladyLearner::new(0.003);
        let total = 4_000u64;
        for i in 0..total {
            let v = if i % 3 == 0 {
                1
            } else if i % 50 == 0 {
                2
            } else {
                (1000 + i) as u32
            };
            bl.observe(v, i);
        }
        assert!(
            bl.keep_score(1) > bl.keep_score(2),
            "short-reuse-distance key should rank above long-reuse-distance key: score1={} score2={}",
            bl.keep_score(1),
            bl.keep_score(2)
        );
    }
}
