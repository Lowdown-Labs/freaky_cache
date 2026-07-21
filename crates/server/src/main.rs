#![forbid(unsafe_code)]

mod cold_path;
mod config;
mod conn;
mod dispatch;

use config::Config;
use conn::handle_conn;
use std::sync::Arc;
use store::Store;
use tokio::net::TcpListener;

fn load_content_model(spec: &str) -> Option<Arc<content::ContentModel>> {
    if spec.eq_ignore_ascii_case("embedded") {
        println!("freakyd: content-aware eviction ON (embedded model)");
        return Some(Arc::new(content::default_model()));
    }
    let bytes = match std::fs::read(spec) {
        Ok(b) => b,
        Err(e) => {
            eprintln!("freakyd: could not read content model {spec}: {e}; running hazard-only");
            return None;
        }
    };
    match content::ContentModel::load(&bytes) {
        Ok(m) => {
            println!("freakyd: content-aware eviction ON (custom model from {spec})");
            Some(Arc::new(m))
        }
        Err(e) => {
            eprintln!("freakyd: could not parse content model {spec}: {e}; running hazard-only");
            None
        }
    }
}

fn main() {
    let cfg = Config::from_env();
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async move {
        let mut store = Store::new(cfg.budget_bytes, cfg.shards);
        store.set_default_dump_path(cfg.dump_path.clone().into());
        let store = Arc::new(store);

        if cfg.dump_interval_ms > 0 {
            let st = store.clone();
            let path: std::path::PathBuf = cfg.dump_path.clone().into();
            let interval = std::time::Duration::from_millis(cfg.dump_interval_ms);
            println!(
                "freakyd: auto-dump every {}ms -> {}",
                cfg.dump_interval_ms, cfg.dump_path
            );
            std::thread::spawn(move || loop {
                std::thread::sleep(interval);
                st.begin_bgsave(path.clone());
            });
        }

        let model = match cfg.content_model_path.as_deref() {
            None => {
                println!("freakyd: content-aware eviction ON (embedded model)");
                Some(Arc::new(content::default_model()))
            }
            Some(s) if s.eq_ignore_ascii_case("off") || s.eq_ignore_ascii_case("none") => {
                println!(
                    "freakyd: content scoring disabled (FREAKY_CONTENT_MODEL={s}); hazard-only"
                );
                None
            }
            Some(spec) => load_content_model(spec),
        };
        cold_path::spawn(store.clone(), model, cfg.refresh_ms, cfg.content_budget);

        let listener = TcpListener::bind(&cfg.bind).await.expect("bind");
        println!(
            "freakyd listening on {} (budget {} MB)",
            cfg.bind,
            cfg.budget_bytes / 1024 / 1024
        );
        loop {
            match listener.accept().await {
                Ok((sock, _)) => {
                    let st = store.clone();
                    tokio::spawn(async move { handle_conn(sock, st).await });
                }
                Err(e) => eprintln!("accept error: {e}"),
            }
        }
    });
}
