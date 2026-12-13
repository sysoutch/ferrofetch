//! The response body stream, with throttling and mid-body connection drops.

use std::io;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Body;
use futures::stream;

use crate::state::InFlight;

/// Largest piece written per step when not throttled.
const CHUNK: usize = 16 * 1024;
/// Throttled servers emit about this many pieces per second to keep the rate smooth.
const THROTTLE_STEPS_PER_SEC: u64 = 10;
/// Pause before aborting so the bytes already queued reach the client first;
/// without it the abort can beat the response headers and the client sees no partial data.
const DROP_FLUSH_DELAY: Duration = Duration::from_millis(100);

pub struct BodyPlan {
    pub bytes: Arc<Vec<u8>>,
    pub start: usize,
    /// Exclusive end.
    pub end: usize,
    pub throttle_bps: Option<u64>,
    pub drop_after: Option<u64>,
    /// Counts served bytes, and ends the in-flight mark when the stream is dropped.
    pub guard: InFlight,
}

pub fn make_body(plan: BodyPlan) -> Body {
    let step = match plan.throttle_bps {
        Some(bps) => ((bps / THROTTLE_STEPS_PER_SEC).max(1) as usize).min(CHUNK),
        None => CHUNK,
    };
    struct State {
        plan: BodyPlan,
        pos: usize,
        sent: u64,
        /// Size of the piece sent last, which sets how long to wait before the next one.
        last: usize,
    }
    let state = State { pos: plan.start, plan, sent: 0, last: 0 };
    let s = stream::unfold(state, move |mut st| async move {
        if st.pos >= st.plan.end {
            return None; // dropping `st` ends the in-flight mark
        }
        let mut n = step.min(st.plan.end - st.pos);
        if let Some(limit) = st.plan.drop_after {
            if st.sent >= limit {
                tokio::time::sleep(DROP_FLUSH_DELAY).await;
                let err = io::Error::new(io::ErrorKind::ConnectionAborted, "test server drop");
                return Some((Err(err), State { pos: st.plan.end, ..st }));
            }
            n = n.min((limit - st.sent) as usize);
        }
        // Wait after a piece rather than before it, so the first bytes arrive at once.
        if let (Some(bps), true) = (st.plan.throttle_bps, st.last > 0) {
            tokio::time::sleep(Duration::from_secs_f64(st.last as f64 / bps as f64)).await;
        }
        let chunk = bytes::Bytes::copy_from_slice(&st.plan.bytes[st.pos..st.pos + n]);
        st.plan.guard.add_served(n as u64);
        st.pos += n;
        st.sent += n as u64;
        st.last = n;
        Some((Ok::<_, io::Error>(chunk), st))
    });
    Body::from_stream(s)
}
