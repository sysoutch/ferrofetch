//! The window shows Ferrofetch's own pages and nothing else. Page content (a link
//! dropped on the window, a script, a redirect) cannot navigate the web view away:
//! every navigation is asked here first (`guard`, a plugin's `on_navigation`), and only
//! the app's own origin, or in development the configured dev server, is allowed.
//!
//! New windows are refused too, without code here: the window's `onNewWindow` setting
//! is left at Tauri's default, `deny`, so `window.open`, a `target="_blank"` link or a
//! Ctrl+click opens nothing (wry then marks every new-window request as handled).

use tauri::plugin::{Builder, TauriPlugin};
use tauri::webview::DownloadEvent;
use tauri::{Runtime, Url};

/// The host the app's own pages are served from on Windows (and Android): Tauri's
/// custom protocol over `http://` (or `https://` with `useHttpsScheme`).
const APP_HOST: &str = "tauri.localhost";
/// The app's own pages on the other desktop systems: `tauri://localhost`.
const APP_SCHEME: &str = "tauri";
const APP_SCHEME_HOST: &str = "localhost";

/// Whether the web view may navigate to `url`: one of the app's own pages, or a page
/// of `dev_url`'s origin when one is given (development builds only). Anything that is
/// not a URL is refused.
pub fn allowed(url: &str, dev_url: Option<&Url>) -> bool {
    let Ok(url) = Url::parse(url) else {
        return false;
    };
    is_app_page(&url) || dev_url.is_some_and(|dev| dev.origin() == url.origin())
}

/// `http(s)://tauri.localhost` (no other port) or `tauri://localhost`.
fn is_app_page(url: &Url) -> bool {
    match url.scheme() {
        "http" | "https" => url.host_str() == Some(APP_HOST) && url.port().is_none(),
        APP_SCHEME => url.host_str() == Some(APP_SCHEME_HOST),
        _ => false,
    }
}

/// Whether the web view may save a file it was sent (a link with `download`, a page
/// answering with an attachment, a `data:` or `blob:` URL). Never: files are fetched
/// by the engine, from links the user added, into the folders the user chose.
pub fn allow_download(event: &DownloadEvent<'_>) -> bool {
    // Only `Requested` asks; the answer to `Finished` (never reached) is ignored.
    !matches!(event, DownloadEvent::Requested { .. })
}

/// The plugin that asks `allowed` before every navigation of every web view.
pub fn guard<R: Runtime>(dev_url: Option<Url>) -> TauriPlugin<R> {
    Builder::new("navigation-guard")
        .on_navigation(move |_webview, url| allowed(url.as_str(), dev_url.as_ref()))
        .build()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dev() -> Url {
        Url::parse("http://localhost:1420").unwrap()
    }

    #[test]
    fn the_apps_own_pages_are_allowed() {
        for url in [
            "http://tauri.localhost",
            "http://tauri.localhost/",
            "http://tauri.localhost/index.html?tab=grabber#top",
            "https://tauri.localhost/",
            "HTTP://TAURI.LOCALHOST/",
            "tauri://localhost/",
            "tauri://localhost/index.html",
        ] {
            assert!(allowed(url, None), "{url}");
            assert!(allowed(url, Some(&dev())), "{url} in development");
        }
    }

    #[test]
    fn the_dev_server_only_in_development() {
        assert!(allowed("http://localhost:1420/", Some(&dev())));
        assert!(allowed("http://localhost:1420/index.html", Some(&dev())));
        assert!(!allowed("http://localhost:1420/", None));
        // Another port or scheme is another origin.
        assert!(!allowed("http://localhost:1421/", Some(&dev())));
        assert!(!allowed("https://localhost:1420/", Some(&dev())));
    }

    #[test]
    fn the_web_view_starts_no_download() {
        let url = Url::parse("http://tauri.localhost/evil.exe").unwrap();
        let mut destination = std::path::PathBuf::from("C:\\Users\\Public\\Downloads\\evil.exe");
        let requested = DownloadEvent::Requested {
            url: url.clone(),
            destination: &mut destination,
        };
        assert!(!allow_download(&requested));
        let data = Url::parse("data:application/octet-stream;base64,AAAA").unwrap();
        let mut destination = std::path::PathBuf::new();
        assert!(!allow_download(&DownloadEvent::Requested {
            url: data,
            destination: &mut destination
        }));
    }

    #[test]
    fn everything_else_is_refused() {
        for url in [
            "https://example.com/",
            "http://example.com/download.zip",
            "http://tauri.localhost.example.com/",
            "http://tauri.localhost:8080/",
            "http://user@example.com@tauri.localhost.evil/",
            "tauri://evil/",
            "file:///C:/Windows/win.ini",
            "file://server/share/list.txt",
            "data:text/html,<b>hello</b>",
            "javascript:alert(1)",
            "about:blank",
            "ftp://tauri.localhost/",
            "not a url",
            "",
        ] {
            assert!(!allowed(url, None), "{url}");
            assert!(!allowed(url, Some(&dev())), "{url} in development");
        }
    }
}
