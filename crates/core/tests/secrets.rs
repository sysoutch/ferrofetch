//! A password store that cannot be reached is not the same as "no password stored": the
//! user is told once, the snapshot says so for the settings pages, and nothing pretends
//! a login was simply never saved.

mod common;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use common::*;
use ferrofetch_core::storage::{MemorySecrets, Result, SecretStore, StorageError};
use ferrofetch_shared::{EngineEvent, LinkState, LoginHost, Notice};
use ferrofetch_testserver::{pattern_bytes, Behaviour};

/// A store that cannot be reached while `down`, as a Linux desktop without a secret
/// service: every read, write and delete fails. Otherwise an ordinary store.
#[derive(Default)]
struct UnreachableSecrets {
    inner: MemorySecrets,
    down: AtomicBool,
}

impl UnreachableSecrets {
    fn down() -> Arc<UnreachableSecrets> {
        let store = UnreachableSecrets::default();
        store.down.store(true, Ordering::SeqCst);
        Arc::new(store)
    }

    fn refuse<T>(&self, key: &str, work: impl FnOnce() -> Result<T>) -> Result<T> {
        match self.down.load(Ordering::SeqCst) {
            true => Err(StorageError::Secret(format!("entry \"{key}\": no secret service is running"))),
            false => work(),
        }
    }
}

impl SecretStore for UnreachableSecrets {
    fn read(&self, key: &str) -> Result<Option<String>> {
        self.refuse(key, || self.inner.read(key))
    }
    fn set(&self, key: &str, password: &str) -> Result<()> {
        self.refuse(key, || self.inner.set(key, password))
    }
    fn delete(&self, key: &str) -> Result<()> {
        self.refuse(key, || self.inner.delete(key))
    }
}

fn store_warnings(rx: &mut tokio::sync::broadcast::Receiver<EngineEvent>) -> Vec<String> {
    warnings_so_far(rx).into_iter().filter(|w| w.contains("password store")).collect()
}

#[tokio::test]
async fn an_unreachable_store_is_reported_once_and_shown_in_the_snapshot() {
    let store = UnreachableSecrets::down();
    let mut h = harness_with_secrets(store.clone()).await;
    // The engine finds out by itself, soon after it opens.
    let snap = until_polled(&h.engine, "the store found unreachable", |s| !s.secret_store_available).await;
    assert!(snap.warnings.iter().any(|w| w.contains("password store")), "{:?}", snap.warnings);

    // Two downloads from a host with a saved login: both read the store, both fail to.
    h.settings(|s| s.general.max_retries = 0).await;
    let locked = Behaviour { basic_auth: Some(("alice".into(), "pw".into())), ..Behaviour::default() };
    let urls = [
        h.server.add_file("/a.bin", pattern_bytes(1_000, 1), locked.clone()),
        h.server.add_file("/b.bin", pattern_bytes(1_000, 2), locked),
    ];
    let mut rx = h.engine.subscribe();
    let (_, l) = h.add("p", &urls).await;
    h.engine.start().await;
    h.until("both ended", |s| l.iter().all(|x| matches!(state_of(s, x.id), LinkState::Failed { .. }))).await;
    assert_eq!(store_warnings(&mut rx), Vec::<String>::new(), "told when it was found, not once per link");
    assert!(!h.engine.snapshot().await.secret_store_available);
    h.engine.shutdown().await;
}

#[tokio::test]
async fn the_warning_is_one_notice_when_the_store_goes_away_while_running() {
    let store = Arc::new(UnreachableSecrets::default());
    let mut h = harness_with_secrets(store.clone()).await;
    h.engine.set_login("127.0.0.1".into(), "alice".into(), "pw".into()).await.unwrap();
    assert!(h.engine.snapshot().await.secret_store_available);
    h.settings(|s| s.general.max_retries = 0).await;
    let locked = Behaviour { basic_auth: Some(("alice".into(), "pw".into())), ..Behaviour::default() };
    let urls = [
        h.server.add_file("/a.bin", pattern_bytes(1_000, 1), locked.clone()),
        h.server.add_file("/b.bin", pattern_bytes(1_000, 2), locked.clone()),
        h.server.add_file("/c.bin", pattern_bytes(1_000, 3), locked),
    ];
    let (_, l) = h.add("p", &urls).await;
    assert_eq!(h.engine.snapshot().await.settings.login_hosts, vec![LoginHost { host: "127.0.0.1".into(), username: "alice".into() }]);

    store.down.store(true, Ordering::SeqCst);
    let mut rx = h.engine.subscribe();
    h.engine.start().await;
    // Without the password the server refuses each of them.
    h.until("all ended", |s| l.iter().all(|x| matches!(state_of(s, x.id), LinkState::Failed { .. }))).await;
    let mut warnings = Vec::new();
    let mut changes = Vec::new();
    while let Ok(event) = rx.try_recv() {
        match event {
            EngineEvent::Notice(Notice::Warning { text }) if text.contains("password store") => warnings.push(text),
            EngineEvent::SecretStoreChanged { available } => changes.push(available),
            _ => {}
        }
    }
    assert_eq!(warnings.len(), 1, "one notice for three links: {warnings:?}");
    assert!(!warnings[0].contains("pw"), "no password in the text: {warnings:?}");
    assert_eq!(changes, [false]);

    // The store comes back: the next read says so, and the saved login works again.
    store.down.store(false, Ordering::SeqCst);
    let mut rx = h.engine.subscribe();
    h.engine.retry(links(&[&l[0]])).await;
    h.engine.start().await;
    h.until("downloaded with the login", |s| state_of(s, l[0].id) == LinkState::Finished).await;
    let snap = h.engine.snapshot().await;
    assert!(snap.secret_store_available);
    assert!(!snap.warnings.iter().any(|w| w.contains("password store")), "{:?}", snap.warnings);
    assert!(std::iter::from_fn(|| rx.try_recv().ok()).any(|e| e == EngineEvent::SecretStoreChanged { available: true }));
    h.engine.shutdown().await;
}

#[tokio::test]
async fn nothing_stored_is_not_a_problem() {
    let h = harness().await;
    let mut rx = h.engine.subscribe();
    h.engine.set_login("files.example".into(), "alice".into(), "pw".into()).await.unwrap();
    h.engine.remove_login("files.example".into()).await.unwrap();
    // Long enough for the engine's own look at the store after opening.
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let snap = h.engine.snapshot().await;
    assert!(snap.secret_store_available);
    assert!(snap.warnings.is_empty(), "{:?}", snap.warnings);
    assert_eq!(store_warnings(&mut rx), Vec::<String>::new());
    h.engine.shutdown().await;
}

#[test]
fn reading_tells_not_stored_from_unreachable() {
    let store = UnreachableSecrets::default();
    assert_eq!(store.read("login:a"), Ok(None));
    store.set("login:a", "pw").unwrap();
    assert_eq!(store.read("login:a"), Ok(Some("pw".into())));
    store.down.store(true, Ordering::SeqCst);
    assert!(store.read("login:a").is_err());
    // The convenience read cannot tell, which is why the engine never uses it.
    assert_eq!(store.get("login:a"), None);
}
