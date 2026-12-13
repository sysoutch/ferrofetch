//! Parsing of the `Range` request header (single range only).

/// What the client asked for, resolved against the file length.
#[derive(Debug, PartialEq, Eq)]
pub enum RangeRequest {
    /// Inclusive byte span inside the file.
    Span(u64, u64),
    /// Well-formed but starts at or past the end of the file.
    Unsatisfiable,
    /// Not a single `bytes=` range we understand; treat as no range.
    Ignore,
}

pub fn parse_range(header: &str, len: u64) -> RangeRequest {
    let Some(spec) = header.trim().strip_prefix("bytes=") else {
        return RangeRequest::Ignore;
    };
    if spec.contains(',') {
        return RangeRequest::Ignore;
    }
    let Some((first, last)) = spec.split_once('-') else {
        return RangeRequest::Ignore;
    };
    match (first.trim().parse::<u64>(), last.trim().parse::<u64>()) {
        (Ok(start), Ok(end)) if start <= end => clamp(start, end, len),
        (Ok(start), Err(_)) if last.trim().is_empty() => clamp(start, u64::MAX, len),
        (Err(_), Ok(suffix)) if first.trim().is_empty() && suffix > 0 => {
            if len == 0 {
                RangeRequest::Unsatisfiable
            } else {
                RangeRequest::Span(len.saturating_sub(suffix), len - 1)
            }
        }
        _ => RangeRequest::Ignore,
    }
}

fn clamp(start: u64, end: u64, len: u64) -> RangeRequest {
    if start >= len {
        RangeRequest::Unsatisfiable
    } else {
        RangeRequest::Span(start, end.min(len - 1))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_forms() {
        assert_eq!(parse_range("bytes=10-19", 100), RangeRequest::Span(10, 19));
        assert_eq!(parse_range("bytes=90-", 100), RangeRequest::Span(90, 99));
        assert_eq!(parse_range("bytes=-5", 100), RangeRequest::Span(95, 99));
        assert_eq!(parse_range("bytes=0-500", 100), RangeRequest::Span(0, 99));
        assert_eq!(parse_range("bytes=100-", 100), RangeRequest::Unsatisfiable);
        assert_eq!(parse_range("bytes=1-2,5-6", 100), RangeRequest::Ignore);
        assert_eq!(parse_range("items=1-2", 100), RangeRequest::Ignore);
    }
}
