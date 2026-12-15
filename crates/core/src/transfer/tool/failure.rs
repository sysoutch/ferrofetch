//! Turning the tool's non-zero exit into the reason the link row shows.

use crate::constants::MAX_TOOL_MESSAGE_CHARS;
use crate::error::TransferError;
use crate::links::strip_url_credentials;

/// How the tool starts the line that says why it failed.
const ERROR_PREFIX: &str = "ERROR:";
/// Where the tool names the HTTP status a server answered with.
const HTTP_ERROR_MARK: &str = "HTTP Error ";
/// Lowercase pieces of the tool's (Python's) wording for a connection that failed, which
/// a retry may get past, unlike a site's refusal.
const NETWORK_MARKS: &[&str] = &[
    "connection reset",
    "connection refused",
    "connection aborted",
    "timed out",
    "temporary failure in name resolution",
    "name or service not known",
    "getaddrinfo failed",
    "network is unreachable",
    "remote end closed connection",
    "incompleteread",
];
/// The tool's words when no format it was offered matches the selection asked for.
const FORMAT_UNAVAILABLE_MARK: &str = "Requested format is not available";
/// Marks a reason that was cut to fit.
const ELLIPSIS: char = '\u{2026}';

/// The reason for the tool's non-zero exit (`exit_code` is `None` when it was ended by a
/// signal), from the last `ERROR:` line among the last lines of its error output: a
/// server's HTTP status, a network failure, or the tool's own words. Without such a line
/// only the exit says anything. Logins in URLs are removed and the text is kept short.
///
/// When the tool says the format asked for is not offered, `unavailable_format` (the
/// caller's explanation, if it has one) is the reason instead: the tool's words point to
/// its own `--list-formats`, which a user of this program cannot act on.
pub fn classify_failure(
    exit_code: Option<i32>,
    stderr_tail: &[String],
    unavailable_format: Option<&str>,
) -> TransferError {
    let last_error = stderr_tail
        .iter()
        .rev()
        .find_map(|line| line.trim().strip_prefix(ERROR_PREFIX))
        .map(|message| strip_url_credentials(message.trim()));
    let Some(message) = last_error else {
        return match exit_code {
            Some(code) => TransferError::Host(format!("the tool ended with exit code {code}")),
            None => TransferError::Host("the tool was ended".into()),
        };
    };
    if let Some(reason) = unavailable_format.filter(|_| message.contains(FORMAT_UNAVAILABLE_MARK)) {
        return TransferError::Host(reason.to_string());
    }
    if let Some(status) = http_status(&message) {
        return TransferError::Http(status);
    }
    let lower = message.to_lowercase();
    if NETWORK_MARKS.iter().any(|mark| lower.contains(mark)) {
        fitted(TransferError::Network, message)
    } else {
        fitted(TransferError::Host, message)
    }
}

/// The status in "... HTTP Error 403: Forbidden".
fn http_status(message: &str) -> Option<u16> {
    let after = &message[message.find(HTTP_ERROR_MARK)? + HTTP_ERROR_MARK.len()..];
    let digits: String = after.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// `make(message)`, with the message cut so the whole reason, as the link row shows it,
/// is at most `MAX_TOOL_MESSAGE_CHARS` long.
fn fitted(make: fn(String) -> TransferError, message: String) -> TransferError {
    let shown = make(message.clone()).to_string().chars().count();
    if shown <= MAX_TOOL_MESSAGE_CHARS {
        return make(message);
    }
    let keep = message
        .chars()
        .count()
        .saturating_sub(shown - MAX_TOOL_MESSAGE_CHARS + 1);
    let mut cut: String = message.chars().take(keep).collect();
    cut.push(ELLIPSIS);
    make(cut)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failures_are_worded_from_the_tools_last_error() {
        let tail = |s: &[&str]| s.iter().map(|l| l.to_string()).collect::<Vec<_>>();
        assert_eq!(
            classify_failure(
                Some(1),
                &tail(&["WARNING: x", "ERROR: [fake] gone: Video unavailable"]),
                None
            ),
            TransferError::Host("[fake] gone: Video unavailable".into())
        );
        assert_eq!(
            classify_failure(
                Some(1),
                &tail(&[
                    "ERROR: unable to download video data: HTTP Error 503: Service Unavailable"
                ]),
                None
            ),
            TransferError::Http(503)
        );
        assert_eq!(
            classify_failure(
                Some(1),
                &tail(&["ERROR: unable to download video data: HTTP Error 403: Forbidden"]),
                None
            ),
            TransferError::Http(403)
        );
        for net in [
            "ERROR: Connection reset by peer",
            "ERROR: The read operation timed out",
            "ERROR: Temporary failure in name resolution",
            "ERROR: [Errno 11001] getaddrinfo failed",
        ] {
            assert!(
                matches!(
                    classify_failure(Some(1), &tail(&[net]), None),
                    TransferError::Network(_)
                ),
                "{net}"
            );
        }
        assert_eq!(
            classify_failure(Some(3), &[], None),
            TransferError::Host("the tool ended with exit code 3".into())
        );
        assert_eq!(
            classify_failure(None, &[], None),
            TransferError::Host("the tool was ended".into())
        );
        let long = format!("ERROR: {}", "x".repeat(900));
        assert!(
            classify_failure(Some(1), &tail(&[&long]), None)
                .to_string()
                .chars()
                .count()
                <= MAX_TOOL_MESSAGE_CHARS
        );
    }

    #[test]
    fn a_missing_format_is_explained_only_when_the_job_knows_why() {
        const WHY: &str = "Only as separate picture and sound.";
        let missing = vec![
            "ERROR: [site] abc: Requested format is not available. Use --list-formats for a list of available formats"
                .to_string(),
        ];
        assert_eq!(
            classify_failure(Some(1), &missing, Some(WHY)),
            TransferError::Host(WHY.into())
        );
        // Without a reason of the job's own, the tool's words stand.
        assert_eq!(
            classify_failure(Some(1), &missing, None),
            TransferError::Host(
                "[site] abc: Requested format is not available. Use --list-formats for a list of available formats"
                    .into()
            )
        );
        // Another failure keeps its own wording even when the job has a reason ready.
        let gone = vec!["ERROR: [fake] gone: Video unavailable".to_string()];
        assert_eq!(
            classify_failure(Some(1), &gone, Some(WHY)),
            TransferError::Host("[fake] gone: Video unavailable".into())
        );
    }

    #[test]
    fn a_login_in_the_tools_words_is_not_shown() {
        let tail = vec!["ERROR: [generic] Unable to fetch https://me:secret@h.test/v".to_string()];
        let TransferError::Host(reason) = classify_failure(Some(1), &tail, None) else {
            panic!("not a host error")
        };
        assert!(!reason.contains("secret"), "{reason}");
        assert!(reason.contains("https://h.test/v"), "{reason}");
    }
}
