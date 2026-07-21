#![forbid(unsafe_code)]

mod backend;
mod config;
mod ring;
mod route;

use backend::Backend;
use bytes::BytesMut;
use config::Config;
use proto::{encode, parse, RespValue};
use ring::Ring;
use route::{plan, Plan};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const MAX_INFLIGHT: usize = 512 * 1024 * 1024 + 64 * 1024;

fn main() {
    let cfg = Config::from_env();
    let ring = Arc::new(Ring::new(cfg.nodes.len(), 160));
    let nodes = Arc::new(cfg.nodes.clone());
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async move {
        let listener = TcpListener::bind(&cfg.bind).await.expect("bind");
        println!(
            "freaky-router listening on {} routing to {} node(s)",
            cfg.bind,
            ring.num_nodes()
        );
        loop {
            match listener.accept().await {
                Ok((sock, _)) => {
                    let ring = ring.clone();
                    let nodes = nodes.clone();
                    tokio::spawn(async move { handle_conn(sock, ring, nodes).await });
                }
                Err(e) => eprintln!("accept error: {e}"),
            }
        }
    });
}

async fn handle_conn(mut stream: TcpStream, ring: Arc<Ring>, nodes: Arc<Vec<String>>) {
    let mut rbuf = BytesMut::with_capacity(4096);
    let mut wbuf = BytesMut::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    let mut backends: HashMap<usize, Backend> = HashMap::new();

    loop {
        loop {
            match parse(&mut rbuf) {
                Ok(Some(cmd)) => {
                    let reply = execute(&cmd, &ring, &nodes, &mut backends).await;
                    encode(&reply, &mut wbuf);
                }
                Ok(None) => break,
                Err(_) => {
                    let _ = stream.write_all(b"-ERR protocol error\r\n").await;
                    return;
                }
            }
        }
        if !wbuf.is_empty() {
            if stream.write_all(&wbuf).await.is_err() {
                return;
            }
            wbuf.clear();
        }
        match stream.read(&mut chunk).await {
            Ok(0) => return,
            Ok(n) => {
                rbuf.extend_from_slice(&chunk[..n]);
                if rbuf.len() > MAX_INFLIGHT {
                    let _ = stream
                        .write_all(b"-ERR Protocol error: request too large\r\n")
                        .await;
                    return;
                }
            }
            Err(_) => return,
        }
    }
}

fn backend_conn<'a>(
    backends: &'a mut HashMap<usize, Backend>,
    nodes: &[String],
    node: usize,
) -> &'a mut Backend {
    backends
        .entry(node)
        .or_insert_with(|| Backend::new(nodes[node].clone()))
}

async fn send_to_node(
    backends: &mut HashMap<usize, Backend>,
    nodes: &[String],
    node: usize,
    cmd: &RespValue,
) -> RespValue {
    let mut buf = BytesMut::new();
    encode(cmd, &mut buf);
    let conn = backend_conn(backends, nodes, node);
    match conn.send(&buf).await {
        Ok(reply) => reply,
        Err(_) => RespValue::Error("ERR backend unavailable".into()),
    }
}

async fn execute(
    cmd: &RespValue,
    ring: &Ring,
    nodes: &[String],
    backends: &mut HashMap<usize, Backend>,
) -> RespValue {
    match plan(cmd, ring) {
        Plan::Direct(v) => v,
        Plan::Single { node, cmd } => send_to_node(backends, nodes, node, &cmd).await,
        Plan::Scatter {
            per_node,
            reassemble,
        } => {
            let mut replies = HashMap::with_capacity(per_node.len());
            for (node, node_cmd) in &per_node {
                let reply = send_to_node(backends, nodes, *node, node_cmd).await;
                replies.insert(*node, reply);
            }
            reassemble.combine(&replies)
        }
    }
}
