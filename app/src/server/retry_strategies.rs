use std::future::Future;
use std::time::Duration;

use anyhow::{anyhow, Result};
use cuteui::r#async::Timer;
use cuteui::{duration_with_jitter, RetryOption};

use crate::server::server_api::presigned_upload::HttpStatusError;

/// For a periodic poll, it's fine to wait for longer period of time between retries. However, we don't want this to be so
/// long that it's around the same as the overall periodic poll interval.
pub const PERIODIC_POLL_RETRY_STRATEGY: RetryOption = RetryOption::exponential(
    Duration::from_secs(2), /* interval */
    2.,                     /* exponential factor */
    3,                      /* max retry count */
)
.with_jitter(0.2 /* max_jitter_percentage */);

/// When there's an out-of-band request for a periodic poll, we want to retry quickly, because the UI is depending on the
/// request succeeding in a timely way. These are things like loading all object updates upon startup, checking the team
/// metadata when we visit the team page, etc.
pub const OUT_OF_BAND_REQUEST_RETRY_STRATEGY: RetryOption = RetryOption::exponential(
    Duration::from_millis(100), /* interval */
    5.,                         /* exponential factor */
    3,                          /* max retry count */
)
.with_jitter(0.5 /* max_jitter_percentage */);

/// Classify an HTTP-backed error as transient (worth retrying) or permanent (fail fast).
///
/// Transient: 5xx responses, 408, 429, or any error whose chain does not carry an
/// [`HttpStatusError`] (connection reset, timeout, DNS failure, etc.).
/// Permanent: other 4xx responses (bad signature, 404, 403, etc.).
pub(crate) fn is_transient_http_error(e: &anyhow::Error) -> bool {
    // Callers typically wrap an `HttpStatusError` cause with a `.context(...)` message for
    // human-friendly Display, so the typed error sits somewhere in the chain rather than as
    // the top-level error object — walk the chain.
    for cause in e.chain() {
        if let Some(http_err) = cause.downcast_ref::<HttpStatusError>() {
            return is_transient_status(http_err.status);
        }
    }
    true
}

fn is_transient_status(status: u16) -> bool {
    matches!(status, 408 | 429 | 500..=599)
}

#[allow(dead_code)]
pub(crate) const MAX_ATTEMPTS: usize = 3;

#[allow(dead_code)]
const INITIAL_BACKOFF: Duration = Duration::from_millis(500);

#[allow(dead_code)]
const BACKOFF_FACTOR: f32 = 2.0;

#[allow(dead_code)]
const BACKOFF_JITTER: f32 = 0.3;

#[allow(dead_code)]
pub(crate) async fn with_bounded_retry<T, F, Fut>(operation: &str, mut attempt_fn: F) -> Result<T>
where
    F: FnMut() -> Fut,
    Fut: Future<Output = Result<T>>,
{
    let mut delay = INITIAL_BACKOFF;
    for attempt in 1..=MAX_ATTEMPTS {
        match attempt_fn().await {
            Ok(value) => return Ok(value),
            Err(e) if attempt >= MAX_ATTEMPTS || !is_transient_http_error(&e) => return Err(e),
            Err(e) => {
                log::warn!("{operation}: attempt {attempt}/{MAX_ATTEMPTS} failed, retrying: {e:#}");
                Timer::after(duration_with_jitter(delay, BACKOFF_JITTER)).await;
                delay = delay.mul_f32(BACKOFF_FACTOR);
            }
        }
    }
    Err(anyhow!(
        "retry loop exhausted without attempting operation (MAX_ATTEMPTS={MAX_ATTEMPTS})"
    ))
}
