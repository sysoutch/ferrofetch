//! The built-in plugin for plain `http://` and `https://` links: the file is what the
//! URL serves. Checks never download the file, and crawling reads a bounded part of a
//! page, so a hostile or huge link cannot make either expensive.

use std::collections::HashSet;

use async_trait::async_trait;
use reqwest::header::{ACCEPT_RANGES, CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, LOCATION, RANGE};
use reqwest::header::HeaderName;
use reqwest::{Method, Response, StatusCode};
use url::Url;

use super::host_plugin::{
    CheckResult, DownloadTarget, HostPlugin, HostRules, PageLinks, PageRead, PluginContext, PluginError, Resolved,
};
use crate::links::{media_part, normalize_for_dedupe, request_login, strip_url_credentials};
use crate::transfer::{checksum_from_headers, checksum_from_url, file_name_from_response};
use ferrofetch_shared::links::DEEP_SCAN_MAX_PAGE_LINKS;
use ferrofetch_shared::Availability;

/// Most of a page `crawl` reads. Directory listings and download pages are far
/// smaller; a page beyond this is not one, and reading on would only cost memory.
pub const MAX_PAGE_BYTES: usize = 2 * 1024 * 1024;

/// Longest `crawl` spends reading a page. The client's read timeout only bounds the gap
/// between pieces; a server dripping a byte at a time would otherwise hold the call for
/// as long as it likes.
pub const MAX_PAGE_SECS: u64 = 60;

/// Extensions (lower case, no dot) that make a link on a page a file worth offering.
/// Numbered archive parts (`.001`, `.r00`) are matched by pattern, see `is_numbered_part`.
pub const FILE_EXTENSIONS: &[&str] = &[
    // Archives.
    "zip", "rar", "7z", "tar", "gz", "tgz", "bz2", "tbz2", "xz", "txz", "zst", "lz", "lzma",
    "cab", "arj", "lzh", "ace",
    // Disk images.
    "iso", "img", "bin", "cue", "nrg", "mdf", "mds", "dmg", "vhd", "vhdx", "vmdk", "ova", "qcow2",
    // Video.
    "mp4", "mkv", "avi", "mov", "wmv", "flv", "webm", "m4v", "mpg", "mpeg", "ts", "m2ts", "3gp",
    "ogv",
    // Audio.
    "mp3", "flac", "wav", "aac", "ogg", "oga", "opus", "m4a", "wma", "ape", "aiff", "mka",
    // Images.
    "jpg", "jpeg", "png", "gif", "bmp", "tif", "tiff", "webp", "svg", "psd", "heic", "avif",
    // Documents.
    "pdf", "epub", "mobi", "azw3", "djvu", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "odt",
    "ods", "odp", "rtf", "cbz", "cbr",
    // Executables and installers.
    "exe", "msi", "msix", "appx", "apk", "deb", "rpm", "appimage", "pkg", "jar",
    // Checksum files.
    "sfv", "md5", "sha1", "sha256",
];

/// Digits in an old-style numbered archive part: `.001` (split files), `.r00` (RAR).
const SPLIT_PART_DIGITS: usize = 3;
const RAR_PART_DIGITS: usize = 2;

/// What a check asks for when HEAD is refused: the first byte, so the answer carries
/// the headers (and the total size in `Content-Range`) but almost no body.
const FIRST_BYTE_RANGE: &str = "bytes=0-0";

/// Content types that mean the link is a web page, not a file.
const PAGE_TYPES: &[&str] = &["text/html", "application/xhtml+xml"];

/// Plain `http(s)` links: the URL is the file.
pub struct DirectHttp;

