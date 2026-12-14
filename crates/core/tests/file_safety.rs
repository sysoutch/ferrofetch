//! Files on disk are only ever replaced or deleted when that is safe: "overwrite" keeps
//! the old file until the new one is complete, a partial file is deleted only for the
//! link it belongs to, and a link's own bad file is replaced without a question.

mod common;

use common::*;
use ferrofetch_shared::{
    EngineEvent, FileExistsPolicy, LinkState, RemoveMode, RunState,
};
use ferrofetch_testserver::{pattern_bytes, Behaviour};

const OLD: &[u8] = b"the file that was there before";

async fn overwrite_harness() -> Harness {
    let h = harness().await;
    h.settings(|s| {
        s.general.file_exists = FileExistsPolicy::Overwrite;
        s.general.max_retries = 0;
    })
    .await;
    std::fs::create_dir_all(&h.downloads).unwrap();
    h
}

#[tokio::test]
async fn a_failed_overwrite_download_leaves_the_old_file() {
    let mut h = overwrite_harness().await;
    let url = h.file("/x.bin", 50_000, 1, None);
    let (_, l) = h.add("p", &[url]).await;
    std::fs::write(h.target("x.bin"), OLD).unwrap();
    // Gone from the server by the time the download starts.
    h.server.remove("/x.bin");
    h.engine.start().await;
    h.until("failed", |s| matches!(state_of(s, l[0].id), LinkState::Failed { .. })).await;
    assert_eq!(std::fs::read(h.target("x.bin")).unwrap(), OLD, "the old file is untouched");
    h.engine.shutdown().await;
}

#[tokio::test]
async fn an_overwrite_interrupted_halfway_leaves_the_old_file() {
    let mut h = overwrite_harness().await;
    const LEN: usize = 400_000;
    let url = h.file("/x.bin", LEN, 1, Some(200_000));
    let (_, l) = h.add("p", &[url]).await;
    std::fs::write(h.target("x.bin"), OLD).unwrap();
    h.engine.start().await;
    h.until("under way", |s| link_in(s, l[0].id).bytes_loaded > 0).await;
    assert_eq!(std::fs::read(h.target("x.bin")).unwrap(), OLD, "still the old file while downloading");
    h.engine.stop().await;
    assert_eq!(std::fs::read(h.target("x.bin")).unwrap(), OLD, "and after a stop");
    assert!(part(&h.target("x.bin")).exists());
    h.engine.shutdown().await;
}

#[tokio::test]
async fn a_successful_overwrite_download_replaces_the_old_file() {
    let mut h = overwrite_harness().await;
    let url = h.file("/x.bin", 50_000, 1, None);
    h.add("p", &[url]).await;
    std::fs::write(h.target("x.bin"), OLD).unwrap();
    h.engine.start().await;
    h.until("finished", all_finished).await;
    assert_eq!(std::fs::read(h.target("x.bin")).unwrap(), pattern_bytes(50_000, 1));
    assert!(!part(&h.target("x.bin")).exists());
    h.engine.shutdown().await;
}

#[tokio::test]
async fn an_overwrite_answer_holds_through_a_retry_wait() {
    let mut h = harness().await;
    std::fs::create_dir_all(&h.downloads).unwrap();
    let flaky = Behaviour { fail_first: 0, ..Behaviour::default() };
    let url = h.server.add_file("/x.bin", pattern_bytes(20_000, 4), flaky);
    let (_, l) = h.add("p", &[url]).await;
    std::fs::write(h.target("x.bin"), OLD).unwrap();
    // The first download request after the answer fails once; the retry must not ask again.
    let mut rx = h.engine.subscribe();
    h.engine.start().await;
    let prompt = match wait_for(&mut rx, |e| matches!(e, EngineEvent::Prompt(_))).await {
        EngineEvent::Prompt(p) => p,
        _ => unreachable!(),
    };
    h.server.set_behaviour("/x.bin", Behaviour { fail_first: 1, ..Behaviour::default() });
    h.engine.answer_prompt(prompt.id, ferrofetch_shared::PromptAnswer::Overwrite).await;
    h.until("finished", |s| state_of(s, l[0].id) == LinkState::Finished).await;
    assert_eq!(std::fs::read(h.target("x.bin")).unwrap(), pattern_bytes(20_000, 4));
    let asked_again = std::iter::from_fn(|| rx.try_recv().ok()).filter(|e| matches!(e, EngineEvent::Prompt(_))).count();
    assert_eq!(asked_again, 0, "one question, one answer");
    h.engine.shutdown().await;
}

/// Two links from different packages that write to the same file: the first is partly
/// downloaded and stopped, the second never ran.
async fn partial_and_bystander(h: &mut Harness) -> (ferrofetch_shared::LinkInfo, ferrofetch_shared::LinkInfo) {
    const LEN: usize = 600_000;
    let first = h.file("/one/same.bin", LEN, 1, Some(200_000));
    let second = h.file("/two/same.bin", LEN, 2, Some(200_000));
    let (_, a) = h.add("one", &[first]).await;
    let (_, b) = h.add("two", &[second]).await;
    h.settings(|s| s.general.max_downloads = 1).await;
    h.engine.start().await;
    let id = a[0].id;
    // Past the first state-file flush, so there is real progress on disk.
    h.until("the first link under way", |s| link_in(s, id).bytes_loaded >= LEN as u64 / 3).await;
    h.engine.stop().await;
    let snap = h.engine.snapshot().await;
    assert_eq!(snap.run_state, RunState::Stopped);
    assert_eq!(link_in(&snap, b[0].id).bytes_loaded, 0, "the second link never ran");
    assert!(part(&h.target("same.bin")).exists());
    assert!(part_state(&h.target("same.bin")).exists());
    (a[0].clone(), b[0].clone())
}

