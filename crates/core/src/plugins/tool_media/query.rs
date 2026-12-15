//! Asking the tool what is behind a page. The tool runs from its own folder (never the
//! engine's current folder), and it and everything it starts are ended when it takes
//! too long or answers more than the engine will read.

use std::path::Path;
use std::time::Duration;

use serde_json::Value;
use tokio::io::{AsyncRead, AsyncReadExt};
use url::Url;

use super::args::query_args;
use crate::constants::{TOOL_JSON_MAX_BYTES, TOOL_STDERR_LINES};
use crate::links::strip_url_credentials;
use crate::plugins::PluginError;
use crate::transfer::tool::{classify_failure, spawn_tree};

/// Bytes of the tool's error output kept while it runs; its last lines say why it
/// failed. Bounded so a tool printing endlessly cannot grow memory.
const STDERR_TAIL_BYTES: usize = 64 * 1024;
/// Bytes read from the tool's output at a time.
const READ_BLOCK: usize = 64 * 1024;

const TIMED_OUT: &str = "yt-dlp did not answer in time";
const NOT_JSON: &str = "yt-dlp answered with something that is not JSON";
const KILLED: &str = "yt-dlp was ended before it answered";

/// Why a question to the tool got no answer. Kept apart so a check can tell "the tool
/// says the video is not there" from "the tool could not be asked".
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum QueryError {
    /// The program could not be started (or waited for).
    NotStarted(String),
    TimedOut,
    TooLarge,
    /// The tool ended with a non-zero exit; its reason, as the link row shows it.
    Refused(String),
    /// The tool was ended from outside (a signal, no exit code) before it answered: it
    /// said nothing about the video, so this is no "not there".
    Killed,
    NotJson,
}

impl From<QueryError> for PluginError {
    fn from(e: QueryError) -> PluginError {
        match e {
            QueryError::NotStarted(reason) => {
                PluginError::Failed(format!("yt-dlp could not be started: {reason}"))
            }
            QueryError::TimedOut => PluginError::Network(TIMED_OUT.into()),
            QueryError::TooLarge => PluginError::Failed(format!(
                "yt-dlp's answer is larger than {} MB",
                TOOL_JSON_MAX_BYTES / (1024 * 1024)
            )),
            QueryError::Refused(reason) => PluginError::Failed(reason),
            // May pass: asked again, the tool may well answer.
            QueryError::Killed => PluginError::Network(KILLED.into()),
            QueryError::NotJson => PluginError::Failed(NOT_JSON.into()),
        }
    }
}

/// The tool's JSON answer about `url` (see `query_args`), through `proxy` when given,
/// within `timeout`.
pub async fn tool_json(
    program: &Path,
    url: &Url,
    proxy: Option<&str>,
    timeout: Duration,
) -> Result<Value, PluginError> {
    ask(program, url, proxy, timeout)
        .await
        .map_err(PluginError::from)
}

/// `tool_json` with the reason it failed kept apart.
pub(super) async fn ask(
    program: &Path,
    url: &Url,
    proxy: Option<&str>,
    timeout: Duration,
) -> Result<Value, QueryError> {
    // A bare name would be looked up on the search path, which could start another program.
    let folder = program
        .parent()
        .filter(|_| program.is_absolute())
        .ok_or_else(|| QueryError::NotStarted("the tool path is not a full path".into()))?;
    let mut child = spawn_tree(program, &query_args(url, proxy), folder)
        .map_err(|e| QueryError::NotStarted(strip_url_credentials(&e.to_string())))?;
    let (stdout, stderr) = child.take_output();
    let answer = async {
        // All three together: a tool that floods one stream must not stall on the
        // other, and the first failure (too much output) ends the wait at once.
        let (out, tail, code) = tokio::try_join!(read_capped(stdout), read_tail(stderr), async {
            // Also ends whatever the tool left running, which would hold the streams open.
            child
                .wait()
                .await
                .map_err(|e| QueryError::NotStarted(format!("waiting for the tool failed: {e}")))
        })?;
        exit_result(code, &tail)?;
        Ok(out)
    };
    let result = tokio::time::timeout(timeout, answer).await;
    // Ends the tree after a timeout or too much output; a no-op once it has exited.
    child.kill_tree().await;
    let out = result.map_err(|_| QueryError::TimedOut)??;
    // Parsing megabytes takes long enough to stall other tasks on this thread.
    tokio::task::spawn_blocking(move || {
        serde_json::from_slice(&out).map_err(|_| QueryError::NotJson)
    })
    .await
    .map_err(|_| QueryError::NotJson)?
}

/// How the tool's exit reads: an exit code of 0 is an answer, another code the tool's
/// refusal, and none at all (ended by a signal) a run that was cut off.
fn exit_result(code: Option<i32>, tail: &[String]) -> Result<(), QueryError> {
    match code {
        Some(0) => Ok(()),
        Some(_) => Err(QueryError::Refused(
            // A question asks for no format, so none can be missing.
            classify_failure(code, tail, None).to_string(),
        )),
        None => Err(QueryError::Killed),
    }
}

/// The whole stream, or `TooLarge` once it passes `TOOL_JSON_MAX_BYTES`.
async fn read_capped(mut stream: impl AsyncRead + Unpin) -> Result<Vec<u8>, QueryError> {
    let mut out = Vec::new();
    let mut block = vec![0; READ_BLOCK];
    loop {
        let n = stream.read(&mut block).await.unwrap_or(0);
        if n == 0 {
            return Ok(out);
        }
        out.extend_from_slice(&block[..n]);
        if out.len() > TOOL_JSON_MAX_BYTES {
            return Err(QueryError::TooLarge);
        }
    }
}

/// The last `TOOL_STDERR_LINES` lines of the stream, decoded leniently (the tool prints
/// in whatever encoding its console uses).
async fn read_tail(mut stream: impl AsyncRead + Unpin) -> Result<Vec<String>, QueryError> {
    let mut kept = Vec::new();
    let mut block = vec![0; READ_BLOCK];
    loop {
        let n = stream.read(&mut block).await.unwrap_or(0);
        if n == 0 {
            break;
        }
        kept.extend_from_slice(&block[..n]);
        if kept.len() > STDERR_TAIL_BYTES {
            kept.drain(..kept.len() - STDERR_TAIL_BYTES);
        }
    }
    let text = String::from_utf8_lossy(&kept);
    let lines: Vec<String> = text
        .lines()
        .map(|l| l.trim_end_matches('\r').to_string())
        .collect();
    Ok(lines[lines.len().saturating_sub(TOOL_STDERR_LINES)..].to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_exit_code_is_a_refusal() {
        let tail = vec!["ERROR: [fake] gone: Video unavailable".to_string()];
        assert_eq!(exit_result(Some(0), &tail), Ok(()));
        assert!(matches!(
            exit_result(Some(1), &tail),
            Err(QueryError::Refused(_))
        ));
        // Killed by a signal: says nothing about the video, and may pass.
        assert_eq!(exit_result(None, &tail), Err(QueryError::Killed));
        assert!(matches!(
            PluginError::from(QueryError::Killed),
            PluginError::Network(_)
        ));
    }
}
