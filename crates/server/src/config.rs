pub struct Config {
    pub bind: String,
    pub budget_bytes: usize,
    pub shards: usize,
    pub content_model_path: Option<String>,
    pub refresh_ms: u64,
    pub content_budget: usize,
    pub dump_path: String,
    pub dump_interval_ms: u64,
}

impl Config {
    pub fn from_env() -> Config {
        let bind = std::env::var("FREAKY_BIND").unwrap_or_else(|_| "127.0.0.1:6969".into());
        let budget_mb: usize = std::env::var("FREAKY_BUDGET_MB")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(256);
        let shards: usize = std::env::var("FREAKY_SHARDS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or_else(|| {
                std::thread::available_parallelism()
                    .map(|n| n.get())
                    .unwrap_or(4)
            });
        let content_model_path = std::env::var("FREAKY_CONTENT_MODEL")
            .ok()
            .filter(|s| !s.is_empty());
        let refresh_ms: u64 = std::env::var("FREAKY_REFRESH_MS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(500);
        let content_budget: usize = std::env::var("FREAKY_CONTENT_BUDGET")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(256);
        let dump_path =
            std::env::var("FREAKY_DUMP_PATH").unwrap_or_else(|_| "freaky.felakv".into());
        let dump_interval_ms: u64 = std::env::var("FREAKY_DUMP_INTERVAL_MS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        Config {
            bind,
            budget_bytes: budget_mb * 1024 * 1024,
            shards,
            content_model_path,
            refresh_ms,
            content_budget,
            dump_path,
            dump_interval_ms,
        }
    }
}
