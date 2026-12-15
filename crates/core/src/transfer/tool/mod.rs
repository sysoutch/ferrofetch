//! Running an external program (the video tool) as one link's transfer: it writes into a
//! work folder of the link's own, its progress lines feed the link's progress, and its
//! finished file is moved out under the link's name.

mod failure;
mod output;
mod process;
mod progress;

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

pub use failure::classify_failure;
pub use output::{final_name, final_path, pick_output, tool_work_dir};
pub use process::{spawn_tree, TreeChild};
pub use progress::{parse_progress, Tally, ToolProgress, PROGRESS_PREFIX, PROGRESS_TEMPLATE};

use super::ProgressSink;
use crate::constants::TOOL_STDERR_LINES;
use crate::error::TransferError;

/// Output lines waiting to be handled. Lines are small and handled at once; the bound
/// only keeps a tool that floods its output from growing memory.
const LINE_QUEUE: usize = 256;
/// The tool uses one connection as far as the link row is concerned.
const TOOL_CONNECTIONS: u8 = 1;

/// One run of the tool: the program (an absolute path), its arguments exactly as they are
/// passed, the work folder it runs in, and the reason shown when the tool says the format
/// asked for is not offered (`None`: the tool's own words).
pub struct ToolCommand {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub dir: PathBuf,
    pub unavailable_format_reason: Option<String>,
}

/// Runs `cmd` and moves the file it produced next to `target`, named after it; returns
/// the file's final path.
///
/// The work folder survives a cancel, a stall and a failure, so the next run continues
/// the tool's partial file; it is removed once the file is out. A cancel or `stall`
/// without any output line ends the tool and every process it started.
pub async fn run_tool(
    cmd: &ToolCommand,
    target: &Path,
    sink: Arc<dyn ProgressSink>,
    cancel: CancellationToken,
    stall: Duration,
) -> Result<PathBuf, TransferError> {
    let result = run(cmd, target, sink.clone(), cancel, stall).await;
    // Whatever the outcome, nothing runs for the link any more.
    sink.set_connections(0);
    result
}

/// `run_tool` without the final connection reset, so every early return is covered.
async fn run(
    cmd: &ToolCommand,
    target: &Path,
    sink: Arc<dyn ProgressSink>,
    cancel: CancellationToken,
    stall: Duration,
) -> Result<PathBuf, TransferError> {
    // A bare name would be looked up on the search path, which could start another program.
    if !cmd.program.is_absolute() {
        return Err(TransferError::Unsupported(
            "the tool path is not a full path".into(),
        ));
    }
    tokio::fs::create_dir_all(&cmd.dir).await?;
    let mut child = spawn_tree(&cmd.program, &cmd.args, &cmd.dir)
        .map_err(|e| TransferError::Host(format!("the tool could not be started: {e}")))?;
    sink.set_connections(TOOL_CONNECTIONS);
    let (stdout, stderr) = child.take_output();
    let (tx, mut lines) = mpsc::channel(LINE_QUEUE);
    let _readers = Readers([
        read_lines(stdout, Stream::Out, tx.clone()),
        read_lines(stderr, Stream::Err, tx),
    ]);

    let mut tally = Tally::default();
    let mut tail = VecDeque::with_capacity(TOOL_STDERR_LINES);
    let mut deadline = Instant::now() + stall;
    let mut output_open = true;
    // The tool's exit code once it has exited. The rest of its output is still read
    // after that: it may come after the exit, and ending what the tool left behind
    // closes the streams a left-behind process would otherwise hold open.
    let mut exit = None;
    let exit = loop {
        if let (Some(code), false) = (exit, output_open) {
            break code;
        }
        tokio::select! {
            _ = cancel.cancelled() => {
                child.kill_tree().await;
                return Err(TransferError::Cancelled);
            }
            _ = tokio::time::sleep_until(deadline) => {
                child.kill_tree().await;
                return Err(TransferError::Network("the tool stopped responding".into()));
            }
            line = lines.recv(), if output_open => match line {
                Some((Stream::Out, line)) => {
                    deadline = Instant::now() + stall;
                    if let Some(p) = parse_progress(&line) {
                        let (loaded, total) = tally.feed(p);
                        sink.set_loaded(loaded);
                        sink.set_total(total);
                    }
                }
                Some((Stream::Err, line)) => {
                    // Any line is a sign of life, not only progress: a long merge or
                    // conversion prints none, only what the tool or ffmpeg says on the
                    // error output, and must not be cut off as hung. Only true silence
                    // on both streams counts toward the stall.
                    deadline = Instant::now() + stall;
                    if tail.len() == TOOL_STDERR_LINES {
                        tail.pop_front();
                    }
                    tail.push_back(line);
                }
                None => output_open = false,
            },
            // Also ends whatever the tool left running.
            code = child.wait(), if exit.is_none() => {
                exit = Some(code.map_err(|e| TransferError::Internal(format!("waiting for the tool failed: {e}")))?);
            }
        }
    };
    if exit != Some(0) {
        return Err(classify_failure(
            exit,
            &Vec::from(tail),
            cmd.unavailable_format_reason.as_deref(),
        ));
    }
    let (path, len) = finish(cmd.dir.clone(), target.to_path_buf()).await?;
    sink.set_loaded(len);
    sink.set_total(Some(len));
    Ok(path)
}

/// Which of the tool's streams a line came from.
#[derive(Clone, Copy)]
enum Stream {
    Out,
    Err,
}

/// Forwards every line of `stream` until it closes. Lines are decoded leniently: the
/// tool prints titles in whatever encoding its console uses.
fn read_lines(
    stream: impl AsyncRead + Unpin + Send + 'static,
    which: Stream,
    tx: mpsc::Sender<(Stream, String)>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut reader = BufReader::new(stream);
        let mut buf = Vec::new();
        loop {
            buf.clear();
            match reader.read_until(b'\n', &mut buf).await {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    let line = String::from_utf8_lossy(&buf)
                        .trim_end_matches(['\r', '\n'])
                        .to_string();
                    if tx.send((which, line)).await.is_err() {
                        break;
                    }
                }
            }
        }
    })
}

/// The reader tasks, ended when the run is over however it ends.
struct Readers([JoinHandle<()>; 2]);

impl Drop for Readers {
    fn drop(&mut self) {
        for reader in &self.0 {
            reader.abort();
        }
    }
}

/// Moves the produced file from the work folder to its final path and removes the work
/// folder; the final path and the file's length. Disk work, so off the runtime.
async fn finish(dir: PathBuf, target: PathBuf) -> Result<(PathBuf, u64), TransferError> {
    tokio::task::spawn_blocking(move || {
        let mut files = Vec::new();
        for entry in std::fs::read_dir(&dir)? {
            let entry = entry?;
            let meta = entry.metadata()?;
            if meta.is_file() {
                files.push((entry.file_name().to_string_lossy().into_owned(), meta.len()));
            }
        }
        let produced = pick_output(&files)
            .ok_or_else(|| TransferError::Host("the tool finished without a file".into()))?;
        let path = final_path(&target, &produced).ok_or_else(|| {
            TransferError::Unsupported("the tool produced an unusable file name".into())
        })?;
        std::fs::rename(dir.join(&produced), &path)?;
        let len = std::fs::metadata(&path)?.len();
        // What is left is the tool's leftovers; failing to remove them loses nothing.
        let _ = std::fs::remove_dir_all(&dir);
        Ok((path, len))
    })
    .await
    .map_err(|e| TransferError::Internal(format!("moving the tool's file failed: {e}")))?
}
