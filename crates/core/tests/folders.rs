//! A package's folder is always a full path: one that is not is a folder inside the
//! download folder, wherever it comes from. And the settings revision counts from zero
//! every run, whatever the settings file says.

mod common;

use std::path::Path;
use std::sync::Arc;

use common::*;
use ferrofetch_core::engine::Engine;
use ferrofetch_core::storage::{ChangeSet, MemorySecrets, Store};
use ferrofetch_shared::{
    AddLinksRequest, Availability, ExtractState, LinkId, LinkInfo, LinkState, ListKind, PackageId,
    PackageInfo, PackagePatch, PackagizerRule, Priority, RuleActions, RuleConditions, TextMatch,
};
use tempfile::TempDir;

fn text(path: &Path) -> String {
    path.display().to_string()
}

fn folder_patch(id: PackageId, folder: &str) -> PackagePatch {
    PackagePatch {
        id,
        name: None,
        save_to: Some(folder.to_string()),
        comment: None,
        archive_password: None,
        auto_extract: None,
    }
}

#[tokio::test]
async fn a_folder_typed_without_a_full_path_is_inside_the_download_folder() {
    let h = harness().await;
    let url = h.file("/a.bin", 1_000, 1, None);
    let req = AddLinksRequest { save_to: Some("movies".into()), ..request("typed", &[url]) };
    let (p, _) = h.add_request(req).await;
    assert_eq!(p.save_to, text(&h.downloads.join("movies")));
    h.engine.shutdown().await;
}

#[tokio::test]
async fn a_blank_folder_is_the_download_folder() {
    let h = harness().await;
    let url = h.file("/a.bin", 1_000, 1, None);
    let req = AddLinksRequest { save_to: Some("   ".into()), ..request("blank", &[url]) };
    let (p, _) = h.add_request(req).await;
    assert_eq!(p.save_to, text(&h.downloads));
    h.engine.shutdown().await;
}

#[tokio::test]
async fn a_rule_folder_without_a_full_path_is_inside_the_download_folder() {
    let h = harness().await;
    h.settings(|s| {
        s.packagizer = vec![PackagizerRule {
            name: "by host".into(),
            enabled: true,
            when: RuleConditions { file_name: Some(TextMatch::Wildcard("*.bin".into())), ..RuleConditions::default() },
            then: RuleActions { save_to: Some("sorted".into()), ..RuleActions::default() },
        }];
    })
    .await;
    let url = h.file("/a.bin", 1_000, 1, None);
    let (p, _) = h.add("ruled", &[url]).await;
    assert_eq!(p.save_to, text(&h.downloads.join("sorted")));
    h.engine.shutdown().await;
}

#[tokio::test]
async fn package_properties_resolve_the_folder_and_the_files_follow() {
    let mut h = harness().await;
    let url = h.file("/a.bin", 2_000, 1, None);
    let (p, _) = h.add("moved", &[url]).await;
    h.engine.start().await;
    h.until("finished", all_finished).await;
    assert!(h.target("a.bin").exists());

    h.engine.update_package(folder_patch(p.id, "kept here")).await;
    let snap = h.engine.snapshot().await;
    let now = snap.packages.iter().find(|x| x.id == p.id).unwrap();
    assert_eq!(now.save_to, text(&h.downloads.join("kept here")));
    assert!(h.downloads.join("kept here").join("a.bin").exists(), "the file moved into the resolved folder");
    assert!(!h.target("a.bin").exists());

    // An emptied folder field is the download folder itself.
    h.engine.update_package(folder_patch(p.id, "")).await;
    let snap = h.engine.snapshot().await;
    assert_eq!(snap.packages.iter().find(|x| x.id == p.id).unwrap().save_to, text(&h.downloads));
    assert!(h.target("a.bin").exists());
    h.engine.shutdown().await;
}

