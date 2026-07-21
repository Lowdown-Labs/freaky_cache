use bytes::BytesMut;
use proto::{parse, RespValue};
use std::io;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
const READ_TIMEOUT: Duration = Duration::from_secs(2);

pub struct Backend {
    addr: String,
    stream: Option<TcpStream>,
    rbuf: BytesMut,
    connect_timeout: Duration,
    read_timeout: Duration,
}

impl Backend {
    pub fn new(addr: String) -> Backend {
        Backend {
            addr,
            stream: None,
            rbuf: BytesMut::with_capacity(4096),
            connect_timeout: CONNECT_TIMEOUT,
            read_timeout: READ_TIMEOUT,
        }
    }

    #[cfg(test)]
    fn with_timeouts(addr: String, connect_timeout: Duration, read_timeout: Duration) -> Backend {
        Backend {
            addr,
            stream: None,
            rbuf: BytesMut::with_capacity(4096),
            connect_timeout,
            read_timeout,
        }
    }

    async fn ensure_connected(&mut self) -> io::Result<&mut TcpStream> {
        if self.stream.is_none() {
            let stream = timeout(self.connect_timeout, TcpStream::connect(&self.addr))
                .await
                .map_err(|_| {
                    io::Error::new(io::ErrorKind::TimedOut, "backend connect timed out")
                })??;
            self.stream = Some(stream);
        }
        Ok(self.stream.as_mut().unwrap())
    }

    pub async fn send(&mut self, cmd_bytes: &[u8]) -> io::Result<RespValue> {
        match self.try_send(cmd_bytes).await {
            Ok(v) => Ok(v),
            Err(e) => {
                self.stream = None;
                self.rbuf.clear();
                Err(e)
            }
        }
    }

    async fn try_send(&mut self, cmd_bytes: &[u8]) -> io::Result<RespValue> {
        let stream = self.ensure_connected().await?;
        stream.write_all(cmd_bytes).await?;

        let mut chunk = [0u8; 4096];
        loop {
            if let Some(v) = parse(&mut self.rbuf).map_err(|e| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("backend protocol error: {e:?}"),
                )
            })? {
                return Ok(v);
            }
            let stream = self.stream.as_mut().expect("connected above");
            let n = timeout(self.read_timeout, stream.read(&mut chunk))
                .await
                .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "backend read timed out"))??;
            if n == 0 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "backend closed connection",
                ));
            }
            self.rbuf.extend_from_slice(&chunk[..n]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bytes::BytesMut as BM;
    use proto::encode;
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn sends_command_and_reads_one_reply() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 1024];
            let _ = sock.read(&mut buf).await.unwrap();
            sock.write_all(b"+PONG\r\n").await.unwrap();
        });

        let mut backend = Backend::new(addr.to_string());
        let mut cmd = BM::new();
        encode(
            &RespValue::Array(vec![RespValue::Bulk(bytes::Bytes::from_static(b"PING"))]),
            &mut cmd,
        );
        let reply = backend.send(&cmd).await.unwrap();
        assert_eq!(reply, RespValue::Simple("PONG".into()));
    }

    #[tokio::test]
    async fn reconnects_after_backend_closes() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (sock, _) = listener.accept().await.unwrap();
            drop(sock);

            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 1024];
            let _ = sock.read(&mut buf).await.unwrap();
            sock.write_all(b"+PONG\r\n").await.unwrap();
        });

        let mut backend = Backend::new(addr.to_string());
        let mut cmd = BM::new();
        encode(
            &RespValue::Array(vec![RespValue::Bulk(bytes::Bytes::from_static(b"PING"))]),
            &mut cmd,
        );

        let first = backend.send(&cmd).await;
        assert!(first.is_err());

        let second = backend.send(&cmd).await.unwrap();
        assert_eq!(second, RespValue::Simple("PONG".into()));
    }

    #[tokio::test]
    async fn stuck_backend_times_out_instead_of_hanging_forever() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 1024];
            let _ = sock.read(&mut buf).await.unwrap();

            tokio::time::sleep(Duration::from_secs(60)).await;
        });

        let mut backend = Backend::with_timeouts(
            addr.to_string(),
            Duration::from_millis(200),
            Duration::from_millis(200),
        );
        let mut cmd = BM::new();
        encode(
            &RespValue::Array(vec![RespValue::Bulk(bytes::Bytes::from_static(b"PING"))]),
            &mut cmd,
        );

        let result = tokio::time::timeout(Duration::from_secs(5), backend.send(&cmd)).await;
        let reply = result.expect("send() must return promptly on a stuck backend, not hang");
        assert!(reply.is_err(), "expected a timeout error, got {reply:?}");
        assert_eq!(reply.unwrap_err().kind(), io::ErrorKind::TimedOut);

        assert!(backend.stream.is_none());
    }

    #[tokio::test]
    async fn connect_to_unreachable_address_times_out() {
        let mut backend = Backend::with_timeouts(
            "10.255.255.1:12345".to_string(),
            Duration::from_millis(200),
            Duration::from_secs(2),
        );
        let mut cmd = BM::new();
        encode(
            &RespValue::Array(vec![RespValue::Bulk(bytes::Bytes::from_static(b"PING"))]),
            &mut cmd,
        );

        let result = tokio::time::timeout(Duration::from_secs(5), backend.send(&cmd)).await;
        let reply =
            result.expect("send() must return promptly on an unreachable backend, not hang");
        assert!(
            reply.is_err(),
            "expected a connect error/timeout, got {reply:?}"
        );
    }
}
