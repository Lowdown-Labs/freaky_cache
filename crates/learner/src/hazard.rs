pub fn hazard_score(dt: f64, count: u64) -> f64 {
    (1.0 + count as f64).ln() - (1.0 + dt.max(0.0)).ln()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_beats_stale_at_equal_frequency() {
        assert!(
            hazard_score(1.0, 10) > hazard_score(100.0, 10),
            "smaller dt -> higher keep"
        );
    }

    #[test]
    fn frequent_beats_rare_at_equal_recency() {
        assert!(
            hazard_score(5.0, 100) > hazard_score(5.0, 2),
            "higher count -> higher keep"
        );
    }

    #[test]
    fn combines_both_dimensions() {
        let frequent_old = hazard_score(20.0, 200);
        let rare_recent = hazard_score(2.0, 1);
        assert!(
            frequent_old > rare_recent,
            "frequency can outweigh a little staleness"
        );
    }
}
