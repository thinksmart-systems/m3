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

#[derive(Default)]
struct LimiterState {
    next_slot: Option<Instant>,
    cooldown_until: Option<Instant>,
}

/// Thread-safe minimum-interval rate limiter for SEC EDGAR Fair Access compliance.
///
/// Revalidates both minimum inter-request spacing and any server-requested cooldown
/// after waking from sleep so queued concurrent callers can never bypass a 429
/// `Retry-After` window recorded while they were waiting.
pub struct SecRateLimiter {
    min_interval: Duration,
    state: Mutex<LimiterState>,
}

impl SecRateLimiter {
    pub const fn new(min_interval: Duration) -> Self {
        Self {
            min_interval,
            state: Mutex::new(LimiterState {
                next_slot: None,
                cooldown_until: None,
            }),
        }
    }

    pub fn acquire(&self) {
        loop {
            let sleep_for = {
                let mut guard = self
                    .state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let now = Instant::now();
                let earliest = match (guard.next_slot, guard.cooldown_until) {
                    (Some(slot), Some(cooldown)) => Some(slot.max(cooldown)),
                    (slot, cooldown) => slot.or(cooldown),
                };
                match earliest {
                    Some(target) if target > now => target.saturating_duration_since(now),
                    _ => {
                        guard.next_slot = now.checked_add(self.min_interval).or(Some(now));
                        return;
                    }
                }
            };
            thread::sleep(sleep_for);
        }
    }

    pub fn defer_at_least(&self, delay: Duration) {
        if delay.is_zero() {
            return;
        }
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let now = Instant::now();
        let floor = now.checked_add(delay).unwrap_or(now);
        match guard.cooldown_until {
            Some(existing) if existing >= floor => {}
            _ => guard.cooldown_until = Some(floor),
        }
    }

    /// Returns the remaining duration before the next request slot or active cooldown expires.
    pub fn remaining_cooldown(&self) -> Duration {
        let guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let earliest = match (guard.next_slot, guard.cooldown_until) {
            (Some(slot), Some(cooldown)) => Some(slot.max(cooldown)),
            (slot, cooldown) => slot.or(cooldown),
        };
        match earliest {
            Some(target) => target.saturating_duration_since(Instant::now()),
            None => Duration::ZERO,
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct RetryPolicy {
    pub max_429_retries: u32,
    pub base_backoff: Duration,
    pub max_retry_after: Duration,
}

impl RetryPolicy {
    pub const DEFAULT: Self = Self {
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

    #[test]
    fn queued_acquire_rechecks_cooldown_recorded_while_sleeping() {
        use std::sync::{Arc, Barrier};

        // Use a wide initial spacing window (250ms) so loaded CI runners never let
        // the waiter finish its initial sleep before the main thread records the 429 cooldown.
        let limiter = Arc::new(SecRateLimiter::new(Duration::from_millis(250)));
        // Consume the initial immediate slot so the next caller sleeps for 250ms.
        limiter.acquire();

        let barrier = Arc::new(Barrier::new(2));
        let limiter_bg = Arc::clone(&limiter);
        let barrier_bg = Arc::clone(&barrier);
        let waiter = thread::spawn(move || {
            barrier_bg.wait();
            limiter_bg.acquire();
            Instant::now()
        });

        barrier.wait();
        // While the waiter is sleeping for the 250ms spacing slot, record a 500ms 429 cooldown.
        thread::sleep(Duration::from_millis(20));
        let cooldown_started = Instant::now();
        limiter.defer_at_least(Duration::from_millis(500));

        let completed_at = waiter.join().expect("waiter thread must not panic");
        let after_cooldown = completed_at.saturating_duration_since(cooldown_started);
        assert!(
            after_cooldown >= Duration::from_millis(450),
            "queued acquire must respect 500ms cooldown added while sleeping, returned {after_cooldown:?} after cooldown start"
        );
    }
}