fn stored_link(id: u64, package: u64) -> LinkInfo {
    LinkInfo {
        id: LinkId(id),
        package_id: PackageId(package),
        url: format!("http://127.0.0.1:9/{id}.bin"),
        name: format!("{id}.bin"),
        host: "127.0.0.1".into(),
        size: None,
        state: LinkState::Queued,
        availability: Availability::Online,
        enabled: true,
        priority: Priority::Default,
        resumable: None,
        checksum: None,
        bytes_loaded: 0,
        speed_bps: 0,
        eta_secs: None,
        connections: 0,
        added_at: 0,
        finished_at: None,
        comment: String::new(),
        pending_intake: None,
        scan_progress: None,
    }
}

fn stored_package(id: u64, save_to: &str, links: &[u64]) -> PackageInfo {
    PackageInfo {
        id: PackageId(id),
        list: ListKind::Downloads,
        name: format!("p{id}"),
        save_to: save_to.into(),
        comment: String::new(),
        priority: Priority::Default,
        archive_password: None,
        auto_extract: false,
        extract_state: ExtractState::Idle,
        links: links.iter().map(|l| LinkId(*l)).collect(),
        added_at: 0,
        finish_announced: false,
        extracted: Vec::new(),
    }
}

#[tokio::test]
async fn packages_stored_with_a_relative_or_empty_folder_are_resolved_at_start() {
    let data = TempDir::new().unwrap();
    let dir = data.path().join("engine");
    let downloads = data.path().join("dl");
    {
        let store = Store::open(&dir).unwrap();
        store
            .save_batch(&ChangeSet {
                upsert_packages: vec![(stored_package(1, "old\\relative", &[1]), 0), (stored_package(2, "", &[2]), 1)],
                upsert_links: vec![stored_link(1, 1), stored_link(2, 2)],
                ..ChangeSet::default()
            })
            .unwrap();
    }
    let secrets = Arc::new(MemorySecrets::default());
    let engine = Engine::open(config(&dir, &downloads, secrets.clone())).await.unwrap();
    let snap = engine.snapshot().await;
    let folder = |id: u64| snap.packages.iter().find(|p| p.id == PackageId(id)).unwrap().save_to.clone();
    assert_eq!(folder(1), format!("{}{}old\\relative", text(&downloads), std::path::MAIN_SEPARATOR));
    assert_eq!(folder(2), text(&downloads));
    engine.shutdown().await;
    // Saved, so a later change of the download folder does not move them again.
    let engine = Engine::open(config(&dir, &downloads, secrets)).await.unwrap();
    assert_eq!(engine.snapshot().await.packages, snap.packages);
    engine.shutdown().await;
}

#[tokio::test]
async fn the_revision_starts_at_zero_whatever_the_file_holds() {
    let data = TempDir::new().unwrap();
    let dir = data.path().join("engine");
    std::fs::create_dir_all(&dir).unwrap();
    let downloads = data.path().join("dl");
    // The largest value the file can hold, and a download folder still to fill in (which
    // counts a revision at once).
    std::fs::write(dir.join("settings.json"), format!("{{\"revision\": {}}}", u64::MAX)).unwrap();
    let engine = Engine::open(config(&dir, &downloads, Arc::new(MemorySecrets::default()))).await.unwrap();
    let snap = engine.snapshot().await;
    assert!(snap.warnings.is_empty(), "{:?}", snap.warnings);
    assert_eq!(snap.settings.revision, 1, "zero at load, plus the filled-in download folder");
    // Saving works from there, and counts on.
    let mut next = snap.settings.clone();
    next.general.max_downloads = 7;
    engine.update_settings(next).await.unwrap();
    assert_eq!(engine.snapshot().await.settings.revision, 2);
    engine.shutdown().await;

    // With nothing to fill in, the next run starts at zero again.
    let engine = Engine::open(config(&dir, &downloads, Arc::new(MemorySecrets::default()))).await.unwrap();
    let snap = engine.snapshot().await;
    assert_eq!(snap.settings.revision, 0);
    assert_eq!(snap.settings.general.max_downloads, 7);
    engine.shutdown().await;
}
