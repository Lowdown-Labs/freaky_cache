use crate::{solve_spd, HARMONICS, RIDGE_LAMBDA};
use std::collections::HashMap;

pub struct SpectralForecaster {
    freqs: Vec<f64>,
    dim: usize,
    gram: Vec<Vec<f64>>,
    moments: HashMap<u32, Vec<f64>>,
    buckets_seen: usize,
}

impl SpectralForecaster {
    pub fn new(period_buckets: usize) -> Self {
        let p = period_buckets.max(2) as f64;
        let freqs: Vec<f64> = (1..=HARMONICS)
            .map(|j| std::f64::consts::TAU * j as f64 / p)
            .collect();
        let dim = 1 + 2 * HARMONICS;
        SpectralForecaster {
            freqs,
            dim,
            gram: vec![vec![0.0; dim]; dim],
            moments: HashMap::new(),
            buckets_seen: 0,
        }
    }

    pub fn basis(&self, t: f64) -> Vec<f64> {
        let mut b = Vec::with_capacity(self.dim);
        b.push(1.0);
        for &w in &self.freqs {
            b.push((w * t).cos());
            b.push((w * t).sin());
        }
        b
    }

    pub fn observe_bucket(&mut self, bucket_t: f64, key_demands: &HashMap<u32, f64>) {
        let phi = self.basis(bucket_t);
        for i in 0..self.dim {
            for j in 0..self.dim {
                self.gram[i][j] += phi[i] * phi[j];
            }
        }
        for (&k, &d) in key_demands {
            let m = self.moments.entry(k).or_insert_with(|| vec![0.0; self.dim]);
            for i in 0..self.dim {
                m[i] += phi[i] * d;
            }
        }
        self.buckets_seen += 1;
    }

    pub fn ready(&self) -> bool {
        self.buckets_seen >= self.dim
    }

    fn regularized_gram(&self) -> Vec<Vec<f64>> {
        let mut g = self.gram.clone();
        for (i, row) in g.iter_mut().enumerate().take(self.dim) {
            row[i] += RIDGE_LAMBDA;
        }
        g
    }

    pub fn prepare(&self, t_future: f64) -> Option<Vec<f64>> {
        let phi = self.basis(t_future);
        solve_spd(&self.regularized_gram(), &phi)
    }

    pub fn forecast_with(&self, u: &[f64], key: u32) -> f64 {
        match self.moments.get(&key) {
            Some(m) => u.iter().zip(m).map(|(a, b)| a * b).sum(),
            None => 0.0,
        }
    }

    pub fn forecast(&self, key: u32, t_future: f64) -> f64 {
        match self.prepare(t_future) {
            Some(u) => self.forecast_with(&u, key),
            None => 0.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn basis_has_right_shape_and_dc() {
        let f = SpectralForecaster::new(12);
        let b = f.basis(0.0);
        assert_eq!(b.len(), 1 + 2 * crate::HARMONICS);
        assert_eq!(b[0], 1.0, "DC term");
        assert!((b[1] - 1.0).abs() < 1e-12, "cos(0)=1");
        assert!(b[2].abs() < 1e-12, "sin(0)=0");
    }

    #[test]
    fn forecasts_a_periodic_key_high_at_its_peak() {
        let period = 12usize;
        let mut f = SpectralForecaster::new(period);
        for t in 0..120usize {
            let mut d = HashMap::new();
            let phase = ((t % period) as f64 - 3.0).abs();
            let hot = if phase < 1.5 { 10.0 } else { 0.0 };
            d.insert(7u32, hot);
            d.insert(9u32, 1.0);
            f.observe_bucket(t as f64, &d);
        }
        assert!(f.ready());

        let hot_t = 123.0;
        let s7 = f.forecast(7, hot_t);
        let s9 = f.forecast(9, hot_t);
        assert!(
            s7 > s9 + 1.0,
            "peak-phase key forecast higher: s7={s7} s9={s9}"
        );
    }

    #[test]
    fn unknown_key_forecasts_zero() {
        let mut f = SpectralForecaster::new(8);
        let mut d = HashMap::new();
        d.insert(1u32, 5.0);
        for t in 0..40 {
            f.observe_bucket(t as f64, &d);
        }
        assert_eq!(f.forecast(999, 5.0), 0.0);
    }
}
