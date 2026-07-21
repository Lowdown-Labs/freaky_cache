use crate::ring::Ring;
use bytes::Bytes;
use proto::RespValue;
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq)]
pub enum Reassemble {
    Mget { order: Vec<(usize, usize)> },
    SumInt,
}

impl Reassemble {
    pub fn combine(&self, replies: &HashMap<usize, RespValue>) -> RespValue {
        for v in replies.values() {
            if let RespValue::Error(_) = v {
                return v.clone();
            }
        }
        match self {
            Reassemble::Mget { order } => {
                let mut out = Vec::with_capacity(order.len());
                for &(node, idx) in order {
                    let val = match replies.get(&node) {
                        Some(RespValue::Array(items)) => {
                            items.get(idx).cloned().unwrap_or(RespValue::Null)
                        }
                        _ => RespValue::Null,
                    };
                    out.push(val);
                }
                RespValue::Array(out)
            }
            Reassemble::SumInt => {
                let mut sum = 0i64;
                for v in replies.values() {
                    if let RespValue::Integer(n) = v {
                        sum += n;
                    }
                }
                RespValue::Integer(sum)
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Plan {
    Direct(RespValue),
    Single {
        node: usize,
        cmd: RespValue,
    },
    Scatter {
        per_node: Vec<(usize, RespValue)>,
        reassemble: Reassemble,
    },
}

fn err(msg: &str) -> RespValue {
    RespValue::Error(msg.to_string())
}

fn arg_bytes(v: &RespValue) -> Option<&Bytes> {
    match v {
        RespValue::Bulk(b) => Some(b),
        _ => None,
    }
}

fn cmd_of(parts: Vec<RespValue>) -> RespValue {
    RespValue::Array(parts)
}

pub fn plan(cmd: &RespValue, ring: &Ring) -> Plan {
    let items = match cmd {
        RespValue::Array(items) if !items.is_empty() => items,
        _ => return Plan::Direct(err("ERR invalid request")),
    };
    let name = match arg_bytes(&items[0]) {
        Some(b) => b.to_ascii_uppercase(),
        None => return Plan::Direct(err("ERR invalid command name")),
    };
    let args = &items[1..];

    match name.as_slice() {
        b"PING" => match args.len() {
            0 => Plan::Direct(RespValue::Simple("PONG".into())),
            1 => Plan::Direct(RespValue::Bulk(
                arg_bytes(&args[0])
                    .cloned()
                    .unwrap_or_else(|| Bytes::from_static(b"")),
            )),
            _ => Plan::Direct(err("ERR wrong number of arguments for 'ping'")),
        },
        b"MGET" => {
            if args.is_empty() {
                return Plan::Direct(err("ERR wrong number of arguments for 'mget'"));
            }

            let mut per_node_keys: HashMap<usize, Vec<Bytes>> = HashMap::new();
            let mut order = Vec::with_capacity(args.len());
            for a in args {
                let key = match arg_bytes(a) {
                    Some(k) => k.clone(),
                    None => {
                        return Plan::Direct(err("ERR bad key"));
                    }
                };
                let node = ring.node_for(&key);
                let bucket = per_node_keys.entry(node).or_default();
                order.push((node, bucket.len()));
                bucket.push(key);
            }
            let per_node = per_node_keys
                .into_iter()
                .map(|(node, keys)| {
                    let mut parts = vec![RespValue::Bulk(Bytes::from_static(b"MGET"))];
                    parts.extend(keys.into_iter().map(RespValue::Bulk));
                    (node, cmd_of(parts))
                })
                .collect();
            Plan::Scatter {
                per_node,
                reassemble: Reassemble::Mget { order },
            }
        }
        b"DEL" => {
            if args.is_empty() {
                return Plan::Direct(err("ERR wrong number of arguments for 'del'"));
            }
            let mut per_node_keys: HashMap<usize, Vec<Bytes>> = HashMap::new();
            for a in args {
                let key = match arg_bytes(a) {
                    Some(k) => k.clone(),
                    None => return Plan::Direct(err("ERR bad key")),
                };
                let node = ring.node_for(&key);
                per_node_keys.entry(node).or_default().push(key);
            }
            if per_node_keys.len() == 1 {
                let node = *per_node_keys.keys().next().unwrap();
                Plan::Single {
                    node,
                    cmd: cmd.clone(),
                }
            } else {
                let per_node = per_node_keys
                    .into_iter()
                    .map(|(node, keys)| {
                        let mut parts = vec![RespValue::Bulk(Bytes::from_static(b"DEL"))];
                        parts.extend(keys.into_iter().map(RespValue::Bulk));
                        (node, cmd_of(parts))
                    })
                    .collect();
                Plan::Scatter {
                    per_node,
                    reassemble: Reassemble::SumInt,
                }
            }
        }
        b"GET" | b"SET" | b"EXISTS" | b"INCR" | b"TTL" | b"EXPIRE" => {
            match args.first().and_then(arg_bytes) {
                Some(key) => Plan::Single {
                    node: ring.node_for(key),
                    cmd: cmd.clone(),
                },
                None => Plan::Direct(err(&format!(
                    "ERR wrong number of arguments for '{}'",
                    String::from_utf8_lossy(&name).to_lowercase()
                ))),
            }
        }
        _ => match args.first().and_then(arg_bytes) {
            Some(key) => Plan::Single {
                node: ring.node_for(key),
                cmd: cmd.clone(),
            },
            None => Plan::Direct(err(&format!(
                "ERR unknown command '{}'",
                String::from_utf8_lossy(&name)
            ))),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bytes::Bytes;

    fn cmd(parts: &[&[u8]]) -> RespValue {
        RespValue::Array(
            parts
                .iter()
                .map(|p| RespValue::Bulk(Bytes::copy_from_slice(p)))
                .collect(),
        )
    }

    fn key_for_node(ring: &Ring, want_node: usize, tag: &str) -> Vec<u8> {
        for i in 0..10_000 {
            let k = format!("{tag}-{i}");
            if ring.node_for(k.as_bytes()) == want_node {
                return k.into_bytes();
            }
        }
        panic!("could not find a key mapping to node {want_node}");
    }

    #[test]
    fn ping_with_no_arg_is_direct_pong() {
        let ring = Ring::new(2, 160);
        let p = plan(&cmd(&[b"PING"]), &ring);
        assert_eq!(p, Plan::Direct(RespValue::Simple("PONG".into())));
    }

    #[test]
    fn ping_with_message_echoes_it_directly() {
        let ring = Ring::new(2, 160);
        let p = plan(&cmd(&[b"PING", b"hello"]), &ring);
        assert_eq!(
            p,
            Plan::Direct(RespValue::Bulk(Bytes::from_static(b"hello")))
        );
    }

    #[test]
    fn get_routes_to_ring_node_for_key() {
        let ring = Ring::new(4, 160);
        let key = b"somekey";
        let expected_node = ring.node_for(key);
        let p = plan(&cmd(&[b"GET", key]), &ring);
        assert_eq!(
            p,
            Plan::Single {
                node: expected_node,
                cmd: cmd(&[b"GET", key])
            }
        );
    }

    #[test]
    fn set_routes_on_first_key_only() {
        let ring = Ring::new(4, 160);
        let key = b"setkey";
        let expected_node = ring.node_for(key);
        let p = plan(&cmd(&[b"SET", key, b"val"]), &ring);
        assert_eq!(
            p,
            Plan::Single {
                node: expected_node,
                cmd: cmd(&[b"SET", key, b"val"])
            }
        );
    }

    #[test]
    fn get_missing_key_is_error() {
        let ring = Ring::new(4, 160);
        let p = plan(&cmd(&[b"GET"]), &ring);
        match p {
            Plan::Direct(RespValue::Error(_)) => {}
            other => panic!("expected direct error, got {other:?}"),
        }
    }

    #[test]
    fn mget_across_two_nodes_splits_and_reassembles_correctly() {
        let ring = Ring::new(2, 160);
        let k0 = key_for_node(&ring, 0, "n0");
        let k1 = key_for_node(&ring, 1, "n1");

        let p = plan(&cmd(&[b"MGET", &k1, &k0]), &ring);
        let (per_node, reassemble) = match p {
            Plan::Scatter {
                per_node,
                reassemble,
            } => (per_node, reassemble),
            other => panic!("expected scatter, got {other:?}"),
        };
        assert_eq!(per_node.len(), 2, "two distinct nodes involved");

        let node1_cmd = per_node.iter().find(|(n, _)| *n == 1).unwrap();
        assert_eq!(
            node1_cmd.1,
            cmd_of(vec![
                RespValue::Bulk(Bytes::from_static(b"MGET")),
                RespValue::Bulk(Bytes::copy_from_slice(&k1))
            ])
        );
        let node0_cmd = per_node.iter().find(|(n, _)| *n == 0).unwrap();
        assert_eq!(
            node0_cmd.1,
            cmd_of(vec![
                RespValue::Bulk(Bytes::from_static(b"MGET")),
                RespValue::Bulk(Bytes::copy_from_slice(&k0))
            ])
        );

        let order = match reassemble {
            Reassemble::Mget { order } => order,
            other => panic!("expected Mget reassemble, got {other:?}"),
        };
        assert_eq!(order, vec![(1, 0), (0, 0)]);

        let mut replies = HashMap::new();
        replies.insert(
            1usize,
            RespValue::Array(vec![RespValue::Bulk(Bytes::from_static(b"v1"))]),
        );
        replies.insert(0usize, RespValue::Array(vec![RespValue::Null]));
        let combined = Reassemble::Mget { order }.combine(&replies);
        assert_eq!(
            combined,
            RespValue::Array(vec![
                RespValue::Bulk(Bytes::from_static(b"v1")),
                RespValue::Null
            ])
        );
    }

    #[test]
    fn mget_all_on_one_node_still_scatters_with_single_entry() {
        let ring = Ring::new(1, 160);
        let p = plan(&cmd(&[b"MGET", b"a", b"b"]), &ring);
        match p {
            Plan::Scatter { per_node, .. } => assert_eq!(per_node.len(), 1),
            other => panic!("expected scatter, got {other:?}"),
        }
    }

    #[test]
    fn del_across_two_nodes_scatters_and_sums() {
        let ring = Ring::new(2, 160);
        let k0 = key_for_node(&ring, 0, "d0");
        let k1 = key_for_node(&ring, 1, "d1");
        let p = plan(&cmd(&[b"DEL", &k0, &k1]), &ring);
        match p {
            Plan::Scatter {
                per_node,
                reassemble: Reassemble::SumInt,
            } => {
                assert_eq!(per_node.len(), 2);
                let mut replies = HashMap::new();
                replies.insert(0usize, RespValue::Integer(1));
                replies.insert(1usize, RespValue::Integer(1));
                assert_eq!(Reassemble::SumInt.combine(&replies), RespValue::Integer(2));
                let _ = replies;
            }
            other => panic!("expected scatter with SumInt, got {other:?}"),
        }
    }

    #[test]
    fn del_all_on_one_node_is_single_not_scatter() {
        let ring = Ring::new(1, 160);
        let p = plan(&cmd(&[b"DEL", b"a", b"b"]), &ring);
        match p {
            Plan::Single { node: 0, .. } => {}
            other => panic!("expected single, got {other:?}"),
        }
    }

    #[test]
    fn unknown_command_routes_on_arg1_if_present() {
        let ring = Ring::new(4, 160);
        let key = b"somekey";
        let expected_node = ring.node_for(key);
        let p = plan(&cmd(&[b"WOBBLE", key]), &ring);
        assert_eq!(
            p,
            Plan::Single {
                node: expected_node,
                cmd: cmd(&[b"WOBBLE", key])
            }
        );
    }

    #[test]
    fn mget_combine_surfaces_error_from_dead_shard_instead_of_nil() {
        let order = vec![(0usize, 0usize), (1usize, 0usize)];
        let mut replies = HashMap::new();
        replies.insert(
            0usize,
            RespValue::Array(vec![RespValue::Bulk(Bytes::from_static(b"v0"))]),
        );
        replies.insert(1usize, RespValue::Error("ERR backend unavailable".into()));
        let combined = Reassemble::Mget { order }.combine(&replies);
        match combined {
            RespValue::Error(_) => {}
            other => panic!("expected error to surface from dead shard, got {other:?}"),
        }
    }

    #[test]
    fn del_combine_surfaces_error_from_dead_shard_instead_of_partial_sum() {
        let mut replies = HashMap::new();
        replies.insert(0usize, RespValue::Integer(1));
        replies.insert(1usize, RespValue::Error("ERR backend unavailable".into()));
        let combined = Reassemble::SumInt.combine(&replies);
        match combined {
            RespValue::Error(_) => {}
            other => panic!("expected error to surface from dead shard, got {other:?}"),
        }
    }

    #[test]
    fn unknown_command_with_no_args_is_direct_error() {
        let ring = Ring::new(4, 160);
        let p = plan(&cmd(&[b"WOBBLE"]), &ring);
        match p {
            Plan::Direct(RespValue::Error(_)) => {}
            other => panic!("expected direct error, got {other:?}"),
        }
    }
}
