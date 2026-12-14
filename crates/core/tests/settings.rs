//! Settings the engine is given are brought into range, wherever they come from (a
//! hand-edited file, a save from the front end), and proxy passwords go to the secret
//! store only.

use std::path::Path;
use std::sync::Arc;

use ferrofetch_core::engine::{Engine, EngineConfig};
use ferrofetch_core::plugins::Registry;
use ferrofetch_core::storage::{proxy_key, MemorySecrets, SecretStore, StorageError};
use ferrofetch_shared::{
    default_user_agent, EngineEvent, Notice, ProxyEntry, ProxyKind, Settings, MAX_CHUNKS_BOUNDS, MAX_DOWNLOADS_BOUNDS,
    SPEED_LIMIT_BOUNDS, TIMEOUT_BOUNDS,
};
use tempfile::TempDir;

const SETTINGS_FILE: &str = "settings.json";

fn config(data: &Path, secrets: Arc<MemorySecrets>) -> EngineConfig {
    EngineConfig {
        data_dir: data.to_path_buf(),
        default_download_dir: data.join("dl"),
        secrets,
        retry_scale_ms: Some(10),
        registry: Arc::new(Registry::with_builtin()),
    }
}

/// Values no engine could run on: nothing at once, no connections, instant timeouts.
fn absurd(mut s: Settings) -> Settings {
    s.general.max_downloads = 0;
    s.general.max_chunks = 0;
    s.general.max_per_host = 1_000_000;
    s.general.speed_limit_bps = Some(1);
    s.connection.connect_timeout_secs = 0;
    s.connection.read_timeout_secs = u64::MAX;
    s.connection.user_agent = "broken\nheader".into();
    s.grabber.check_parallel = 0;
    s
}

fn assert_in_range(s: &Settings) {
    assert_eq!(s.general.max_downloads, MAX_DOWNLOADS_BOUNDS.min as u32);
    assert_eq!(s.general.max_chunks, MAX_CHUNKS_BOUNDS.min as u32);
    assert_eq!(s.general.speed_limit_bps, Some(SPEED_LIMIT_BOUNDS.min));
    assert_eq!(s.connection.connect_timeout_secs, TIMEOUT_BOUNDS.min);
    assert_eq!(s.connection.read_timeout_secs, TIMEOUT_BOUNDS.max);
    assert_eq!(s.connection.user_agent, default_user_agent());
    assert_eq!(s.grabber.check_parallel, 1);
}

#[tokio::test]
async fn a_hand_edited_file_is_brought_into_range_when_loaded() {
    let data = TempDir::new().unwrap();
    let mut on_disk = absurd(Settings::default());
    on_disk.general.download_dir = "relative".into();
    std::fs::write(
        data.path().join(SETTINGS_FILE),
        serde_json::to_string(&on_disk).unwrap(),
    )
    .unwrap();
    // A broken user agent would make the HTTP clients impossible to build: the engine
    // must still open.
    let engine = Engine::open(config(data.path(), Arc::default())).await.unwrap();
    let snap = engine.snapshot().await;
    assert_in_range(&snap.settings);
    assert_eq!(
        snap.settings.general.download_dir,
        data.path().join("dl").display().to_string(),
        "a folder that is not a full path is replaced by the default one"
    );
    engine.shutdown().await;
}

#[tokio::test]
async fn an_update_is_brought_into_range_and_keeps_the_folder() {
    let data = TempDir::new().unwrap();
    let engine = Engine::open(config(data.path(), Arc::default())).await.unwrap();
    let before = engine.snapshot().await.settings;
    let mut update = absurd(before.clone());
    update.general.download_dir = "not a full path".into();
    engine.update_settings(update).await.unwrap();
    let after = engine.snapshot().await.settings;
    assert_in_range(&after);
    assert_eq!(after.general.download_dir, before.general.download_dir);
    assert_eq!(after.revision, before.revision + 1);
    // And what was saved is what the engine runs on.
    engine.shutdown().await;
    let saved: Settings =
        serde_json::from_str(&std::fs::read_to_string(data.path().join(SETTINGS_FILE)).unwrap())
            .unwrap();
    assert_eq!(saved, after);
}

