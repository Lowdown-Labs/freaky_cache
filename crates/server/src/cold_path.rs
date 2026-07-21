use content::ContentModel;
use std::sync::Arc;
use std::time::Duration;
use store::Store;

const CONTENT_WEIGHT: f64 = 0.5;

fn content_gate(freq: u64) -> f64 {
    let f = freq.max(1) as f64;
    (-(f - 1.0) / 3.0).exp()
}

fn keep_score(dt: u64, freq: u64, content_score: f64) -> f32 {
    let hazard = learner::hazard_score(dt as f64, freq);
    (hazard + CONTENT_WEIGHT * content_gate(freq) * content_score) as f32
}

pub fn spawn(
    store: Arc<Store>,
    model: Option<Arc<ContentModel>>,
    refresh_ms: u64,
    content_budget: usize,
) {
    std::thread::spawn(move || {
        let interval = Duration::from_millis(refresh_ms.max(1));

        let combine = |dt: u64, freq: u64, cs: f32| -> f32 { keep_score(dt, freq, cs as f64) };
        loop {
            std::thread::sleep(interval);
            match &model {
                Some(m) => {
                    let score = |key: &[u8], val: &[u8]| -> f32 { m.score(key, val) };
                    store.refresh_keep_scores_cached(&combine, Some(&score), content_budget);
                }
                None => {
                    store.refresh_keep_scores_cached(&combine, None::<&fn(&[u8], &[u8]) -> f32>, 0);
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use bytes::Bytes;
    use std::sync::Arc;
    use std::time::Duration;
    use store::Store;

    #[test]
    fn content_gate_is_one_at_freq_one_and_decays_with_frequency() {
        assert!(
            (content_gate(1) - 1.0).abs() < 1e-9,
            "gate(1) == 1.0 exactly"
        );
        assert!(
            content_gate(4) < content_gate(1),
            "gate decreases as freq rises"
        );
        assert!(content_gate(10) < content_gate(4), "gate keeps decreasing");
        assert!(
            content_gate(0) <= content_gate(1) + 1e-9,
            "freq is floored at 1 (freq=0 treated like freq=1)"
        );
    }

    #[test]
    fn keep_score_matches_pure_hazard_when_no_content_signal() {
        let dt = 5u64;
        let freq = 3u64;
        let expected = learner::hazard_score(dt as f64, freq) as f32;
        assert_eq!(
            keep_score(dt, freq, 0.0),
            expected,
            "content_score=0 -> pure hazard"
        );
    }

    #[test]
    fn keep_score_rewards_positive_content_signal() {
        let dt = 5u64;
        let freq = 1u64;
        let with_content = keep_score(dt, freq, 10.0);
        let without = keep_score(dt, freq, 0.0);
        assert!(
            with_content > without,
            "a strong positive content score raises keep_score"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn spawned_task_runs_without_blocking_the_store() {
        let store = Arc::new(Store::new(1 << 20, 4));
        store.set(b"k", Bytes::from_static(b"v"), None);
        spawn(store.clone(), None, 10, 0);
        tokio::time::sleep(Duration::from_millis(150)).await;
        assert_eq!(
            store.get(b"k"),
            Some(Bytes::from_static(b"v")),
            "store still serves gets fine"
        );
    }
}
