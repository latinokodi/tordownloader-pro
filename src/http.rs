//! Shared HTTP client + retry policy.
//!
//! Standards applied (api-design-principles, data-api-observability, rust-core):
//! * exactly ONE `reqwest::Client` for the whole app (pooling + TLS sessions);
//! * retries only for idempotent reads and transient failures, bounded, with
//!   exponential backoff and a cap;
//! * the sleeper is injected so retry timing is testable without wall-clock waits.

use std::time::Duration;

use crate::error::{AppError, Result};

/// Project User-Agent (also identifies us to the debrid APIs politely).
pub fn user_agent() -> String {
    format!("TorDownloader-PRO-Rust/{}", crate::VERSION)
}

/// Build the process-wide HTTP client.
///
/// `timeout` is the per-request default; long downloads override it per request
/// (`.timeout(None)`) instead of building a second client.
pub fn build_client() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .user_agent(user_agent())
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(90))
        .gzip(true)
        .pool_max_idle_per_host(8)
        .build()
        .map_err(AppError::Http)
}

/// Build a client that ignores `HTTP(S)_PROXY`.
///
/// Used by the integration tests (a proxy in the environment must never
/// intercept the local fixture server) and available for diagnostics.
pub fn build_client_no_proxy() -> Result<reqwest::Client> {
    reqwest::Client::builder()
        .user_agent(user_agent())
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(90))
        .no_proxy()
        .build()
        .map_err(AppError::Http)
}

/// Bounded retry policy.
#[derive(Debug, Clone)]
pub struct RetryPolicy {
    pub max_attempts: u32,
    pub base_delay: Duration,
    pub max_delay: Duration,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_attempts: 4,
            base_delay: Duration::from_millis(400),
            max_delay: Duration::from_secs(8),
        }
    }
}

impl RetryPolicy {
    /// Delay before attempt `attempt` (1-based): exponential with a small
    /// deterministic jitter so parallel transfers do not stampede.
    pub fn delay_for(&self, attempt: u32, seed: u64) -> Duration {
        let exp = self
            .base_delay
            .saturating_mul(1u32 << (attempt.saturating_sub(1)).min(6));
        let jitter_ms = seed % 300;
        (exp + Duration::from_millis(jitter_ms)).min(self.max_delay)
    }
}

/// Injectable sleeper (tests record instead of waiting).
pub trait Sleeper: Send + Sync {
    fn sleep(&self, duration: Duration) -> futures_util::future::BoxFuture<'static, ()>;
}

/// Real sleeper.
pub struct TokioSleeper;

impl Sleeper for TokioSleeper {
    fn sleep(&self, duration: Duration) -> futures_util::future::BoxFuture<'static, ()> {
        Box::pin(tokio::time::sleep(duration))
    }
}

/// Run `operation` with bounded retries for retryable errors.
///
/// Non-retryable errors and cancellation return immediately; the last error is
/// propagated so callers can surface it.
pub async fn with_retry<T, F, Fut>(
    policy: &RetryPolicy,
    sleeper: &dyn Sleeper,
    mut operation: F,
) -> Result<T>
where
    F: FnMut(u32) -> Fut,
    Fut: std::future::Future<Output = Result<T>>,
{
    let mut attempt = 1;
    loop {
        match operation(attempt).await {
            Ok(value) => return Ok(value),
            Err(err) => {
                if !err.is_retryable() || attempt >= policy.max_attempts {
                    return Err(err);
                }
                let delay = policy.delay_for(attempt, u64::from(attempt) * 977);
                tracing::debug!(
                    attempt,
                    delay_ms = delay.as_millis() as u64,
                    error = %err,
                    "reintentando tras error transitorio"
                );
                sleeper.sleep(delay).await;
                attempt += 1;
            }
        }
    }
}

/// Map an HTTP status to a typed provider error.
pub fn api_error(provider: &'static str, status: u16, body: &str) -> AppError {
    let message = summarise_body(body);
    AppError::Api {
        provider,
        status,
        message,
    }
}

