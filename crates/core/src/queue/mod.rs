//! The download list and everything that runs it: the in-memory model, the scheduler,
//! list actions and the one task (the actor) that owns them. `Engine` talks to the actor
//! only through the messages defined here, so every change happens in one place, in order.

mod actions;
mod actor;
mod client;
mod config;
mod control;
mod dirty;
mod holds;
mod model;
mod persist;
mod progress;
mod prompts;
mod relocate;
mod scheduler;
mod sort;
mod transfer;

use ferrofetch_shared::{
    AddLinksRequest, LinkId, LinkPatch, ListKind, MoveTarget, PackagePatch, Priority,
    PromptAnswer, RemoveMode, Selection, Settings, Snapshot,
};
use tokio::sync::oneshot;

pub(crate) use actor::{Actor, ActorParts};
pub(crate) use client::Clients;
pub(crate) use model::Model;
pub(crate) use persist::Persist;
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
    UpdateSettings(Settings, Reply),
    SetLogin { host: String, user: String, password: String, reply: Reply },
    RemoveLogin(String, Reply),
    AnswerPrompt(u64, PromptAnswer, Reply),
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
}

pub(crate) enum Msg {
    Command(Command),
    Internal(Internal),
}
