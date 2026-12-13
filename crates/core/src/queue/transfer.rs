//! One run of one link: settle what to do about an existing file, turn the link into a
//! `DownloadRequest`, download, and report how it ended. A retryable failure ends the run
//! with the wait instead of waiting here, so a waiting link holds no download slot.

use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use ferrofetch_shared::{FileExistsPolicy, LinkId, PromptAnswer, Settings};
use futures::FutureExt;
use tokio::sync::mpsc::WeakUnboundedSender;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use url::Url;

use super::progress::LinkProgress;
use super::{Clients, Internal, Msg};
use crate::constants::SKIPPED_EXISTS_REASON;
use crate::error::TransferError;
use crate::storage::{lookup_login, SecretStore};
use crate::throttle::Limiter;
use crate::transfer::{is_retryable, next_free_name, run_download, DownloadRequest, RetryPolicy};

/// Reason shown when a transfer stopped on an internal error instead of an outcome.
const PANIC_REASON: &str = "the download stopped unexpectedly";

/// What to do when the finished file is already there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ExistsChoice {
    Ask,
    Overwrite,
    Skip,
    Rename,
}

impl ExistsChoice {
    pub fn from_policy(policy: FileExistsPolicy) -> ExistsChoice {
        match policy {
            FileExistsPolicy::Ask => ExistsChoice::Ask,
            FileExistsPolicy::Overwrite => ExistsChoice::Overwrite,
            FileExistsPolicy::Skip => ExistsChoice::Skip,
            FileExistsPolicy::Rename => ExistsChoice::Rename,
        }
    }

    /// The user's answer to a "file exists" prompt; `None` for answers that mean "leave it".
    pub fn from_answer(answer: &PromptAnswer) -> Option<ExistsChoice> {
        match answer {
            PromptAnswer::Overwrite => Some(ExistsChoice::Overwrite),
            PromptAnswer::Skip => Some(ExistsChoice::Skip),
            PromptAnswer::Rename => Some(ExistsChoice::Rename),
            _ => None,
        }
    }
}

/// How a run ended.
#[derive(Debug)]
pub(crate) enum Outcome {
    Finished,
    Failed(TransferError),
    Cancelled,
    Skipped(String),
    /// The file exists and the policy is to ask.
    AskExists(PathBuf),
    /// Failed for a reason that may pass: run again as `attempt` after `wait`.
    RetryAfter { wait: Duration, attempt: u32 },
}

pub(crate) struct Job {
    pub link: LinkId,
    pub run: u64,
    pub url: String,
    pub target: PathBuf,
    pub exists: ExistsChoice,
    /// 0 for a first try; retries count up so the policy's waits keep growing.
    pub attempt: u32,
    pub policy: RetryPolicy,
    pub settings: Arc<Settings>,
    pub secrets: Arc<dyn SecretStore>,
    pub clients: Arc<Clients>,
    pub limiter: Arc<Limiter>,
    pub cancel: CancellationToken,
    pub progress: Arc<LinkProgress>,
    pub report: WeakUnboundedSender<Msg>,
}

impl Job {
    fn send(&self, msg: Internal) {
        if let Some(tx) = self.report.upgrade() {
            let _ = tx.send(Msg::Internal(msg));
        }
    }
}

/// Runs the job and reports the outcome. `ended` is dropped only after the report is
/// sent, so whoever waits on it sees the outcome already queued for the engine.
pub(crate) async fn run(job: Job, ended: watch::Sender<()>) {
    // A panic must still end the run with a report, or the link would stay
    // "downloading" and keep its slot for good.
    let outcome = match AssertUnwindSafe(attempt(&job)).catch_unwind().await {
        Ok(outcome) => outcome,
        Err(_) => Outcome::Failed(TransferError::Internal(PANIC_REASON.into())),
    };
    job.send(Internal::Ended { link: job.link, run: job.run, outcome });
    drop(ended);
}

async fn attempt(job: &Job) -> Outcome {
    let target = match settle_existing(job).await {
        Ok(target) => target,
        Err(outcome) => return outcome,
    };
    if job.cancel.is_cancelled() {
        return Outcome::Cancelled;
    }
    let request = match build_request(job, target).await {
        Ok(r) => r,
        Err(e) => return Outcome::Failed(e),
    };
    job.progress.new_attempt();
    // Probing a proxy can take up to the connect timeout; a stop must not wait for it.
    let client = tokio::select! {
        client = job.clients.pick() => client,
        _ = job.cancel.cancelled() => return Outcome::Cancelled,
    };
    let result = run_download(
        &client,
        request,
        job.progress.clone(),
        job.limiter.clone(),
        job.cancel.clone(),
    )
    .await;
    match result {
        Ok(_) => Outcome::Finished,
        Err(TransferError::Cancelled) => Outcome::Cancelled,
        Err(e) if is_retryable(&e) && job.attempt < job.policy.max_retries => {
            Outcome::RetryAfter { wait: job.policy.wait(job.attempt), attempt: job.attempt + 1 }
        }
        Err(e) => Outcome::Failed(e),
    }
}

/// Checked right before the transfer: the finished file (not the `.part`) being there
/// already is decided by `job.exists`. Returns the target to download to.
async fn settle_existing(job: &Job) -> Result<PathBuf, Outcome> {
    let target = job.target.clone();
    let check = target.clone();
    let exists = blocking(move || check.exists()).await?;
    if !exists {
        return Ok(target);
    }
    match job.exists {
        ExistsChoice::Ask => Err(Outcome::AskExists(target)),
        ExistsChoice::Skip => Err(Outcome::Skipped(SKIPPED_EXISTS_REASON.to_string())),
        ExistsChoice::Overwrite => {
            let doomed = target.clone();
            blocking(move || std::fs::remove_file(&doomed))
                .await?
                .map_err(|e| Outcome::Failed(TransferError::Disk(describe(&target, e))))?;
            Ok(target)
        }
        ExistsChoice::Rename => {
            let free = blocking(move || next_free_name(&target)).await?;
            let name = free.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            job.send(Internal::Renamed { link: job.link, run: job.run, name });
            Ok(free)
        }
    }
}

/// The one place a link becomes a `DownloadRequest`. Task 8 resolves the link through
/// its host plugin here (which may also answer "wait" or "ask the user").
async fn build_request(job: &Job, target: PathBuf) -> Result<DownloadRequest, TransferError> {
    let url = Url::parse(&job.url)
        .map_err(|e| TransferError::Unsupported(format!("not a valid link ({e})")))?;
    let host = url.host_str().unwrap_or_default().to_string();
    let (settings, secrets) = (job.settings.clone(), job.secrets.clone());
    // The credential store may block.
    let basic_auth = blocking(move || lookup_login(&settings, secrets.as_ref(), &host))
        .await
        .map_err(|_| TransferError::Internal("the login lookup stopped unexpectedly".into()))?;
    let max_chunks = job.settings.general.max_chunks.clamp(1, u32::from(u8::MAX)) as u8;
    Ok(DownloadRequest { url, headers: Vec::new(), target, max_chunks, basic_auth, expected: None })
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<T, Outcome> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| Outcome::Failed(TransferError::Disk(e.to_string())))
}

fn describe(path: &Path, e: std::io::Error) -> String {
    format!("cannot replace {}: {e}", path.display())
}
