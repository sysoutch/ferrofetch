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
/// Marks a reason that was cut to fit.
const ELLIPSIS: char = '\u{2026}';

/// The reason for the tool's non-zero exit (`exit_code` is `None` when it was ended by a
/// signal), from the last `ERROR:` line among the last lines of its error output: a
/// server's HTTP status, a network failure, or the tool's own words. Without such a line
/// only the exit says anything. Logins in URLs are removed and the text is kept short.
pub fn classify_failure(exit_code: Option<i32>, stderr_tail: &[String]) -> TransferError {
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
                &tail(&["WARNING: x", "ERROR: [fake] gone: Video unavailable"])
            ),
            TransferError::Host("[fake] gone: Video unavailable".into())
        );
        assert_eq!(
            classify_failure(
                Some(1),
                &tail(&[
                    "ERROR: unable to download video data: HTTP Error 503: Service Unavailable"
                ])
            ),
            TransferError::Http(503)
        );
        assert_eq!(
            classify_failure(
                Some(1),
                &tail(&["ERROR: unable to download video data: HTTP Error 403: Forbidden"])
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
                    classify_failure(Some(1), &tail(&[net])),
                    TransferError::Network(_)
                ),
                "{net}"
            );
        }
        assert_eq!(
            classify_failure(Some(3), &[]),
            TransferError::Host("the tool ended with exit code 3".into())
        );
        assert_eq!(
            classify_failure(None, &[]),
            TransferError::Host("the tool was ended".into())
        );
        let long = format!("ERROR: {}", "x".repeat(900));
        assert!(
            classify_failure(Some(1), &tail(&[&long]))
                .to_string()
                .chars()
                .count()
                <= MAX_TOOL_MESSAGE_CHARS
        );
    }

    #[test]
    fn a_login_in_the_tools_words_is_not_shown() {
        let tail = vec!["ERROR: [generic] Unable to fetch https://me:secret@h.test/v".to_string()];
        let TransferError::Host(reason) = classify_failure(Some(1), &tail) else {
            panic!("not a host error")
        };
        assert!(!reason.contains("secret"), "{reason}");
        assert!(reason.contains("https://h.test/v"), "{reason}");
    }
}
