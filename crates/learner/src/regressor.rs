pub struct ReuseRegressor {
    pub w: Vec<f64>,
    lr: f64,
    l2: f64,
}

impl ReuseRegressor {
    pub fn new(lr: f64) -> Self {
        ReuseRegressor {
            w: vec![0.0, 1.0, -1.0, 0.0, 0.0],
            lr,
            l2: 1e-5,
        }
    }

    pub fn predict(&self, x: &[f64]) -> f64 {
        self.w.iter().zip(x).map(|(a, b)| a * b).sum()
    }

    pub fn update(&mut self, x: &[f64], y: f64) {
        let err = self.predict(x) - y;
        for (i, &xi) in x.iter().enumerate().take(self.w.len()) {
            self.w[i] -= self.lr * (err * xi + self.l2 * self.w[i]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn init_reproduces_hazard_ordering() {
        let reg = ReuseRegressor::new(0.01);
        let dt = 7.0_f64;
        let count = 3_u64;
        let x = vec![1.0, (1.0 + dt).ln(), (1.0 + count as f64).ln(), 0.0, 0.0];
        let expected = (1.0 + dt).ln() - (1.0 + count as f64).ln();
        assert!((reg.predict(&x) - expected).abs() < 1e-12);
    }

    #[test]
    fn sgd_converges_toward_constant_label() {
        let mut reg = ReuseRegressor::new(0.05);
        let x = vec![
            1.0,
            0.4_f64.ln_1p(),
            2.0_f64.ln_1p(),
            1.0_f64.ln_1p(),
            0.5_f64.ln_1p(),
        ];
        let target = 3.0;
        for _ in 0..2000 {
            reg.update(&x, target);
        }
        let pred = reg.predict(&x);
        assert!(
            (pred - target).abs() < 0.05,
            "expected convergence toward {target}, got {pred}"
        );
    }
}
