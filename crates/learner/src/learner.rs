use crate::{detect_period, hazard_score, SpectralForecaster, BUCKET_SIZE, WARMUP_BUCKETS};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpectralMode {
    Off,
    Raw,
    Anticipation,
    CycleAhead,
}

#[derive(Clone, Copy, Debug)]
pub struct LearnerConfig {
    pub mode: SpectralMode,
    pub forecast_weight: f64,
    pub horizon_frac: f64,
    pub warmup_buckets: usize,
    pub bucket_size: usize,
}

impl Default for LearnerConfig {
    fn default() -> Self {
        LearnerConfig {
            mode: SpectralMode::Raw,
            forecast_weight: 1.0,
            horizon_frac: 0.0,
            warmup_buckets: WARMUP_BUCKETS,
            bucket_size: BUCKET_SIZE,
        }
    }
}

struct KeyStat {
    last_tick: u64,
    count: u64,
}

pub struct Learner {
    ticks: u64,
    key_stats: HashMap<u32, KeyStat>,
    bucket_idx: u64,
    cur_bucket_fill: usize,
    cur_bucket_demand: HashMap<u32, f64>,
    warmup_demand: Vec<std::collections::HashMap<u32, f64>>,
    forecaster: Option<SpectralForecaster>,
    detected_period: Option<usize>,
    solve_u: Option<Vec<f64>>,
    spectral_enabled: bool,
    cfg: LearnerConfig,
}

impl Learner {
    pub fn new() -> Self {
        Self::with_config(LearnerConfig::default())
    }

    pub fn new_hazard_only() -> Self {
        Self::with_config(LearnerConfig {
            mode: SpectralMode::Off,
            ..Default::default()
        })
    }

    pub fn with_config(cfg: LearnerConfig) -> Self {
        Learner {
            ticks: 0,
            key_stats: HashMap::new(),
            bucket_idx: 0,
            cur_bucket_fill: 0,
            cur_bucket_demand: HashMap::new(),
            warmup_demand: Vec::new(),
            forecaster: None,
            detected_period: None,
            solve_u: None,
            spectral_enabled: cfg.mode != SpectralMode::Off,
            cfg,
        }
    }

    pub fn observe(&mut self, key: u32, tick: u64) {
        self.ticks += 1;
        let st = self.key_stats.entry(key).or_insert(KeyStat {
            last_tick: tick,
            count: 0,
        });
        st.last_tick = tick;
        st.count += 1;

        *self.cur_bucket_demand.entry(key).or_insert(0.0) += 1.0;
        self.cur_bucket_fill += 1;
        if self.cur_bucket_fill >= self.cfg.bucket_size {
            self.close_bucket();
        }
    }

    fn close_bucket(&mut self) {
        let t = self.bucket_idx as f64;

        if let Some(f) = self.forecaster.as_mut() {
            f.observe_bucket(t, &self.cur_bucket_demand);
        } else if self.spectral_enabled {
            self.warmup_demand.push(self.cur_bucket_demand.clone());
        }

        if self.spectral_enabled
            && self.forecaster.is_none()
            && self.warmup_demand.len() == self.cfg.warmup_buckets
        {
            if let Some(p) = self.detect_period_from_keys() {
                self.detected_period = Some(p);
                let mut f = SpectralForecaster::new(p);
                for (b, snap) in self.warmup_demand.iter().enumerate() {
                    f.observe_bucket(b as f64, snap);
                }
                self.forecaster = Some(f);
            }
            self.warmup_demand = Vec::new();
        }

        self.bucket_idx += 1;
        self.cur_bucket_fill = 0;
        self.cur_bucket_demand.clear();

        self.solve_u = if let Some(f) = self.forecaster.as_ref().filter(|f| f.ready()) {
            let period = self.detected_period.unwrap_or(1).max(1) as f64;
            let horizon = (period * self.cfg.horizon_frac).round().max(0.0);
            let t_now = self.bucket_idx as f64;
            match self.cfg.mode {
                SpectralMode::Off => None,
                SpectralMode::Raw => f.prepare(t_now + horizon),
                SpectralMode::Anticipation => {
                    match (f.prepare(t_now), f.prepare(t_now + horizon)) {
                        (Some(a), Some(b)) => Some(b.iter().zip(&a).map(|(x, y)| x - y).collect()),
                        _ => None,
                    }
                }
                SpectralMode::CycleAhead => {
                    let p = self.detected_period.unwrap_or(1).max(1);
                    let mut acc: Option<Vec<f64>> = None;
                    for j in 1..=p {
                        if let Some(u) = f.prepare(t_now + j as f64) {
                            match acc.as_mut() {
                                None => acc = Some(u),
                                Some(a) => {
                                    for (x, y) in a.iter_mut().zip(&u) {
                                        *x += *y;
                                    }
                                }
                            }
                        }
                    }
                    acc
                }
            }
        } else {
            None
        };
    }

