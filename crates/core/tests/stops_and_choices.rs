//! A hand stop holds until the user starts the link again, whatever else happens to it
//! (an auto start of other links, a move of its files); and what the user chose for a
//! paste is not lost when its links join a package that is already there.

mod common;

use common::*;
use ferrofetch_shared::{
    AddLinksRequest, EngineEvent, LinkState, ListKind, Notice, PackagePatch, Priority, RunState,
};

/// The Grabber package of that name.
fn grabber_package<'a>(snap: &'a ferrofetch_shared::Snapshot, name: &str) -> &'a ferrofetch_shared::PackageInfo {
    snap.packages.iter().find(|p| p.list == ListKind::Grabber && p.name == name).expect("the Grabber package")
}

#[tokio::test]
async fn auto_start_leaves_links_stopped_by_hand_stopped() {
    let mut h = harness().await;
    let (_, old) = h.add("old", &[h.file("/old.bin", 400_000, 1, Some(200_000))]).await;
    h.engine.start().await;
    let id = old[0].id;
    h.until("the old link under way", |s| link_in(s, id).bytes_loaded > 0).await;
    h.engine.stop_items(links(&[&old[0]])).await;
    h.engine.stop().await;
    let snap = h.engine.snapshot().await;
    assert_eq!(state_of(&snap, id), LinkState::Stopped);
    assert_eq!(snap.run_state, RunState::Stopped);

    // New links pasted with "start at once": they run, and only they.
    h.settings(|s| s.grabber.auto_add = false).await;
    let req = AddLinksRequest { auto_start: true, ..request("new", &[h.file("/new.bin", 20_000, 2, None)]) };
    let (_, new) = h.add_request(req).await;
    let new_id = new[0].id;
    let snap = h.until("the new link finished", |s| state_of(s, new_id) == LinkState::Finished).await;
    assert_eq!(state_of(&snap, id), LinkState::Stopped, "the link stopped by hand was not started");
    h.until("the run ended", |s| s.run_state == RunState::Stopped).await;
    assert_eq!(state_of(&h.engine.snapshot().await, id), LinkState::Stopped);
    h.engine.shutdown().await;
}

#[tokio::test]
async fn moving_files_keeps_a_link_whose_stop_is_still_under_way_stopped() {
    let mut h = harness().await;
    let (p, l) = h.add("moved", &[h.file("/slow.bin", 800_000, 1, Some(200_000))]).await;
    h.engine.start().await;
    let id = l[0].id;
    h.until("under way", |s| link_in(s, id).bytes_loaded > 0).await;
    // Both commands reach the engine before the stopped transfer has ended.
    let folder = h.downloads.join("elsewhere");
    let patch = PackagePatch {
        id: p.id,
        name: None,
        save_to: Some(folder.display().to_string()),
        comment: None,
        archive_password: None,
        auto_extract: None,
    };
    tokio::join!(h.engine.stop_items(links(&[&l[0]])), h.engine.update_package(patch));
    let snap = h.engine.snapshot().await;
    assert_eq!(snap.packages.iter().find(|x| x.id == p.id).unwrap().save_to, folder.display().to_string());
    assert_eq!(state_of(&snap, id), LinkState::Stopped, "moving its files did not queue it again");
    assert!(part(&folder.join("slow.bin")).exists(), "the partial file moved along");
    h.engine.shutdown().await;
}

#[tokio::test]
async fn a_global_stop_keeps_a_link_whose_hand_stop_is_still_under_way_stopped() {
    let mut h = harness().await;
    let (_, l) = h.add("p", &[h.file("/slow.bin", 800_000, 1, Some(200_000))]).await;
    h.engine.start().await;
    let id = l[0].id;
    h.until("under way", |s| link_in(s, id).bytes_loaded > 0).await;
    tokio::join!(h.engine.stop_items(links(&[&l[0]])), h.engine.stop());
    assert_eq!(state_of(&h.engine.snapshot().await, id), LinkState::Stopped);
    h.engine.shutdown().await;
}

