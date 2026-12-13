//! Lists, settings file and secret store survive a restart exactly as saved.

use std::fs;
use std::path::Path;

use ferrofetch_core::storage::{
    load_settings, lookup_login, proxy_key, remove_login, save_settings, set_login, ChangeSet,
    MemorySecrets, SecretStore, Store, StorageError, SCHEMA_VERSION,
};
use ferrofetch_shared::{
    Availability, Checksum, ChecksumKind, ExtractState, LinkId, LinkInfo, LinkState, ListKind,
    PackageId, PackageInfo, Priority, Settings,
};
use tempfile::TempDir;

fn link(id: u64, package: u64, state: LinkState) -> LinkInfo {
    LinkInfo {
        id: LinkId(id),
        package_id: PackageId(package),
        url: format!("https://example.com/file{id}.bin"),
        name: format!("file{id}.bin"),
        host: "example.com".into(),
        size: Some(1000 * id),
        state,
        availability: Availability::Online,
        enabled: id % 2 == 1,
        priority: Priority::Higher,
        resumable: Some(true),
        checksum: Some(Checksum { kind: ChecksumKind::Sha256, hex: "ab".repeat(32) }),
        bytes_loaded: 10 * id,
        speed_bps: 0,
        eta_secs: None,
        connections: 0,
        added_at: 1_700_000_000 + id as i64,
        finished_at: None,
        comment: format!("note {id}"),
    }
}

fn package(id: u64, list: ListKind, links: &[u64]) -> PackageInfo {
    PackageInfo {
        id: PackageId(id),
        list,
        name: format!("package {id}"),
        save_to: format!("C:/dl/p{id}"),
        comment: String::new(),
        priority: Priority::Default,
        archive_password: None,
        auto_extract: true,
        extract_state: ExtractState::Idle,
        links: links.iter().map(|l| LinkId(*l)).collect(),
        added_at: 1_700_000_000,
    }
}

/// 3 packages (two in Downloads, one in Grabber), 7 links, deliberately
/// not in id order so ordering bugs show up.
fn sample() -> ChangeSet {
    ChangeSet {
        upsert_packages: vec![
            (package(2, ListKind::Downloads, &[5, 3, 4]), 0),
            (package(1, ListKind::Downloads, &[2, 1]), 1),
            (package(3, ListKind::Grabber, &[7, 6]), 0),
        ],
        upsert_links: vec![
            link(1, 1, LinkState::Queued),
            link(2, 1, LinkState::Finished),
            link(3, 2, LinkState::Queued),
            link(4, 2, LinkState::Queued),
            link(5, 2, LinkState::Queued),
            link(6, 3, LinkState::Queued),
            link(7, 3, LinkState::Queued),
        ],
        ..ChangeSet::default()
    }
}

#[test]
fn round_trips_lists_in_order() {
    let dir = TempDir::new().unwrap();
    let changes = sample();
    {
        let store = Store::open(dir.path()).unwrap();
        store.save_batch(&changes).unwrap();
    }
    let store = Store::open(dir.path()).unwrap();
    let (packages, links) = store.load().unwrap();

    // Ordered by list (Grabber first, then Downloads), then position.
    let ids: Vec<u64> = packages.iter().map(|p| p.id.0).collect();
    assert_eq!(ids, vec![3, 2, 1]);
    for p in &packages {
        let original = &changes.upsert_packages.iter().find(|(o, _)| o.id == p.id).unwrap().0;
        assert_eq!(p, original);
    }
    // Links come back grouped by package, in each package's own order.
    let link_ids: Vec<u64> = links.iter().map(|l| l.id.0).collect();
    assert_eq!(link_ids, vec![7, 6, 5, 3, 4, 2, 1]);
    for l in &links {
        let original = changes.upsert_links.iter().find(|o| o.id == l.id).unwrap();
        assert_eq!(l, original);
    }
}

#[test]
fn reordering_replaces_stored_link_order() {
    let dir = TempDir::new().unwrap();
    let store = Store::open(dir.path()).unwrap();
    store.save_batch(&sample()).unwrap();
    let reordered = ChangeSet {
        upsert_packages: vec![(package(2, ListKind::Downloads, &[4, 5, 3]), 5)],
        ..ChangeSet::default()
    };
    store.save_batch(&reordered).unwrap();
    let (packages, links) = store.load().unwrap();
    let p2 = packages.iter().find(|p| p.id == PackageId(2)).unwrap();
    assert_eq!(p2.links, vec![LinkId(4), LinkId(5), LinkId(3)]);
    let ids: Vec<u64> = links.iter().map(|l| l.id.0).collect();
    assert_eq!(ids, vec![7, 6, 2, 1, 4, 5, 3]);
}