    fn detect_period_from_keys(&self) -> Option<usize> {
        use std::collections::HashMap;
        let mut totals: HashMap<u32, f64> = HashMap::new();
        for snap in &self.warmup_demand {
            for (&k, &d) in snap {
                *totals.entry(k).or_insert(0.0) += d;
            }
        }
        let mut keys: Vec<(u32, f64)> = totals.into_iter().collect();

        keys.sort_by(|a, b| {
            b.1.partial_cmp(&a.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(a.0.cmp(&b.0))
        });
        let m = 5.min(keys.len());
        let max_p = self.cfg.warmup_buckets / 2;
        let mut periods: Vec<usize> = Vec::new();
        for &(k, _) in keys.iter().take(m) {
            let series: Vec<f64> = self
                .warmup_demand
                .iter()
                .map(|snap| *snap.get(&k).unwrap_or(&0.0))
                .collect();
            if let Some(p) = detect_period(&series, 2, max_p) {
                periods.push(p);
            }
        }
        if periods.is_empty() {
            return None;
        }
        periods.sort_unstable();
        Some(periods[periods.len() / 2])
    }

    pub fn spectral_active(&self) -> bool {
        self.forecaster.as_ref().map(|f| f.ready()).unwrap_or(false)
    }

    pub fn keep_score(&self, key: u32) -> f64 {
        let (dt, count) = match self.key_stats.get(&key) {
            Some(st) => (
                (self.ticks.saturating_sub(st.last_tick.min(self.ticks))) as f64,
                st.count,
            ),
            None => return f64::NEG_INFINITY,
        };
        let hazard = hazard_score(dt, count);

        let spectral = match (self.forecaster.as_ref(), self.solve_u.as_ref()) {
            (Some(f), Some(u)) => self.cfg.forecast_weight * f.forecast_with(u, key),
            _ => 0.0,
        };
        hazard + spectral
    }
}

impl Default for Learner {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cold_key_scores_below_a_warm_key() {
        let mut l = Learner::new();
        for t in 0..1000u64 {
            l.observe(1, t);
        }

        assert!(l.keep_score(1) > l.keep_score(424242));
    }

    #[test]
    fn recent_key_outranks_stale_key_during_warmup() {
        let mut l = Learner::new();

        for t in 0..500u64 {
            l.observe(2, t * 2);
            l.observe(1, t * 2 + 1);
        }
        for t in 1000..1100u64 {
            l.observe(1, t);
        }
        assert!(
            l.keep_score(1) > l.keep_score(2),
            "recently used key kept over stale"
        );
    }

    #[test]
    fn spectral_activates_after_warmup_on_periodic_stream() {
        let mut l = Learner::new();

        let bucket = crate::BUCKET_SIZE as u64;
        let n = (crate::WARMUP_BUCKETS as u64 + 40) * bucket;
        for t in 0..n {
            let hot = ((t / (2 * bucket)) % 4) as u32;
            l.observe(hot, t);
        }
        assert!(
            l.spectral_active(),
            "spectral term should be active after warmup on a periodic stream"
        );
    }
}
