//! The tool's progress lines. The tool is given `PROGRESS_TEMPLATE`, so each line it
//! prints while downloading reads `ferrofetch|<downloaded>|<total>|<estimate>`; anything
//! else on its output is ignored.

/// Starts every progress line, so it cannot be mistaken for the tool's other output.
pub const PROGRESS_PREFIX: &str = "ferrofetch|";
/// Given to the tool as `--progress-template`: one line per update, figures only.
pub const PROGRESS_TEMPLATE: &str = "download:ferrofetch|%(progress.downloaded_bytes)s|%(progress.total_bytes)s|%(progress.total_bytes_estimate)s";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToolProgress {
    pub downloaded: u64,
    /// The exact size when the tool knows it, else its estimate.
    pub total: Option<u64>,
}

/// What the template prints for a figure the tool does not know.
const NOT_AVAILABLE: &str = "NA";
/// Fields after the prefix: downloaded, total, estimate.
const FIELDS: usize = 3;

/// One progress line, or `None` for any other line. The total is the exact size when
/// the tool knows it, else its estimate; a line without a downloaded count is not one.
pub fn parse_progress(line: &str) -> Option<ToolProgress> {
    let rest = line
        .trim_end_matches(['\r', '\n'])
        .strip_prefix(PROGRESS_PREFIX)?;
    let fields: Vec<&str> = rest.split('|').collect();
    let [downloaded, total, estimate] = <[&str; FIELDS]>::try_from(fields).ok()?;
    Some(ToolProgress {
        downloaded: figure(downloaded)?,
        total: figure(total).or_else(|| figure(estimate)),
    })
}

/// A byte count as the tool prints it: a whole number, or a float for estimates
/// (`2097152.0`). Negative, non-finite or unknown (`NA`) figures are none.
fn figure(text: &str) -> Option<u64> {
    let text = text.trim();
    if text == NOT_AVAILABLE {
        return None;
    }
    if let Ok(n) = text.parse::<u64>() {
        return Some(n);
    }
    let f = text.parse::<f64>().ok()?;
    // `u64::MAX as f64` rounds up, so a figure equal to it would not fit either.
    (f.is_finite() && f >= 0.0 && f < u64::MAX as f64).then_some(f as u64)
}

/// Sums the progress of the files one run downloads one after the other (video, then
/// audio, before they are merged): each starts its count from zero again.
#[derive(Default)]
pub struct Tally {
    /// Bytes and sizes of the files already finished.
    done: u64,
    done_total: u64,
    /// The file being downloaded now.
    current: u64,
    current_total: Option<u64>,
}

impl Tally {
    /// Takes one progress line and returns the run's (downloaded, total) so far. The total
    /// is unknown while the current file's is.
    pub fn feed(&mut self, p: ToolProgress) -> (u64, Option<u64>) {
        if p.downloaded < self.current {
            // A count that falls means the next file began; the last one is complete,
            // so its count is its size if the tool never said.
            self.done += self.current;
            self.done_total += self.current_total.unwrap_or(self.current);
        }
        self.current = p.downloaded;
        self.current_total = p.total;
        (
            self.done + self.current,
            self.current_total.map(|t| self.done_total + t),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_recorded_progress_lines() {
        assert_eq!(
            parse_progress("ferrofetch|1048576|10485760|NA"),
            Some(ToolProgress {
                downloaded: 1048576,
                total: Some(10485760)
            })
        );
        assert_eq!(
            parse_progress("ferrofetch|524288|NA|2097152.0"),
            Some(ToolProgress {
                downloaded: 524288,
                total: Some(2097152)
            })
        );
        assert_eq!(
            parse_progress("ferrofetch|1024.0|NA|NA"),
            Some(ToolProgress {
                downloaded: 1024,
                total: None
            })
        );
        assert_eq!(
            parse_progress("ferrofetch|  2048|4096|NA\r"),
            Some(ToolProgress {
                downloaded: 2048,
                total: Some(4096)
            })
        );
        for junk in [
            "",
            "[download] Destination: media.mp4",
            "ferrofetch|NA|NA|NA",
            "ferrofetch|1|2",
            "ferrofetch|-5|1|1",
            "ferrofetch|1e400|1|1",
            "x ferrofetch|1|2|3",
        ] {
            assert_eq!(parse_progress(junk), None, "{junk}");
        }
    }

    #[test]
    fn tally_adds_up_the_files_of_one_run() {
        let mut t = Tally::default();
        let p = |d, total| ToolProgress {
            downloaded: d,
            total,
        };
        assert_eq!(t.feed(p(100, Some(1000))), (100, Some(1000)));
        assert_eq!(t.feed(p(1000, Some(1000))), (1000, Some(1000)));
        // The count fell: a second file began.
        assert_eq!(t.feed(p(50, Some(400))), (1050, Some(1400)));
        assert_eq!(t.feed(p(400, None)), (1400, None));
    }
}
