//! How one served file misbehaves, so engine tests can provoke each edge case.

/// Per-file server behaviour. `Default` is a well-behaved server.
#[derive(Clone, Debug)]
pub struct Behaviour {
    /// Honour `Range` requests with 206.
    pub ranges: bool,
    /// Send `Content-Length`; when false the body is chunked.
    pub content_length: bool,
    /// Limit body speed to this many bytes per second.
    pub throttle_bps: Option<u64>,
    /// Abort the connection after this many body bytes of one response.
    pub drop_after: Option<u64>,
    /// Answer the first N GET requests with 503.
    pub fail_first: u32,
    /// Demand HTTP basic auth with these credentials (401 otherwise; 400 for a login sent
    /// twice).
    pub basic_auth: Option<(String, String)>,
    /// Value for the `ETag` header (sent verbatim).
    pub etag: Option<String>,
    /// Value for the `Last-Modified` header (sent verbatim).
    pub last_modified: Option<String>,
    /// Treat every `If-Range` as naming an older file, whatever it says (a server whose
    /// validators differ from answer to answer).
    pub if_range_never_holds: bool,
    /// Answer range requests with a plain 200 and the whole body.
    pub ignore_range: bool,
    /// Send a `Content-Range` whose start is off by one.
    pub wrong_content_range: bool,
    /// Value for the `Content-Disposition` header (sent verbatim).
    pub content_disposition: Option<String>,
    pub content_type: String,
    /// When false, HEAD requests get 405.
    pub head_allowed: bool,
}

impl Default for Behaviour {
    fn default() -> Self {
        Self {
            ranges: true,
            content_length: true,
            throttle_bps: None,
            drop_after: None,
            fail_first: 0,
            basic_auth: None,
            etag: None,
            last_modified: None,
            if_range_never_holds: false,
            ignore_range: false,
            wrong_content_range: false,
            content_disposition: None,
            content_type: "application/octet-stream".to_string(),
            head_allowed: true,
        }
    }
}