#[test]
fn transient_states_reset_on_load() {
    let dir = TempDir::new().unwrap();
    let store = Store::open(dir.path()).unwrap();
    let mut downloading = link(1, 1, LinkState::Downloading);
    downloading.speed_bps = 5_000;
    downloading.connections = 4;
    downloading.eta_secs = Some(30);
    downloading.bytes_loaded = 777;
    let mut finished = link(3, 1, LinkState::Finished);
    finished.speed_bps = 9;
    let changes = ChangeSet {
        upsert_packages: vec![
            (package(1, ListKind::Downloads, &[1, 2, 3, 4, 5, 6, 7, 8, 9]), 0),
            {
                let mut p = package(2, ListKind::Downloads, &[]);
                p.extract_state = ExtractState::Extracting { percent: 40 };
                (p, 1)
            },
            {
                let mut p = package(3, ListKind::Downloads, &[]);
                p.extract_state = ExtractState::NeedsPassword { prompt_id: 4 };
                (p, 2)
            },
            {
                let mut p = package(4, ListKind::Downloads, &[]);
                p.extract_state = ExtractState::Failed { reason: "bad".into() };
                (p, 3)
            },
            {
                let mut p = package(5, ListKind::Downloads, &[]);
                p.extract_state = ExtractState::Done;
                (p, 4)
            },
        ],
        upsert_links: vec![
            downloading,
            link(2, 1, LinkState::Checking),
            finished,
            link(4, 1, LinkState::Waiting { seconds_left: 12 }),
            link(5, 1, LinkState::NeedsInput { prompt_id: 3 }),
            link(6, 1, LinkState::Failed { reason: "boom".into() }),
            link(7, 1, LinkState::Skipped { reason: "exists".into() }),
            link(8, 1, LinkState::Offline),
            link(9, 1, LinkState::Stopped),
        ],
        ..ChangeSet::default()
    };
    store.save_batch(&changes).unwrap();
    let (packages, links) = store.load().unwrap();

    let state = |id: u64| links.iter().find(|l| l.id == LinkId(id)).unwrap().clone();
    assert_eq!(state(1).state, LinkState::Queued);
    assert_eq!(state(1).bytes_loaded, 777, "progress on disk is kept");
    assert_eq!(state(2).state, LinkState::Queued);
    assert_eq!(state(4).state, LinkState::Queued);
    assert_eq!(state(5).state, LinkState::Queued);
    assert_eq!(state(3).state, LinkState::Finished);
    assert_eq!(state(6).state, LinkState::Failed { reason: "boom".into() });
    assert_eq!(state(7).state, LinkState::Skipped { reason: "exists".into() });
    assert_eq!(state(8).state, LinkState::Offline);
    assert_eq!(state(9).state, LinkState::Stopped);
    for l in &links {
        assert_eq!(l.speed_bps, 0);
        assert_eq!(l.connections, 0);
        assert_eq!(l.eta_secs, None);
    }
    let ex = |id: u64| packages.iter().find(|p| p.id == PackageId(id)).unwrap().extract_state.clone();
    assert_eq!(ex(2), ExtractState::Idle);
    assert_eq!(ex(3), ExtractState::Idle);
    assert_eq!(ex(4), ExtractState::Failed { reason: "bad".into() });
    assert_eq!(ex(5), ExtractState::Done);
}

#[test]
fn remove_package_removes_its_links() {
    let dir = TempDir::new().unwrap();
    let store = Store::open(dir.path()).unwrap();
    store.save_batch(&sample()).unwrap();
    store
        .save_batch(&ChangeSet { remove_packages: vec![PackageId(2)], ..ChangeSet::default() })
        .unwrap();
    let (packages, links) = store.load().unwrap();
    assert_eq!(packages.len(), 2);
    let ids: Vec<u64> = links.iter().map(|l| l.id.0).collect();
    assert_eq!(ids, vec![7, 6, 2, 1]);
}

