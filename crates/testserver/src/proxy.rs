//! A minimal HTTP forward proxy for plain `http://` targets, so engine tests can check
//! that downloads go through the configured proxy. Not a general proxy: no `CONNECT`,
//! one request per client connection.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

/// A request head longer than this is refused; real test requests are far smaller.
const MAX_HEAD_BYTES: usize = 64 * 1024;
const READ_STEP: usize = 4096;
const HEAD_END: &[u8] = b"\r\n\r\n";
/// Headers meant for the proxy itself, or that would keep the upstream connection open.
const DROPPED_HEADERS: &[&str] = &["proxy-connection", "proxy-authorization", "connection"];

pub struct TestProxy {
    addr: SocketAddr,
    requests: Arc<AtomicU32>,
    task: JoinHandle<()>,
}

impl TestProxy {
    pub(crate) async fn start() -> TestProxy {
        let listener =
            TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0))).await.expect("bind test proxy");
        let addr = listener.local_addr().expect("local addr");
        let requests = Arc::new(AtomicU32::new(0));
        let counter = requests.clone();
        let task = tokio::spawn(async move {
            while let Ok((conn, _)) = listener.accept().await {
                let counter = counter.clone();
                tokio::spawn(async move {
                    let _ = forward(conn, &counter).await;
                });
            }
        });
        TestProxy { addr, requests, task }
    }

    pub fn port(&self) -> u16 {
        self.addr.port()
    }

    /// Requests forwarded so far.
    pub fn requests(&self) -> u32 {
        self.requests.load(Ordering::SeqCst)
    }
}

impl Drop for TestProxy {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn forward(mut client: TcpStream, counter: &AtomicU32) -> std::io::Result<()> {
    let (head, rest) = read_head(&mut client).await?;
    let Some((upstream_addr, request)) = rewrite(&head) else {
        client.write_all(b"HTTP/1.1 400 Bad Request\r\ncontent-length: 0\r\n\r\n").await?;
        return Ok(());
    };
    counter.fetch_add(1, Ordering::SeqCst);
    let mut upstream = match TcpStream::connect(&upstream_addr).await {
        Ok(s) => s,
        Err(_) => {
            client.write_all(b"HTTP/1.1 502 Bad Gateway\r\ncontent-length: 0\r\n\r\n").await?;
            return Ok(());
        }
    };
    upstream.write_all(request.as_bytes()).await?;
    upstream.write_all(&rest).await?;
    let (mut client_read, mut client_write) = client.split();
    let (mut up_read, mut up_write) = upstream.split();
    // The response ends when the upstream closes (we asked it to); whatever the client
    // still sends after that is irrelevant.
    tokio::select! {
        r = tokio::io::copy(&mut up_read, &mut client_write) => { r?; }
        _ = tokio::io::copy(&mut client_read, &mut up_write) => {}
    }
    client_write.shutdown().await
}

/// Reads up to the blank line ending the request head; returns it and any bytes after it.
async fn read_head(conn: &mut TcpStream) -> std::io::Result<(String, Vec<u8>)> {
    let mut buf = Vec::new();
    loop {
        if let Some(end) = buf.windows(HEAD_END.len()).position(|w| w == HEAD_END) {
            let rest = buf.split_off(end + HEAD_END.len());
            return Ok((String::from_utf8_lossy(&buf).into_owned(), rest));
        }
        if buf.len() > MAX_HEAD_BYTES {
            return Err(std::io::Error::other("request head too long"));
        }
        let mut step = [0u8; READ_STEP];
        let n = conn.read(&mut step).await?;
        if n == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        buf.extend_from_slice(&step[..n]);
    }
}

/// `GET http://host:port/path HTTP/1.1` becomes `GET /path HTTP/1.1` sent to `host:port`,
/// with proxy headers dropped and `Connection: close` so the upstream ends the response.
fn rewrite(head: &str) -> Option<(String, String)> {
    let mut lines = head.split("\r\n");
    let mut parts = lines.next()?.split(' ');
    let (method, uri, version) = (parts.next()?, parts.next()?, parts.next()?);
    let after_scheme = uri.strip_prefix("http://")?;
    let (authority, path) = match after_scheme.find('/') {
        Some(i) => (&after_scheme[..i], &after_scheme[i..]),
        None => (after_scheme, "/"),
    };
    let upstream = if authority.contains(':') {
        authority.to_string()
    } else {
        format!("{authority}:80")
    };
    let mut out = format!("{method} {path} {version}\r\n");
    for line in lines.filter(|l| !l.is_empty()) {
        let name = line.split(':').next().unwrap_or("").trim().to_ascii_lowercase();
        if !DROPPED_HEADERS.contains(&name.as_str()) {
            out.push_str(line);
            out.push_str("\r\n");
        }
    }
    out.push_str("Connection: close\r\n\r\n");
    Some((upstream, out))
}
