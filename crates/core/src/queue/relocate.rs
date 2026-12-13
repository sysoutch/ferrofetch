//! Files follow the list: when a link's location (`package.save_to` + `link.name`) changes,
//! its files on disk move with it before the change is applied.
//!
//! Two phases. First the links are held and their transfers stopped; once those have
//! ended, the engine decides from the links' states which files are theirs (a finished
//! file only for a `Finished` link; a `.part` and its state for any link) and a file job
//! moves them off the runtime. If any file cannot move, the change is not applied,
//! moved files go back, and the user is told what and why.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use ferrofetch_shared::{EngineEvent, LinkId, LinkState, Notice, PackageId};
use tokio::sync::watch;

use super::actor::{Actor, Intent};
use super::{Internal, Reply};
use crate::constants::COPY_BLOCK;
use crate::transfer::{part_path_for, state_path_for};

/// One link's old and new location.
pub(crate) struct Relocation {
    pub link: LinkId,
    pub from: PathBuf,
    pub to: PathBuf,
}

/// The list change to make once the files are where it says they are.
pub(crate) type Edit = Box<dyn FnOnce(&mut Actor) + Send>;

/// A location change waiting for its transfers to end or its files to move.
pub(crate) struct PendingMove {
    plan: Vec<Relocation>,
    links: Vec<LinkId>,
    packages: Vec<PackageId>,
    edit: Edit,
    reply: Reply,
}

impl Actor {
    /// Moves the files of `plan`, then applies `edit` and answers `reply`. With nothing
    /// to move the edit applies at once. Until then the moving links and `packages` are
    /// held: the scheduler skips them and commands touching them wait.
    pub(super) fn relocate(
        &mut self,
        plan: Vec<Relocation>,
        packages: Vec<PackageId>,
        edit: Edit,
        reply: Reply,
    ) {
        let plan: Vec<Relocation> = plan.into_iter().filter(|r| r.from != r.to).collect();
        if plan.is_empty() {
            edit(self);
            self.reply(reply);
            return;
        }
        let mut links: Vec<LinkId> = plan.iter().map(|r| r.link).collect();
        links.dedup();
        let mut ends: Vec<watch::Receiver<()>> = Vec::new();
        for &id in &links {
            // A question about the old place no longer applies; the check runs again
            // at the new one.
            if matches!(self.model.link(id).map(|l| &l.state), Some(LinkState::NeedsInput { .. })) {
                self.close_prompt_of(id);
                self.set_state(id, LinkState::Queued);
            }
            self.exists_answer.remove(&id);
            // The transfer writes to the old place; it continues from the moved `.part`.
            if self.cancel_run(id, Intent::Requeue) {
                self.set_state(id, LinkState::Queued);
            }
            if let Some(r) = self.running.get(&id) {
                ends.push(r.ended.clone());
            }
            self.holds.hold_link(id);
        }
        for &p in &packages {
            self.holds.hold_package(p);
        }
        self.next_move += 1;
        let job = self.next_move;
        self.moves.insert(job, PendingMove { plan, links, packages, edit, reply });
        self.spawn_file_job(async move {
            for end in &mut ends {
                while end.changed().await.is_ok() {}
            }
            Internal::ReadyToMove { job }
        });
    }

    /// The transfers have ended: decide which files are the links' own and move them.
    pub(super) fn on_ready_to_move(&mut self, job: u64) {
        let Some(pending) = self.moves.get(&job) else { return };
        let moves: Vec<FileMove> = pending
            .plan
            .iter()
            .map(|r| FileMove {
                from: r.from.clone(),
                to: r.to.clone(),
                // Any other file at the target is the user's (that is why the "file
                // exists" check fired), so it stays where it is.
                finished: self.model.link(r.link).is_some_and(|l| l.state == LinkState::Finished),
            })
            .collect();
        let cancel = self.file_cancel.clone();
        self.spawn_file_job(async move {
            let result = tokio::task::spawn_blocking(move || move_all(&moves, &cancel))
                .await
                .unwrap_or_else(|e| Err(format!("Moving files stopped unexpectedly: {e}")));
            Internal::Relocated { job, result }
        });
    }

