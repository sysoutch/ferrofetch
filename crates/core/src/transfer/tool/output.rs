//! Where the tool works and what its finished file is called once moved out.

use std::path::{Component, Path, PathBuf};

use ferrofetch_shared::LinkId;

use crate::constants::{TOOL_PARTIAL_SUFFIXES, TOOL_STEM, TOOL_WORK_PREFIX};
use crate::extract::safe_join;
use crate::transfer::next_free_name;

/// Marks the tool's work files that are not its finished output, whatever they end in:
/// a file it is still converting or merging into (`media.temp.mp4`), and the pieces of a
/// download in fragments (`media.mp4.part-Frag3`).
const WORK_FILE_MARKERS: &[&str] = &[".temp.", ".part-Frag"];
/// Before the stream files of a video are merged, each is named after its format
/// (`media.f137.mp4`): one stream, never the finished file.
const FORMAT_MARKER: char = 'f';

/// The folder the tool works in for `link`: beside the link's target, in its package
/// folder, so moving the finished file out is a rename on the same disk.
pub fn tool_work_dir(target: &Path, link: LinkId) -> PathBuf {
    let folder = target.parent().unwrap_or(Path::new(""));
    folder.join(format!("{TOOL_WORK_PREFIX}{}", link.0))
}

/// The tool's finished output among the work folder's files (name, length): a file it
/// was told to write (`media.<ext>`) that is not a leftover of its work (see
/// `is_work_file`). The largest wins, so a subtitle or thumbnail written along never
/// stands in for the video; ties go to the first name, so the choice does not depend
/// on the order the folder was listed in.
pub fn pick_output(files: &[(String, u64)]) -> Option<String> {
    let stem = format!("{TOOL_STEM}.");
    files
        .iter()
        .filter_map(|(name, len)| Some((name, name.strip_prefix(&stem)?, len)))
        .filter(|(name, rest, _)| !is_work_file(name, rest))
        .min_by(|(a, _, a_len), (b, _, b_len)| b_len.cmp(a_len).then_with(|| a.cmp(b)))
        .map(|(name, _, _)| name.clone())
}

/// Whether `name` (`rest` is what follows `media.`) is one of the tool's unfinished or
/// in-between files. A run that was ended (a pause, a stop, a crash) leaves them, and
/// one of them can be larger than the finished file, so they must never be taken for it.
fn is_work_file(name: &str, rest: &str) -> bool {
    let partial = TOOL_PARTIAL_SUFFIXES
        .iter()
        .any(|suffix| name.ends_with(suffix));
    let marked = WORK_FILE_MARKERS.iter().any(|marker| name.contains(marker));
    partial || marked || is_format_stream(rest)
}

/// `f<digits>.` at the start of `rest`: a single stream named after its format.
fn is_format_stream(rest: &str) -> bool {
    let Some((first, _)) = rest.split_once('.') else {
        return false;
    };
    first
        .strip_prefix(FORMAT_MARKER)
        .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()))
}

/// The link's name for the produced file: kept when it already ends in the produced
/// file's extensions (`.mp4`, `.en.vtt`), else with its last extension replaced by them,
/// since the tool, not the link, decides the container (`webm` instead of `mp4`).
pub fn final_name(link_name: &str, produced: &str) -> String {
    let produced_ext = produced
        .strip_prefix(TOOL_STEM)
        .and_then(|rest| rest.strip_prefix('.'));
    let Some(produced_ext) = produced_ext.filter(|ext| !ext.is_empty()) else {
        return link_name.to_string();
    };
    if link_name
        .to_lowercase()
        .ends_with(&format!(".{}", produced_ext.to_lowercase()))
    {
        return link_name.to_string();
    }
    // A leading dot (".hidden") starts a name, not an extension.
    let base = match link_name.rfind('.') {
        Some(dot) if dot > 0 => &link_name[..dot],
        _ => link_name,
    };
    format!("{base}.{produced_ext}")
}

/// Where the produced file goes: the link's target folder, under `final_name`, or the
/// next free name when that is taken. `None` when the name would leave the folder or is
/// not a valid file name, or the target itself climbs out of its folder (`..`).
pub fn final_path(target: &Path, produced: &str) -> Option<PathBuf> {
    if target.components().any(|c| c == Component::ParentDir) {
        return None;
    }
    let folder = target.parent()?;
    let link_name = target.file_name()?.to_string_lossy();
    let path = safe_join(folder, &final_name(&link_name, produced))?;
    // `safe_join` splits at separators; the name must stay one file in that folder.
    if path.parent() != Some(folder) {
        return None;
    }
    Some(if path.exists() {
        next_free_name(&path)
    } else {
        path
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_finished_file_and_names_it_after_the_link() {
        let f = |n: &str, s| (n.to_string(), s);
        assert_eq!(
            pick_output(&[
                f("media.mp4.part", 9),
                f("media.f1.mp4.ytdl", 1),
                f("media.webm", 5),
                f("other.txt", 99)
            ]),
            Some("media.webm".into())
        );
        assert_eq!(pick_output(&[f("media.mp4.part", 9)]), None);
        // Leftovers of an ended run, each larger than the finished file.
        assert_eq!(
            pick_output(&[
                f("media.f137.mp4", 90),
                f("media.f140.m4a", 80),
                f("media.temp.mp4", 70),
                f("media.mp4.part-Frag3", 60),
                f("media.mp4", 5),
            ]),
            Some("media.mp4".into())
        );
        assert_eq!(
            pick_output(&[f("media.f137.mp4", 9), f("media.temp.mp4", 9)]),
            None
        );
        // Only `f` and digits is a format: other names starting with `f` are output.
        assert_eq!(pick_output(&[f("media.flac", 3)]), Some("media.flac".into()));
        assert_eq!(pick_output(&[f("media.f.mp4", 3)]), Some("media.f.mp4".into()));
        assert_eq!(final_name("Clip a.mp4", "media.webm"), "Clip a.webm");
        assert_eq!(final_name("Clip a.mp4", "media.mp4"), "Clip a.mp4");
        assert_eq!(final_name("Clip a.en.vtt", "media.en.vtt"), "Clip a.en.vtt");
        assert_eq!(final_name("Clip", "media.mkv"), "Clip.mkv");
    }

    #[cfg(windows)]
    #[test]
    fn the_work_folder_and_final_path_stay_in_the_package_folder() {
        assert_eq!(
            final_path(Path::new("C:\\dl\\p\\..\\..\\evil.mp4"), "media.mp4"),
            None
        );
        assert_eq!(
            tool_work_dir(Path::new("C:\\dl\\p\\Clip a.mp4"), LinkId(7)),
            Path::new("C:\\dl\\p\\.ferrofetch-tool-7")
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_work_folder_and_final_path_stay_in_the_package_folder() {
        assert_eq!(final_path(Path::new("/dl/p/../../evil.mp4"), "media.mp4"), None);
        assert_eq!(
            tool_work_dir(Path::new("/dl/p/Clip a.mp4"), LinkId(7)),
            Path::new("/dl/p/.ferrofetch-tool-7")
        );
    }
}
