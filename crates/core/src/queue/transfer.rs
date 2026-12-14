//! One run of one link: settle what to do about an existing file, ask the link's host
//! plugin what to download, download, and report how it ended. A retryable failure, a
//! host's "wait" and a host's question end the run with that instead of waiting here, so
//! a waiting or asking link holds no download slot.

use std::panic::AssertUnwindSafe;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use ferrofetch_shared::{Checksum, FileExistsPolicy, LinkId, PromptAnswer, Settings};
use futures::FutureExt;
use tokio::sync::mpsc::WeakUnboundedSender;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use url::Url;

use super::progress::LinkProgress;
use super::{Clients, Internal, Msg};
use crate::constants::{MAX_HOST_WAIT_SECS, MIN_HOST_WAIT_SECS, SKIPPED_EXISTS_REASON};
use crate::error::TransferError;
use crate::plugins::{DownloadTarget, PluginContext, PluginError, Registry, Resolved};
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
    /// Failed for a reason that may pass, or the host asked to wait: run again as
    /// `attempt` after `wait`.
    RetryAfter { wait: Duration, attempt: u32 },
    /// The host plugin needs an answer from the user before it can go on.
    AskHost(String),
}

pub(crate) struct Job {
    pub link: LinkId,
    pub run: u64,
    pub url: String,
    pub target: PathBuf,
    /// The link's checksum when the run started; the finished file must match it.
    pub expected: Option<Checksum>,
    pub exists: ExistsChoice,
    /// 0 for a first try; retries count up so the policy's waits keep growing.
    pub attempt: u32,
    pub policy: RetryPolicy,
    pub settings: Arc<Settings>,
    pub secrets: Arc<dyn SecretStore>,
    pub clients: Arc<Clients>,
    pub registry: Arc<Registry>,
    /// The user's answer to this link's last host question, for the plugin.
    pub answer: Option<String>,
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
    // Probing a proxy can take up to the connect timeout; a stop must not wait for it.
    let client = tokio::select! {
        client = job.clients.pick() => client,
        _ = job.cancel.cancelled() => return Outcome::Cancelled,
    };
    // A proxy is switched on and none can be used: the download fails, it does not go
    // out without one.
    let client = match client {
        Ok(client) => client,
        Err(reason) => return Outcome::Failed(TransferError::Proxy(reason.to_string())),
    };
    let request = match build_request(job, target, &client).await {
        Ok(r) => r,
        Err(outcome) => return outcome,
    };
    job.progress.new_attempt();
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
        Err(e) => failure(job, e),
    }
}

/// How a failed run ends: retried after a wait while the error may pass and retries are
/// left, failed otherwise.
fn failure(job: &Job, e: TransferError) -> Outcome {
    match e {
        TransferError::Cancelled => Outcome::Cancelled,
        e if is_retryable(&e) && job.attempt < job.policy.max_retries => {
            Outcome::RetryAfter { wait: job.policy.wait(job.attempt), attempt: job.attempt + 1 }
        }
        e => Outcome::Failed(e),
    }
}

/// A plugin's error as the transfer error of the same kind, so it is retried (or not)
/// and shown like one.
fn from_plugin(e: PluginError) -> TransferError {
    match e {
        PluginError::Network(text) => TransferError::Network(text),
        PluginError::Http(code) => TransferError::Http(code),
        PluginError::Failed(text) => TransferError::Host(text),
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
        // Nothing is deleted here: the old file stays until the new one is complete and
        // verified, and the finishing rename of the `.part` replaces it. A download that
        // fails or is stopped therefore leaves the old file as it was.
        ExistsChoice::Overwrite => Ok(target),
        ExistsChoice::Rename => {
            let free = blocking(move || next_free_name(&target)).await?;
            let name = free.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            job.send(Internal::Renamed { link: job.link, run: job.run, name });
            Ok(free)
        }
    }
}