/// Keep provider error bodies useful but bounded and single-line.
fn summarise_body(body: &str) -> String {
    let flat = body.split_whitespace().collect::<Vec<_>>().join(" ");
    let truncated: String = flat.chars().take(300).collect();
    if truncated.is_empty() {
        "respuesta sin detalle".to_string()
    } else {
        truncated
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    struct RecordingSleeper {
        slept: Mutex<Vec<Duration>>,
    }

    impl Sleeper for RecordingSleeper {
        fn sleep(&self, duration: Duration) -> futures_util::future::BoxFuture<'static, ()> {
            self.slept.lock().unwrap().push(duration);
            Box::pin(async {})
        }
    }

    #[tokio::test]
    async fn retries_transient_then_succeeds() {
        let attempts = Arc::new(AtomicU32::new(0));
        let sleeper = RecordingSleeper::default();
        let policy = RetryPolicy {
            max_attempts: 4,
            base_delay: Duration::from_millis(10),
            max_delay: Duration::from_millis(100),
        };

        let counter = attempts.clone();
        let result: Result<&'static str> = with_retry(&policy, &sleeper, move |attempt| {
            let counter = counter.clone();
            async move {
                counter.fetch_add(1, Ordering::SeqCst);
                if attempt < 3 {
                    Err(AppError::Api {
                        provider: "test",
                        status: 503,
                        message: "unavailable".into(),
                    })
                } else {
                    Ok("ok")
                }
            }
        })
        .await;

        assert_eq!(result.unwrap(), "ok");
        assert_eq!(attempts.load(Ordering::SeqCst), 3);
        assert_eq!(sleeper.slept.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn does_not_retry_permanent_errors() {
        let attempts = Arc::new(AtomicU32::new(0));
        let sleeper = RecordingSleeper::default();
        let policy = RetryPolicy::default();
        let counter = attempts.clone();

        let result: Result<()> = with_retry(&policy, &sleeper, move |_| {
            let counter = counter.clone();
            async move {
                counter.fetch_add(1, Ordering::SeqCst);
                Err(AppError::Api {
                    provider: "test",
                    status: 404,
                    message: "gone".into(),
                })
            }
        })
        .await;

        assert!(result.is_err());
        assert_eq!(
            attempts.load(Ordering::SeqCst),
            1,
            "404 must not be retried"
        );
    }

    #[tokio::test]
    async fn respects_max_attempts() {
        let sleeper = RecordingSleeper::default();
        let policy = RetryPolicy {
            max_attempts: 3,
            base_delay: Duration::from_millis(1),
            max_delay: Duration::from_millis(5),
        };
        let attempts = Arc::new(AtomicU32::new(0));
        let counter = attempts.clone();

        let result: Result<()> = with_retry(&policy, &sleeper, move |_| {
            let counter = counter.clone();
            async move {
                counter.fetch_add(1, Ordering::SeqCst);
                Err(AppError::Api {
                    provider: "test",
                    status: 500,
                    message: "boom".into(),
                })
            }
        })
        .await;

        assert!(result.is_err());
        assert_eq!(attempts.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn backoff_is_exponential_and_capped() {
        let policy = RetryPolicy {
            max_attempts: 8,
            base_delay: Duration::from_millis(100),
            max_delay: Duration::from_millis(1500),
        };
        let first = policy.delay_for(1, 0);
        let third = policy.delay_for(3, 0);
        assert!(third > first);
        let late = policy.delay_for(8, 0);
        assert!(late <= policy.max_delay);
    }

    #[test]
    fn error_body_is_bounded_and_single_line() {
        let body = format!("line1\nline2 {}", "x".repeat(1000));
        let msg = summarise_body(&body);
        assert!(!msg.contains('\n'));
        assert!(msg.chars().count() <= 300);
    }
}