#[tokio::test]
async fn proxy_passwords_go_to_the_secret_store_only() {
    let data = TempDir::new().unwrap();
    let secrets = Arc::new(MemorySecrets::default());
    let engine = Engine::open(config(data.path(), secrets.clone())).await.unwrap();
    let mut s = engine.snapshot().await.settings;
    s.connection.proxies.push(ProxyEntry {
        id: 0,
        enabled: true,
        kind: ProxyKind::Socks5,
        host: "proxy.example".into(),
        port: 1080,
        username: Some("alice".into()),
    });
    engine.update_settings(s).await.unwrap();
    let revision = engine.snapshot().await.settings.revision;

    // The host as typed (with blanks) names the same entry the clients look up.
    engine
        .set_proxy_password(" proxy.example ".into(), 1080, Some("pr0xy-secret".into()))
        .await
        .unwrap();
    let key = proxy_key("proxy.example", 1080);
    assert_eq!(secrets.get(&key).as_deref(), Some("pr0xy-secret"));
    let snap = engine.snapshot().await;
    assert_eq!(snap.settings.revision, revision, "the settings did not change");
    assert!(snap.warnings.is_empty(), "{:?}", snap.warnings);
    let file = std::fs::read_to_string(data.path().join(SETTINGS_FILE)).unwrap();
    assert!(!file.contains("pr0xy-secret"));

    engine.set_proxy_password("proxy.example".into(), 1080, None).await.unwrap();
    assert_eq!(secrets.get(&key), None, "None deletes the entry");
    // Deleting what is not there is fine too.
    engine.set_proxy_password("other.example".into(), 3128, None).await.unwrap();
    assert!(engine.snapshot().await.warnings.is_empty());
    engine.shutdown().await;
}

/// A credential store that refuses everything, as a locked or broken password store
/// does: reads fail too, which is not the same as "nothing stored".
#[derive(Default)]
struct BrokenSecrets;

impl SecretStore for BrokenSecrets {
    fn read(&self, key: &str) -> ferrofetch_core::storage::Result<Option<String>> {
        Err(StorageError::Secret(format!("entry \"{key}\": access denied")))
    }
    fn set(&self, key: &str, _password: &str) -> ferrofetch_core::storage::Result<()> {
        Err(StorageError::Secret(format!("entry \"{key}\": access denied")))
    }
    fn delete(&self, key: &str) -> ferrofetch_core::storage::Result<()> {
        Err(StorageError::Secret(format!("entry \"{key}\": access denied")))
    }
}

fn config_with(data: &Path, secrets: Arc<dyn SecretStore>) -> EngineConfig {
    EngineConfig { secrets, ..config(data, Arc::default()) }
}

#[tokio::test]
async fn a_failing_credential_store_is_an_error_for_the_caller() {
    let data = TempDir::new().unwrap();
    let engine = Engine::open(config_with(data.path(), Arc::new(BrokenSecrets))).await.unwrap();
    let before = engine.snapshot().await.settings;

    let stored = engine.set_proxy_password("proxy.example".into(), 1080, Some("pw-never-shown".into())).await;
    let error = stored.expect_err("a refused write is not a success").to_string();
    assert!(error.contains("proxy:proxy.example:1080"), "{error}");
    assert!(!error.contains("pw-never-shown"), "the password never reaches an error text");
    assert!(engine.set_proxy_password("proxy.example".into(), 1080, None).await.is_err());

    let login = engine.set_login("files.example".into(), "alice".into(), "pw-never-shown".into()).await;
    let error = login.expect_err("a refused login is not a success").to_string();
    assert!(!error.contains("pw-never-shown"), "{error}");
    assert!(engine.remove_login("files.example".into()).await.is_err());

    // Nothing changed, so nothing was counted.
    let snap = engine.snapshot().await;
    assert_eq!(snap.settings, before);
    // And the engine has found out by itself that the store does not answer: said in
    // the snapshot (for the settings pages) with one warning line.
    assert!(!snap.secret_store_available);
    let about_store: Vec<&String> = snap.warnings.iter().filter(|w| w.contains("password store")).collect();
    assert_eq!(about_store.len(), 1, "{:?}", snap.warnings);
    assert!(!about_store[0].contains("pw-never-shown"));
    engine.shutdown().await;
}

#[tokio::test]
async fn hand_edited_proxies_stay_switched_on_when_unusable() {
    let data = TempDir::new().unwrap();
    let mut on_disk = Settings::default();
    let proxy = |host: &str, port: u16| ProxyEntry {
        id: 0,
        enabled: true,
        kind: ProxyKind::Http,
        host: host.into(),
        port,
        username: None,
    };
    on_disk.connection.proxies = vec![proxy(" ok.example ", 3128), proxy("", 3128), proxy("bad\u{1}host", 3128), proxy("zero.example", 0)];
    std::fs::write(data.path().join(SETTINGS_FILE), serde_json::to_string(&on_disk).unwrap()).unwrap();
    let engine = Engine::open(config(data.path(), Arc::default())).await.unwrap();
    let proxies = engine.snapshot().await.settings.connection.proxies;
    let got: Vec<(&str, bool)> = proxies.iter().map(|p| (p.host.as_str(), p.enabled)).collect();
    // Only the blanks go. A proxy that is switched on means "not directly": switching an
    // unusable one off would send downloads out without it (they fail with a reason instead).
    assert_eq!(got, [("ok.example", true), ("", true), ("bad\u{1}host", true), ("zero.example", true)]);
    engine.shutdown().await;
}

