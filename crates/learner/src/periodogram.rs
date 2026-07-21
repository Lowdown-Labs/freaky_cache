pub fn detect_period(demand: &[f64], min_p: usize, max_p: usize) -> Option<usize> {
    let n = demand.len();
    let hi = max_p.min(n / 2);
    if n < 8 || min_p > hi {
        return None;
    }
    let mean = demand.iter().sum::<f64>() / n as f64;
    let variance = demand.iter().map(|&d| (d - mean).powi(2)).sum::<f64>() / n as f64;
    if variance < 1e-9 {
        return None;
    }
    let mut best_p = 0usize;
    let mut best_power = 0.0f64;
    for p in min_p..=hi {
        let w = std::f64::consts::TAU / p as f64;
        let (mut re, mut im) = (0.0f64, 0.0f64);
        for (t, &d) in demand.iter().enumerate() {
            let dev = d - mean;
            re += dev * (w * t as f64).cos();
            im -= dev * (w * t as f64).sin();
        }
        let power = re * re + im * im;
        if power > best_power {
            best_power = power;
            best_p = p;
        }
    }

    let total = variance * n as f64;
    if best_p == 0 || best_power / (total * n as f64) < 1e-3 {
        return None;
    }
    Some(best_p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_a_clean_period() {
        let demand: Vec<f64> = (0..240)
            .map(|t| 1.0 + (t as f64 * std::f64::consts::TAU / 12.0).sin())
            .collect();
        let p = detect_period(&demand, 2, 60).unwrap();
        assert_eq!(p, 12, "should recover the true period");
    }

    #[test]
    fn flat_series_has_no_period() {
        let demand = vec![3.0; 200];
        assert!(
            detect_period(&demand, 2, 60).is_none(),
            "flat -> no dominant period"
        );
    }

    #[test]
    fn too_short_is_none() {
        assert!(detect_period(&[1.0, 2.0, 1.0], 2, 60).is_none());
    }
}
