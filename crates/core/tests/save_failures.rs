//! A save of the list database that fails loses nothing: what it held is written by a
//! later save, and the user is told once.

mod common;

use common::*;
use ferrofetch_core::engine::Engine;
use ferrofetch_shared::Snapshot;

/// The lists as a restart must bring them back.
fn stored(snap: &Snapshot) -> (Vec<ferrofetch_shared::PackageInfo>, Vec<impl PartialEq + std::fmt::Debug>) {
    (snap.packages.clone(), snap.links.iter().map(lasting).collect())
}

/// Kills the engine (nothing is flushed) and opens its folder again.
async fn killed_and_reopened(h: &Harness) -> Engine {
    h.engine.abort_for_tests().await;
    h.reopen().await
}

fn save_warning(snap: &Snapshot) -> bool {
    snap.warnings.iter().any(|w| w.contains("injected save failure"))
}

#[tokio::test]
async fn a_save_that_fails_once_is_written_by_the_next_flush() {
    let h = harness().await;
    h.engine.fail_list_saves_for_tests(1);
    let mut rx = h.engine.subscribe();
    let (_, l) = h.add("kept", &[h.file("/a.bin", 1_000, 1, None), h.file("/b.bin", 1_000, 2, None)]).await;
    assert_eq!(l.len(), 2);
    let text = next_warning(&mut rx).await;
    assert!(text.contains("could not be saved"), "{text}");
    // The retry at the next flush works: the stored warning goes away again.
    let before = until_polled(&h.engine, "the save warning cleared", |s| !save_warning(s)).await;
    let engine = killed_and_reopened(&h).await;
    assert_eq!(stored(&engine.snapshot().await), stored(&before));
    engine.shutdown().await;
}

#[tokio::test]
async fn saves_failing_for_a_while_warn_once_and_lose_nothing() {
    let h = harness().await;
    h.engine.fail_list_saves_for_tests(u32::MAX);
    let mut rx = h.engine.subscribe();
    let (first, _) = h.add("first", &[h.file("/a.bin", 1_000, 1, None)]).await;
    next_warning(&mut rx).await;
    // More changes during the failing window: a second package, and a link that joins
    // the first package (its row depends on a package row that was never written).
    h.add("second", &[h.file("/b.bin", 1_000, 2, None)]).await;
    h.add("first", &[h.file("/c.bin", 1_000, 3, None)]).await;
    h.engine.update_package(ferrofetch_shared::PackagePatch {
        id: first.id,
        name: None,
        save_to: None,
        comment: Some("edited while saving failed".into()),
        archive_password: None,
        auto_extract: None,
    })
    .await;
    // Several flush intervals pass: every retry fails, the user is told only once.
    tokio::time::sleep(std::time::Duration::from_millis(4_500)).await;
    assert!(save_warning(&h.engine.snapshot().await), "the snapshot names the problem while it lasts");
    assert_eq!(warnings_so_far(&mut rx), Vec::<String>::new(), "one notice, not one per failed save");

    h.engine.fail_list_saves_for_tests(0);
    let before = until_polled(&h.engine, "the save warning cleared", |s| !save_warning(s)).await;
    assert_eq!(before.packages.len(), 2);
    assert_eq!(before.links.len(), 3);
    let engine = killed_and_reopened(&h).await;
    assert_eq!(stored(&engine.snapshot().await), stored(&before));
    engine.shutdown().await;
}

#[tokio::test]
async fn a_failed_save_is_written_at_shutdown() {
    let h = harness().await;
    h.engine.fail_list_saves_for_tests(1);
    let mut rx = h.engine.subscribe();
    h.add("kept", &[h.file("/a.bin", 1_000, 1, None)]).await;
    next_warning(&mut rx).await;
    let before = h.engine.snapshot().await;
    // Before the next periodic flush: the shutdown itself has to write it.
    h.engine.shutdown().await;
    let engine = h.reopen().await;
    assert_eq!(stored(&engine.snapshot().await), stored(&before));
    engine.shutdown().await;
}

#[tokio::test]
async fn a_failing_save_warns_again_after_it_had_recovered() {
    let h = harness().await;
    h.engine.fail_list_saves_for_tests(1);
    let mut rx = h.engine.subscribe();
    h.add("one", &[h.file("/a.bin", 1_000, 1, None)]).await;
    next_warning(&mut rx).await;
    until_polled(&h.engine, "the save warning cleared", |s| !save_warning(s)).await;
    h.engine.fail_list_saves_for_tests(1);
    h.add("two", &[h.file("/b.bin", 1_000, 2, None)]).await;
    next_warning(&mut rx).await;
    let before = until_polled(&h.engine, "the save warning cleared", |s| !save_warning(s)).await;
    let engine = killed_and_reopened(&h).await;
    assert_eq!(stored(&engine.snapshot().await), stored(&before));
    engine.shutdown().await;
}
