#![allow(clippy::expect_used)]

//! Deterministic Simulation Testing (DST) suite for SEC EDGAR ingestion resilience.
//!
//! Drives seeded sequences of HTTP `200 OK` (valid XBRL JSON), `200 OK` (corrupt/truncated body),
//! `429 Too Many Requests` (with bounded `Retry-After` or exponential backoff), and
//! `500 Internal Server Error` through [`SecRateLimiter`] and atomic cache writes (`atomic_io`),
//! asserting across all seeds:
//! 1. **Cache integrity**: on-disk cache always parses as valid JSON matching the latest successful
//!    `200 OK` valid payload (never corrupted, truncated, or clobbered by 429/500/corrupt bodies),
//!    with zero orphan `.tmp` files left behind.
//! 2. **Rate-limit monotonicity**: observed request timestamps are monotonically non-decreasing
//!    and respect the limiter's minimum inter-request spacing.
//! 3. **Determinism**: re-running the same seed produces identical outcome sequences and final
//!    cache SHA-256 digests.

use m3_core::edgar::{
    fetch_and_extract_from_url_with_policy,
    rate_limit::{RetryPolicy, SecRateLimiter},
};
use m3_core::store::write_atomic;
use reqwest::blocking::Client;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};
use std::thread;
use std::time::{Duration, Instant};

/// Deterministic SplitMix64 PRNG so every DST seed is 100% reproducible with zero extra deps.
struct SplitMix64(u64);

