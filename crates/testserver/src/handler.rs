//! The single catch-all request handler.

use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, Response, StatusCode};
use base64::Engine;

use crate::behaviour::Behaviour;
use crate::body::{make_body, BodyPlan};
use crate::range::{parse_range, RangeRequest};
use crate::state::{Content, InFlight, Shared};

fn plain(status: StatusCode) -> Response<Body> {
    Response::builder().status(status).body(Body::empty()).unwrap()
}

fn auth_ok(headers: &HeaderMap, creds: &(String, String)) -> bool {
    let expected = format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(format!("{}:{}", creds.0, creds.1))
    );
    headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()) == Some(expected.as_str())
}

/// More than one `Authorization` header, or one holding several merged values.
fn sent_twice(headers: &HeaderMap) -> bool {
    let values: Vec<_> = headers.get_all(header::AUTHORIZATION).iter().collect();
    values.len() > 1 || values.iter().any(|v| v.as_bytes().contains(&b','))
}

pub async fn handle(State(shared): State<Shared>, req: Request) -> Response<Body> {
    let path = req.uri().path().to_string();
    let method = req.method().clone();
    if method != Method::GET && method != Method::HEAD {
        return plain(StatusCode::METHOD_NOT_ALLOWED);
    }
    let is_head = method == Method::HEAD;

    // Decide under the lock, then build the response without holding it.
    let (bytes, behaviour) = {
        let mut inner = shared.lock().unwrap();
        let Some(entry) = inner.entries.get_mut(&path) else {
            return plain(StatusCode::NOT_FOUND);
        };
        entry.requests += 1;
        if req.headers().contains_key(header::AUTHORIZATION) {
            entry.authorized += 1;
        }
        if !is_head {
            entry.hits += 1;
        }
        match &entry.content {
            Content::Page(html) => {
                let html = html.clone();
                return Response::builder()
                    .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
                    .header(header::CONTENT_LENGTH, html.len())
                    .body(if is_head { Body::empty() } else { Body::from(html) })
                    .unwrap();
            }
            Content::Redirect(location) => {
                return Response::builder()
                    .status(StatusCode::FOUND)
                    .header(header::LOCATION, location.as_str())
                    .body(Body::empty())
                    .unwrap();
            }
            Content::File { bytes, behaviour } => {
                let (bytes, behaviour) = (bytes.clone(), behaviour.clone());
                if is_head && !behaviour.head_allowed {
                    return plain(StatusCode::METHOD_NOT_ALLOWED);
                }
                if let Some(creds) = &behaviour.basic_auth {
                    // As strict servers answer a login sent twice (nginx: 400; Apache
                    // merges the headers into one that never matches).
                    if sent_twice(req.headers()) {
                        return plain(StatusCode::BAD_REQUEST);
                    }
                    if !auth_ok(req.headers(), creds) {
                        return Response::builder()
                            .status(StatusCode::UNAUTHORIZED)
                            .header(header::WWW_AUTHENTICATE, "Basic realm=\"test\"")
                            .body(Body::empty())
                            .unwrap();
                    }
                }
                if !is_head && entry.fail_remaining > 0 {
                    entry.fail_remaining -= 1;
                    return plain(StatusCode::SERVICE_UNAVAILABLE);
                }
                (bytes, behaviour)
            }
        }
    };

    let len = bytes.len() as u64;
    let range = req
        .headers()
        .get(header::RANGE)
        .and_then(|v| v.to_str().ok())
        .filter(|_| behaviour.ranges && !behaviour.ignore_range)
        .filter(|_| if_range_holds(req.headers(), &behaviour))
        .map(|v| parse_range(v, len))
        .unwrap_or(RangeRequest::Ignore);

    let mut builder = Response::builder()
        .header(header::CONTENT_TYPE, &behaviour.content_type);
    if behaviour.ranges {
        builder = builder.header(header::ACCEPT_RANGES, "bytes");
    }
    if let Some(etag) = &behaviour.etag {
        builder = builder.header(header::ETAG, etag);
    }
    if let Some(modified) = &behaviour.last_modified {
        builder = builder.header(header::LAST_MODIFIED, modified);
    }
    if let Some(cd) = &behaviour.content_disposition {
        builder = builder.header(header::CONTENT_DISPOSITION, HeaderValue::from_str(cd).unwrap());
    }

    let (status, start, end) = match range {
        RangeRequest::Unsatisfiable => {
            return builder
                .status(StatusCode::RANGE_NOT_SATISFIABLE)
                .header(header::CONTENT_RANGE, format!("bytes */{len}"))
                .body(Body::empty())
                .unwrap();
        }
        RangeRequest::Span(s, e) => {
            let shown_start = if behaviour.wrong_content_range { s + 1 } else { s };
            builder = builder.header(header::CONTENT_RANGE, format!("bytes {shown_start}-{e}/{len}"));
            (StatusCode::PARTIAL_CONTENT, s, e + 1)
        }
        RangeRequest::Ignore => (StatusCode::OK, 0, len),
    };
    builder = builder.status(status);
    if behaviour.content_length {
        builder = builder.header(header::CONTENT_LENGTH, end - start);
    }
    if is_head {
        return builder.body(Body::empty()).unwrap();
    }
    let guard = InFlight::start(&shared, &path);
    builder
        .body(make_body(BodyPlan {
            bytes,
            start: start as usize,
            end: end as usize,
            throttle_bps: throttle(&behaviour),
            drop_after: behaviour.drop_after,
            guard,
        }))
        .unwrap()
}

/// A range request with `If-Range` is honoured only while the validator it names is
/// the file's current `ETag` or `Last-Modified`; otherwise the whole file is sent with
/// 200, as a real server does when the file changed.
fn if_range_holds(headers: &HeaderMap, behaviour: &Behaviour) -> bool {
    let Some(wanted) = headers.get(header::IF_RANGE).and_then(|v| v.to_str().ok()) else {
        return true;
    };
    if behaviour.if_range_never_holds {
        return false;
    }
    behaviour.etag.as_deref() == Some(wanted) || behaviour.last_modified.as_deref() == Some(wanted)
}

fn throttle(b: &Behaviour) -> Option<u64> {
    b.throttle_bps.filter(|bps| *bps > 0)
}
