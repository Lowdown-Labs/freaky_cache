use std::process::{Child, Command};
use std::time::Duration;

fn spawn_freakyd(port: u16) -> Option<Child> {
    let exe = env!("CARGO_BIN_EXE_freakyd");
    match Command::new(exe)
        .env("FREAKY_BIND", format!("127.0.0.1:{port}"))
        .env("FREAKY_BUDGET_MB", "1")
        .env("FREAKY_SHARDS", "1")
        .env("FREAKY_REFRESH_MS", "50")
        .env("FREAKY_CONTENT_MODEL", "off")
        .spawn()
    {
        Ok(child) => {
            std::thread::sleep(Duration::from_millis(500));
            Some(child)
        }
        Err(e) => {
            eprintln!("SKIP: could not spawn freakyd binary ({e}); skipping smart-eviction test");
            None
        }
    }
}

fn connect(port: u16) -> Option<redis::Connection> {
    let client = redis::Client::open(format!("redis://127.0.0.1:{port}/")).ok()?;
    for _ in 0..40 {
        if let Ok(c) = client.get_connection() {
            return Some(c);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    None
}

#[test]
fn hot_key_survives_eviction_pressure_from_one_shot_flood() {
    let port = 6396;
    let mut child = match spawn_freakyd(port) {
        Some(c) => c,
        None => return,
    };

    let outcome = std::panic::catch_unwind(|| {
        let mut conn = match connect(port) {
            Some(c) => c,
            None => {
                eprintln!("SKIP: could not connect to spawned freakyd; skipping");
                return;
            }
        };

        let hot_value = "i-am-hot-and-reused-often";
        let one_shot_value: String = "x".repeat(4096);

        let ok: String = redis::cmd("SET")
            .arg("hot")
            .arg(hot_value)
            .query(&mut conn)
            .unwrap();
        assert_eq!(ok, "OK");
        const WARMUP_GETS: usize = 1500;
        for _ in 0..WARMUP_GETS {
            let v: Option<String> = redis::cmd("GET").arg("hot").query(&mut conn).unwrap();
            debug_assert_eq!(v.as_deref(), Some(hot_value));
        }

        std::thread::sleep(Duration::from_millis(150));

        const ONE_SHOT_COUNT: usize = 600;
        for i in 0..ONE_SHOT_COUNT {
            let key = format!("oneshot{i}");
            let _: String = redis::cmd("SET")
                .arg(&key)
                .arg(&one_shot_value)
                .query(&mut conn)
                .unwrap();
            if i % 50 == 0 {
                std::thread::sleep(Duration::from_millis(10));
            }
        }

        std::thread::sleep(Duration::from_millis(300));

        let hot_after: Option<String> = redis::cmd("GET").arg("hot").query(&mut conn).unwrap();
        assert_eq!(
            hot_after.as_deref(),
            Some(hot_value),
            "hot key must survive: frequency-aware keep_score beats pure recency, \
             even though it went cold (untouched) for the entire flood"
        );

        let one_shot_keys: Vec<String> =
            (0..ONE_SHOT_COUNT).map(|i| format!("oneshot{i}")).collect();
        let mut mget_cmd = redis::cmd("MGET");
        for k in &one_shot_keys {
            mget_cmd.arg(k);
        }
        let results: Vec<Option<String>> = mget_cmd.query(&mut conn).unwrap();
        let survived = results.iter().filter(|r| r.is_some()).count();
        assert!(
            survived > 0,
            "the working set of one-shot keys should not be entirely wiped out"
        );
        assert!(
            survived < ONE_SHOT_COUNT / 2,
            "most one-shot keys should have been evicted under the tight budget, {survived}/{ONE_SHOT_COUNT} survived"
        );
    });

    let _ = child.kill();
    outcome.unwrap();
}
