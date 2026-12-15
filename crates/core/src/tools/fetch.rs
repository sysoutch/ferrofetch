//! Fetching a release file, with a ceiling on how much is read.

use async_trait::async_trait;

/// Fetches the release's files; the tests stand in their own.
#[async_trait]
pub trait ReleaseFetch: Send + Sync {
    /// The body at `url`, or an error once it would be longer than `max_bytes`.
    async fn fetch(&self, url: &str, max_bytes: u64) -> Result<Vec<u8>, String>;
}

/// Fetches over HTTP(S) with a client of the engine (`Engine::http_client`), so the
/// download goes through the user's proxy and timeouts like every other request, and
/// never directly when a proxy is switched on.
pub struct HttpFetch {
    client: reqwest::Client,
}

impl HttpFetch {
    pub fn new(client: reqwest::Client) -> HttpFetch {
        HttpFetch { client }
    }
}

#[async_trait]
impl ReleaseFetch for HttpFetch {
    async fn fetch(&self, url: &str, max_bytes: u64) -> Result<Vec<u8>, String> {
        let parsed = url::Url::parse(url).map_err(|e| format!("Not a web address: {url} ({e})"))?;
        if !matches!(parsed.scheme(), "https" | "http") {
            return Err(format!("Only web addresses can be fetched: {url}"));
        }
        let failed = |e: reqwest::Error| format!("{url} could not be fetched: {e}");
        let mut response = self.client.get(parsed).send().await.map_err(failed)?;
        if !response.status().is_success() {
            return Err(format!("{url} could not be fetched: the server answered HTTP {}.", response.status().as_u16()));
        }
        let too_large = || format!("{url} is larger than expected ({max_bytes} bytes at most), so it was not kept.");
        // A stated length over the ceiling ends it before any of the body is read.
        if response.content_length().is_some_and(|len| len > max_bytes) {
            return Err(too_large());
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(failed)? {
            if body.len() as u64 + chunk.len() as u64 > max_bytes {
                return Err(too_large());
            }
            body.extend_from_slice(&chunk);
        }
        Ok(body)
    }
}
