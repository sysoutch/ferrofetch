//! The seam between the engine and the code that knows a host: what a plugin is asked
//! and what it answers. Everything that crosses it is plain serialisable data, so a
//! plugin could later live outside this binary (a script, a separate process).

use std::path::PathBuf;

use async_trait::async_trait;
use ferrofetch_shared::{Availability, Checksum, Settings};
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

/// An external program (the video tool) that downloads the link itself. The engine runs
/// it as the link's transfer: no shell, the arguments exactly as given, in `dir`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ToolJob {
    /// A full path; a bare name is refused, as it would be looked up on the search path.
    pub program: PathBuf,
    pub args: Vec<String>,
    /// Must be the work folder the engine gave (`ToolSlot::dir`), or nothing is started.
    pub dir: PathBuf,
    /// The link's failure reason when the tool answers that the format asked for is not
    /// offered, from a plugin that knows why (the tool's words name no cause); `None`
    /// keeps the tool's own words.
    #[serde(default)]
    pub unavailable_format_reason: Option<String>,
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
    /// Run this program to download the link.
    Tool(ToolJob),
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

/// What the engine gives a download that a tool runs: the folder the tool must work in
/// and its share of the speed limit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolSlot {
    /// The link's own work folder, beside its target (see `tool_work_dir`).
    pub dir: PathBuf,
    /// Bytes per second the tool may use; `None` while no speed limit is on.
    pub rate_limit_bps: Option<u64>,
}

/// What a crawl found behind a page: its links in page order, and the name the page
/// gives them together (a playlist's or a video's title), if it gives one.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct Crawled {
    pub package_name: Option<String>,
    pub links: Vec<Url>,
}

/// The links of one web page, as a deep scan reads them: the file links the page scan
/// collects, and the page's other `http(s)` links, which may be pages to read next.
/// Each list in page order, each link once.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct PageLinks {
    pub files: Vec<Url>,
    pub pages: Vec<Url>,
    /// The page held more links than a deep scan takes from one page; the rest of it
    /// was not read.
    pub cut: bool,
}

/// What reading one address for a deep scan gave.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(tag = "type", content = "value", rename_all = "snake_case")]
pub enum PageRead {
    /// A web page and its links.
    Links(PageLinks),
    /// The address answered with a redirect to this one, which was not fetched: the
    /// scan decides whether it may be.
    Redirect(Url),
    /// The answer is not a web page (a file): not read.
    NotHtml,
    /// This plugin reads no pages for a deep scan: nothing was fetched.
    NotRead,
}

/// What the engine lends a plugin for one call.
#[derive(Clone)]
pub struct PluginContext {
    /// The engine's current client, so proxies and timeouts apply to plugins too.
    pub client: reqwest::Client,
    /// The stored login for the link's host, if the user saved one.
    pub basic_auth: Option<(String, String)>,
    /// Set only in `resolve`: where a tool would run for this link, and how fast.
    pub download: Option<ToolSlot>,
    /// The proxy `client` goes through, for a plugin that runs a program which must
    /// connect the same way (the video tool).
    pub proxy: ProxyRoute,
}

/// How the engine's client for a call goes out: the same choice of proxy, told so a
/// program the plugin runs can be sent the same way.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub enum ProxyRoute {
    /// No proxy is switched on.
    #[default]
    Direct,
    /// Through the proxy at `scheme://host:port`, which needs no login.
    Open(String),
    /// Through a proxy that needs a login. Its password is kept for the engine's own
    /// requests: a command line would show it to every program on the machine.
    WithLogin,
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
    /// The engine's settings, at start and after every change. Cheap and never blocks:
    /// called on the engine task. A plugin that reads no settings ignores it.
    fn settings_changed(&self, _settings: &Settings) {}
    /// Whether `url` is a page to crawl as soon as it is added (its links replace it in
    /// the Link Grabber), not a file to check. Cheap: called on the engine task.
    fn expands(&self, _url: &Url) -> bool {
        false
    }
    /// The file links found behind `url` (a folder or page), in page order.
    async fn crawl(&self, cx: &PluginContext, url: &Url) -> Result<Vec<Url>, PluginError>;
    /// `crawl`, with the name the page gives its links together. Plugins whose pages
    /// name nothing keep this default: the links without a name.
    async fn crawl_named(&self, cx: &PluginContext, url: &Url) -> Result<Crawled, PluginError> {
        let links = self.crawl(cx, url).await?;
        Ok(Crawled { package_name: None, links })
    }
    /// For a deep scan: the links of the web page `url`, read with a client that does
    /// not follow redirects (a redirect is answered, not followed). Only links present
    /// in the page are given. The default reads nothing: a plugin that knows its pages
    /// otherwise (the video tool) is never run by a deep scan.
    async fn read_page(&self, _cx: &PluginContext, _url: &Url) -> Result<PageRead, PluginError> {
        Ok(PageRead::NotRead)
    }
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
