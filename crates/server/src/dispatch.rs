use bytes::Bytes;
use proto::RespValue;
use std::path::PathBuf;
use store::{Bgsave, Store};

fn err(msg: &str) -> RespValue {
    RespValue::Error(msg.to_string())
}

fn dump_path(args: &[RespValue], store: &Store) -> PathBuf {
    match args.first().and_then(arg_bytes) {
        Some(p) => PathBuf::from(String::from_utf8_lossy(p).into_owned()),
        None => store.default_dump_path().to_path_buf(),
    }
}

fn arg_bytes(v: &RespValue) -> Option<&Bytes> {
    match v {
        RespValue::Bulk(b) => Some(b),
        _ => None,
    }
}

pub fn dispatch(cmd: &RespValue, store: &Store) -> RespValue {
    let items = match cmd {
        RespValue::Array(items) if !items.is_empty() => items,
        _ => return err("ERR invalid request"),
    };
    let name = match arg_bytes(&items[0]) {
        Some(b) => b.to_ascii_uppercase(),
        None => return err("ERR invalid command name"),
    };
    let args = &items[1..];

    match name.as_slice() {
        b"PING" => RespValue::Simple("PONG".into()),
        b"INFO" => RespValue::Bulk(Bytes::from(store.info())),
        b"BGSAVE" => match store.begin_bgsave(dump_path(args, store)) {
            Bgsave::Started => RespValue::Simple("Background saving started".into()),
            Bgsave::AlreadyRunning => err("ERR background save already in progress"),
        },
        b"SAVE" => match store.save(&dump_path(args, store)) {
            Ok(_) => RespValue::Simple("OK".into()),
            Err(e) => err(&format!("ERR save failed: {e}")),
        },
        b"GET" => {
            if args.len() != 1 {
                return err("ERR wrong number of arguments for 'get'");
            }
            let key = match arg_bytes(&args[0]) {
                Some(b) => b,
                None => return err("ERR bad key"),
            };
            match store.get(key) {
                Some(v) => RespValue::Bulk(v),
                None => RespValue::Null,
            }
        }
        b"SET" => {
            if args.len() != 2 && args.len() != 4 {
                return err("ERR wrong number of arguments for 'set'");
            }
            let key = match arg_bytes(&args[0]) {
                Some(b) => b,
                None => return err("ERR bad key"),
            };
            let val = match arg_bytes(&args[1]) {
                Some(b) => b.clone(),
                None => return err("ERR bad value"),
            };
            let mut ttl_ms: Option<u64> = None;
            if args.len() == 4 {
                let opt = arg_bytes(&args[2]).map(|b| b.to_ascii_uppercase());
                let amt = arg_bytes(&args[3])
                    .and_then(|b| std::str::from_utf8(b).ok()?.parse::<u64>().ok());
                match (opt.as_deref(), amt) {
                    (Some(b"EX"), Some(s)) => match s.checked_mul(1000) {
                        Some(ms) => ttl_ms = Some(ms),
                        None => return err("ERR invalid expire time in 'set' command"),
                    },
                    (Some(b"PX"), Some(ms)) => ttl_ms = Some(ms),
                    _ => return err("ERR syntax error"),
                }
            }
            store.set(key, val, ttl_ms);
            RespValue::Simple("OK".into())
        }
        b"DEL" => {
            if args.is_empty() {
                return err("ERR wrong number of arguments for 'del'");
            }
            let mut n = 0i64;
            for a in args {
                if let Some(k) = arg_bytes(a) {
                    if store.del(k) {
                        n += 1;
                    }
                }
            }
            RespValue::Integer(n)
        }
        b"EXISTS" => {
            if args.is_empty() {
                return err("ERR wrong number of arguments for 'exists'");
            }
            let mut n = 0i64;
            for a in args {
                if let Some(k) = arg_bytes(a) {
                    if store.exists(k) {
                        n += 1;
                    }
                }
            }
            RespValue::Integer(n)
        }
        b"INCR" => {
            if args.len() != 1 {
                return err("ERR wrong number of arguments for 'incr'");
            }
            let key = match arg_bytes(&args[0]) {
                Some(b) => b,
                None => return err("ERR bad key"),
            };
            match store.incr(key) {
                Ok(n) => RespValue::Integer(n),
                Err(()) => err("ERR value is not an integer or out of range"),
            }
        }
        b"MGET" => {
            if args.is_empty() {
                return err("ERR wrong number of arguments for 'mget'");
            }
            let mut out = Vec::with_capacity(args.len());
            for a in args {
                match arg_bytes(a).and_then(|k| store.get(k)) {
                    Some(v) => out.push(RespValue::Bulk(v)),
                    None => out.push(RespValue::Null),
                }
            }
            RespValue::Array(out)
        }
        b"EXPIRE" => {
            if args.len() != 2 {
                return err("ERR wrong number of arguments for 'expire'");
            }
            let key = match arg_bytes(&args[0]) {
                Some(b) => b,
                None => return err("ERR bad key"),
            };
            let secs =
                arg_bytes(&args[1]).and_then(|b| std::str::from_utf8(b).ok()?.parse::<u64>().ok());
            match secs {
                Some(s) => match s.checked_mul(1000) {
                    Some(ms) => RespValue::Integer(if store.expire(key, ms) { 1 } else { 0 }),
                    None => err("ERR invalid expire time in 'expire' command"),
                },
                None => err("ERR value is not an integer or out of range"),
            }
        }
        b"TTL" => {
            if args.len() != 1 {
                return err("ERR wrong number of arguments for 'ttl'");
            }
            let key = match arg_bytes(&args[0]) {
                Some(b) => b,
                None => return err("ERR bad key"),
            };
            match store.ttl_ms(key) {
                None => RespValue::Integer(-2),
                Some(-1) => RespValue::Integer(-1),
                Some(ms) => RespValue::Integer((ms + 999) / 1000),
            }
        }
        _ => err(&format!(
            "ERR unknown command '{}'",
            String::from_utf8_lossy(&name)
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bytes::Bytes;
    use proto::RespValue;
    use store::Store;

    fn cmd(parts: &[&[u8]]) -> RespValue {
        RespValue::Array(
            parts
                .iter()
                .map(|p| RespValue::Bulk(Bytes::copy_from_slice(p)))
                .collect(),
        )
    }

    #[test]
    fn ping_returns_pong() {
        let s = Store::new(1 << 20, 4);
        assert_eq!(
            dispatch(&cmd(&[b"PING"]), &s),
            RespValue::Simple("PONG".into())
        );
    }

    #[test]
    fn set_then_get_roundtrip() {
        let s = Store::new(1 << 20, 4);
        assert_eq!(
            dispatch(&cmd(&[b"SET", b"k", b"v"]), &s),
            RespValue::Simple("OK".into())
        );
        assert_eq!(
            dispatch(&cmd(&[b"GET", b"k"]), &s),
            RespValue::Bulk(Bytes::from_static(b"v"))
        );
    }

    #[test]
    fn get_miss_is_null() {
        let s = Store::new(1 << 20, 4);
        assert_eq!(dispatch(&cmd(&[b"GET", b"absent"]), &s), RespValue::Null);
    }

    #[test]
    fn unknown_command_is_error_not_panic() {
        let s = Store::new(1 << 20, 4);
        match dispatch(&cmd(&[b"WOBBLE"]), &s) {
            RespValue::Error(_) => {}
            other => panic!("expected error, got {other:?}"),
        }
    }

    #[test]
    fn wrong_arity_is_error() {
        let s = Store::new(1 << 20, 4);
        match dispatch(&cmd(&[b"GET"]), &s) {
            RespValue::Error(_) => {}
            other => panic!("expected arity error, got {other:?}"),
        }
    }

    #[test]
    fn mget_mixes_hits_and_nulls() {
        let s = Store::new(1 << 20, 4);
        dispatch(&cmd(&[b"SET", b"a", b"1"]), &s);
        let r = dispatch(&cmd(&[b"MGET", b"a", b"b"]), &s);
        assert_eq!(
            r,
            RespValue::Array(vec![
                RespValue::Bulk(Bytes::from_static(b"1")),
                RespValue::Null
            ])
        );
    }

    #[test]
    fn set_incomplete_option_is_error() {
        let s = Store::new(1 << 20, 4);
        match dispatch(&cmd(&[b"SET", b"k", b"v", b"EX"]), &s) {
            RespValue::Error(_) => {}
            other => panic!("expected error, got {other:?}"),
        }
    }

    #[test]
    fn set_trailing_junk_is_error() {
        let s = Store::new(1 << 20, 4);
        match dispatch(&cmd(&[b"SET", b"k", b"v", b"EX", b"10", b"JUNK"]), &s) {
            RespValue::Error(_) => {}
            other => panic!("expected error, got {other:?}"),
        }
    }

    #[test]
    fn set_ex_overflow_is_error_not_panic() {
        let s = Store::new(1 << 20, 4);
        let huge = u64::MAX.to_string();
        match dispatch(&cmd(&[b"SET", b"k", b"v", b"EX", huge.as_bytes()]), &s) {
            RespValue::Error(_) => {}
            other => panic!("expected error, got {other:?}"),
        }
    }

    #[test]
    fn info_reports_hits_misses_and_keys() {
        let s = Store::new(1 << 20, 4);
        dispatch(&cmd(&[b"SET", b"a", b"1"]), &s);
        dispatch(&cmd(&[b"GET", b"a"]), &s);
        dispatch(&cmd(&[b"GET", b"a"]), &s);
        dispatch(&cmd(&[b"GET", b"nope"]), &s);
        let body = match dispatch(&cmd(&[b"INFO"]), &s) {
            RespValue::Bulk(b) => String::from_utf8(b.to_vec()).unwrap(),
            other => panic!("expected bulk info, got {other:?}"),
        };
        assert!(body.contains("keyspace_hits:2"), "info was: {body}");
        assert!(body.contains("keyspace_misses:1"), "info was: {body}");
        assert!(body.contains("sets:1"), "info was: {body}");
        assert!(body.contains("keys:1"), "info was: {body}");
        assert!(body.contains("hit_rate:0.6667"), "info was: {body}");
    }

    #[test]
    fn info_accepts_and_ignores_section_arg() {
        let s = Store::new(1 << 20, 4);
        match dispatch(&cmd(&[b"INFO", b"stats"]), &s) {
            RespValue::Bulk(_) => {}
            other => panic!("expected bulk, got {other:?}"),
        }
    }

    #[test]
    fn save_writes_a_readable_snapshot() {
        let s = Store::new(1 << 20, 4);
        dispatch(&cmd(&[b"SET", b"k", b"v"]), &s);
        let path =
            std::env::temp_dir().join(format!("freaky_dispatch_{}.felakv", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let pbytes = path.to_str().unwrap().as_bytes();
        match dispatch(&cmd(&[b"SAVE", pbytes]), &s) {
            RespValue::Simple(ref sstr) if sstr == "OK" => {}
            other => panic!("expected +OK, got {other:?}"),
        }

        let f = std::fs::File::open(&path).unwrap();
        let mut rd = store::dump::SnapshotReader::open(f).unwrap();
        let mut found = false;
        while let Some(r) = rd.next_record().unwrap() {
            if r.key.as_ref() == b"k" {
                found = true;
            }
        }
        assert!(found, "saved snapshot contains the key");
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn bgsave_returns_started() {
        let s = Store::new(1 << 20, 4);
        let path = std::env::temp_dir().join(format!("freaky_bg_{}.felakv", std::process::id()));
        let _ = std::fs::remove_file(&path);
        match dispatch(&cmd(&[b"BGSAVE", path.to_str().unwrap().as_bytes()]), &s) {
            RespValue::Simple(ref sstr) if sstr == "Background saving started" => {}
            other => panic!("expected +Background saving started, got {other:?}"),
        }

        std::thread::sleep(std::time::Duration::from_millis(100));
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn expire_overflow_is_error_not_panic() {
        let s = Store::new(1 << 20, 4);
        dispatch(&cmd(&[b"SET", b"k", b"v"]), &s);
        let huge = u64::MAX.to_string();
        match dispatch(&cmd(&[b"EXPIRE", b"k", huge.as_bytes()]), &s) {
            RespValue::Error(_) => {}
            other => panic!("expected error, got {other:?}"),
        }
    }
}
