//! Files follow the list: when a link's location (`package.save_to` + `link.name`) changes,
//! its files on disk move with it before the change is applied.
//!
//! Two phases. First the links are held and their transfers stopped; once those have
//! ended, the engine decides from the links' states which files are theirs (a finished
//! file only for a link that finished it; a `.part` and its state unless another link
//! is downloading to that file) and a file job
//! moves them off the runtime. If any file cannot move, the change is not applied,
//! moved files go back, and the user is told what and why. A video tool's work folder
//! does not move: once the files are in place, the one in the old folder is removed and
//! the tool starts over in the new one.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use ferrofetch_shared::{EngineEvent, LinkId, LinkState, Notice, PackageId};
use tokio::sync::watch;

use super::actor::{Actor, Intent};
use super::{Internal, Reply};
use crate::constants::COPY_BLOCK;
use crate::transfer::tool::tool_work_dir;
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
    /// Names the links take after the edit, where the plan had to follow a file the
    /// tool finished under another name meanwhile (see `replanned`).
    renames: Vec<(LinkId, String)>,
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
            // at the new one. A host plugin's question does not depend on the place
            // and stays open.
            if self.asks_about_file(id) {
                self.close_prompt_of(id);
                self.set_state(id, LinkState::Queued);
            }
            self.exists_answer.remove(&id);
            // The transfer writes to the old place; it continues from the moved `.part`.
            // A link stopped by hand whose transfer is still ending stays stopped:
            // moving files never changes whether a link is stopped.
            if self.cancel_run(id, Intent::Requeue) {
                self.set_state_after_cancel(id, LinkState::Queued);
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
        self.moves.insert(job, PendingMove { plan, links, packages, edit, reply, renames: Vec::new() });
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
        let (plan, renames) = self.as_now(&pending.plan);
        let foreign = self.foreign_partials(&pending.links);
        let moves: Vec<FileMove> = plan
            .iter()
            .map(|r| FileMove {
                from: r.from.clone(),
                to: r.to.clone(),
                // Any other file at the target is the user's (that is why the "file
                // exists" check fired), so it stays where it is.
                finished: self.model.owns_finished_file(r.link),
                // A partial file another link is downloading there stays with that link.
                partial: !foreign.contains(&r.from),
                stale_work: stale_work(r),
            })
            .collect();
        if let Some(pending) = self.moves.get_mut(&job) {
            pending.renames = renames;
        }
        let cancel = self.file_cancel.clone();
        self.spawn_file_job(async move {
            let result = tokio::task::spawn_blocking(move || move_all(&moves, &cancel))
                .await
                .unwrap_or_else(|e| Err(format!("Moving files stopped unexpectedly: {e}")));
            Internal::Relocated { job, result }
        });
    }

    /// `plan` for the links as they are now, with the names the links must take after
    /// the edit where that differs from what the plan said. The plan was made from the
    /// names the links had when the command came; a tool that finished as its run was
    /// being stopped may have renamed its link since (another container), and the move
    /// follows the file as it is.
    fn as_now(&self, plan: &[Relocation]) -> (Vec<Relocation>, Vec<(LinkId, String)>) {
        let mut renames = Vec::new();
        let mut now = Vec::new();
        for r in plan {
            let r = match self.model.target_of(r.link) {
                Some(current) if current != r.from => {
                    let moved = replanned(r, current);
                    if let Some(name) = moved.to.file_name().filter(|n| Some(*n) != r.to.file_name()) {
                        renames.push((r.link, name.to_string_lossy().into_owned()));
                    }
                    moved
                }
                _ => Relocation { link: r.link, from: r.from.clone(), to: r.to.clone() },
            };
            if r.from != r.to {
                now.push(r);
            }
        }
        (now, renames)
    }

    /// The files have moved (or not): apply the edit or warn, then release the holds.
    pub(super) fn on_relocated(&mut self, job: u64, result: MoveResult) {
        let Some(pending) = self.moves.remove(&job) else { return };
        match result {
            Ok(leftover) => {
                (pending.edit)(self);
                for (id, name) in pending.renames {
                    if let Some(link) = self.model.link_mut(id) {
                        link.name = name;
                        self.touch_link(id);
                    }
                }
                if let Some(text) = leftover {
                    self.emit(EngineEvent::Notice(Notice::Warning { text }));
                }
            }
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

/// `r` for a link whose target is `current` now, no longer `r.from`: it moves from
/// there, and its new name follows `moved_name`.
fn replanned(r: &Relocation, current: PathBuf) -> Relocation {
    let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let to_name = moved_name(&name(&r.from), &name(&current), &name(&r.to));
    Relocation { link: r.link, to: r.to.with_file_name(to_name), from: current }
}

/// The name a link gets at its new place when its file was renamed from `old` to
/// `produced` (the tool chose the container) after the move asked for `wanted`.
/// - The name was not being changed (`wanted` is `old`, a folder change): the file's
///   name, `produced`.
/// - The user renamed it and kept the old, guessed extension: their name with the
///   produced file's extension, as the file is of that type (`New.mp4` → `New.m4a`).
/// - The user chose another extension on purpose: their name as given.
fn moved_name(old: &str, produced: &str, wanted: &str) -> String {
    if wanted == old {
        return produced.to_string();
    }
    let (Some(old_ext), Some(new_ext)) = (extension(old), extension(produced)) else {
        return wanted.to_string();
    };
    let dotted = format!(".{old_ext}");
    let Some(cut) = wanted.len().checked_sub(dotted.len()).filter(|c| *c > 0 && wanted.is_char_boundary(*c)) else {
        return wanted.to_string();
    };
    if wanted[cut..].eq_ignore_ascii_case(&dotted) {
        format!("{}.{new_ext}", &wanted[..cut])
    } else {
        wanted.to_string()
    }
}

/// The last extension of a file name; a leading dot starts a name, not an extension.
fn extension(name: &str) -> Option<&str> {
    match name.rfind('.') {
        Some(dot) if dot > 0 && dot + 1 < name.len() => Some(&name[dot + 1..]),
        _ => None,
    }
}

/// `Ok` when every file is in its new place (with a note if an old copy could not be
/// deleted); `Err` with what went wrong when the change must not be applied.
pub(crate) type MoveResult = Result<Option<String>, String>;

/// One link's files to move.
struct FileMove {
    from: PathBuf,
    to: PathBuf,
    /// The link finished, so the file at `from` is its own.
    finished: bool,
    /// A `.part` (and its state) at `from` is the link's own.
    partial: bool,
    /// The link's tool work folder at the old place, when the move takes the link to
    /// another folder: removed once the files are in place.
    stale_work: Option<PathBuf>,
}

/// The tool work folder `r` leaves behind: the old one, unless the link stays in the
/// same folder (only its name changes), where the tool's partial files still serve.
fn stale_work(r: &Relocation) -> Option<PathBuf> {
    let (old, new) = (tool_work_dir(&r.from, r.link), tool_work_dir(&r.to, r.link));
    (old != new).then_some(old)
}

/// How a file reached its new place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Moved {
    /// Same volume: the file is gone from the old place.
    Renamed,
    /// Across volumes: a full copy is at the new place; the original is still there.
    Copied,
}

/// How one file is moved; a parameter so tests can make a move or a move back fail.
type Mover<'a> = &'a dyn Fn(&Path, &Path, &AtomicBool) -> io::Result<Moved>;

fn move_all(moves: &[FileMove], cancel: &AtomicBool) -> MoveResult {
    let note = move_all_with(moves, cancel, &move_file)?;
    Ok(join_notes(note, remove_stale_work(moves)))
}

/// Removes the tool work folders the moved links left behind (a missing one is fine);
/// a note naming those that could not be removed. Partial files only: losing them costs
/// a fresh start of the tool, never a finished file.
fn remove_stale_work(moves: &[FileMove]) -> Option<String> {
    let mut note = String::new();
    for dir in moves.iter().filter_map(|m| m.stale_work.as_ref()) {
        match fs::remove_dir_all(dir) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => {
                note.push_str(&format!("The old work folder {} could not be deleted ({e}). ", dir.display()));
            }
            _ => {}
        }
    }
    (!note.is_empty()).then(|| note.trim_end().to_string())
}