#[test]
fn remove_links_and_removals_apply_before_upserts() {
    let dir = TempDir::new().unwrap();
    let store = Store::open(dir.path()).unwrap();
    store.save_batch(&sample()).unwrap();
    // Remove link 1 and re-add it in the same batch: the upsert wins.
    // Remove link 2 for good (package 1 no longer lists it).
    let changes = ChangeSet {
        upsert_packages: vec![(package(1, ListKind::Downloads, &[1]), 1)],
        upsert_links: vec![link(1, 1, LinkState::Stopped)],
        remove_links: vec![LinkId(1), LinkId(2)],
        remove_packages: vec![],
    };
    store.save_batch(&changes).unwrap();
    let (_, links) = store.load().unwrap();
    assert!(links.iter().any(|l| l.id == LinkId(1) && l.state == LinkState::Stopped));
    assert!(!links.iter().any(|l| l.id == LinkId(2)));
    assert_eq!(links.len(), 6);
}

#[test]
fn empty_change_set_is_a_no_op_and_ids_start_at_one() {
    let dir = TempDir::new().unwrap();
    let store = Store::open(dir.path()).unwrap();
    assert_eq!(store.next_ids().unwrap(), (1, 1));
    store.save_batch(&ChangeSet::default()).unwrap();
    assert_eq!(store.load().unwrap(), (vec![], vec![]));
    store.save_batch(&sample()).unwrap();
    assert_eq!(store.next_ids().unwrap(), (4, 8));
}

#[test]
fn next_ids_survive_reopen() {
    let dir = TempDir::new().unwrap();
    Store::open(dir.path()).unwrap().save_batch(&sample()).unwrap();
    assert_eq!(Store::open(dir.path()).unwrap().next_ids().unwrap(), (4, 8));
}

#[test]
fn failed_batch_leaves_nothing_behind() {
    let dir = TempDir::new().unwrap();
    let store = Store::open(dir.path()).unwrap();
    store.save_batch(&sample()).unwrap();
    // The link names a package that exists nowhere: the database rejects
    // it when the transaction commits, so the new package 9 must vanish too.
    let bad = ChangeSet {
        upsert_packages: vec![(package(9, ListKind::Downloads, &[]), 9)],
        upsert_links: vec![link(50, 99, LinkState::Queued)],
        ..ChangeSet::default()
    };
    assert!(store.save_batch(&bad).is_err());
    let (packages, links) = store.load().unwrap();
    assert_eq!(packages.len(), 3);
    assert_eq!(links.len(), 7);
    assert_eq!(store.next_ids().unwrap(), (4, 8));
}

#[test]
fn newer_schema_is_refused_and_untouched() {
    let dir = TempDir::new().unwrap();
    drop(Store::open(dir.path()).unwrap());
    let db = dir.path().join("lists.sqlite");
    {
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute("UPDATE schema_version SET version = ?1", [SCHEMA_VERSION + 1]).unwrap();
    }
    match Store::open(dir.path()) {
        Err(StorageError::NewerSchema { found, known }) => {
            assert_eq!(found, SCHEMA_VERSION + 1);
            assert_eq!(known, SCHEMA_VERSION);
        }
        other => panic!("expected NewerSchema, got {:?}", other.map(|_| ())),
    }
    let conn = rusqlite::Connection::open(&db).unwrap();
    let v: u32 = conn.query_row("SELECT version FROM schema_version", [], |r| r.get(0)).unwrap();
    assert_eq!(v, SCHEMA_VERSION + 1, "refused database is left as it was");
}

#[test]
fn open_creates_missing_data_dir_in_wal_mode() {
    let dir = TempDir::new().unwrap();
    let nested = dir.path().join("a").join("b");
    let _store = Store::open(&nested).unwrap();
    let conn = rusqlite::Connection::open(nested.join("lists.sqlite")).unwrap();
    let mode: String = conn.query_row("PRAGMA journal_mode", [], |r| r.get(0)).unwrap();
    assert_eq!(mode, "wal");
}

fn assert_send_sync<T: Send + Sync>() {}

#[test]
fn store_is_send_and_sync() {
    assert_send_sync::<Store>();
}

#[test]
fn missing_settings_give_defaults_and_create_nothing() {
    let dir = TempDir::new().unwrap();
    assert_eq!(load_settings(dir.path()), Settings::default());
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
}

#[test]
fn settings_round_trip() {
    let dir = TempDir::new().unwrap();
    let mut s = Settings::default();
    s.general.max_downloads = 9;
    s.general.speed_limit_bps = Some(123_456);
    s.connection.user_agent = "Custom/1".into();
    save_settings(dir.path(), &s).unwrap();
    assert_eq!(load_settings(dir.path()), s);
    let text = fs::read_to_string(dir.path().join("settings.json")).unwrap();
    assert!(text.contains('\n'), "pretty-printed");
}