    /// The files have moved (or not): apply the edit or warn, then release the holds.
    pub(super) fn on_relocated(&mut self, job: u64, result: Result<(), String>) {
        let Some(pending) = self.moves.remove(&job) else { return };
        match result {
            Ok(()) => (pending.edit)(self),
            Err(text) => self.emit(EngineEvent::Notice(Notice::Warning { text })),
        }
        for id in pending.links {
            self.holds.release_link(id);
        }
        for p in pending.packages {
            self.holds.release_package(p);
        }
        self.schedule();
        self.reply(pending.reply);
    }
}

/// One link's files to move.
struct FileMove {
    from: PathBuf,
    to: PathBuf,
    /// The link finished, so the file at `from` is its own.
    finished: bool,
}

/// How one file is moved; a parameter so tests can make a move or a move back fail.
type Mover<'a> = &'a dyn Fn(&Path, &Path, &AtomicBool) -> io::Result<()>;

fn move_all(moves: &[FileMove], cancel: &AtomicBool) -> Result<(), String> {
    move_all_with(moves, cancel, &move_file)
}

/// Moves the files that exist: the finished file of a finished link, and any `.part`
/// with its `.part.state`. Nothing is overwritten. On a failure the files already moved
/// go back; any that cannot is named with where it is now.
fn move_all_with(moves: &[FileMove], cancel: &AtomicBool, mover: Mover<'_>) -> Result<(), String> {
    let mut files: Vec<(PathBuf, PathBuf)> = Vec::new();
    for m in moves {
        if m.finished && m.from.exists() {
            files.push((m.from.clone(), m.to.clone()));
        }
        for (from, to) in [
            (part_path_for(&m.from), part_path_for(&m.to)),
            (state_path_for(&m.from), state_path_for(&m.to)),
        ] {
            if from.exists() {
                files.push((from, to));
            }
        }
    }
    for (i, (from, to)) in files.iter().enumerate() {
        let clash = files[..i].iter().any(|(_, other)| other == to);
        if clash || (to.exists() && !same_file(from, to)) {
            return Err(cannot(from, to, "a file with that name is already there"));
        }
    }
    // Putting files back must not be cut short by a shutdown.
    let never = AtomicBool::new(false);
    for (i, (from, to)) in files.iter().enumerate() {
        if let Err(e) = mover(from, to, cancel) {
            let mut text = cannot(from, to, &e.to_string());
            for (back_to, now_at) in files[..i].iter().rev() {
                if let Err(e) = mover(now_at, back_to, &never) {
                    text.push_str(&format!(
                        " {} could not be put back ({e}); it is now at {}.",
                        back_to.display(),
                        now_at.display()
                    ));
                }
            }
            return Err(text);
        }
    }
    Ok(())
}

fn cannot(from: &Path, to: &Path, why: &str) -> String {
    format!("{} could not be moved to {}: {why}.", from.display(), to.display())
}

/// A rename that only changes letter case names the same file on Windows.
fn same_file(a: &Path, b: &Path) -> bool {
    matches!((fs::canonicalize(a), fs::canonicalize(b)), (Ok(a), Ok(b)) if a == b)
}

/// Rename, or copy and delete when the folders are on different volumes. A rename is
/// instant and always completes; a copy stops between blocks once `cancel` is set.
fn move_file(from: &Path, to: &Path, cancel: &AtomicBool) -> io::Result<()> {
    if let Some(parent) = to.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    #[cfg(feature = "test-util")]
    if let Some(pause) = crate::transfer::fault::copy_pause(from) {
        return copy_then_delete(from, to, cancel, Some(pause));
    }
    match fs::rename(from, to) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices => copy_then_delete(from, to, cancel, None),
        Err(e) => Err(e),
    }
}

/// Copies in blocks, then deletes the source. Never replaces an existing file; when it
/// fails or is cancelled, the partial copy is removed and the source is left untouched.
fn copy_then_delete(
    from: &Path,
    to: &Path,
    cancel: &AtomicBool,
    pause: Option<std::time::Duration>,
) -> io::Result<()> {
    let mut source = File::open(from)?;
    // Fails if `to` exists; from here on `to` is ours to clean up.
    let mut target = File::options().write(true).create_new(true).open(to)?;
    let copied = copy_blocks(&mut source, &mut target, cancel, pause);
    drop((source, target));
    if let Err(e) = copied.and_then(|()| fs::remove_file(from)) {
        let _ = fs::remove_file(to);
        return Err(e);
    }
    Ok(())
}

