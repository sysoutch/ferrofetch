//! HTTP clients built from the connection settings, and the proxy choice: the first
//! enabled proxy is used; the next one only when the current one cannot be reached.
//! No rotation: once a proxy works it stays in use until the settings change.
//!
//! A proxy the user switched on is a wish not to connect directly. When none of the
//! enabled entries can be used, there is no client at all (`PROXY_UNUSABLE`): transfers
//! and checks fail with that reason instead of quietly going out without a proxy.

use std::sync::Mutex;
use std::time::Duration;

use ferrofetch_shared::{ConnectionSettings, ProxyEntry, ProxyKind};
use reqwest::redirect::Policy;
use tokio::net::TcpStream;

use crate::plugins::ProxyRoute;
use crate::storage::{proxy_key, SecretStore};

/// Why there is no client when every enabled proxy entry is unusable.
pub(crate) const PROXY_UNUSABLE: &str = "None of the proxies that are switched on can be used, so nothing was sent. \
     Check their addresses in the settings, or switch the proxies off to connect directly.";

/// The same connection settings as two clients: one that follows redirects (everything
/// else), one that does not (a deep scan's pages, whose redirects the scan judges first).
#[derive(Clone)]
struct Pair {
    client: reqwest::Client,
    pages: reqwest::Client,
}

impl Pair {
    fn get(&self, kind: Kind) -> reqwest::Client {
        match kind {
            Kind::Follow => self.client.clone(),
            Kind::Pages => self.pages.clone(),
        }
    }
}

#[derive(Clone, Copy)]
enum Kind {
    Follow,
    Pages,
}

struct ProxyClient {
    host: String,
    port: u16,
    client: Pair,
    /// The same proxy, as told to a program a plugin runs.
    route: ProxyRoute,
}

struct ClientSet {
    direct: Pair,
    proxies: Vec<ProxyClient>,
    /// At least one entry of the settings is switched on, usable or not.
    proxy_wanted: bool,
    /// Index into `proxies` of the one in use.
    active: usize,
    connect_timeout: Duration,
    /// Bumped on every rebuild, so a probe that finishes late cannot move `active` of a
    /// newer proxy list.
    generation: u64,
}

pub(crate) struct Clients {
    set: Mutex<ClientSet>,
}

impl Clients {
    /// Reads proxy passwords from `secrets`, which may block: call off the async runtime.
    pub fn build(conn: &ConnectionSettings, secrets: &dyn SecretStore) -> Result<Clients, String> {
        Ok(Clients { set: Mutex::new(build_set(conn, secrets, 0)?) })
    }

    /// Swaps in clients for new connection settings; transfers already running keep theirs.
    pub fn replace(&self, conn: &ConnectionSettings, secrets: &dyn SecretStore) -> Result<(), String> {
        let mut set = self.lock();
        *set = build_set(conn, secrets, set.generation + 1)?;
        Ok(())
    }

    /// The client for the next transfer. With proxies configured, the one in use is
    /// checked first with a plain TCP connect; if it cannot be reached the next ones are
    /// tried in order. If none answers, the one in use is returned and the transfer fails
    /// with its connection error, which names the problem better than a guess would.
    /// The direct client only when no proxy is switched on; with one switched on and
    /// none usable, the error `PROXY_UNUSABLE`.
    pub async fn pick(&self) -> Result<reqwest::Client, &'static str> {
        self.pick_route().await.map(|(client, _)| client)
    }

    /// `pick`, with the proxy the client goes through, so a program a plugin runs for
    /// the same call (the video tool) is sent exactly the same way.
    pub async fn pick_route(&self) -> Result<(reqwest::Client, ProxyRoute), &'static str> {
        self.pick_kind(Kind::Follow).await
    }

    /// `pick_route` for a deep scan's page: the same choice of proxy, with a client that
    /// answers a redirect instead of following it.
    pub async fn pick_page_route(&self) -> Result<(reqwest::Client, ProxyRoute), &'static str> {
        self.pick_kind(Kind::Pages).await
    }

    async fn pick_kind(&self, kind: Kind) -> Result<(reqwest::Client, ProxyRoute), &'static str> {
        let (candidates, active, timeout, generation) = {
            let set = self.lock();
            if set.proxies.is_empty() {
                return match set.proxy_wanted {
                    true => Err(PROXY_UNUSABLE),
                    false => Ok((set.direct.get(kind), ProxyRoute::Direct)),
                };
            }
            let candidates: Vec<(String, u16, reqwest::Client, ProxyRoute)> = set
                .proxies
                .iter()
                .map(|p| (p.host.clone(), p.port, p.client.get(kind), p.route.clone()))
                .collect();
            (candidates, set.active, set.connect_timeout, set.generation)
        };
        for (index, (host, port, client, route)) in candidates.iter().enumerate().skip(active) {
            if reachable(host, *port, timeout).await {
                let mut set = self.lock();
                if set.generation == generation {
                    set.active = index;
                }
                return Ok((client.clone(), route.clone()));
            }
        }
        let (_, _, client, route) = &candidates[active];
        Ok((client.clone(), route.clone()))
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ClientSet> {
        self.set.lock().unwrap_or_else(|p| p.into_inner())
    }
}

