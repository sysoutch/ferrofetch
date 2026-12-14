//! The seam between the engine and the code that knows a host: what a plugin is asked
//! and what it answers. Everything that crosses it is plain serialisable data, so a
//! plugin could later live outside this binary (a script, a separate process).

use async_trait::async_trait;
use ferrofetch_shared::{Availability, Checksum};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use url::Url;

/// Limits a host imposes. `None` means "no rule of its own": the user's settings apply.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct HostRules {
    /// Most connections for one file.
    pub max_chunks: Option<u8>,
    /// Most links of this host downloading at once.
    pub max_downloads: Option<u8>,
    /// `Some(false)`: the host breaks on ranges, so every file gets one connection.
    pub resumable: Option<bool>,
}

/// What a check learned about a link. A check describes, it never fails a link.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct CheckResult {
    pub name: String,
    pub size: Option<u64>,
    pub availability: Availability,
    pub resumable: Option<bool>,
    pub checksum: Option<Checksum>,
}

/// The request that actually fetches the file, which may differ from the link the user
/// added (a host's page link resolves to its file server).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct DownloadTarget {
    pub url: Url,
    pub headers: Vec<(String, String)>,
    /// Sent together as one `Cookie` header.
    pub cookies: Vec<(String, String)>,
}

/// A plugin's answer to "how is this link downloaded now?".
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum Resolved {
    Ready(DownloadTarget),
    /// The host makes everyone wait (a countdown on its page, a limit per hour).
    Wait { seconds: u32 },
    /// The host needs something only the user can give (a password, a choice).
    Ask { text: String },
}

/// Why a plugin could not answer. `Display` is shown to the user as is.
#[derive(Serialize, Deserialize, Error, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum PluginError {
    #[error("Network error: {0}")]
    Network(String),
    #[error("Server answered HTTP {0}")]
    Http(u16),
    #[error("{0}")]
    Failed(String),
}

/// What the engine lends a plugin for one call.
#[derive(Clone)]
pub struct PluginContext {
    /// The engine's current client, so proxies and timeouts apply to plugins too.
    pub client: reqwest::Client,
    /// The stored login for the link's host, if the user saved one.
    pub basic_auth: Option<(String, String)>,
}

/// Code that knows how one kind of link is checked, crawled and downloaded.
#[async_trait]
pub trait HostPlugin: Send + Sync {
    /// Stable name, for logs and settings.
    fn id(&self) -> &'static str;
    /// Whether this plugin is the one for `url`. Cheap: called while scheduling.
    fn handles(&self, url: &Url) -> bool;
    /// Limits for `host`. Cheap and synchronous: called while scheduling.
    fn rules(&self, host: &str) -> HostRules;
    /// The file links found behind `url` (a folder or page), in page order.
    async fn crawl(&self, cx: &PluginContext, url: &Url) -> Result<Vec<Url>, PluginError>;
    /// Name, size and availability, without downloading the file.
    async fn check(&self, cx: &PluginContext, url: &Url) -> Result<CheckResult, PluginError>;
    /// What to download right now. `answer` is the user's reply to this link's last
    /// `Ask`. It is given to every call for the link from then on (after a `Wait`, a
    /// failed download, a stop and start) until the link is finished, failed or skipped,
    /// stopped by hand, reset or removed. Returning `Ask` again (the answer was wrong)
    /// shows a new question, and its answer replaces the old one.
    async fn resolve(
        &self,
        cx: &PluginContext,
        url: &Url,
        answer: Option<String>,
    ) -> Result<Resolved, PluginError>;
}
