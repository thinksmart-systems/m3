#![deny(clippy::float_arithmetic)]

use anyhow::{Context, Result, bail};
use reqwest::StatusCode;
use reqwest::blocking::{Client, Response};
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

/// SEC EDGAR Fair Access allows at most 10 requests/second; 160ms minimum spacing
/// (~6.25 req/s) keeps a conservative safety margin under clock jitter.
pub const DEFAULT_SEC_MIN_INTERVAL: Duration = Duration::from_millis(160);
pub const DEFAULT_MAX_429_RETRIES: u32 = 2;
pub const DEFAULT_RETRY_BASE_BACKOFF: Duration = Duration::from_millis(500);
pub const DEFAULT_MAX_RETRY_AFTER: Duration = Duration::from_secs(10);

/// Thread-safe minimum-interval rate limiter for SEC EDGAR Fair Access compliance.
///
/// Reserves the next eligible request slot under a mutex and releases the lock
/// before sleeping so concurrent callers serialize without holding the lock across sleeps.
pub(crate) struct SecRateLimiter {
    min_interval: Duration,
    next_allowed: Mutex<Option<Instant>>,
}

impl SecRateLimiter {
    pub(crate) const fn new(min_interval: Duration) -> Self {
        Self {
            min_interval,
            next_allowed: Mutex::new(None),
        }
    }

    pub(crate) fn acquire(&self) {
        let sleep_for = {
            let mut guard = self
                .next_allowed
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let now = Instant::now();
            match *guard {
                Some(target) if target > now => {
                    let wait = target.saturating_duration_since(now);
                    *guard = target.checked_add(self.min_interval).or(Some(target));
                    wait
                }
                _ => {
                    *guard = now.checked_add(self.min_interval).or(Some(now));
                    Duration::ZERO
                }
            }
        };
        if !sleep_for.is_zero() {
            thread::sleep(sleep_for);
        }
    }

    pub(crate) fn defer_at_least(&self, delay: Duration) {
        if delay.is_zero() {
            return;
        }
        let mut guard = self
            .next_allowed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let now = Instant::now();
        let floor = now.checked_add(delay).unwrap_or(now);
        match *guard {
            Some(existing) if existing >= floor => {}
            _ => *guard = Some(floor),
        }
    }