#[test]
fn broken_settings_fall_back_to_defaults() {
    let dir = TempDir::new().unwrap();
    let file = dir.path().join("settings.json");
    fs::write(&file, "{ this is not json").unwrap();
    assert_eq!(load_settings(dir.path()), Settings::default());
    assert!(!file.exists());
    assert_eq!(fs::read_to_string(dir.path().join("settings.json.bad")).unwrap(), "{ this is not json");

    // A second broken file replaces the older .bad.
    fs::write(&file, "second").unwrap();
    assert_eq!(load_settings(dir.path()), Settings::default());
    assert_eq!(fs::read_to_string(dir.path().join("settings.json.bad")).unwrap(), "second");
}

fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

#[test]
fn settings_write_is_atomic() {
    let dir = TempDir::new().unwrap();
    let mut s = Settings::default();
    save_settings(dir.path(), &s).unwrap();
    s.general.max_chunks = 8;
    save_settings(dir.path(), &s).unwrap();
    assert_eq!(names(dir.path()), vec!["settings.json".to_string()], "no temp file left");
    assert_eq!(load_settings(dir.path()).general.max_chunks, 8);
}

#[test]
fn saving_into_a_missing_folder_fails_cleanly() {
    let dir = TempDir::new().unwrap();
    let missing = dir.path().join("nope");
    let err = save_settings(&missing, &Settings::default()).unwrap_err();
    assert!(matches!(err, StorageError::Io(_)));
    assert!(err.to_string().contains("nope"), "message names the path: {err}");
    assert!(names(dir.path()).is_empty());
}

#[test]
fn leftover_temp_file_from_a_crash_does_not_block_saving() {
    let dir = TempDir::new().unwrap();
    fs::write(dir.path().join("settings.json.tmp"), "half writ").unwrap();
    let mut s = Settings::default();
    s.general.max_chunks = 7;
    save_settings(dir.path(), &s).unwrap();
    assert_eq!(names(dir.path()), vec!["settings.json".to_string()]);
    assert_eq!(load_settings(dir.path()).general.max_chunks, 7);
}

#[test]
fn passwords_never_in_settings_json() {
    let dir = TempDir::new().unwrap();
    let secrets = MemorySecrets::default();
    let mut s = Settings::default();
    set_login(&mut s, &secrets, "Files.Example.COM", "alice", "hunter2-secret").unwrap();
    save_settings(dir.path(), &s).unwrap();

    let text = fs::read_to_string(dir.path().join("settings.json")).unwrap();
    assert!(text.contains("files.example.com"));
    assert!(text.contains("alice"));
    assert!(!text.contains("hunter2-secret"));
    assert_eq!(secrets.get("login:files.example.com").as_deref(), Some("hunter2-secret"));

    let reloaded = load_settings(dir.path());
    assert_eq!(
        lookup_login(&reloaded, &secrets, "FILES.example.com"),
        Some(("alice".to_string(), "hunter2-secret".to_string()))
    );
}

#[test]
fn login_helpers_update_remove_and_match_exactly() {
    let secrets = MemorySecrets::default();
    let mut s = Settings::default();
    set_login(&mut s, &secrets, "a.com", "u1", "p1").unwrap();
    set_login(&mut s, &secrets, "A.com", "u2", "p2").unwrap();
    assert_eq!(s.login_hosts.len(), 1, "one entry per host");
    assert_eq!(lookup_login(&s, &secrets, "a.com"), Some(("u2".into(), "p2".into())));
    assert_eq!(lookup_login(&s, &secrets, "sub.a.com"), None, "exact host only");

    // A host entry whose password is gone is not a usable login.
    secrets.delete("login:a.com").unwrap();
    assert_eq!(lookup_login(&s, &secrets, "a.com"), None);

    set_login(&mut s, &secrets, "a.com", "u3", "p3").unwrap();
    remove_login(&mut s, &secrets, "A.COM").unwrap();
    assert!(s.login_hosts.is_empty());
    assert_eq!(secrets.get("login:a.com"), None);
    // Removing an unknown host is fine.
    remove_login(&mut s, &secrets, "zzz").unwrap();
}

#[test]
fn proxy_key_format_and_memory_store() {
    assert_eq!(proxy_key("proxy.local", 8080), "proxy:proxy.local:8080");
    let m = MemorySecrets::default();
    assert_eq!(m.get("k"), None);
    m.set("k", "v").unwrap();
    assert_eq!(m.get("k").as_deref(), Some("v"));
    m.set("k", "w").unwrap();
    assert_eq!(m.get("k").as_deref(), Some("w"));
    m.delete("k").unwrap();
    assert_eq!(m.get("k"), None);
    m.delete("k").unwrap();
}