#[tokio::test]
async fn auto_add_and_start_at_once_together_move_the_links_and_start_them() {
    let mut h = harness().await;
    assert!(h.engine.snapshot().await.settings.grabber.auto_add);
    let (_, old) = h.add("old", &[h.file("/old.bin", 400_000, 1, Some(200_000))]).await;
    h.engine.start().await;
    let id = old[0].id;
    h.until("the old link under way", |s| link_in(s, id).bytes_loaded > 0).await;
    h.engine.stop_items(links(&[&old[0]])).await;
    h.engine.stop().await;

    // Without "start at once", auto add only moves: the run stays stopped.
    let (_, quiet) = h.add("quiet", &[h.file("/quiet.bin", 20_000, 3, None)]).await;
    let snap = h.engine.snapshot().await;
    assert_eq!(snap.run_state, RunState::Stopped);
    assert_eq!(state_of(&snap, quiet[0].id), LinkState::Queued);

    // With it, the links auto add moved are started; the hand stop holds.
    let req = AddLinksRequest { auto_start: true, ..request("new", &[h.file("/new.bin", 20_000, 2, None)]) };
    let (_, new) = h.add_request(req).await;
    let new_id = new[0].id;
    let snap = h.until("the new link finished", |s| state_of(s, new_id) == LinkState::Finished).await;
    assert_eq!(state_of(&snap, id), LinkState::Stopped, "the link stopped by hand was not started");
    h.engine.shutdown().await;
}

/// A request for the Grabber (no auto add) with the paste's own choices.
fn chosen(package: &str, urls: &[String], password: Option<&str>, priority: Priority) -> AddLinksRequest {
    AddLinksRequest { archive_password: password.map(str::to_string), priority, ..request(package, urls) }
}

async fn checked(h: &mut Harness, count: usize) -> ferrofetch_shared::Snapshot {
    h.until("the links checked", |s| s.links.len() == count && s.links.iter().all(|l| l.state != LinkState::Checking)).await
}

#[tokio::test]
async fn a_paste_fills_the_empty_archive_password_of_the_package_it_joins() {
    let mut h = harness().await;
    h.settings(|s| s.grabber.auto_add = false).await;
    h.engine.add_links(chosen("set", &[h.file("/a.part1.rar", 1_000, 1, None)], None, Priority::Default)).await.unwrap();
    let snap = checked(&mut h, 1).await;
    assert_eq!(grabber_package(&snap, "set").archive_password, None);

    let second = chosen("set", &[h.file("/a.part2.rar", 1_000, 2, None)], Some("opens-it"), Priority::Highest);
    h.engine.add_links(second).await.unwrap();
    let snap = checked(&mut h, 2).await;
    let package = grabber_package(&snap, "set");
    assert_eq!(package.links.len(), 2, "the new link joined the package");
    assert_eq!(package.archive_password.as_deref(), Some("opens-it"));
    // The per-link choice goes to the link that came with the paste, and only to it.
    let priority = |name: &str| snap.links.iter().find(|l| l.name == name).unwrap().priority;
    assert_eq!(priority("a.part2.rar"), Priority::Highest);
    assert_eq!(priority("a.part1.rar"), Priority::Default);
    h.engine.shutdown().await;
}

#[tokio::test]
async fn a_package_keeps_its_own_archive_password_and_the_user_is_told() {
    let mut h = harness().await;
    h.settings(|s| s.grabber.auto_add = false).await;
    h.engine.add_links(chosen("set", &[h.file("/a.part1.rar", 1_000, 1, None)], Some("first"), Priority::Default)).await.unwrap();
    checked(&mut h, 1).await;

    let mut rx = h.engine.subscribe();
    let urls = [h.file("/a.part2.rar", 1_000, 2, None), h.file("/a.part3.rar", 1_000, 3, None)];
    h.engine.add_links(chosen("set", &urls, Some("second"), Priority::Default)).await.unwrap();
    let snap = checked(&mut h, 3).await;
    let package = grabber_package(&snap, "set");
    assert_eq!(package.links.len(), 3);
    assert_eq!(package.archive_password.as_deref(), Some("first"), "the package's own password is kept");
    let warnings: Vec<String> = std::iter::from_fn(|| rx.try_recv().ok())
        .filter_map(|e| match e {
            EngineEvent::Notice(Notice::Warning { text }) => Some(text),
            _ => None,
        })
        .collect();
    assert_eq!(warnings.len(), 1, "told once for the paste, not once per link: {warnings:?}");
    assert!(warnings[0].contains("set") && warnings[0].contains("password"), "{warnings:?}");
    assert!(!warnings[0].contains("first") && !warnings[0].contains("second"), "no password in the text");

    // The same password again is no conflict and no news.
    let mut rx = h.engine.subscribe();
    h.engine.add_links(chosen("set", &[h.file("/a.part4.rar", 1_000, 4, None)], Some("first"), Priority::Default)).await.unwrap();
    checked(&mut h, 4).await;
    assert_eq!(warnings_so_far(&mut rx), Vec::<String>::new());
    h.engine.shutdown().await;
}