async fn reachable(host: &str, port: u16, timeout: Duration) -> bool {
    matches!(tokio::time::timeout(timeout, TcpStream::connect((host, port))).await, Ok(Ok(_)))
}

fn builder(conn: &ConnectionSettings) -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .user_agent(conn.user_agent.clone())
        .connect_timeout(Duration::from_secs(conn.connect_timeout_secs))
        .read_timeout(Duration::from_secs(conn.read_timeout_secs))
}

fn build_set(
    conn: &ConnectionSettings,
    secrets: &dyn SecretStore,
    generation: u64,
) -> Result<ClientSet, String> {
    // The proxy list in the settings is the whole truth: system proxy variables would
    // silently route around it.
    let build = |b: reqwest::ClientBuilder| b.build().map_err(|e| e.to_string());
    let direct = Pair {
        client: build(builder(conn).no_proxy())?,
        pages: build(builder(conn).no_proxy().redirect(Policy::none()))?,
    };
    let mut proxies = Vec::new();
    let proxy_wanted = conn.proxies.iter().any(|p| p.enabled);
    for entry in conn.proxies.iter().filter(|p| p.enabled && !p.host.trim().is_empty()) {
        // An entry reqwest refuses (a malformed host) is left out rather than failing
        // every download; the next entry takes its place. When no entry is left, the
        // downloads do fail (`pick`): they never go out directly instead.
        if let (Some(client), Some(route)) = (proxy_client(conn, entry, secrets), proxy_route(entry)) {
            proxies.push(ProxyClient { host: entry.host.trim().to_string(), port: entry.port, client, route });
        }
    }
    Ok(ClientSet {
        direct,
        proxies,
        proxy_wanted,
        active: 0,
        connect_timeout: Duration::from_secs(conn.connect_timeout_secs),
        generation,
    })
}

/// The proxy's address without a login: `None` for an entry no URL can be built from.
fn proxy_url(entry: &ProxyEntry) -> Option<url::Url> {
    let scheme = match entry.kind {
        ProxyKind::Http => "http",
        // `socks5h`: names are resolved by the proxy, as a user behind one expects.
        ProxyKind::Socks5 => "socks5h",
    };
    url::Url::parse(&format!("{scheme}://{}:{}", entry.host.trim(), entry.port)).ok()
}

fn has_login(entry: &ProxyEntry) -> bool {
    entry.username.as_deref().is_some_and(|u| !u.is_empty())
}

/// The entry as told to a program a plugin runs: `scheme://host:port` (the port always
/// written out, an IPv6 host in brackets), or only that it needs a login.
fn proxy_route(entry: &ProxyEntry) -> Option<ProxyRoute> {
    let url = proxy_url(entry)?;
    if has_login(entry) {
        return Some(ProxyRoute::WithLogin);
    }
    Some(ProxyRoute::Open(format!("{}://{}:{}", url.scheme(), url.host_str()?, entry.port)))
}

fn proxy_client(
    conn: &ConnectionSettings,
    entry: &ProxyEntry,
    secrets: &dyn SecretStore,
) -> Option<Pair> {
    let host = entry.host.trim();
    let mut url = proxy_url(entry)?;
    let login = entry.username.as_deref().filter(|_| has_login(entry)).map(|user| {
        // An unreachable store reads as no password here; the proxy then refuses the
        // login, and the store the engine reads through has told the user why.
        (user, secrets.read(&proxy_key(host, entry.port)).ok().flatten().unwrap_or_default())
    });
    // SOCKS takes its login from the proxy URL; HTTP proxies from a header.
    if let (ProxyKind::Socks5, Some((user, password))) = (entry.kind, &login) {
        url.set_username(user).ok()?;
        url.set_password(Some(password)).ok()?;
    }
    let mut proxy = reqwest::Proxy::all(url.as_str()).ok()?;
    if let (ProxyKind::Http, Some((user, password))) = (entry.kind, &login) {
        proxy = proxy.basic_auth(user, password);
    }
    Some(Pair {
        client: builder(conn).proxy(proxy.clone()).build().ok()?,
        pages: builder(conn).proxy(proxy).redirect(Policy::none()).build().ok()?,
    })
}