#[async_trait]
impl HostPlugin for DirectHttp {
    fn id(&self) -> &'static str {
        "direct-http"
    }

    fn handles(&self, url: &Url) -> bool {
        // A video part link stands for something only the video tool can fetch; fetched
        // as a file it would save the page.
        matches!(url.scheme(), "http" | "https") && media_part(url).is_none()
    }

    fn rules(&self, _host: &str) -> HostRules {
        HostRules::default()
    }

    async fn crawl(&self, cx: &PluginContext, url: &Url) -> Result<Vec<Url>, PluginError> {
        // The user asked for this page to be read: its answer is taken as a page
        // whatever it says it is, and every link of it counts.
        let response = send(cx, Method::GET, url, None).await?;
        Ok(read_links(successful(response)?, None).await?.files)
    }

    async fn read_page(&self, cx: &PluginContext, url: &Url) -> Result<PageRead, PluginError> {
        let response = send(cx, Method::GET, url, None).await?;
        if response.status().is_redirection() {
            if let Some(target) = redirect_target(&response) {
                return Ok(PageRead::Redirect(target));
            }
        }
        let response = successful(response)?;
        // A link found on a page that answers with a file is neither read (its body is
        // never fetched) nor followed.
        if !is_page(&response) {
            return Ok(PageRead::NotHtml);
        }
        read_links(response, Some(DEEP_SCAN_MAX_PAGE_LINKS)).await.map(PageRead::Links)
    }

    async fn check(&self, cx: &PluginContext, url: &Url) -> Result<CheckResult, PluginError> {
        let head = send(cx, Method::HEAD, url, None).await;
        let (response, ranged) = match head {
            Ok(r) if !refused(r.status()) => (Ok(r), false),
            // HEAD refused or not reaching the server: the first byte by GET tells the same.
            _ => (send(cx, Method::GET, url, Some((RANGE, FIRST_BYTE_RANGE))).await, true),
        };
        let Ok(response) = response else {
            return Ok(described(url, Availability::Unknown));
        };
        // The response is dropped unread at the end of this call: a server that ignored
        // the range never sends more than what was already on its way.
        Ok(describe(url, &response, ranged))
    }

    async fn resolve(
        &self,
        _cx: &PluginContext,
        url: &Url,
        _answer: Option<String>,
    ) -> Result<Resolved, PluginError> {
        Ok(Resolved::Ready(DownloadTarget { url: url.clone(), headers: Vec::new(), cookies: Vec::new() }))
    }
}

/// HEAD is not offered: try the GET fallback.
fn refused(status: StatusCode) -> bool {
    status == StatusCode::METHOD_NOT_ALLOWED || status == StatusCode::NOT_IMPLEMENTED
}

/// Requests `url` (with one extra header, if any) from the link without its login, sent
/// with the one login `request_login` chooses: never twice.
async fn send(
    cx: &PluginContext,
    method: Method,
    url: &Url,
    header: Option<(HeaderName, &str)>,
) -> Result<Response, PluginError> {
    let (url, login) = request_login(url, cx.basic_auth.clone());
    let mut request = cx.client.request(method, url);
    if let Some((name, value)) = header {
        request = request.header(name, value);
    }
    if let Some((user, password)) = login {
        request = request.basic_auth(user, Some(password));
    }
    request.send().await.map_err(|e| PluginError::Network(strip_url_credentials(&e.to_string())))
}

/// Only the name (from the URL) and the checksum in the link are known.
fn described(url: &Url, availability: Availability) -> CheckResult {
    CheckResult {
        name: file_name_from_response(url, None),
        size: None,
        availability,
        resumable: None,
        checksum: checksum_from_url(url),
    }
}

/// What a HEAD answer (`ranged == false`) or a first-byte GET answer says about the link.
fn describe(url: &Url, response: &Response, ranged: bool) -> CheckResult {
    let status = response.status();
    if status == StatusCode::NOT_FOUND || status == StatusCode::GONE {
        return described(url, Availability::Offline);
    }
    if !status.is_success() {
        // A login, a block or a server error says nothing about the file itself.
        return described(url, Availability::Unknown);
    }
    let headers = response.headers();
    let header = |name| headers.get(name).and_then(|v| v.to_str().ok());
    let partial = status == StatusCode::PARTIAL_CONTENT;
    let size = if partial {
        header(CONTENT_RANGE).and_then(range_total)
    } else {
        header(CONTENT_LENGTH).and_then(|v| v.trim().parse().ok())
    };
    let resumable = if partial {
        Some(true)
    } else if ranged {
        // Asked for a range and got the whole file: ranges are not honoured.
        Some(false)
    } else if header(ACCEPT_RANGES).is_some_and(|v| v.trim().eq_ignore_ascii_case("bytes")) {
        Some(true)
    } else {
        None
    };
    let is_page = is_page(response);
    // Checksum headers describe the whole file, which a one-byte answer is not.
    let checksum = checksum_from_url(url).or_else(|| (!partial).then(|| checksum_from_headers(headers)).flatten());
    CheckResult {
        // Named after where the link really led, so a redirect to the file names it.
        name: file_name_from_response(response.url(), header(CONTENT_DISPOSITION)),
        size,
        availability: if is_page { Availability::WebPage } else { Availability::Online },
        resumable,
        checksum,
    }
}

