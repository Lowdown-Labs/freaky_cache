pub struct Config {
    pub bind: String,
    pub nodes: Vec<String>,
}

impl Config {
    pub fn from_env() -> Config {
        let bind = std::env::var("FREAKY_ROUTER_BIND").unwrap_or_else(|_| "127.0.0.1:6380".into());
        let nodes_env = std::env::var("FREAKY_NODES")
            .expect("FREAKY_NODES must be set to a comma-separated list of host:port backends");
        let nodes: Vec<String> = nodes_env
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        if nodes.is_empty() {
            panic!("FREAKY_NODES must contain at least one host:port backend");
        }
        Config { bind, nodes }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_comma_separated_nodes() {
        std::env::set_var(
            "FREAKY_NODES",
            " 127.0.0.1:7000, 127.0.0.1:7001 ,127.0.0.1:7002",
        );
        std::env::remove_var("FREAKY_ROUTER_BIND");
        let cfg = Config::from_env();
        assert_eq!(cfg.bind, "127.0.0.1:6380");
        assert_eq!(
            cfg.nodes,
            vec![
                "127.0.0.1:7000".to_string(),
                "127.0.0.1:7001".to_string(),
                "127.0.0.1:7002".to_string()
            ]
        );
        std::env::remove_var("FREAKY_NODES");
    }
}