#[tokio::test]
async fn removing_a_link_with_files_keeps_another_links_partial_file() {
    let mut h = harness().await;
    let (a, b) = partial_and_bystander(&mut h).await;
    h.engine.remove(links(&[&b]), RemoveMode::WithFiles).await;
    assert!(part(&h.target("same.bin")).exists(), "the partial file belongs to the other link");
    assert!(part_state(&h.target("same.bin")).exists());
    // Its owner still resumes and finishes with its own bytes.
    h.engine.start().await;
    h.until("the owner finished", |s| state_of(s, a.id) == LinkState::Finished).await;
    assert_eq!(std::fs::read(h.target("same.bin")).unwrap(), pattern_bytes(600_000, 1));
    h.engine.shutdown().await;
}

#[tokio::test]
async fn resetting_a_link_keeps_another_links_partial_file() {
    let mut h = harness().await;
    let (_, b) = partial_and_bystander(&mut h).await;
    h.engine.reset(links(&[&b])).await;
    assert!(part(&h.target("same.bin")).exists(), "the partial file belongs to the other link");
    assert!(part_state(&h.target("same.bin")).exists());
    h.engine.shutdown().await;
}

#[tokio::test]
async fn removing_and_resetting_the_owner_deletes_its_partial_file() {
    let mut h = harness().await;
    let (a, _) = partial_and_bystander(&mut h).await;
    h.engine.reset(links(&[&a])).await;
    assert!(!part(&h.target("same.bin")).exists());
    assert!(!part_state(&h.target("same.bin")).exists());
    h.engine.shutdown().await;
}

fn crc_hex(bytes: &[u8]) -> String {
    format!("{:08x}", crc32fast::hash(bytes))
}

#[tokio::test]
async fn retrying_a_link_whose_finished_file_failed_its_checksum_asks_nothing() {
    let mut h = harness().await;
    h.settings(|s| s.general.max_downloads = 1).await;
    assert_eq!(h.engine.snapshot().await.settings.general.file_exists, FileExistsPolicy::Ask);
    let (good, bad) = (pattern_bytes(30_000, 1), pattern_bytes(30_000, 2));
    // The server holds the wrong bytes at first; the checksum file lists the right ones.
    let data = h.server.add_file("/p/data.bin", bad.clone(), Behaviour::default());
    let (_, l) = h.add("p", &[data]).await;
    h.engine.start().await;
    h.until("the data file finished", all_finished).await;
    let sfv = format!("data.bin {}\n", crc_hex(&good));
    let sfv_url = h.server.add_file("/p/sums.sfv", sfv.into_bytes(), Behaviour::default());
    h.add("p", &[sfv_url]).await;
    h.engine.start().await;
    let id = l[0].id;
    h.until("the data file failed its check", |s| matches!(state_of(s, id), LinkState::Failed { .. })).await;
    assert_eq!(std::fs::read(h.target("data.bin")).unwrap(), bad, "the bad file is still under its name");

    h.server.replace_file("/p/data.bin", good.clone());
    let mut rx = h.engine.subscribe();
    h.engine.retry(links(&[&l[0]])).await;
    h.engine.start().await;
    let snap = h.until("retried to an end", |s| {
        matches!(state_of(s, id), LinkState::Finished | LinkState::Failed { .. } | LinkState::NeedsInput { .. })
    })
    .await;
    assert_eq!(state_of(&snap, id), LinkState::Finished);
    let asked = std::iter::from_fn(|| rx.try_recv().ok()).filter(|e| matches!(e, EngineEvent::Prompt(_))).count();
    assert_eq!(asked, 0, "its own file is replaced without a question");
    assert_eq!(std::fs::read(h.target("data.bin")).unwrap(), good);
    h.engine.shutdown().await;
}

#[tokio::test]
async fn resetting_a_link_whose_finished_file_failed_its_checksum_deletes_that_file() {
    let mut h = harness().await;
    let bad = pattern_bytes(30_000, 2);
    let data = h.server.add_file("/p/data.bin", bad, Behaviour::default());
    let (_, l) = h.add("p", &[data]).await;
    h.engine.start().await;
    h.until("the data file finished", all_finished).await;
    let sfv_url = h.server.add_file("/p/sums.sfv", b"data.bin 00000000\n".to_vec(), Behaviour::default());
    h.add("p", &[sfv_url]).await;
    h.engine.start().await;
    let id = l[0].id;
    h.until("the data file failed its check", |s| matches!(state_of(s, id), LinkState::Failed { .. })).await;
    assert!(h.target("data.bin").exists());
    h.engine.reset(links(&[&l[0]])).await;
    assert!(!h.target("data.bin").exists(), "reset starts from scratch: the bad file goes");
    h.engine.shutdown().await;
}
