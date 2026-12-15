//! Which plugin is the one for a link.

use std::ffi::OsString;
use std::sync::Arc;

use ferrofetch_shared::Settings;
use url::Url;

use super::direct_http::DirectHttp;
use super::host_plugin::HostPlugin;
use super::tool_media::ToolMedia;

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

    /// The plugins built into the engine. The video plugin comes first: a page on a
    /// listed video host is its, not a plain web page. It handles nothing until
    /// `settings_changed` switches video sites on.
    pub fn with_builtin() -> Registry {
        Registry::with(vec![Arc::new(ToolMedia::new()), Arc::new(DirectHttp)])
    }

    /// The built-in plugins, with programs (ffmpeg) looked for in the folders of
    /// `path_var` instead of the process's PATH: tests give folders of their own.
    pub fn with_builtin_search_path(path_var: OsString) -> Registry {
        let media = ToolMedia::new().with_search_path(path_var);
        Registry::with(vec![Arc::new(media), Arc::new(DirectHttp)])
    }

    /// Hands the engine's settings to every plugin, at start and after every change.
    /// Cheap: each plugin only copies what it reads.
    pub fn settings_changed(&self, settings: &Settings) {
        for plugin in &self.plugins {
            plugin.settings_changed(settings);
        }
    }

    /// The plugin for `url`; `None` means the link cannot be downloaded (an `ftp://`
    /// link, say), which the caller shows instead of dropping it.
    pub fn find(&self, url: &Url) -> Option<Arc<dyn HostPlugin>> {
        self.plugins.iter().find(|p| p.handles(url)).cloned()
    }
}
