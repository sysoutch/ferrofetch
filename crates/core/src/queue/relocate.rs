//! Files follow the list: when a link's location (`package.save_to` + `link.name`) changes,
//! its files on disk move with it before the change is applied. A running transfer is
//! stopped first and resumes from the moved `.part`. If any file cannot be moved, the
//! change is not applied, files already moved go back, and the user is told why.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

use ferrofetch_shared::{EngineEvent, LinkId, LinkState, Notice};
use tokio::sync::watch;

use super::actor::{Actor, Intent};
use super::{Internal, Msg, Reply};
use crate::transfer::{part_path_for, state_path_for};

/// One link's old and new location.
pub(crate) struct Relocation {
    pub link: LinkId,
    pub from: PathBuf,
    pub to: PathBuf,
}

/// The list change to make once the files are where it says they are.
pub(crate) type Edit = Box<dyn FnOnce(&mut Actor) + Send>;

impl Actor {
    /// Moves the files of `plan`, then applies `edit` and answers `reply`. Links without
    /// a location change are left out by the caller; with nothing to move the edit
    /// applies at once. While files move, the links are held out of scheduling and
    /// further commands wait, so nothing can change the list under the move.
    pub(super) fn relocate(&mut self, plan: Vec<Relocation>, edit: Edit, reply: Reply) {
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
            // The transfer writes to the old place; it continues from the moved `.part`.
            if self.cancel_run(id, Intent::Requeue) {
                self.set_state(id, LinkState::Queued);
            }
            if let Some(r) = self.running.get(&id) {
                ends.push(r.ended.clone());
            }
            self.held.insert(id);
        }
        self.relocating = true;
        let me = self.me.clone();
        self.spawn(async move {
            for end in &mut ends {
                while end.changed().await.is_ok() {}
            }
            let moves: Vec<(PathBuf, PathBuf)> = plan.into_iter().map(|r| (r.from, r.to)).collect();
            let result = tokio::task::spawn_blocking(move || move_all(&moves))
                .await
                .unwrap_or_else(|e| Err(format!("Moving files stopped unexpectedly: {e}")));
            if let Some(tx) = me.upgrade() {
                let _ = tx.send(Msg::Internal(Internal::Relocated { links, result, edit, reply }));
            }
        });
    }

    /// The files have moved (or not): apply the edit or warn, release the links, then
    /// run the commands that waited. Returns false if one of them shut the engine down.
    pub(super) async fn on_relocated(
        &mut self,
        links: Vec<LinkId>,
        result: Result<(), String>,
        edit: Edit,
        reply: Reply,
    ) -> bool {
        for id in links {
            self.held.remove(&id);
        }
        self.relocating = false;
        match result {
            Ok(()) => edit(self),
            Err(text) => self.emit(EngineEvent::Notice(Notice::Warning { text })),
        }
        self.schedule();
        self.reply(reply);
        while !self.relocating {
            let Some(cmd) = self.backlog.pop_front() else { break };
            if !self.command(cmd).await {
                return false;
            }
        }
        true
    }
}

/// Moves every file that exists for each `(from, to)` target: the finished file, the
/// `.part` and its `.part.state`. Nothing is overwritten; on any failure the files
/// already moved go back and the error names the file.
fn move_all(targets: &[(PathBuf, PathBuf)]) -> Result<(), String> {
    let mut files: Vec<(PathBuf, PathBuf)> = Vec::new();
    for (from, to) in targets {
        let pairs = [
            (from.clone(), to.clone()),
            (part_path_for(from), part_path_for(to)),
            (state_path_for(from), state_path_for(to)),
        ];
        files.extend(pairs.into_iter().filter(|(f, _)| f.exists()));
    }
    for (i, (from, to)) in files.iter().enumerate() {
        let clash = files[..i].iter().any(|(_, other)| other == to);
        if clash || (to.exists() && !same_file(from, to)) {
            return Err(cannot(from, to, "a file with that name is already there"));
        }
    }
    let mut done: Vec<&(PathBuf, PathBuf)> = Vec::new();
    for pair in &files {
        if let Err(e) = move_file(&pair.0, &pair.1) {
            for (from, to) in done.into_iter().rev() {
                let _ = move_file(to, from);
            }
            return Err(cannot(&pair.0, &pair.1, &e.to_string()));
        }
        done.push(pair);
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

/// Rename, or copy and delete when the folders are on different volumes. The copy never
/// replaces an existing file.
fn move_file(from: &Path, to: &Path) -> io::Result<()> {
    if let Some(parent) = to.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    match fs::rename(from, to) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices => copy_then_delete(from, to),
        Err(e) => Err(e),
    }
}

fn copy_then_delete(from: &Path, to: &Path) -> io::Result<()> {
    let mut source = File::open(from)?;
    // Fails if `to` exists; from here on `to` is ours to clean up.
    let mut target = File::options().write(true).create_new(true).open(to)?;
    let copied = io::copy(&mut source, &mut target).and_then(|_| target.sync_all());
    drop((source, target));
    if let Err(e) = copied.and_then(|()| fs::remove_file(from)) {
        let _ = fs::remove_file(to);
        return Err(e);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moves_part_and_state_and_never_overwrites() {
        let dir = tempfile::TempDir::new().unwrap();
        let (a, b) = (dir.path().join("a.bin"), dir.path().join("sub").join("b.bin"));
        fs::write(part_path_for(&a), "part").unwrap();
        fs::write(state_path_for(&a), "state").unwrap();
        move_all(&[(a.clone(), b.clone())]).unwrap();
        assert_eq!(fs::read_to_string(part_path_for(&b)).unwrap(), "part");
        assert_eq!(fs::read_to_string(state_path_for(&b)).unwrap(), "state");
        assert!(!part_path_for(&a).exists() && !state_path_for(&a).exists());

        // A taken name: nothing moves, nothing is replaced.
        fs::write(&a, "mine").unwrap();
        fs::write(part_path_for(&a), "other part").unwrap();
        let err = move_all(&[(a.clone(), b.clone())]).unwrap_err();
        assert!(err.contains("b.bin.part"), "{err}");
        assert_eq!(fs::read_to_string(&a).unwrap(), "mine");
        assert_eq!(fs::read_to_string(part_path_for(&b)).unwrap(), "part");
    }

    #[test]
    fn copy_fallback_refuses_an_existing_file() {
        let dir = tempfile::TempDir::new().unwrap();
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        fs::write(&a, "a").unwrap();
        fs::write(&b, "b").unwrap();
        assert!(copy_then_delete(&a, &b).is_err());
        assert_eq!(fs::read_to_string(&b).unwrap(), "b");
        assert_eq!(fs::read_to_string(&a).unwrap(), "a");
        fs::remove_file(&b).unwrap();
        copy_then_delete(&a, &b).unwrap();
        assert!(!a.exists());
        assert_eq!(fs::read_to_string(&b).unwrap(), "a");
    }
}