fn copy_blocks(
    source: &mut File,
    target: &mut File,
    cancel: &AtomicBool,
    pause: Option<std::time::Duration>,
) -> io::Result<()> {
    let mut block = vec![0u8; COPY_BLOCK];
    loop {
        if cancel.load(Ordering::SeqCst) {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "stopped because Ferrofetch is closing"));
        }
        let n = source.read(&mut block)?;
        if n == 0 {
            return target.sync_all();
        }
        target.write_all(&block[..n])?;
        if let Some(pause) = pause {
            std::thread::sleep(pause);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plan(from: &Path, to: &Path, finished: bool) -> Vec<FileMove> {
        vec![FileMove { from: from.to_path_buf(), to: to.to_path_buf(), finished }]
    }

    #[test]
    fn moves_part_and_state_and_never_overwrites() {
        let dir = tempfile::TempDir::new().unwrap();
        let (a, b) = (dir.path().join("a.bin"), dir.path().join("sub").join("b.bin"));
        let go = AtomicBool::new(false);
        fs::write(part_path_for(&a), "part").unwrap();
        fs::write(state_path_for(&a), "state").unwrap();
        move_all(&plan(&a, &b, false), &go).unwrap();
        assert_eq!(fs::read_to_string(part_path_for(&b)).unwrap(), "part");
        assert_eq!(fs::read_to_string(state_path_for(&b)).unwrap(), "state");
        assert!(!part_path_for(&a).exists() && !state_path_for(&a).exists());

        // A taken name: nothing moves, nothing is replaced.
        fs::write(&a, "mine").unwrap();
        fs::write(part_path_for(&a), "other part").unwrap();
        let err = move_all(&plan(&a, &b, true), &go).unwrap_err();
        assert!(err.contains("b.bin.part"), "{err}");
        assert_eq!(fs::read_to_string(&a).unwrap(), "mine");
        assert_eq!(fs::read_to_string(part_path_for(&b)).unwrap(), "part");
    }

    #[test]
    fn the_file_of_an_unfinished_link_is_not_moved() {
        let dir = tempfile::TempDir::new().unwrap();
        let (a, b) = (dir.path().join("a.bin"), dir.path().join("b.bin"));
        fs::write(&a, "user's").unwrap();
        move_all(&plan(&a, &b, false), &AtomicBool::new(false)).unwrap();
        assert_eq!(fs::read_to_string(&a).unwrap(), "user's");
        assert!(!b.exists());
    }

    #[test]
    fn a_failed_move_back_is_named_with_where_the_file_is() {
        let dir = tempfile::TempDir::new().unwrap();
        let (a, b) = (dir.path().join("a.bin"), dir.path().join("b.bin"));
        fs::write(&a, "done").unwrap();
        fs::write(part_path_for(&a), "part").unwrap();
        // The finished file moves; the `.part` fails; moving the file back fails too.
        let mover = |from: &Path, to: &Path, _: &AtomicBool| -> io::Result<()> {
            if from == a.as_path() {
                fs::rename(from, to)
            } else {
                Err(io::Error::other("refused"))
            }
        };
        let err = move_all_with(&plan(&a, &b, true), &AtomicBool::new(false), &mover).unwrap_err();
        assert!(err.contains("a.bin.part could not be moved"), "{err}");
        assert!(err.contains("could not be put back") && err.contains(&format!("now at {}", b.display())), "{err}");
    }

    #[test]
    fn copy_refuses_an_existing_file_and_stops_when_cancelled() {
        let dir = tempfile::TempDir::new().unwrap();
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        let go = AtomicBool::new(false);
        fs::write(&a, "a").unwrap();
        fs::write(&b, "b").unwrap();
        assert!(copy_then_delete(&a, &b, &go, None).is_err());
        assert_eq!(fs::read_to_string(&b).unwrap(), "b");
        assert_eq!(fs::read_to_string(&a).unwrap(), "a");
        fs::remove_file(&b).unwrap();

        let stop = AtomicBool::new(true);
        let err = copy_then_delete(&a, &b, &stop, None).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::Interrupted);
        assert!(!b.exists(), "the partial copy is removed");
        assert_eq!(fs::read_to_string(&a).unwrap(), "a");

        copy_then_delete(&a, &b, &go, None).unwrap();
        assert!(!a.exists());
        assert_eq!(fs::read_to_string(&b).unwrap(), "a");
    }
}
