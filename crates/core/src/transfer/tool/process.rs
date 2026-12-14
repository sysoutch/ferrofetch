//! Starting the tool so that it and everything it starts (ffmpeg, its own helpers) can be
//! ended together. The only platform-specific file of the tool runner: on Windows the
//! program runs in a job object that ends every process in it when it is closed, and
//! without a console window; on Unix it leads its own process group.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use process_wrap::tokio::{ChildWrapper, CommandWrap, KillOnDrop};
use tokio::process::{ChildStderr, ChildStdout, Command};

/// Longest wait for the ended processes to be gone. Ending them is immediate on every
/// platform; this only keeps a stuck wait from holding up the transfer.
const KILL_WAIT: Duration = Duration::from_secs(5);

/// The tool's process and every process it starts. Dropping it ends them all.
pub struct TreeChild {
    child: Box<dyn ChildWrapper>,
    /// Set once the tree is known to be gone, so a drop does not signal a reused id.
    ended: bool,
}

/// Starts `program` with `args` in `cwd`: no shell, stdin empty, stdout and stderr piped.
pub fn spawn_tree(program: &Path, args: &[String], cwd: &Path) -> std::io::Result<TreeChild> {
    let mut command = Command::new(program);
    command
        .args(args)
        .current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut wrap = CommandWrap::from(command);
    #[cfg(windows)]
    {
        use process_wrap::tokio::{CreationFlags, JobObject};
        // The tool is a console program; without this every run would flash a window.
        wrap.wrap(CreationFlags(
            windows_sys::Win32::System::Threading::CREATE_NO_WINDOW,
        ));
        wrap.wrap(JobObject);
    }
    #[cfg(unix)]
    {
        wrap.wrap(process_wrap::tokio::ProcessGroup::leader());
    }
    // With the job object this also makes closing the job end every process in it.
    wrap.wrap(KillOnDrop);
    let child = wrap.spawn()?;
    Ok(TreeChild {
        child,
        ended: false,
    })
}

impl TreeChild {
    /// The tool's output streams. `spawn_tree` always pipes both; they can be taken once.
    pub fn take_output(&mut self) -> (ChildStdout, ChildStderr) {
        let stdout = self
            .child
            .stdout()
            .take()
            .expect("stdout is piped and taken once");
        let stderr = self
            .child
            .stderr()
            .take()
            .expect("stderr is piped and taken once");
        (stdout, stderr)
    }

    /// Waits until the tool itself exits; the tool's exit code, or `None` when it was
    /// ended by a signal. Whatever it started and left running is then ended, not waited
    /// for: nothing would ever end it otherwise, and the link would wait on it.
    pub async fn wait(&mut self) -> std::io::Result<Option<i32>> {
        // The wrappers wrap the process once (the job object or the process group around
        // it), so one level in is the tool's own process. Its wait is cancel safe.
        let status = self.child.inner_mut().wait().await?;
        self.kill_tree().await;
        Ok(status.code())
    }

    /// Ends the tool and every process it started (the job object on Windows, the
    /// process group on Unix), and waits for them to be gone.
    pub async fn kill_tree(&mut self) {
        if self.ended {
            return;
        }
        let _ = self.child.start_kill();
        if let Ok(Ok(_)) = tokio::time::timeout(KILL_WAIT, self.child.wait()).await {
            self.ended = true;
        }
    }
}

impl Drop for TreeChild {
    fn drop(&mut self) {
        // On Unix nothing else ends the group; on Windows closing the job would, and
        // ending it here first is harmless.
        if !self.ended {
            let _ = self.child.start_kill();
        }
    }
}
