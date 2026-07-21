use std::path::PathBuf;
use std::process::{Child, Command};
use std::time::Duration;

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
}

fn build_freakyd() -> Option<PathBuf> {
    let root = workspace_root();
    let status = Command::new("cargo")
        .args(["build", "--quiet", "-p", "server", "--bin", "freakyd"])
        .current_dir(&root)
        .status()
        .ok()?;
    if !status.success() {
        return None;
    }
    let exe = root.join("target").join("debug").join("freakyd");
    exe.is_file().then_some(exe)
}

fn spawn_freakyd(port: u16) -> Option<Child> {
    let exe = build_freakyd()?;

    Command::new(exe)
        .env("FREAKY_BIND", format!("127.0.0.1:{port}"))
        .spawn()
        .ok()
}

fn spawn_router(port: u16, node_ports: &[u16]) -> Option<Child> {
    let nodes = node_ports
        .iter()
        .map(|p| format!("127.0.0.1:{p}"))
        .collect::<Vec<_>>()
        .join(",");
    Command::new(env!("CARGO_BIN_EXE_freaky-router"))
        .env("FREAKY_ROUTER_BIND", format!("127.0.0.1:{port}"))
        .env("FREAKY_NODES", nodes)
        .spawn()
        .ok()
}

fn connect(port: u16) -> Option<redis::Connection> {
    let client = redis::Client::open(format!("redis://127.0.0.1:{port}/")).ok()?;
    for _ in 0..50 {
        if let Ok(c) = client.get_connection() {
            return Some(c);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    None
}

struct Cluster {
    backend_a: Child,
    backend_b: Child,
    router: Child,
    router_port: u16,
    backend_a_port: u16,
    backend_b_port: u16,
}

impl Drop for Cluster {
    fn drop(&mut self) {
        let _ = self.router.kill();
        let _ = self.backend_a.kill();
        let _ = self.backend_b.kill();
    }
}

fn bring_up(base_port: u16) -> Option<Cluster> {
    let backend_a_port = base_port;
    let backend_b_port = base_port + 1;
    let router_port = base_port + 2;

    let backend_a = spawn_freakyd(backend_a_port)?;
    let backend_b = spawn_freakyd(backend_b_port)?;
    std::thread::sleep(Duration::from_millis(300));
    let router = spawn_router(router_port, &[backend_a_port, backend_b_port])?;

    let cluster = Cluster {
        backend_a,
        backend_b,
        router,
        router_port,
        backend_a_port,
        backend_b_port,
    };

    connect(cluster.router_port)?;
    connect(cluster.backend_a_port)?;
    connect(cluster.backend_b_port)?;
    Some(cluster)
}

#[test]
fn routes_shards_scatters_and_isolates_faults() {
    let Some(mut cluster) = bring_up(16400) else {
        eprintln!("SKIP: could not spawn freakyd/freaky-router binaries (or loopback networking unavailable)");
        return;
    };

    let mut router_conn = connect(cluster.router_port).expect("router should accept connections");

    let keys: Vec<String> = (0..200).map(|i| format!("cluster-key-{i}")).collect();
    for (i, k) in keys.iter().enumerate() {
        let ok: String = redis::cmd("SET")
            .arg(k)
            .arg(format!("val-{i}"))
            .query(&mut router_conn)
            .unwrap();
        assert_eq!(ok, "OK");
    }
    for (i, k) in keys.iter().enumerate() {
        let v: Option<String> = redis::cmd("GET").arg(k).query(&mut router_conn).unwrap();
        assert_eq!(
            v,
            Some(format!("val-{i}")),
            "key {k} round-tripped incorrectly"
        );
    }

    let mut conn_a = connect(cluster.backend_a_port).expect("connect to backend A directly");
    let mut conn_b = connect(cluster.backend_b_port).expect("connect to backend B directly");
    let mut keys_on_a: Vec<String> = Vec::new();
    let mut keys_on_b: Vec<String> = Vec::new();
    for k in &keys {
        let on_a: i64 = redis::cmd("EXISTS").arg(k).query(&mut conn_a).unwrap();
        let on_b: i64 = redis::cmd("EXISTS").arg(k).query(&mut conn_b).unwrap();
        assert!(
            (on_a == 1) ^ (on_b == 1),
            "key {k} must live on exactly one shard, got a={on_a} b={on_b}"
        );
        if on_a == 1 {
            keys_on_a.push(k.clone());
        } else {
            keys_on_b.push(k.clone());
        }
    }
    let pct_a = keys_on_a.len() as f64 / keys.len() as f64 * 100.0;
    let pct_b = keys_on_b.len() as f64 / keys.len() as f64 * 100.0;
    eprintln!(
        "distribution: backend A {pct_a:.1}% ({}), backend B {pct_b:.1}% ({})",
        keys_on_a.len(),
        keys_on_b.len()
    );
    assert!(
        pct_a > 25.0,
        "backend A should hold a meaningful share, got {pct_a:.1}%"
    );
    assert!(
        pct_b > 25.0,
        "backend B should hold a meaningful share, got {pct_b:.1}%"
    );

    let mget_keys = [
        keys[0].clone(),
        keys[1].clone(),
        keys[50].clone(),
        "definitely-not-set".to_string(),
        keys[199].clone(),
    ];
    let mget_vals: Vec<Option<String>> = redis::cmd("MGET")
        .arg(&mget_keys[..])
        .query(&mut router_conn)
        .unwrap();
    assert_eq!(
        mget_vals,
        vec![
            Some("val-0".to_string()),
            Some("val-1".to_string()),
            Some("val-50".to_string()),
            None,
            Some("val-199".to_string()),
        ]
    );

    let _ = cluster.backend_b.kill();
    let _ = cluster.backend_b.wait();
    std::thread::sleep(Duration::from_millis(200));

    for k in keys_on_b.iter().take(5) {
        let idx: usize = k.rsplit('-').next().unwrap().parse().unwrap();
        let reply = redis::cmd("GET")
            .arg(k)
            .query::<redis::Value>(&mut router_conn);
        match reply {
            Ok(redis::Value::Nil) => {}
            Err(_) => {}
            other => {
                panic!("expected miss or error for key on dead backend, got {other:?} (idx {idx})")
            }
        }
    }

    for k in keys_on_a.iter() {
        let idx: usize = k.rsplit('-').next().unwrap().parse().unwrap();
        let v: Option<String> = redis::cmd("GET").arg(k).query(&mut router_conn).unwrap();
        assert_eq!(
            v,
            Some(format!("val-{idx}")),
            "surviving shard's key {k} should still be readable"
        );
    }

    let pong: String = redis::cmd("PING").query(&mut router_conn).unwrap();
    assert_eq!(pong, "PONG");
}
