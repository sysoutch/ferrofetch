//! Which plugin is the one for a link.

use std::sync::Arc;

use url::Url;

use super::direct_http::DirectHttp;
use super::host_plugin::HostPlugin;

/// The plugins the engine knows, in the order they are asked.
pub struct Registry {
    plugins: Vec<Arc<dyn HostPlugin>>,
}

impl Registry {
    /// Asks `plugins` in this order; the first whose `handles` is true wins, so put the
    /// specific ones before general ones such as `DirectHttp`.
    pub fn with(plugins: Vec<Arc<dyn HostPlugin>>) -> Registry {
        Registry { plugins }
    }

    /// The plugins built into the engine.
    pub fn with_builtin() -> Registry {
        Registry::with(vec![Arc::new(DirectHttp)])
    }

    /// The plugin for `url`; `None` means the link cannot be downloaded (an `ftp://`
    /// link, say), which the caller shows instead of dropping it.
    pub fn find(&self, url: &Url) -> Option<Arc<dyn HostPlugin>> {
        self.plugins.iter().find(|p| p.handles(url)).cloned()
    }
}
