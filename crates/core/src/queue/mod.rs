//! The download list and everything that runs it: the in-memory model, the scheduler,
//! list actions and the one task (the actor) that owns them. `Engine` talks to the actor
//! only through the messages defined here, so every change happens in one place, in order.

mod actions;
mod actor;
mod checks;
mod checksums;
mod client;
mod config;
mod confirm;
mod control;
mod deep_scan;
mod deep_walk;
mod dirty;
mod extraction;
mod grabber;
mod grouper;
mod holds;
mod model;
mod persist;
mod progress;
mod prompts;
mod relocate;
mod scan;
mod scheduler;
mod secrets_watch;
mod sort;
mod transfer;

use ferrofetch_shared::{
    AddLinksRequest, LinkId, LinkPatch, ListKind, MoveTarget, PackagePatch, Priority,
    PromptAnswer, RemoveMode, ScanProgress, Selection, Settings, Snapshot,
};
use tokio::sync::oneshot;

pub(crate) use actor::{Actor, ActorParts};
pub(crate) use client::Clients;
pub(crate) use model::Model;
pub(crate) use persist::Persist;
pub(crate) use secrets_watch::WatchedSecrets;
pub(crate) use transfer::Outcome;

use crate::error::EngineError;

/// Answers the caller once its request is done.
pub(crate) type Reply<T = ()> = oneshot::Sender<T>;

/// Requests from the `Engine` handle; each carries the reply its method awaits.
pub(crate) enum Command {
    Snapshot(Reply<Snapshot>),
    AddLinks(AddLinksRequest, Reply<Result<(), EngineError>>),
    Confirm(Selection, Reply),
    Start(Reply),
    Stop(Reply),
    SetPaused(bool, Reply),
    StopAfterCurrent(bool, Reply),
    ForceStart(Selection, Reply),
    StopItems(Selection, Reply),
    Reset(Selection, Reply),
    Retry(Selection, Reply),
    Remove(Selection, RemoveMode, Reply),
    SetEnabled(Selection, bool, Reply),
    SetPriority(Selection, Priority, Reply),
    Move(Selection, MoveTarget, Reply),
    Sort(ListKind, String, bool, Reply),
    UpdatePackage(PackagePatch, Reply),
    UpdateLink(LinkPatch, Reply),
    Merge(Selection, String, Reply),
    Split(Vec<LinkId>, String, Reply),
    // Boxed: the settings are by far the largest payload, and every message is as big
    // as its largest kind.
    UpdateSettings(Box<Settings>, Reply<Result<(), EngineError>>),
    SetLogin { host: String, user: String, password: String, reply: Reply<Result<(), EngineError>> },
    RemoveLogin(String, Reply<Result<(), EngineError>>),
    SetProxyPassword { host: String, port: u16, password: Option<String>, reply: Reply<Result<(), EngineError>> },
    AnswerPrompt(u64, PromptAnswer, Reply),
    ScanPage(LinkId, Reply),
    /// The link, the depth, and whether pages on other sites are read too.
    ScanDeeper(LinkId, u8, bool, Reply),
    CancelScan(LinkId, Reply),
    DownloadAnyway(LinkId, Reply),
    Recheck(Selection, Reply),
    ExtractNow(Selection, Reply),
    Shutdown(Reply),
}

/// Reports from tasks the actor started. `run` names the transfer a report belongs to,
/// so a late report from a cancelled run never touches the link's next run.
pub(crate) enum Internal {
    /// The target existed and "rename" picked a free name.
    Renamed { link: LinkId, run: u64, name: String },
    Ended { link: LinkId, run: u64, outcome: Outcome },
    /// A retry wait is over; the link may be scheduled again.
    WaitOver { link: LinkId, run: u64 },
    /// Transfers that had to end first have ended and their files are deleted.
    Cleaned { release: Vec<LinkId>, failed: Vec<(LinkId, String)>, reply: Option<Reply> },
    /// The transfers of a location change have ended; its files can move.
    ReadyToMove { job: u64 },
    /// The files of a location change were moved (or could not be).
    Relocated { job: u64, result: relocate::MoveResult },
    /// Link checks that have ended since the last report, gathered so a paste of
    /// thousands of links is not one message (and one save, one event) per link.
    Checked(Vec<checks::CheckReport>),
    /// The password store stopped answering (`problem` says how) or answers again.
    SecretStore { problem: Option<String> },
    /// A background task has something to tell the user that belongs to no single link.
    Warned(String),
    /// A page was read for file links (or could not be).
    Scanned { link: LinkId, gen: u64, found: Result<Vec<url::Url>, String> },
    /// A page of a deep scan was read: the new file links found on it, and how far the
    /// scan is.
    DeepPage { link: LinkId, gen: u64, page: url::Url, files: Vec<url::Url>, progress: ScanProgress },
    /// A deep scan has ended (or its given page could not be read).
    DeepScanned { link: LinkId, gen: u64, result: Result<deep_walk::WalkSummary, String> },
    /// A page added to the Grabber was crawled for the links that replace it (or could
    /// not be).
    Expanded { link: LinkId, gen: u64, found: Result<crate::plugins::Crawled, String> },
    /// A finished checksum file was read from disk.
    ChecksumFile { link: LinkId, token: u64, text: Result<String, String> },
    /// A finished file was hashed against the checksum it is expected to have.
    Verified { link: LinkId, token: u64, outcome: checksums::VerifyOutcome },
    /// The archive being unpacked by extraction run `run` is `percent` done.
    ExtractProgress { run: u64, percent: u8 },
    /// Extraction run `run` has ended (unpacked, failed, or stopped).
    Extracted { run: u64, report: extraction::ExtractReport },
}

pub(crate) enum Msg {
    Command(Command),
    Internal(Internal),
}