#[cfg(test)]
mod tests {
    use ferrofetch_shared::ProxyEntry;

    use super::*;
    use crate::storage::MemorySecrets;

    #[test]
    fn enabled_proxies_become_clients_in_order() {
        let entry = |host: &str, port, enabled| ProxyEntry {
            id: 0,
            enabled,
            kind: ProxyKind::Http,
            host: host.into(),
            port,
            username: None,
        };
        let conn = ConnectionSettings {
            proxies: vec![entry("127.0.0.1", 1, true), entry("127.0.0.1", 2, false), entry("10.0.0.1", 3, true)],
            ..ConnectionSettings::default()
        };
        let clients = Clients::build(&conn, &MemorySecrets::default()).unwrap();
        let set = clients.lock();
        let got: Vec<(String, u16)> = set.proxies.iter().map(|p| (p.host.clone(), p.port)).collect();
        assert_eq!(got, [("127.0.0.1".to_string(), 1), ("10.0.0.1".to_string(), 3)]);
    }

    fn entry(host: &str, enabled: bool) -> ProxyEntry {
        ProxyEntry { id: 0, enabled, kind: ProxyKind::Http, host: host.into(), port: 8080, username: None }
    }

    async fn picked(proxies: Vec<ProxyEntry>) -> Result<reqwest::Client, &'static str> {
        let conn = ConnectionSettings { proxies, ..ConnectionSettings::default() };
        Clients::build(&conn, &MemorySecrets::default()).unwrap().pick().await
    }

    #[tokio::test]
    async fn no_client_when_every_enabled_proxy_is_unusable() {
        // A host no proxy URL can be built from, and an entry without a host.
        assert_eq!(picked(vec![entry("not a host", true)]).await.err(), Some(PROXY_UNUSABLE));
        assert_eq!(picked(vec![entry("", true), entry("  ", true)]).await.err(), Some(PROXY_UNUSABLE));
        // A usable entry that is switched off does not stand in for it.
        assert_eq!(picked(vec![entry("not a host", true), entry("127.0.0.1", false)]).await.err(), Some(PROXY_UNUSABLE));
    }

    #[test]
    fn a_proxy_is_told_to_programs_by_address_never_with_its_login() {
        let route = |kind, host: &str, port, username: Option<&str>| {
            proxy_route(&ProxyEntry { id: 0, enabled: true, kind, host: host.into(), port, username: username.map(Into::into) })
        };
        assert_eq!(route(ProxyKind::Http, " 127.0.0.1 ", 8080, None), Some(ProxyRoute::Open("http://127.0.0.1:8080".into())));
        // The default port is written out too, and an empty user name is no login.
        assert_eq!(route(ProxyKind::Http, "proxy.test", 80, Some("")), Some(ProxyRoute::Open("http://proxy.test:80".into())));
        assert_eq!(route(ProxyKind::Socks5, "[::1]", 1080, None), Some(ProxyRoute::Open("socks5h://[::1]:1080".into())));
        assert_eq!(route(ProxyKind::Socks5, "proxy.test", 1080, Some("me")), Some(ProxyRoute::WithLogin));
        assert_eq!(route(ProxyKind::Http, "not a host", 1, None), None);
    }

    #[tokio::test]
    async fn the_route_is_the_picked_proxys() {
        let conn = |proxies| ConnectionSettings { proxies, ..ConnectionSettings::default() };
        let direct = Clients::build(&conn(Vec::new()), &MemorySecrets::default()).unwrap();
        assert_eq!(direct.pick_route().await.unwrap().1, ProxyRoute::Direct);
        // A proxy that answers (nothing more is asked of it here).
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let entries = vec![ProxyEntry { port, ..entry("127.0.0.1", true) }];
        let clients = Clients::build(&conn(entries), &MemorySecrets::default()).unwrap();
        assert_eq!(clients.pick_route().await.unwrap().1, ProxyRoute::Open(format!("http://127.0.0.1:{port}")));
    }

    #[tokio::test]
    async fn the_direct_client_only_when_no_proxy_is_switched_on() {
        assert!(picked(Vec::new()).await.is_ok());
        assert!(picked(vec![entry("not a host", false), entry("", false)]).await.is_ok());
    }
}
