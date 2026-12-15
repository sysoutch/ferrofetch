//! Where ffmpeg is for the video tool: the path the user set, or else the one found on
//! the PATH. Many sites offer a video's picture and sound only as separate streams,
//! which the tool joins only with ffmpeg, so whether there is one decides which formats
//! are asked for. Nothing here runs ffmpeg; the tool is only told where it is.

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};

use ferrofetch_shared::ToolProgram;

use crate::tools::{find_on_path, program_names};

/// The environment variable that lists the folders programs are looked for in.
const PATH_VAR: &str = "PATH";

/// The folders ffmpeg is looked for in when no path is set.
pub(super) enum SearchPath {
    /// The process's own PATH, read at each search.
    Process,
    /// A PATH value of the caller's (tests give folders of their own).
    Given(OsString),
}

/// The search for ffmpeg and its remembered answer, so the PATH's folders are not
/// looked through again for every link.
pub(super) struct Ffmpeg {
    search_path: SearchPath,
    remembered: Mutex<Remembered>,
}

#[derive(Default)]
struct Remembered {
    /// Counts `forget`s: a search that began before one does not keep its answer, which
    /// may be from before the change.
    generation: u64,
    /// The last search's answer (`Some(None)`: no ffmpeg); `None` before any.
    answer: Option<Option<PathBuf>>,
}

impl Ffmpeg {
    pub(super) fn new(search_path: SearchPath) -> Ffmpeg {
        Ffmpeg {
            search_path,
            remembered: Mutex::new(Remembered::default()),
        }
    }

    /// Forgets the search's answer: after a change of the settings, the next link looks
    /// again (the user may just have installed ffmpeg). Cheap, never touches the disk.
    pub(super) fn forget(&self) {
        let mut remembered = self.lock();
        remembered.generation = remembered.generation.wrapping_add(1);
        remembered.answer = None;
    }

    /// ffmpeg for the setting `configured` (`video.ffmpeg_path`): that path when one is
    /// set, without any search; otherwise the one on the PATH, an absolute path to an
    /// existing file (never one in the current folder); `None` when there is none. The
    /// search touches the disk, so it runs on a blocking thread, and its answer is kept
    /// until `forget`.
    pub(super) async fn locate(&self, configured: &str) -> Option<PathBuf> {
        if !configured.trim().is_empty() {
            return Some(PathBuf::from(configured));
        }
        let generation = {
            let remembered = self.lock();
            if let Some(answer) = &remembered.answer {
                return answer.clone();
            }
            remembered.generation
        };
        let answer = self.search().await?;
        self.remember(generation, answer.clone());
        answer
    }

    /// Looks through the PATH's folders; `None` when the search itself broke down (its
    /// thread panicked), which is not remembered as "no ffmpeg".
    async fn search(&self) -> Option<Option<PathBuf>> {
        let path_var = match &self.search_path {
            SearchPath::Process => std::env::var_os(PATH_VAR),
            SearchPath::Given(path_var) => Some(path_var.clone()),
        };
        let Some(path_var) = path_var else {
            return Some(None);
        };
        tokio::task::spawn_blocking(move || {
            find_on_path(program_names(ToolProgram::Ffmpeg), &path_var)
                // The tool's command line is text: a path that is not cannot be passed.
                .filter(|path| path.to_str().is_some())
        })
        .await
        .ok()
    }

    /// Keeps `answer` of a search begun at `generation`, unless the settings changed
    /// meanwhile.
    fn remember(&self, generation: u64, answer: Option<PathBuf>) {
        let mut remembered = self.lock();
        if remembered.generation == generation {
            remembered.answer = Some(answer);
        }
    }

    fn lock(&self) -> MutexGuard<'_, Remembered> {
        // Two plain values, always set together: a panic cannot leave them half set.
        self.remembered
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder holding a file named as ffmpeg is here, and a PATH of that folder alone.
    fn folder_with_ffmpeg() -> (tempfile::TempDir, PathBuf, OsString) {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(program_names(ToolProgram::Ffmpeg)[0]);
        std::fs::write(&file, b"x").unwrap();
        let path_var = std::env::join_paths([dir.path()]).unwrap();
        (dir, file, path_var)
    }

    #[tokio::test]
    async fn an_empty_setting_finds_ffmpeg_on_the_path() {
        let (_dir, file, path_var) = folder_with_ffmpeg();
        let ffmpeg = Ffmpeg::new(SearchPath::Given(path_var));
        let found = ffmpeg.locate("").await;
        assert_eq!(found, Some(file));
        assert!(found.unwrap().is_absolute());
        // Blank is empty too.
        ffmpeg.forget();
        assert!(ffmpeg.locate("  ").await.is_some());
    }

    #[tokio::test]
    async fn a_set_path_is_used_without_a_search() {
        let (_dir, _file, path_var) = folder_with_ffmpeg();
        let ffmpeg = Ffmpeg::new(SearchPath::Given(path_var));
        let mine = "C:\\Tools\\ffmpeg.exe";
        assert_eq!(ffmpeg.locate(mine).await, Some(PathBuf::from(mine)));
        assert!(ffmpeg.lock().answer.is_none(), "the PATH was searched");
    }

    #[tokio::test]
    async fn nothing_on_the_path_is_no_ffmpeg() {
        let empty = tempfile::tempdir().unwrap();
        let path_var = std::env::join_paths([empty.path()]).unwrap();
        assert_eq!(
            Ffmpeg::new(SearchPath::Given(path_var)).locate("").await,
            None
        );
        // Entries that stand for the current folder are never searched.
        let here = std::env::join_paths(["", "."]).unwrap();
        assert_eq!(Ffmpeg::new(SearchPath::Given(here)).locate("").await, None);
    }

    #[tokio::test]
    async fn the_answer_is_kept_until_forgotten() {
        let (_dir, file, path_var) = folder_with_ffmpeg();
        let ffmpeg = Ffmpeg::new(SearchPath::Given(path_var));
        assert_eq!(ffmpeg.locate("").await, Some(file.clone()));
        std::fs::remove_file(&file).unwrap();
        assert_eq!(ffmpeg.locate("").await, Some(file), "searched again");
        ffmpeg.forget();
        assert_eq!(ffmpeg.locate("").await, None);
    }

    #[test]
    fn a_search_from_before_a_change_is_not_kept() {
        let ffmpeg = Ffmpeg::new(SearchPath::Given(OsString::new()));
        let before = ffmpeg.lock().generation;
        ffmpeg.forget();
        ffmpeg.remember(before, Some(PathBuf::from("/old/ffmpeg")));
        assert!(ffmpeg.lock().answer.is_none());
        let now = ffmpeg.lock().generation;
        ffmpeg.remember(now, None);
        assert_eq!(ffmpeg.lock().answer, Some(None));
    }
}