fn join_notes(a: Option<String>, b: Option<String>) -> Option<String> {
    match (a, b) {
        (Some(a), Some(b)) => Some(format!("{a} {b}")),
        (a, b) => a.or(b),
    }
}

/// Moves the files that exist: the finished file of a finished link, and the link's own
/// `.part` with its `.part.state`. Nothing is overwritten.
///
/// Copies across volumes keep their originals until every file of the change is in
/// place, so undoing a cancelled or failed move only deletes copies (fast) and never
/// copies anything back. Renamed files are renamed back. Whatever cannot be undone is
/// named in the error with where it is now.
fn move_all_with(moves: &[FileMove], cancel: &AtomicBool, mover: Mover<'_>) -> MoveResult {
    let mut files: Vec<(PathBuf, PathBuf)> = Vec::new();
    for m in moves {
        if m.finished && m.from.exists() {
            files.push((m.from.clone(), m.to.clone()));
        }
        for (from, to) in [
            (part_path_for(&m.from), part_path_for(&m.to)),
            (state_path_for(&m.from), state_path_for(&m.to)),
        ] {
            if m.partial && from.exists() {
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
    // Undoing must not be cut short by a shutdown.
    let never = AtomicBool::new(false);
    let mut done: Vec<(&PathBuf, &PathBuf, Moved)> = Vec::new();
    for (from, to) in &files {
        match mover(from, to, cancel) {
            Ok(how) => done.push((from, to, how)),
            Err(e) => {
                let mut text = cannot(from, to, &e.to_string());
                for (original, now_at, how) in done.into_iter().rev() {
                    let undone = match how {
                        Moved::Renamed => mover(now_at, original, &never).map(|_| ()),
                        Moved::Copied => fs::remove_file(now_at),
                    };
                    match (how, undone) {
                        (_, Ok(())) => {}
                        (Moved::Renamed, Err(e)) => text.push_str(&format!(
                            " {} could not be put back ({e}); it is now at {}.",
                            original.display(),
                            now_at.display()
                        )),
                        (Moved::Copied, Err(e)) => text.push_str(&format!(
                            " The copy at {} could not be deleted ({e}); the original is still at {}.",
                            now_at.display(),
                            original.display()
                        )),
                    }
                }
                return Err(text);
            }
        }
    }
    // Every file is in its new place: only now do the originals of copies go.
    let mut leftover = String::new();
    for (original, _, how) in &done {
        if *how == Moved::Copied {
            if let Err(e) = fs::remove_file(original) {
                leftover.push_str(&format!(
                    "The old copy at {} could not be deleted ({e}). ",
                    original.display()
                ));
            }
        }
    }
    Ok((!leftover.is_empty()).then(|| leftover.trim_end().to_string()))
}

fn cannot(from: &Path, to: &Path, why: &str) -> String {
    format!("{} could not be moved to {}: {why}.", from.display(), to.display())
}

/// A rename that only changes letter case names the same file on Windows.
fn same_file(a: &Path, b: &Path) -> bool {
    matches!((fs::canonicalize(a), fs::canonicalize(b)), (Ok(a), Ok(b)) if a == b)
}

/// Rename, or copy when the folders are on different volumes. A rename is instant and
/// always completes; a copy stops between blocks once `cancel` is set.
fn move_file(from: &Path, to: &Path, cancel: &AtomicBool) -> io::Result<Moved> {
    if let Some(parent) = to.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    #[cfg(feature = "test-util")]
    if let Some(pause) = crate::transfer::fault::copy_pause(from) {
        return copy_file(from, to, cancel, Some(pause)).map(|()| Moved::Copied);
    }
    match fs::rename(from, to) {
        Ok(()) => Ok(Moved::Renamed),
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {
            copy_file(from, to, cancel, None).map(|()| Moved::Copied)
        }
        Err(e) => Err(e),
    }
}

/// Copies in blocks. Never replaces an existing file; leaves the source alone. When it
/// fails or is cancelled the partial copy is deleted, and if even that fails the error
/// says where it is.
fn copy_file(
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
    if let Err(e) = copied {
        if let Err(cleanup) = fs::remove_file(to) {
            return Err(io::Error::new(
                e.kind(),
                format!("{e}; the partial copy at {} could not be deleted ({cleanup})", to.display()),
            ));
        }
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
        let r = Relocation { link: LinkId(7), from: from.to_path_buf(), to: to.to_path_buf() };
        vec![FileMove { from: from.to_path_buf(), to: to.to_path_buf(), finished, partial: true, stale_work: stale_work(&r) }]
    }

    #[test]
    fn a_move_follows_the_name_the_tool_gave_the_file() {
        // A folder change: the file's name as it is.
        assert_eq!(moved_name("Clip.mp4", "Clip.m4a", "Clip.mp4"), "Clip.m4a");
        // A rename keeping the guessed extension takes the produced one.
        assert_eq!(moved_name("Clip.mp4", "Clip.m4a", "New.mp4"), "New.m4a");
        assert_eq!(moved_name("Clip.mp4", "Clip.m4a", "New.MP4"), "New.m4a");
        // Another extension, or none, chosen on purpose stays.
        assert_eq!(moved_name("Clip.mp4", "Clip.m4a", "New.mkv"), "New.mkv");
        assert_eq!(moved_name("Clip.mp4", "Clip.m4a", "New"), "New");
        assert_eq!(moved_name("Clip.mp4", "Clip.m4a", ".mp4"), ".mp4");
        let r = Relocation { link: LinkId(1), from: PathBuf::from("old").join("Clip.mp4"), to: PathBuf::from("new").join("Clip.mp4") };
        let now = replanned(&r, PathBuf::from("old").join("Clip.m4a"));
        assert_eq!((now.from, now.to), (PathBuf::from("old").join("Clip.m4a"), PathBuf::from("new").join("Clip.m4a")));
    }

    #[test]
    fn the_old_work_folder_goes_only_when_the_folder_changes() {
        let dir = tempfile::TempDir::new().unwrap();
        let go = AtomicBool::new(false);
        let a = dir.path().join("a.mp4");
        let work = tool_work_dir(&a, LinkId(7));
        fs::create_dir_all(&work).unwrap();
        fs::write(work.join("media.mp4.part"), "part").unwrap();
        // Renamed in the same folder: the tool's partial files still serve.
        move_all(&plan(&a, &dir.path().join("b.mp4"), false), &go).unwrap();
        assert!(work.join("media.mp4.part").exists());
        // Moved to another folder: the old work folder is removed, a missing one is fine.
        let far = dir.path().join("far").join("a.mp4");
        assert_eq!(move_all(&plan(&a, &far, false), &go), Ok(None));
        assert!(!work.exists());
        assert_eq!(move_all(&plan(&a, &far, false), &go), Ok(None));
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
        let mover = |from: &Path, to: &Path, _: &AtomicBool| -> io::Result<Moved> {
            if from == a.as_path() {
                fs::rename(from, to).map(|()| Moved::Renamed)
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
        assert!(copy_file(&a, &b, &go, None).is_err());
        assert_eq!(fs::read_to_string(&b).unwrap(), "b");
        assert_eq!(fs::read_to_string(&a).unwrap(), "a");
        fs::remove_file(&b).unwrap();

        let stop = AtomicBool::new(true);
        let err = copy_file(&a, &b, &stop, None).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::Interrupted);
        assert!(!b.exists(), "the partial copy is removed");
        assert_eq!(fs::read_to_string(&a).unwrap(), "a");

        copy_file(&a, &b, &go, None).unwrap();
        assert_eq!(fs::read_to_string(&b).unwrap(), "a");
        assert!(a.exists(), "a copy leaves the original for the caller to remove");
    }

    #[test]
    fn copies_keep_originals_until_all_are_in_place() {
        let dir = tempfile::TempDir::new().unwrap();
        let (a, b) = (dir.path().join("a.bin"), dir.path().join("far").join("a.bin"));
        fs::write(&a, "done").unwrap();
        fs::write(part_path_for(&a), "part").unwrap();
        let copier = |from: &Path, to: &Path, c: &AtomicBool| -> io::Result<Moved> {
            fs::create_dir_all(to.parent().unwrap())?;
            copy_file(from, to, c, None).map(|()| Moved::Copied)
        };
        // All copies succeed: then, and only then, the originals go.
        move_all_with(&plan(&a, &b, true), &AtomicBool::new(false), &copier).unwrap();
        assert!(!a.exists() && !part_path_for(&a).exists());
        assert_eq!(fs::read_to_string(&b).unwrap(), "done");

        // The second copy fails: the first copy is deleted, the original never moved.
        fs::write(&a, "again").unwrap();
        fs::write(part_path_for(&a), "part").unwrap();
        fs::remove_file(&b).unwrap();
        fs::remove_file(part_path_for(&b)).unwrap();
        let failing = |from: &Path, to: &Path, c: &AtomicBool| -> io::Result<Moved> {
            if from == part_path_for(&a) {
                return Err(io::Error::other("cancelled"));
            }
            copier(from, to, c)
        };
        assert!(move_all_with(&plan(&a, &b, true), &AtomicBool::new(false), &failing).is_err());
        assert_eq!(fs::read_to_string(&a).unwrap(), "again");
        assert!(part_path_for(&a).exists());
        assert!(!b.exists(), "the first copy was deleted");
    }
}
