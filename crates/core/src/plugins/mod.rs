//! Host plugins: the code that knows how a kind of link is checked, crawled and turned
//! into a download. `DirectHttp` handles plain `http(s)` links; a registry picks the
//! plugin for each link.

mod direct_http;
mod host_plugin;
mod registry;

pub use direct_http::{DirectHttp, FILE_EXTENSIONS, MAX_PAGE_BYTES, MAX_PAGE_SECS};
pub use host_plugin::{
    CheckResult, DownloadTarget, HostPlugin, HostRules, PluginContext, PluginError, Resolved,
    ToolJob, ToolSlot,
};
pub use registry::Registry;
