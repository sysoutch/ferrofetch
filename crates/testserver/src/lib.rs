//! Local HTTP server that misbehaves on demand, for engine tests.

mod behaviour;
mod body;
mod handler;
mod pattern;
mod proxy;
mod range;
mod state;

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

use axum::Router;
use tokio::task::JoinHandle;

pub use behaviour::Behaviour;
pub use pattern::pattern_bytes;
pub use proxy::TestProxy;
use state::{normalise, Content, Entry, Inner, Shared};

pub struct TestServer {
    addr: SocketAddr,
    shared: Shared,
    task: JoinHandle<()>,
}

impl TestServer {
    /// Starts on a free loopback port.
    pub async fn start() -> TestServer {
        Self::start_on(SocketAddr::from(([127, 0, 0, 1], 0))).await
    }

    /// Starts on a fixed address (used by the manual-run binary).
    pub async fn start_on(addr: SocketAddr) -> TestServer {
        let shared: Shared = Arc::new(Mutex::new(Inner::default()));
        let app = Router::new().fallback(handler::handle).with_state(shared.clone());
        let listener = tokio::net::TcpListener::bind(addr).await.expect("bind test server");
        let addr = listener.local_addr().expect("local addr");
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        TestServer { addr, shared, task }
    }

    /// Starts a minimal HTTP forward proxy (plain `http://` targets) on a free loopback port.
    pub async fn start_proxy() -> TestProxy {
        TestProxy::start().await
    }

    pub fn port(&self) -> u16 {
        self.addr.port()
    }

    fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{}", self.addr.port(), path)
    }

    /// Serves `bytes` at `path`; returns the full URL.
    pub fn add_file(&self, path: &str, bytes: Vec<u8>, b: Behaviour) -> String {
        let path = normalise(path);
        let entry = Entry {
            fail_remaining: b.fail_first,
            content: Content::File { bytes: Arc::new(bytes), behaviour: b },
            hits: 0,
            requests: 0,
            authorized: 0,
            in_flight: 0,
            max_parallel: 0,
            served: 0,
        };
        self.shared.lock().unwrap().entries.insert(path.clone(), entry);
        self.url(&path)
    }

    /// Serves an HTML page at `path`; returns the full URL.
    pub fn add_page(&self, path: &str, html: &str) -> String {
        let path = normalise(path);
        let entry = Entry {
            content: Content::Page(html.to_string()),
            hits: 0,
            requests: 0,
            authorized: 0,
            in_flight: 0,
            max_parallel: 0,
            served: 0,
            fail_remaining: 0,
        };
        self.shared.lock().unwrap().entries.insert(path.clone(), entry);
        self.url(&path)
    }

    /// Answers requests for `path` with `302 Found` to `location`; returns the full URL.
    pub fn add_redirect(&self, path: &str, location: &str) -> String {
        let path = normalise(path);
        let entry = Entry {
            content: Content::Redirect(location.to_string()),
            hits: 0,
            requests: 0,
            authorized: 0,
            in_flight: 0,
            max_parallel: 0,
            served: 0,
            fail_remaining: 0,
        };
        self.shared.lock().unwrap().entries.insert(path.clone(), entry);
        self.url(&path)
    }

    /// Swaps the behaviour of an existing file and re-arms its `fail_first` counter.
    pub fn set_behaviour(&self, path: &str, b: Behaviour) {
        let mut inner = self.shared.lock().unwrap();
        if let Some(entry) = inner.entries.get_mut(&normalise(path)) {
            entry.fail_remaining = b.fail_first;
            if let Content::File { behaviour, .. } = &mut entry.content {
                *behaviour = b;
            }
        }
    }

    /// Stops serving the path: from now on it answers 404, as if the file was deleted.
    pub fn remove(&self, path: &str) {
        self.shared.lock().unwrap().entries.remove(&normalise(path));
    }

    /// Changes the served bytes (simulates the remote file changing).
    pub fn replace_file(&self, path: &str, bytes: Vec<u8>) {
        let mut inner = self.shared.lock().unwrap();
        if let Some(entry) = inner.entries.get_mut(&normalise(path)) {
            if let Content::File { bytes: old, .. } = &mut entry.content {
                *old = Arc::new(bytes);
            }
        }
    }

    /// GET requests seen for the path (HEAD is not counted).
    pub fn hits(&self, path: &str) -> u32 {
        let inner = self.shared.lock().unwrap();
        inner.entries.get(&normalise(path)).map_or(0, |e| e.hits)
    }

    /// Requests of any method seen for the path, HEAD included.
    pub fn requests(&self, path: &str) -> u32 {
        let inner = self.shared.lock().unwrap();
        inner.entries.get(&normalise(path)).map_or(0, |e| e.requests)
    }

    /// Requests of any method for the path that carried an `Authorization` header.
    pub fn authorized_requests(&self, path: &str) -> u32 {
        let inner = self.shared.lock().unwrap();
        inner.entries.get(&normalise(path)).map_or(0, |e| e.authorized)
    }

    /// Body bytes sent for GETs of the path, counted as each piece leaves for the client.
    pub fn bytes_served(&self, path: &str) -> u64 {
        let inner = self.shared.lock().unwrap();
        inner.entries.get(&normalise(path)).map_or(0, |e| e.served)
    }

    /// Most GET responses for the path that were in flight at once.
    pub fn max_parallel(&self, path: &str) -> u32 {
        let inner = self.shared.lock().unwrap();
        inner.entries.get(&normalise(path)).map_or(0, |e| e.max_parallel)
    }

    /// GET responses for the path in flight right now: 0 once every body has ended or
    /// its connection has gone.
    pub fn in_flight(&self, path: &str) -> u32 {
        let inner = self.shared.lock().unwrap();
        inner.entries.get(&normalise(path)).map_or(0, |e| e.in_flight)
    }

    /// Same as `max_parallel`, across every path.
    pub fn max_parallel_total(&self) -> u32 {
        self.shared.lock().unwrap().max_parallel_total
    }

    /// GET responses in flight right now, across every path.
    pub fn in_flight_total(&self) -> u32 {
        self.shared.lock().unwrap().in_flight_total
    }

    /// Starts `max_parallel_total` again from what is in flight now, so a test can
    /// measure from a moment on.
    pub fn reset_max_parallel_total(&self) {
        let mut inner = self.shared.lock().unwrap();
        inner.max_parallel_total = inner.in_flight_total;
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn serves_ranges() {
        let server = TestServer::start().await;
        let data = pattern_bytes(100, 1);
        let url = server.add_file("/a.bin", data.clone(), Behaviour::default());
        let resp = reqwest::Client::new()
            .get(&url)
            .header("Range", "bytes=10-19")
            .send()
            .await
            .unwrap();
        assert_eq!(resp.status(), 206);
        assert_eq!(resp.headers()["content-range"], "bytes 10-19/100");
        assert_eq!(resp.bytes().await.unwrap().as_ref(), &data[10..20]);
    }

    #[tokio::test]
    async fn if_range_sends_the_whole_file_once_the_validator_is_stale() {
        let server = TestServer::start().await;
        let data = pattern_bytes(100, 1);
        let tagged = Behaviour {
            etag: Some("\"v1\"".into()),
            last_modified: Some("Mon, 01 Jan 2024 00:00:00 GMT".into()),
            ..Behaviour::default()
        };
        let url = server.add_file("/v.bin", data.clone(), tagged);
        let ranged = |validator: &'static str| {
            reqwest::Client::new().get(&url).header("Range", "bytes=10-19").header("If-Range", validator).send()
        };
        let current = ranged("\"v1\"").await.unwrap();
        assert_eq!(current.status(), 206);
        assert_eq!(current.headers()["last-modified"], "Mon, 01 Jan 2024 00:00:00 GMT");
        assert_eq!(ranged("Mon, 01 Jan 2024 00:00:00 GMT").await.unwrap().status(), 206);
        let stale = ranged("\"v0\"").await.unwrap();
        assert_eq!(stale.status(), 200);
        assert_eq!(stale.bytes().await.unwrap().as_ref(), &data[..]);
    }

    #[tokio::test]
    async fn counts_served_bytes() {
        let server = TestServer::start().await;
        let url = server.add_file("/s.bin", pattern_bytes(1_000, 4), Behaviour::default());
        let client = reqwest::Client::new();
        assert_eq!(server.bytes_served("/s.bin"), 0);
        client.get(&url).send().await.unwrap().bytes().await.unwrap();
        assert_eq!(server.bytes_served("/s.bin"), 1_000);
        let resp = client.get(&url).header("Range", "bytes=100-199").send().await.unwrap();
        assert_eq!(resp.bytes().await.unwrap().len(), 100);
        assert_eq!(server.bytes_served("/s.bin"), 1_100);
        // HEAD sends no body, and a dropped response counts only what went out before the drop.
        client.head(&url).send().await.unwrap();
        assert_eq!(server.bytes_served("/s.bin"), 1_100);
        server.set_behaviour("/s.bin", Behaviour { drop_after: Some(300), ..Behaviour::default() });
        if let Ok(resp) = reqwest::Client::new().get(&url).send().await {
            assert!(resp.bytes().await.is_err(), "a dropped response must not complete");
        }
        assert_eq!(server.bytes_served("/s.bin"), 1_400);
        assert_eq!(server.bytes_served("/unknown"), 0);
    }

    #[tokio::test]
    async fn proxy_forwards_and_counts() {
        let server = TestServer::start().await;
        let data = pattern_bytes(50_000, 9);
        let url = server.add_file("/p.bin", data.clone(), Behaviour::default());
        let proxy = TestServer::start_proxy().await;
        assert_eq!(proxy.requests(), 0);
        let client = reqwest::Client::builder()
            .proxy(reqwest::Proxy::http(format!("http://127.0.0.1:{}", proxy.port())).unwrap())
            .build()
            .unwrap();
        for _ in 0..2 {
            let body = client.get(&url).send().await.unwrap().bytes().await.unwrap();
            assert_eq!(body.as_ref(), &data[..]);
        }
        let resp = client.get(&url).header("Range", "bytes=10-19").send().await.unwrap();
        assert_eq!(resp.status(), 206);
        assert_eq!(resp.bytes().await.unwrap().as_ref(), &data[10..20]);
        assert_eq!(proxy.requests(), 3);
        assert_eq!(server.hits("/p.bin"), 3);
    }

    #[tokio::test]
    async fn counts_parallel() {
        let server = TestServer::start().await;
        let behaviour = Behaviour { throttle_bps: Some(10_000), ..Behaviour::default() };
        let url = server.add_file("/slow.bin", pattern_bytes(5_000, 2), behaviour);
        let client = reqwest::Client::new();
        let (a, b) = tokio::join!(
            async { client.get(&url).send().await.unwrap().bytes().await.unwrap() },
            async { client.get(&url).send().await.unwrap().bytes().await.unwrap() },
        );
        assert_eq!(a.len(), 5_000);
        assert_eq!(b.len(), 5_000);
        assert_eq!(server.max_parallel("/slow.bin"), 2);
        assert_eq!(server.max_parallel_total(), 2);
        assert_eq!(server.hits("/slow.bin"), 2);
    }

    #[tokio::test]
    async fn behaviours_apply() {
        let server = TestServer::start().await;
        let client = reqwest::Client::new();
        let data = pattern_bytes(1_000, 3);

        let no_head = Behaviour { head_allowed: false, ..Behaviour::default() };
        let url = server.add_file("/nohead", data.clone(), no_head);
        assert_eq!(client.head(&url).send().await.unwrap().status(), 405);
        assert_eq!(server.hits("/nohead"), 0);

        let flaky = Behaviour { fail_first: 2, ..Behaviour::default() };
        let url = server.add_file("/flaky", data.clone(), flaky);
        assert_eq!(client.get(&url).send().await.unwrap().status(), 503);
        assert_eq!(client.get(&url).send().await.unwrap().status(), 503);
        assert_eq!(client.get(&url).send().await.unwrap().status(), 200);

        let ignore = Behaviour { ignore_range: true, ..Behaviour::default() };
        let url = server.add_file("/ignore", data.clone(), ignore);
        let resp = client.get(&url).header("Range", "bytes=5-9").send().await.unwrap();
        assert_eq!(resp.status(), 200);
        assert_eq!(resp.bytes().await.unwrap().len(), 1_000);

        let wrong = Behaviour { wrong_content_range: true, ..Behaviour::default() };
        let url = server.add_file("/wrong", data.clone(), wrong);
        let resp = client.get(&url).header("Range", "bytes=5-9").send().await.unwrap();
        assert_eq!(resp.headers()["content-range"], "bytes 6-9/1000");

        let auth = Behaviour { basic_auth: Some(("u".into(), "p".into())), ..Behaviour::default() };
        let url = server.add_file("/auth", data.clone(), auth);
        assert_eq!(client.get(&url).send().await.unwrap().status(), 401);
        assert_eq!(client.get(&url).basic_auth("u", Some("p")).send().await.unwrap().status(), 200);

        let meta = Behaviour {
            etag: Some("\"v1\"".into()),
            content_disposition: Some("attachment; filename=\"x.bin\"".into()),
            ..Behaviour::default()
        };
        let url = server.add_file("/meta", data.clone(), meta);
        let resp = client.get(&url).send().await.unwrap();
        assert_eq!(resp.headers()["etag"], "\"v1\"");
        assert_eq!(resp.headers()["content-disposition"], "attachment; filename=\"x.bin\"");

        let chunked = Behaviour { content_length: false, ..Behaviour::default() };
        let url = server.add_file("/chunked", data.clone(), chunked);
        let resp = client.get(&url).send().await.unwrap();
        assert!(resp.headers().get("content-length").is_none());
        assert_eq!(resp.bytes().await.unwrap().as_ref(), &data[..]);

        let dropper = Behaviour { drop_after: Some(100), ..Behaviour::default() };
        let url = server.add_file("/drop", data.clone(), dropper);
        // The abort may surface while reading headers or while reading the body.
        let fresh = reqwest::Client::new();
        let outcome = match fresh.get(&url).send().await {
            Ok(resp) => resp.bytes().await.map(|b| b.len()),
            Err(e) => Err(e),
        };
        assert!(outcome.is_err(), "a dropped response must not look complete");
    }
}
