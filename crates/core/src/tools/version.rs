//! Asking the tool for its version, the way the settings show it.

use std::path::Path;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt};

use super::{MAX_VERSION_CHARS, TOOL_VERSION_SECS};
use crate::transfer::tool::spawn_tree;

/// The option the tool answers with its version alone.
const VERSION_ARG: &str = "--version";
/// More output than any version answer; the rest is read and dropped, so the program
/// never waits on a full pipe.
const OUTPUT_KEPT_BYTES: usize = 4 * 1024;

/// What `<program> --version` prints first, trimmed and cut to `MAX_VERSION_CHARS`.
/// `program` must be a full path (nothing is searched for); it runs from its own folder,
/// and it and whatever it started are ended after `TOOL_VERSION_SECS`.
pub async fn tool_version(program: &Path) -> Result<String, String> {
    if !program.is_absolute() {
        return Err(format!("The program must be given with its full path: {}", program.display()));
    }
    let folder = program
        .parent()
        .ok_or_else(|| format!("The program has no folder: {}", program.display()))?;
    let failed = |reason: String| format!("{} could not be asked for its version: {reason}", program.display());
    let mut child = spawn_tree(program, &[VERSION_ARG.to_string()], folder).map_err(|e| failed(e.to_string()))?;
    let (stdout, stderr) = child.take_output();
    let run = async {
        let (out, _) = tokio::join!(read_kept(stdout), read_kept(stderr));
        let code = child.wait().await;
        (out, code)
    };
    let answer = tokio::time::timeout(Duration::from_secs(TOOL_VERSION_SECS), run).await;
    // Whatever happened, nothing it started keeps running.
    child.kill_tree().await;
    let (out, code) = answer.map_err(|_| failed(format!("it did not answer within {TOOL_VERSION_SECS} seconds")))?;
    match code {
        Ok(Some(0)) => {}
        Ok(Some(code)) => return Err(failed(format!("it ended with exit code {code}"))),
        Ok(None) => return Err(failed("it was ended".into())),
        Err(e) => return Err(failed(e.to_string())),
    }
    first_line(&out).ok_or_else(|| failed("it printed nothing".into()))
}

/// The first `OUTPUT_KEPT_BYTES` of `stream`; the rest is read to its end and dropped.
async fn read_kept(stream: impl AsyncRead + Unpin) -> Vec<u8> {
    let mut stream = stream;
    let mut kept = Vec::new();
    let mut buffer = [0u8; 1024];
    loop {
        match stream.read(&mut buffer).await {
            Ok(0) | Err(_) => return kept,
            Ok(n) => {
                let room = OUTPUT_KEPT_BYTES.saturating_sub(kept.len());
                kept.extend_from_slice(&buffer[..n.min(room)]);
            }
        }
    }
}

fn first_line(output: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(output);
    let line = text.lines().next()?.trim();
    (!line.is_empty()).then(|| line.chars().take(MAX_VERSION_CHARS).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_line_is_trimmed_and_cut() {
        assert_eq!(first_line(b"  2026.01.01 \r\nmore\n").as_deref(), Some("2026.01.01"));
        assert_eq!(first_line(b"\n").as_deref(), None);
        let long = "9".repeat(MAX_VERSION_CHARS + 10);
        assert_eq!(first_line(long.as_bytes()).unwrap().chars().count(), MAX_VERSION_CHARS);
    }
}