impl SplitMix64 {
    const fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SimFault {
    Valid200 { revenue_billions: u64 },
    CorruptBody200,
    RateLimited429RetryZero,
    RateLimited429Backoff,
    ServerError500,
}

fn valid_xbrl_payload(revenue_billions: u64) -> String {
    let rev = revenue_billions * 1_000_000_000;
    format!(
        r#"{{"entityName":"Simulated Corp {revenue_billions}","facts":{{"us-gaap":{{"Revenues":{{"units":{{"USD":[{{"start":"2023-01-01","end":"2023-12-31","val":{rev},"form":"10-K","filed":"2024-02-01"}}]}}}},"GrossProfit":{{"units":{{"USD":[{{"start":"2023-01-01","end":"2023-12-31","val":100000000000,"form":"10-K","filed":"2024-02-01"}}]}}}},"OperatingIncomeLoss":{{"units":{{"USD":[{{"start":"2023-01-01","end":"2023-12-31","val":70000000000,"form":"10-K","filed":"2024-02-01"}}]}}}},"NetCashProvidedByUsedInOperatingActivities":{{"units":{{"USD":[{{"start":"2023-01-01","end":"2023-12-31","val":65000000000,"form":"10-K","filed":"2024-02-01"}}]}}}},"PaymentsToAcquirePropertyPlantAndEquipment":{{"units":{{"USD":[{{"start":"2023-01-01","end":"2023-12-31","val":8000000000,"form":"10-K","filed":"2024-02-01"}}]}}}},"CashCashEquivalentsAndShortTermInvestments":{{"units":{{"USD":[{{"end":"2023-12-31","val":50000000000,"form":"10-K","filed":"2024-02-01"}}]}}}},"StockholdersEquity":{{"units":{{"USD":[{{"end":"2023-12-31","val":60000000000,"form":"10-K","filed":"2024-02-01"}}]}}}},"WeightedAverageNumberOfDilutedSharesOutstanding":{{"units":{{"shares":[{{"start":"2023-01-01","end":"2023-12-31","val":10000000000,"form":"10-K","filed":"2024-02-01"}}]}}}}}}}}}}"#
    )
}

fn generate_fault_queue(seed: u64, steps: usize) -> Vec<SimFault> {
    let mut rng = SplitMix64::new(seed);
    let mut out = Vec::with_capacity(steps);
    for step in 0..steps {
        let fault = match rng.next_u64() % 5 {
            0 => SimFault::Valid200 {
                revenue_billions: 100 + (step as u64) * 10 + (seed % 7),
            },
            1 => SimFault::CorruptBody200,
            2 => SimFault::RateLimited429RetryZero,
            3 => SimFault::RateLimited429Backoff,
            _ => SimFault::ServerError500,
        };
        out.push(fault);
    }
    out
}

fn fault_to_http(fault: SimFault) -> (&'static str, &'static str, String) {
    match fault {
        SimFault::Valid200 { revenue_billions } => {
            ("200 OK", "", valid_xbrl_payload(revenue_billions))
        }
        SimFault::CorruptBody200 => (
            "200 OK",
            "",
            r#"{"entityName":"Truncated","facts":{"us-gaap":{"Revenues":"#.to_owned(),
        ),
        SimFault::RateLimited429RetryZero => (
            "429 Too Many Requests",
            "Retry-After: 0\r\n",
            r#"{"error":"rate limited"}"#.to_owned(),
        ),
        SimFault::RateLimited429Backoff => (
            "429 Too Many Requests",
            "",
            r#"{"error":"rate limited backoff"}"#.to_owned(),
        ),
        SimFault::ServerError500 => (
            "500 Internal Server Error",
            "",
            r#"{"error":"upstream 500"}"#.to_owned(),
        ),
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

struct SeedRunResult {
    outcomes: Vec<bool>,
    final_cache_sha256: String,
    request_timestamps: Vec<Instant>,
}

fn run_seeded_simulation(seed: u64, min_interval: Duration) -> SeedRunResult {
    let dir = std::env::temp_dir().join(format!(
        "m3_dst_edgar_{seed}_{}_{}",
        std::process::id(),
        m3_core::store::now_ms()
    ));
    std::fs::create_dir_all(&dir).expect("create DST temp dir");
    let cache_path = dir.join("CIK0000320193.json");

    // Seed an initial valid baseline cache via atomic_io::write_atomic.
    let baseline_payload = valid_xbrl_payload(50);
    write_atomic(&cache_path, baseline_payload.as_bytes()).expect("write baseline cache");
    let mut expected_cache_bytes = baseline_payload.into_bytes();

    // Build a deterministic sequence of 10 faults (enough to cover retries + multiple fetches).
    let faults = generate_fault_queue(seed, 10);
    let total_faults = faults.len();
    let served = Arc::new(AtomicUsize::new(0));
    let timestamps: Arc<Mutex<Vec<Instant>>> = Arc::new(Mutex::new(Vec::new()));

    let listener = TcpListener::bind("127.0.0.1:0").expect("bind DST mock server");
    let addr = listener.local_addr().expect("DST mock local_addr");
    let served_srv = Arc::clone(&served);
    let ts_srv = Arc::clone(&timestamps);

    let server_handle = thread::spawn(move || {
        for fault in faults {
            let Ok((mut stream, _)) = listener.accept() else {
                break;
            };
            ts_srv.lock().expect("lock timestamps").push(Instant::now());
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut req_buf = [0u8; 2048];
            let _ = stream.read(&mut req_buf);
            let (status, headers, body) = fault_to_http(fault);
            let response = format!(
                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{headers}Connection: close\r\n\r\n{body}",
                body.len()
            );
            // Increment before writing response so the client observes updated count upon return.
            served_srv.fetch_add(1, Ordering::SeqCst);
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.flush();
        }
    });

    let client = Client::builder()
        .timeout(Duration::from_secs(5))
        .user_agent("M3DstTest/0.1 (contact: test@thinksmart.systems)")
        .build()
        .expect("build DST reqwest client");
    let limiter = SecRateLimiter::new(min_interval);
    let policy = RetryPolicy {
        max_429_retries: 1,
        base_backoff: Duration::from_millis(4),
        max_retry_after: Duration::from_millis(50),
    };
    let url = format!("http://{addr}/api/xbrl/companyfacts/CIK0000320193.json");

    let mut outcomes = Vec::new();
    while served.load(Ordering::SeqCst) < total_faults {
        let res = fetch_and_extract_from_url_with_policy(
            &client,
            "AAPL",
            "0000320193",
            &url,
            &cache_path,
            1_760_000_000_000,
            &limiter,
            &policy,
        );
        let disk_bytes = std::fs::read(&cache_path).expect("cache file must always exist");
        match res {
            Ok(summary) => {
                outcomes.push(true);
                assert!(
                    summary.entity_name.starts_with("Simulated Corp "),
                    "seed {seed}: unexpected entity_name {}",
                    summary.entity_name
                );
                let parsed: serde_json::Value =
                    serde_json::from_slice(&disk_bytes).expect("cached bytes must be valid JSON");
                assert_eq!(
                    parsed.get("entityName").and_then(serde_json::Value::as_str),
                    Some(summary.entity_name.as_str())
                );
                expected_cache_bytes = disk_bytes;
            }
            Err(_) => {
                outcomes.push(false);
                assert_eq!(
                    disk_bytes, expected_cache_bytes,
                    "seed {seed}: failed/corrupt/429/500 fetch must never alter committed cache"
                );
            }
        }
        // Assert zero orphan temp files after every step.
        let stray_tmps: Vec<_> = std::fs::read_dir(&dir)
            .expect("read DST dir")
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp"))
            .collect();
        assert!(
            stray_tmps.is_empty(),
            "seed {seed}: orphan temp files left after step: {stray_tmps:?}"
        );
    }

    server_handle.join().expect("DST server thread join");
    let final_cache_sha256 = sha256_hex(&expected_cache_bytes);
    let _ = std::fs::remove_dir_all(&dir);

    let request_timestamps = timestamps.lock().expect("lock timestamps").clone();
    SeedRunResult {
        outcomes,
        final_cache_sha256,
        request_timestamps,
    }
}

#[test]
fn dst_edgar_resilience_preserves_cache_and_rate_limit_monotonicity_across_seeds() {
    let min_interval = Duration::from_millis(8);

    for seed in 1..=12u64 {
        let run = run_seeded_simulation(seed, min_interval);
        assert!(
            !run.outcomes.is_empty(),
            "seed {seed} must execute at least one fetch"
        );
        let n = run.request_timestamps.len();
        assert!(n > 0, "seed {seed} must observe server requests");

        // Assert strict monotonicity across all observed request arrivals.
        for pair in run.request_timestamps.windows(2) {
            assert!(
                pair[1] >= pair[0],
                "seed {seed}: request timestamps must be monotonically non-decreasing"
            );
        }

        // Across N >= 3 requests, total span must reflect the minimum inter-request spacing
        // (allowing 1 slot of jitter for the first request's TCP accept latency).
        if n >= 3 {
            let total_span =
                run.request_timestamps[n - 1].saturating_duration_since(run.request_timestamps[0]);
            let min_expected_span = min_interval.saturating_mul((n - 2) as u32);
            assert!(
                total_span >= min_expected_span,
                "seed {seed}: SecRateLimiter aggregate pacing violated across {n} requests: span={total_span:?} < expected={min_expected_span:?}"
            );
        }
    }
}

#[test]
fn dst_edgar_resilience_is_reproducible_for_identical_seed() {
    let min_interval = Duration::from_millis(4);
    let run_a = run_seeded_simulation(42, min_interval);
    let run_b = run_seeded_simulation(42, min_interval);
    assert_eq!(run_a.outcomes, run_b.outcomes);
    assert_eq!(run_a.final_cache_sha256, run_b.final_cache_sha256);
}