    #[cfg(test)]
    pub(crate) fn remaining_cooldown(&self) -> Duration {
        let guard = self
            .next_allowed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        match *guard {
            Some(target) => target.saturating_duration_since(Instant::now()),
            None => Duration::ZERO,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct RetryPolicy {
    pub(crate) max_429_retries: u32,
    pub(crate) base_backoff: Duration,
    pub(crate) max_retry_after: Duration,
}

impl RetryPolicy {
    pub(crate) const DEFAULT: Self = Self {
        max_429_retries: DEFAULT_MAX_429_RETRIES,
        base_backoff: DEFAULT_RETRY_BASE_BACKOFF,
        max_retry_after: DEFAULT_MAX_RETRY_AFTER,
    };
}

static SHARED_SEC_LIMITER: OnceLock<SecRateLimiter> = OnceLock::new();

pub(crate) fn shared_sec_limiter() -> &'static SecRateLimiter {
    SHARED_SEC_LIMITER.get_or_init(|| SecRateLimiter::new(DEFAULT_SEC_MIN_INTERVAL))
}

/// Parses an HTTP `Retry-After` delta-seconds header value (e.g., `"2"`, `"0"`).
pub(crate) fn parse_retry_after_seconds(raw: &str) -> Option<Duration> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || !trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    trimmed.parse::<u64>().ok().map(Duration::from_secs)
}

pub(crate) fn send_sec_get(client: &Client, url: &str, context_label: &str) -> Result<Response> {
    send_sec_get_with_policy(
        client,
        url,
        context_label,
        shared_sec_limiter(),
        &RetryPolicy::DEFAULT,
    )
}

pub(crate) fn send_sec_get_with_policy(
    client: &Client,
    url: &str,
    context_label: &str,
    limiter: &SecRateLimiter,
    policy: &RetryPolicy,
) -> Result<Response> {
    for attempt in 0..=policy.max_429_retries {
        limiter.acquire();
        let resp = client
            .get(url)
            .send()
            .with_context(|| format!("request {context_label}"))?;

        if resp.status().is_success() {
            return Ok(resp);
        }

        if resp.status() == StatusCode::TOO_MANY_REQUESTS {
            let retry_after_header = resp
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|v| v.to_str().ok())
                .map(str::to_owned);

            let delay = if let Some(raw_header) = retry_after_header.as_deref() {
                if let Some(server_delay) = parse_retry_after_seconds(raw_header) {
                    if server_delay > policy.max_retry_after {
                        limiter.defer_at_least(server_delay);
                        bail!(
                            "{context_label} returned HTTP 429 Too Many Requests (Retry-After {}s exceeds bounded backoff limit {}s)",
                            server_delay.as_secs(),
                            policy.max_retry_after.as_secs()
                        );
                    }
                    server_delay
                } else {
                    exponential_backoff(policy.base_backoff, attempt, policy.max_retry_after)
                }
            } else {
                exponential_backoff(policy.base_backoff, attempt, policy.max_retry_after)
            };

            limiter.defer_at_least(delay);

            if attempt == policy.max_429_retries {
                bail!(
                    "{context_label} returned HTTP 429 Too Many Requests after {} attempt(s)",
                    attempt + 1
                );
            }

            tracing::warn!(
                url,
                attempt = attempt + 1,
                max_retries = policy.max_429_retries,
                delay_ms = delay.as_millis(),
                "SEC EDGAR returned HTTP 429; backing off before retry"
            );
            if !delay.is_zero() {
                thread::sleep(delay);
            }
            continue;
        }

        bail!("{context_label} returned HTTP {}", resp.status());
    }

    bail!("{context_label} failed after exhausting HTTP 429 retries")
}

fn exponential_backoff(base: Duration, attempt: u32, cap: Duration) -> Duration {
    let shift = attempt.min(10);
    let factor = 1u32 << shift;
    base.saturating_mul(factor).min(cap)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_retry_after_seconds_handles_valid_and_invalid_values() {
        assert_eq!(parse_retry_after_seconds("0"), Some(Duration::from_secs(0)));
        assert_eq!(
            parse_retry_after_seconds(" 60 "),
            Some(Duration::from_secs(60))
        );
        assert_eq!(parse_retry_after_seconds(""), None);
        assert_eq!(parse_retry_after_seconds("-5"), None);
        assert_eq!(
            parse_retry_after_seconds("Wed, 21 Oct 2026 07:28:00 GMT"),
            None
        );
    }

    #[test]
    fn rate_limiter_enforces_minimum_spacing_across_sequential_calls() {
        let interval = Duration::from_millis(25);
        let limiter = SecRateLimiter::new(interval);
        let start = Instant::now();
        limiter.acquire();
        limiter.acquire();
        limiter.acquire();
        let elapsed = start.elapsed();
        assert!(
            elapsed >= Duration::from_millis(45),
            "3 sequential acquires with 25ms interval must take at least ~50ms, took {elapsed:?}"
        );
    }

    #[test]
    fn exponential_backoff_is_bounded_by_cap() {
        let base = Duration::from_millis(500);
        let cap = Duration::from_secs(10);
        assert_eq!(
            exponential_backoff(base, 0, cap),
            Duration::from_millis(500)
        );
        assert_eq!(exponential_backoff(base, 1, cap), Duration::from_secs(1));
        assert_eq!(exponential_backoff(base, 2, cap), Duration::from_secs(2));
        assert_eq!(exponential_backoff(base, 10, cap), cap);
    }
}
