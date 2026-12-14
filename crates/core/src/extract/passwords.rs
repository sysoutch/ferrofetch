//! Which password opens an archive: the candidates in order, each tried once, by
//! decoding a real encrypted entry (a header check alone lets wrong passwords through).

use std::io::{self, Read};

use tokio_util::sync::CancellationToken;

use super::ExtractError;
use crate::constants::EXTRACT_BLOCK;

/// What one try showed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Probe {
    /// The archive opens with this password (or, tried without one, needs none).
    Fits,
    /// Encrypted, and this password (or none) does not open it.
    NeedsPassword,
}

/// The passwords to try for a package, in order: its own, then the saved list. Each
/// appears once; empty ones are left out.
pub fn password_candidates(package: Option<&str>, saved: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for pw in package.into_iter().chain(saved.iter().map(String::as_str)) {
        if !pw.is_empty() && !out.iter().any(|o| o == pw) {
            out.push(pw.to_string());
        }
    }
    out
}

/// `None` when the archive needs no password; otherwise the first of `passwords` that
/// fits, or `NeedsPassword` when none does.
pub(super) fn choose(
    passwords: &[String],
    mut probe: impl FnMut(Option<&str>) -> Result<Probe, ExtractError>,
) -> Result<Option<String>, ExtractError> {
    if probe(None)? == Probe::Fits {
        return Ok(None);
    }
    let mut tried: Vec<&str> = Vec::new();
    for pw in passwords {
        if tried.contains(&pw.as_str()) {
            continue;
        }
        tried.push(pw);
        if probe(Some(pw))? == Probe::Fits {
            return Ok(Some(pw.clone()));
        }
    }
    Err(ExtractError::NeedsPassword)
}

/// Reads `reader` to its end in bounded blocks: `Ok(true)` when it decoded cleanly (the
/// formats verify checksums at the end), `Ok(false)` on a read error.
pub(super) fn decodes(reader: &mut dyn Read, cancel: &CancellationToken) -> Result<bool, ExtractError> {
    let mut buf = vec![0u8; EXTRACT_BLOCK];
    loop {
        if cancel.is_cancelled() {
            return Err(ExtractError::Cancelled);
        }
        match reader.read(&mut buf) {
            Ok(0) => return Ok(true),
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(_) => return Ok(false),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_password_is_tried_once_in_order_after_trying_none() {
        let passwords: Vec<String> = ["a", "b", "a", "c"].iter().map(|s| s.to_string()).collect();
        let mut seen = Vec::new();
        let found = choose(&passwords, |pw| {
            seen.push(pw.map(str::to_string));
            Ok(if pw == Some("c") { Probe::Fits } else { Probe::NeedsPassword })
        });
        assert_eq!(found, Ok(Some("c".into())));
        assert_eq!(seen, vec![None, Some("a".into()), Some("b".into()), Some("c".into())]);
    }

    #[test]
    fn an_archive_that_needs_none_is_never_given_one() {
        let mut calls = 0;
        let found = choose(&["x".into()], |_| {
            calls += 1;
            Ok(Probe::Fits)
        });
        assert_eq!((found, calls), (Ok(None), 1));
    }

    #[test]
    fn errors_while_probing_end_the_search() {
        let found = choose(&["x".into()], |pw| match pw {
            None => Ok(Probe::NeedsPassword),
            Some(_) => Err(ExtractError::Cancelled),
        });
        assert_eq!(found, Err(ExtractError::Cancelled));
    }
}
