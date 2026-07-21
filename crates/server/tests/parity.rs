use std::process::{Child, Command};
use std::time::Duration;

fn spawn_freakyd(port: u16) -> Child {
    let exe = env!("CARGO_BIN_EXE_freakyd");
    let child = Command::new(exe)
        .env("FREAKY_BIND", format!("127.0.0.1:{port}"))
        .spawn()
        .expect("spawn freakyd");
    std::thread::sleep(Duration::from_millis(500));
    child
}

fn connect(port: u16) -> redis::Connection {
    let client = redis::Client::open(format!("redis://127.0.0.1:{port}/")).unwrap();
    for _ in 0..40 {
        if let Ok(c) = client.get_connection() {
            return c;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("could not connect to freakyd on port {port}");
}

#[test]
fn freakyd_answers_real_redis_client() {
    let port = 6398;
    let mut child = spawn_freakyd(port);
    let outcome = std::panic::catch_unwind(|| {
        let mut conn = connect(port);

        let pong: String = redis::cmd("PING").query(&mut conn).unwrap();
        assert_eq!(pong, "PONG");

        let ok: String = redis::cmd("SET")
            .arg("k1")
            .arg("hello")
            .query(&mut conn)
            .unwrap();
        assert_eq!(ok, "OK");

        let hit: Option<String> = redis::cmd("GET").arg("k1").query(&mut conn).unwrap();
        assert_eq!(hit, Some("hello".to_string()));

        let miss: Option<String> = redis::cmd("GET").arg("missing").query(&mut conn).unwrap();
        assert_eq!(miss, None, "a miss must be nil, exactly like Redis");

        let ex: i64 = redis::cmd("EXISTS").arg("k1").query(&mut conn).unwrap();
        assert_eq!(ex, 1);
        let nex: i64 = redis::cmd("EXISTS")
            .arg("missing")
            .query(&mut conn)
            .unwrap();
        assert_eq!(nex, 0);

        let c1: i64 = redis::cmd("INCR").arg("counter").query(&mut conn).unwrap();
        assert_eq!(c1, 1);
        let c2: i64 = redis::cmd("INCR").arg("counter").query(&mut conn).unwrap();
        assert_eq!(c2, 2);

        let mg: Vec<Option<String>> = redis::cmd("MGET")
            .arg("k1")
            .arg("missing")
            .arg("counter")
            .query(&mut conn)
            .unwrap();
        assert_eq!(
            mg,
            vec![Some("hello".to_string()), None, Some("2".to_string())]
        );

        let deleted: i64 = redis::cmd("DEL").arg("k1").query(&mut conn).unwrap();
        assert_eq!(deleted, 1);
        let gone: Option<String> = redis::cmd("GET").arg("k1").query(&mut conn).unwrap();
        assert_eq!(gone, None);

        let ttl_noexp: i64 = redis::cmd("TTL").arg("counter").query(&mut conn).unwrap();
        assert_eq!(ttl_noexp, -1, "no expiry -> -1");
        let ttl_missing: i64 = redis::cmd("TTL").arg("nope").query(&mut conn).unwrap();
        assert_eq!(ttl_missing, -2, "missing key -> -2");

        let ok2: String = redis::cmd("SET")
            .arg("tk")
            .arg("v")
            .query(&mut conn)
            .unwrap();
        assert_eq!(ok2, "OK");
        let exp: i64 = redis::cmd("EXPIRE")
            .arg("tk")
            .arg("100")
            .query(&mut conn)
            .unwrap();
        assert_eq!(exp, 1);
        let ttl_set: i64 = redis::cmd("TTL").arg("tk").query(&mut conn).unwrap();
        assert!(ttl_set > 0 && ttl_set <= 100, "ttl in range, got {ttl_set}");
    });
    let _ = child.kill();
    let _ = child.wait();
    outcome.unwrap();
}

fn have_redis_server() -> bool {
    Command::new("redis-server")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

#[test]
fn freakyd_matches_redis_server() {
    if !have_redis_server() {
        eprintln!("SKIP: redis-server not on PATH; byte-parity comparison needs it installed");
        return;
    }
    let corpus: Vec<Vec<&str>> = vec![
        vec!["PING"],
        vec!["SET", "k1", "hello"],
        vec!["GET", "k1"],
        vec!["GET", "missing"],
        vec!["EXISTS", "k1"],
        vec!["INCR", "counter"],
        vec!["INCR", "counter"],
        vec!["MGET", "k1", "missing", "counter"],
        vec!["DEL", "k1"],
        vec!["GET", "k1"],
        vec!["TTL", "counter"],
    ];
    let run = |port: u16| -> Vec<redis::Value> {
        let mut conn = connect(port);
        corpus
            .iter()
            .map(|parts| {
                let mut c = redis::cmd(parts[0]);
                for p in &parts[1..] {
                    c.arg(*p);
                }
                c.query(&mut conn)
                    .unwrap_or_else(|e| redis::Value::SimpleString(format!("ERR {e}")))
            })
            .collect()
    };

    let mut redis_proc = Command::new("redis-server")
        .args(["--port", "6399", "--save", ""])
        .spawn()
        .expect("spawn redis-server");
    std::thread::sleep(Duration::from_millis(500));
    let redis_out = run(6399);
    let _ = redis_proc.kill();
    let _ = redis_proc.wait();

    let mut freaky_proc = spawn_freakyd(6397);
    let freaky_out = run(6397);
    let _ = freaky_proc.kill();
    let _ = freaky_proc.wait();

    assert_eq!(
        freaky_out, redis_out,
        "freakyd replies must match redis-server"
    );
}