#[test]
fn a_proxy_key_ignores_case_and_blanks_as_the_credential_store_does() {
    assert_eq!(proxy_key(" Proxy.Example ", 8080), proxy_key("proxy.example", 8080));
}

// ------------------------------------------------ stored proxy passwords follow the list

fn http_proxy(id: u64, host: &str, port: u16) -> ProxyEntry {
    ProxyEntry { id, enabled: true, kind: ProxyKind::Http, host: host.into(), port, username: Some("u".into()) }
}

/// An engine whose settings hold `proxies`, with a password stored for each address.
async fn with_proxies(data: &Path, secrets: Arc<dyn SecretStore>, store: &MemorySecrets, proxies: Vec<ProxyEntry>) -> Engine {
    let engine = Engine::open(config_with(data, secrets)).await.unwrap();
    let mut s = engine.snapshot().await.settings;
    for p in &proxies {
        store.set(&proxy_key(&p.host, p.port), "pw").unwrap();
    }
    s.connection.proxies = proxies;
    engine.update_settings(s).await.unwrap();
    engine
}

#[tokio::test]
async fn removing_the_only_entry_at_an_address_deletes_its_password() {
    let data = TempDir::new().unwrap();
    let store = Arc::new(MemorySecrets::default());
    let engine = with_proxies(data.path(), store.clone(), &store, vec![http_proxy(1, "a.example", 1), http_proxy(2, "b.example", 2)]).await;
    let mut s = engine.snapshot().await.settings;
    s.connection.proxies.retain(|p| p.id != 1);
    engine.update_settings(s).await.unwrap();
    assert_eq!(store.get(&proxy_key("a.example", 1)), None);
    assert_eq!(store.get(&proxy_key("b.example", 2)).as_deref(), Some("pw"));
    engine.shutdown().await;
}

#[tokio::test]
async fn removing_one_of_two_entries_sharing_an_address_keeps_the_password() {
    let data = TempDir::new().unwrap();
    let store = Arc::new(MemorySecrets::default());
    let engine = with_proxies(data.path(), store.clone(), &store, vec![http_proxy(1, "a.example", 1), http_proxy(2, "A.Example", 1)]).await;
    let mut s = engine.snapshot().await.settings;
    s.connection.proxies.retain(|p| p.id != 1);
    engine.update_settings(s).await.unwrap();
    assert_eq!(store.get(&proxy_key("a.example", 1)).as_deref(), Some("pw"));
    engine.shutdown().await;
}

#[tokio::test]
async fn an_address_edit_deletes_the_old_password() {
    let data = TempDir::new().unwrap();
    let store = Arc::new(MemorySecrets::default());
    let engine = with_proxies(data.path(), store.clone(), &store, vec![http_proxy(1, "a.example", 1)]).await;
    let mut s = engine.snapshot().await.settings;
    s.connection.proxies[0].port = 2;
    engine.update_settings(s).await.unwrap();
    assert_eq!(store.get(&proxy_key("a.example", 1)), None);
    engine.shutdown().await;
}

#[tokio::test]
async fn a_refused_update_deletes_nothing() {
    let data = TempDir::new().unwrap();
    let store = Arc::new(MemorySecrets::default());
    let engine = with_proxies(data.path(), store.clone(), &store, vec![http_proxy(1, "a.example", 1)]).await;
    let mut stale = engine.snapshot().await.settings;
    stale.revision -= 1;
    stale.connection.proxies.clear();
    assert!(engine.update_settings(stale).await.is_err());
    assert_eq!(store.get(&proxy_key("a.example", 1)).as_deref(), Some("pw"));
    assert_eq!(engine.snapshot().await.settings.connection.proxies.len(), 1);
    engine.shutdown().await;
}

/// Lets writes through but refuses deletes, so the deletion after an update fails.
#[derive(Default)]
struct NoDeletes(MemorySecrets);

impl SecretStore for NoDeletes {
    fn read(&self, key: &str) -> ferrofetch_core::storage::Result<Option<String>> {
        self.0.read(key)
    }
    fn set(&self, key: &str, password: &str) -> ferrofetch_core::storage::Result<()> {
        self.0.set(key, password)
    }
    fn delete(&self, key: &str) -> ferrofetch_core::storage::Result<()> {
        Err(StorageError::Secret(format!("entry \"{key}\": access denied")))
    }
}

