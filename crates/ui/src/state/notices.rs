//! Short messages for the toast host, and the warnings found at start.

use std::cell::{Cell, RefCell};
use std::future::Future;

use ferrofetch_shared::view::startup_warnings::StartupWarnings;
use ferrofetch_shared::Notice;
use leptos::prelude::*;
use leptos::task::spawn_local;

use crate::i18n::Key;

use super::stores;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastKind {
    Success,
    Error,
    Warning,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Toast {
    pub id: u64,
    pub kind: ToastKind,
    pub title: Key,
    /// Names and reasons from the engine, shown as they are.
    pub details: Vec<String>,
    /// Stays until dismissed instead of fading after a while.
    pub sticky: bool,
    /// A button the toast offers, besides dismissing it.
    pub action: Option<ToastAction>,
}

/// What a toast's button does. Data, not a closure, so a toast stays comparable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastAction {
    /// File-exists questions are shown again instead of answered for the session.
    AskFileExistsAgain,
}

#[derive(Clone, Copy)]
pub struct NoticeStore {
    /// Every toast not yet dismissed; the host shows the first few and queues the rest.
    pub toasts: RwSignal<Vec<Toast>>,
    /// The lines of `Snapshot.warnings` the banner shows: those not dismissed.
    pub startup_warnings: RwSignal<Vec<String>>,
}

thread_local! {
    static NEXT_TOAST: Cell<u64> = const { Cell::new(0) };
    /// Which startup warnings the user dismissed; every snapshot reports them again.
    static DISMISSED: RefCell<StartupWarnings> = RefCell::new(StartupWarnings::new());
}

impl NoticeStore {
    pub fn new() -> Self {
        Self {
            toasts: RwSignal::new(Vec::new()),
            startup_warnings: RwSignal::new(Vec::new()),
        }
    }

    pub fn push(&self, kind: ToastKind, title: Key, details: Vec<String>, sticky: bool) {
        self.push_with_action(kind, title, details, sticky, None);
    }

    pub fn push_with_action(
        &self,
        kind: ToastKind,
        title: Key,
        details: Vec<String>,
        sticky: bool,
        action: Option<ToastAction>,
    ) {
        let id = NEXT_TOAST.with(|n| {
            n.set(n.get() + 1);
            n.get()
        });
        self.toasts.update(|t| {
            t.push(Toast {
                id,
                kind,
                title,
                details,
                sticky,
                action,
            })
        });
    }

    /// A snapshot's warnings: only lines not dismissed before are shown.
    pub fn startup_warnings_reported(&self, reported: &[String]) {
        let shown = DISMISSED.with(|d| d.borrow().shown(reported));
        if self.startup_warnings.with_untracked(|w| *w != shown) {
            self.startup_warnings.set(shown);
        }
    }

    /// The user closed the banner.
    pub fn dismiss_startup_warnings(&self) {
        let lines = self.startup_warnings.get_untracked();
        DISMISSED.with(|d| d.borrow_mut().dismiss(&lines));
        self.startup_warnings.set(Vec::new());
    }

    pub fn dismiss(&self, id: u64) {
        self.toasts.update(|t| t.retain(|toast| toast.id != id));
    }

    pub fn notice(&self, notice: Notice) {
        match notice {
            Notice::PackageFinished { name } => self.push(
                ToastKind::Success,
                Key::NoticePackageFinished,
                vec![name],
                false,
            ),
            Notice::PackageFailed { name, reason } => self.push(
                ToastKind::Error,
                Key::NoticePackageFailed,
                vec![name, reason],
                false,
            ),
            Notice::AllFinished => self.push(
                ToastKind::Success,
                Key::NoticeAllFinished,
                Vec::new(),
                false,
            ),
            Notice::Warning { text } => {
                self.push(ToastKind::Warning, Key::NoticeWarning, vec![text], true)
            }
            // A scan a limit, a stop or unreadable pages cut short stays until read.
            Notice::ScanFinished { text, complete } => {
                let kind = if complete {
                    ToastKind::Success
                } else {
                    ToastKind::Warning
                };
                self.push(kind, Key::NoticeScanFinished, vec![text], !complete)
            }
        }
    }
}

/// Shows a failed command's error.
pub fn action_failed(error: String) {
    stores()
        .notices
        .push(ToastKind::Error, Key::ActionFailed, vec![error], false);
}

/// Runs a command in the background; a failure becomes a toast.
pub fn perform(command: impl Future<Output = Result<(), String>> + 'static) {
    spawn_local(async move {
        if let Err(error) = command.await {
            action_failed(error);
        }
    });
}