/// Whether the answer's content type is a web page's.
fn is_page(response: &Response) -> bool {
    let header = response.headers().get(CONTENT_TYPE).and_then(|v| v.to_str().ok());
    header.is_some_and(|v| {
        let essence = v.split(';').next().unwrap_or_default().trim();
        PAGE_TYPES.iter().any(|t| essence.eq_ignore_ascii_case(t))
    })
}

/// `response` if it answers with success; its body is not read yet.
fn successful(response: Response) -> Result<Response, PluginError> {
    if !response.status().is_success() {
        return Err(PluginError::Http(response.status().as_u16()));
    }
    Ok(response)
}

/// Where a redirect answer points, made absolute against the address it came from.
fn redirect_target(response: &Response) -> Option<Url> {
    let location = response.headers().get(LOCATION)?.to_str().ok()?;
    response.url().join(location.trim()).ok()
}

/// Reads a bounded part of the page `response` within the time limit and finds its
/// links, at most `cap` of each kind (see `page_links`).
async fn read_links(response: Response, cap: Option<usize>) -> Result<PageLinks, PluginError> {
    // Relative links are relative to where the page really is, after redirects.
    let page_url = response.url().clone();
    let deadline = std::time::Duration::from_secs(MAX_PAGE_SECS);
    let body = tokio::time::timeout(deadline, read_capped(response, MAX_PAGE_BYTES))
        .await
        .map_err(|_| PluginError::Network(format!("The page took longer than {MAX_PAGE_SECS} s to load")))??;
    // Parsing a large page takes long enough to stall other tasks on this thread.
    tokio::task::spawn_blocking(move || page_links(&String::from_utf8_lossy(&body), &page_url, cap))
        .await
        .map_err(|e| PluginError::Failed(format!("Reading the page stopped unexpectedly: {e}")))
}

/// The total in `Content-Range: bytes 0-0/1234`; `None` for an unknown total (`*`).
fn range_total(value: &str) -> Option<u64> {
    value.rsplit_once('/')?.1.trim().parse().ok()
}

/// The body up to `cap` bytes; the rest is never read.
async fn read_capped(mut response: Response, cap: usize) -> Result<Vec<u8>, PluginError> {
    let mut body = Vec::new();
    while body.len() < cap {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                let room = cap - body.len();
                body.extend_from_slice(&chunk[..chunk.len().min(room)]);
            }
            Ok(None) => break,
            Err(e) => return Err(PluginError::Network(strip_url_credentials(&e.to_string()))),
        }
    }
    Ok(body)
}

/// Every `<a href>` of the page, absolute, `http(s)` only, each once, in page order:
/// those that point at a file (by extension, or marked `download`) and the others. With
/// a `cap`, the links after the first `cap` of a kind are ignored, and `cut` says so.
fn page_links(html: &str, page_url: &Url, cap: Option<usize>) -> PageLinks {
    let document = scraper::Html::parse_document(html);
    let base = document
        .select(&selector("base[href]"))
        .next()
        .and_then(|b| b.value().attr("href"))
        .and_then(|href| page_url.join(href.trim()).ok())
        .unwrap_or_else(|| page_url.clone());
    let (mut file_keys, mut page_keys) = (HashSet::new(), HashSet::new());
    let mut found = PageLinks::default();
    for anchor in document.select(&selector("a[href]")) {
        let element = anchor.value();
        let Some(Ok(url)) = element.attr("href").map(|h| base.join(h.trim())) else { continue };
        if !matches!(url.scheme(), "http" | "https") {
            continue;
        }
        let key = normalize_for_dedupe(&url);
        let is_file = element.attr("download").is_some() || has_file_extension(&url);
        let (keys, list) = match is_file {
            true => (&mut file_keys, &mut found.files),
            false => (&mut page_keys, &mut found.pages),
        };
        if keys.contains(&key) {
            continue;
        }
        if cap.is_some_and(|cap| list.len() >= cap) {
            found.cut = true;
            continue;
        }
        keys.insert(key);
        list.push(url);
    }
    // A link the page also marks as a download elsewhere is a file, not a page.
    found.pages.retain(|p| !file_keys.contains(&normalize_for_dedupe(p)));
    found
}

