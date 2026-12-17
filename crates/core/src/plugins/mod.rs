//! Host plugins: the code that knows how a kind of link is checked, crawled and turned
//! into a download. `ToolMedia` handles video pages on the hosts the user listed, through
//! the video tool; `DirectHttp` handles plain `http(s)` links; a registry picks the
//! plugin for each link.

mod direct_http;
mod host_plugin;
mod registry;
pub mod tool_media;

pub use direct_http::{DirectHttp, FILE_EXTENSIONS, MAX_PAGE_BYTES, MAX_PAGE_SECS};
pub use host_plugin::{
    CheckResult, Crawled, DownloadTarget, HostPlugin, HostRules, PageLinks, PageRead, PluginContext, PluginError, ProxyRoute,
    Resolved, ToolJob, ToolSlot,
};
pub use registry::Registry;
pub use tool_media::{ToolMedia, FEATURE_OFF};