#[tokio::test]
async fn a_failed_deletion_keeps_the_update_and_says_which_address() {
    let data = TempDir::new().unwrap();
    let store = Arc::new(NoDeletes::default());
    let engine = Engine::open(config_with(data.path(), store.clone())).await.unwrap();
    let mut s = engine.snapshot().await.settings;
    s.connection.proxies = vec![http_proxy(1, "a.example", 1)];
    engine.update_settings(s).await.unwrap();
    store.set(&proxy_key("a.example", 1), "pw-kept").unwrap();
    let mut rx = engine.subscribe();
    let mut s = engine.snapshot().await.settings;
    s.connection.proxies.clear();
    engine.update_settings(s).await.unwrap();
    assert!(engine.snapshot().await.settings.connection.proxies.is_empty(), "the update stands");
    let mut warning = None;
    while let Ok(event) = rx.try_recv() {
        if let EngineEvent::Notice(Notice::Warning { text }) = event {
            warning = Some(text);
        }
    }
    let warning = warning.expect("a warning names the entry left behind");
    assert!(warning.contains("a.example:1"), "{warning}");
    assert!(!warning.contains("pw-kept"));
    engine.shutdown().await;
}

#[tokio::test]
async fn nothing_is_deleted_when_the_settings_file_was_not_written() {
    let data = TempDir::new().unwrap();
    let store = Arc::new(MemorySecrets::default());
    let engine = with_proxies(data.path(), store.clone(), &store, vec![http_proxy(1, "a.example", 1)]).await;
    // The file can no longer be replaced: a folder stands where it was.
    let file = data.path().join(SETTINGS_FILE);
    std::fs::remove_file(&file).unwrap();
    std::fs::create_dir(&file).unwrap();
    let mut s = engine.snapshot().await.settings;
    s.connection.proxies.clear();
    engine.update_settings(s).await.unwrap();
    assert_eq!(
        store.get(&proxy_key("a.example", 1)).as_deref(),
        Some("pw"),
        "after a restart the old file brings the entry back: its password must still be there"
    );
    let warnings = engine.snapshot().await.warnings;
    assert!(warnings.iter().any(|w| w.contains("settings")), "{warnings:?}");
    engine.shutdown().await;
}

#[tokio::test]
async fn loading_repairs_proxies_without_deleting_passwords() {
    let data = TempDir::new().unwrap();
    let store = Arc::new(MemorySecrets::default());
    let mut on_disk = Settings::default();
    on_disk.connection.proxies = vec![
        http_proxy(0, "a.example", 1),
        http_proxy(0, "bad host", 2),
        http_proxy(u64::MAX, "c.example", 3),
    ];
    for p in &on_disk.connection.proxies {
        store.set(&proxy_key(&p.host, p.port), "pw").unwrap();
    }
    std::fs::write(data.path().join(SETTINGS_FILE), serde_json::to_string(&on_disk).unwrap()).unwrap();
    let engine = Engine::open(config_with(data.path(), store.clone())).await.unwrap();
    let proxies = engine.snapshot().await.settings.connection.proxies;
    assert!(proxies.iter().all(|p| p.id >= 1 && p.id <= ferrofetch_shared::MAX_PROXY_ID), "{proxies:?}");
    assert!(proxies[1].enabled, "the unusable entry stays as the user set it");
    for p in &on_disk.connection.proxies {
        assert_eq!(store.get(&proxy_key(&p.host, p.port)).as_deref(), Some("pw"), "{}", p.host);
    }
    // And the ids stay as they are through an update.
    let ids: Vec<u64> = proxies.iter().map(|p| p.id).collect();
    let mut s = engine.snapshot().await.settings;
    s.general.max_downloads = 4;
    engine.update_settings(s).await.unwrap();
    let after: Vec<u64> = engine.snapshot().await.settings.connection.proxies.iter().map(|p| p.id).collect();
    assert_eq!(after, ids);
    engine.shutdown().await;
}

#[tokio::test]
async fn a_proxy_password_without_a_host_is_refused_and_nothing_is_stored() {
    let data = TempDir::new().unwrap();
    let secrets = Arc::new(MemorySecrets::default());
    let engine = Engine::open(config(data.path(), secrets.clone())).await.unwrap();
    for host in ["", "   "] {
        let stored = engine.set_proxy_password(host.into(), 8080, Some("pw-never-shown".into())).await;
        let error = stored.expect_err("no host, no entry to store under").to_string();
        assert!(error.contains("host"), "{error}");
        assert!(!error.contains("pw-never-shown"), "{error}");
        assert!(engine.set_proxy_password(host.into(), 8080, None).await.is_err());
    }
    assert_eq!(secrets.get(&proxy_key("", 8080)), None, "nothing was stored");
    engine.shutdown().await;
}