fn selector(css: &str) -> scraper::Selector {
    // Fixed, valid selectors: a parse failure is a bug caught by the tests.
    scraper::Selector::parse(css).expect("valid selector")
}

/// Whether the last path segment ends in one of `FILE_EXTENSIONS` or a numbered part.
fn has_file_extension(url: &Url) -> bool {
    let segment = url.path_segments().and_then(|mut s| s.next_back()).unwrap_or_default();
    let Some((_, ext)) = segment.rsplit_once('.') else { return false };
    let ext = ext.to_ascii_lowercase();
    FILE_EXTENSIONS.contains(&ext.as_str()) || is_numbered_part(&ext)
}

/// `001`, `002` ... (split files) and `r00`, `r01` ... (old RAR volumes).
fn is_numbered_part(ext: &str) -> bool {
    let digits = |s: &str, n: usize| s.len() == n && s.bytes().all(|b| b.is_ascii_digit());
    digits(ext, SPLIT_PART_DIGITS) || ext.strip_prefix('r').is_some_and(|d| digits(d, RAR_PART_DIGITS))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_extension_rules() {
        let yes = ["a.ZIP", "a.tar.gz", "x.001", "x.r07", "x.part2.rar", "f.SHA256", "s.sfv"];
        for name in yes {
            assert!(has_file_extension(&Url::parse(&format!("http://h/d/{name}")).unwrap()), "{name}");
        }
        let no = ["page.html", "dir/", "x.0001", "x.r000", "noext", "x.php", "a.zip/"];
        for name in no {
            assert!(!has_file_extension(&Url::parse(&format!("http://h/d/{name}")).unwrap()), "{name}");
        }
        // The query does not count: the path names the file.
        assert!(!has_file_extension(&Url::parse("http://h/get.php?f=a.zip").unwrap()));
    }

    #[test]
    fn part_links_are_not_files() {
        let page = Url::parse("https://v.test/watch?v=1").unwrap();
        assert!(DirectHttp.handles(&page));
        assert!(!DirectHttp.handles(&Url::parse("https://v.test/watch?v=1#ferrofetch-part=video").unwrap()));
        // Any other fragment is the page's own.
        assert!(DirectHttp.handles(&Url::parse("https://v.test/a.zip#top").unwrap()));
    }

    #[test]
    fn page_links_tell_files_from_pages() {
        let page = Url::parse("http://h.test/dir/index.html").unwrap();
        let html = r#"<a href="a.zip">a</a> <a href="/next">next</a> <a href="get.php">get</a>
            <a href="get.php" download>get</a> <a href="mailto:x@h.test">mail</a>
            <a href="/next#top">again</a> <a href="http://other.test/b.ISO">b</a>"#;
        let found = page_links(html, &page, None);
        let text = |list: &[Url]| list.iter().map(Url::to_string).collect::<Vec<_>>();
        assert_eq!(
            text(&found.files),
            ["http://h.test/dir/a.zip", "http://h.test/dir/get.php", "http://other.test/b.ISO"]
        );
        // Marked as a download once, a link is a file only; a fragment is the same page.
        assert_eq!(text(&found.pages), ["http://h.test/next"]);
        assert!(!found.cut);
    }

    #[test]
    fn a_deep_scan_takes_the_first_links_of_each_kind_of_a_page() {
        let page = Url::parse("http://h.test/").unwrap();
        let html = r#"<a href="1.zip"></a><a href="/a"></a><a href="1.zip"></a><a href="2.zip"></a>
            <a href="/b"></a><a href="3.zip"></a><a href="/c"></a>"#;
        let found = page_links(html, &page, Some(2));
        let names = |list: &[Url]| list.iter().map(|u| u.path().to_string()).collect::<Vec<_>>();
        assert_eq!(names(&found.files), ["/1.zip", "/2.zip"]);
        assert_eq!(names(&found.pages), ["/a", "/b"]);
        assert!(found.cut);
        // A page scan takes all.
        assert_eq!(page_links(html, &page, None).files.len(), 3);
    }

    #[test]
    fn range_totals() {
        assert_eq!(range_total("bytes 0-0/1234"), Some(1234));
        assert_eq!(range_total("bytes 0-0/*"), None);
        assert_eq!(range_total("garbage"), None);
    }
}
