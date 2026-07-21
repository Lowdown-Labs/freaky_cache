use crate::dispatch::dispatch;
use bytes::BytesMut;
use proto::{encode, parse};
use std::sync::Arc;
use store::Store;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const MAX_INFLIGHT: usize = 512 * 1024 * 1024 + 64 * 1024;

pub async fn handle_conn(mut stream: TcpStream, store: Arc<Store>) {
    let mut rbuf = BytesMut::with_capacity(4096);
    let mut wbuf = BytesMut::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    loop {
        loop {
            match parse(&mut rbuf) {
                Ok(Some(cmd)) => {
                    let reply = dispatch(&cmd, &store);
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use store::Store;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream};

    #[tokio::test]
    async fn serves_set_then_get_over_tcp() {
        let store = Arc::new(Store::new(1 << 20, 4));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let st = store.clone();
        tokio::spawn(async move {
            let (sock, _) = listener.accept().await.unwrap();
            handle_conn(sock, st).await;
        });

        let mut c = TcpStream::connect(addr).await.unwrap();
        c.write_all(b"*3\r\n$3\r\nSET\r\n$1\r\nk\r\n$1\r\nv\r\n")
            .await
            .unwrap();
        let mut buf = [0u8; 64];
        let n = c.read(&mut buf).await.unwrap();
        assert_eq!(&buf[..n], b"+OK\r\n");

        c.write_all(b"*2\r\n$3\r\nGET\r\n$1\r\nk\r\n")
            .await
            .unwrap();
        let n = c.read(&mut buf).await.unwrap();
        assert_eq!(&buf[..n], b"$1\r\nv\r\n");
    }
}