/// The one place a link becomes a `DownloadRequest`: its host plugin resolves it, which
/// may also answer "wait" or "ask the user" (returned as the run's outcome).
async fn build_request(
    job: &Job,
    target: PathBuf,
    client: &reqwest::Client,
) -> Result<DownloadRequest, Outcome> {
    let url = Url::parse(&job.url)
        .map_err(|e| Outcome::Failed(TransferError::Unsupported(format!("not a valid link ({e})"))))?;
    let Some(plugin) = job.registry.find(&url) else {
        let reason = format!("This type of link is not supported ({}://)", url.scheme());
        return Err(Outcome::Failed(TransferError::Host(reason)));
    };
    let host = url.host_str().unwrap_or_default().to_string();
    let basic_auth = login_for(job, &host).await?;
    let cx = PluginContext { client: client.clone(), basic_auth: basic_auth.clone() };
    let resolved = tokio::select! {
        resolved = plugin.resolve(&cx, &url, job.answer.clone()) => resolved,
        _ = job.cancel.cancelled() => return Err(Outcome::Cancelled),
    };
    let ready = match resolved {
        Ok(Resolved::Ready(ready)) => ready,
        Ok(Resolved::Wait { seconds }) => {
            let seconds = seconds.clamp(MIN_HOST_WAIT_SECS, MAX_HOST_WAIT_SECS);
            // Not a failure: the attempt count stays, so later retry waits do not grow.
            let wait = Duration::from_secs(u64::from(seconds));
            return Err(Outcome::RetryAfter { wait, attempt: job.attempt });
        }
        Ok(Resolved::Ask { text }) => return Err(Outcome::AskHost(text)),
        Err(e) => return Err(failure(job, from_plugin(e))),
    };
    if !matches!(ready.url.scheme(), "http" | "https") {
        let reason = format!("the host gave a {}:// link, which cannot be downloaded", ready.url.scheme());
        return Err(Outcome::Failed(TransferError::Unsupported(reason)));
    }
    let rules = plugin.rules(&host);
    let mut max_chunks = job.settings.general.max_chunks.clamp(1, u32::from(u8::MAX)) as u8;
    if let Some(cap) = rules.max_chunks {
        max_chunks = max_chunks.min(cap.max(1));
    }
    if rules.resumable == Some(false) {
        max_chunks = 1;
    }
    // A login is only ever sent to the host it was saved for.
    let target_host = ready.url.host_str().unwrap_or_default().to_string();
    let basic_auth = if target_host.eq_ignore_ascii_case(&host) {
        basic_auth
    } else {
        login_for(job, &target_host).await?
    };
    let DownloadTarget { url, mut headers, cookies } = ready;
    headers.extend(cookie_header(&cookies));
    Ok(DownloadRequest { url, headers, target, max_chunks, basic_auth, expected: job.expected.clone() })
}

/// The stored login for `host`. The credential store may block, so it is read off the runtime.
async fn login_for(job: &Job, host: &str) -> Result<Option<(String, String)>, Outcome> {
    let (settings, secrets, host) = (job.settings.clone(), job.secrets.clone(), host.to_string());
    blocking(move || lookup_login(&settings, secrets.as_ref(), &host)).await.map_err(|_| {
        Outcome::Failed(TransferError::Internal("the login lookup stopped unexpectedly".into()))
    })
}

/// All cookies as the one `Cookie` header a browser would send; none for no cookies.
fn cookie_header(cookies: &[(String, String)]) -> Option<(String, String)> {
    if cookies.is_empty() {
        return None;
    }
    let value: Vec<String> = cookies.iter().map(|(name, value)| format!("{name}={value}")).collect();
    Some(("Cookie".to_string(), value.join("; ")))
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<T, Outcome> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| Outcome::Failed(TransferError::Disk(e.to_string())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cookies_become_one_header() {
        assert_eq!(cookie_header(&[]), None);
        let cookies = [("a".to_string(), "1".to_string()), ("b".to_string(), "x y".to_string())];
        assert_eq!(cookie_header(&cookies), Some(("Cookie".into(), "a=1; b=x y".into())));
    }

    #[test]
    fn plugin_errors_keep_their_kind() {
        assert_eq!(from_plugin(PluginError::Http(503)), TransferError::Http(503));
        assert!(is_retryable(&from_plugin(PluginError::Network("x".into()))));
        let failed = from_plugin(PluginError::Failed("Gone for good".into()));
        assert!(!is_retryable(&failed));
        assert_eq!(failed.to_string(), "Gone for good");
    }
}
