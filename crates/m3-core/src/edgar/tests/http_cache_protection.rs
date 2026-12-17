use super::super::{
    fetch_and_extract_from_url_with_policy,
    rate_limit::{RetryPolicy, SecRateLimiter},
};
use reqwest::blocking::Client;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use std::thread;
use std::time::Duration;

fn spawn_single_status_server(status_line: &'static str, extra_headers: &'static str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback mock HTTP server");
    let addr = listener.local_addr().expect("mock server local_addr");
    thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut req_buf = [0u8; 2048];
            let _ = stream.read(&mut req_buf);
            let body = format!("{{\"error\":\"{status_line}\"}}");
            let response = format!(
                "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{extra_headers}Connection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
            let _ = stream.flush();
        }
    });
    format!("http://{addr}/api/xbrl/companyfacts/CIK0000320193.json")
}

#[test]
fn http_403_429_451_fail_diagnostically_without_clobbering_existing_cache() {
    let dir = std::env::temp_dir().join(format!(
        "m3_edgar_http_cache_guard_{}_{}",
        std::process::id(),
        crate::store::now_ms()
    ));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let cache_path = dir.join("CIK0000320193.json");
    let original_bytes = br#"{"entityName":"Apple Inc.","facts":{"us-gaap":{}}}"#;
    std::fs::write(&cache_path, original_bytes).expect("seed historical cache");
    let original_sha = hex::encode(Sha256::digest(original_bytes));

    let client = Client::builder()
        .timeout(Duration::from_secs(5))
        .user_agent("M3Test/0.1 (contact: test@thinksmart.systems)")
        .build()
        .expect("build reqwest client");

    let cases: [(&str, &str, &str); 3] = [
        ("403 Forbidden", "", "403"),
        ("429 Too Many Requests", "Retry-After: 60\r\n", "429"),
        ("451 Unavailable For Legal Reasons", "", "451"),
    ];

    let policy = RetryPolicy {
        max_429_retries: 2,
        base_backoff: Duration::from_millis(5),
        max_retry_after: Duration::from_secs(10),
    };

    for (status_line, extra_headers, expected_code) in cases {
        let limiter = SecRateLimiter::new(Duration::from_millis(5));
        let url = spawn_single_status_server(status_line, extra_headers);
        let err = fetch_and_extract_from_url_with_policy(
            &client,
            "AAPL",
            "0000320193",
            &url,
            &cache_path,
            1_760_000_000_000,
            &limiter,
            &policy,
        )
        .expect_err("non-2xx SEC response must fail");
        let msg = format!("{err:#}");
        assert!(
            msg.contains(expected_code),
            "expected diagnostic error to mention HTTP {expected_code}, got: {msg}"
        );
        if expected_code == "429" {
            assert!(
                limiter.remaining_cooldown() >= Duration::from_secs(55),
                "over-limit Retry-After: 60 must preserve full server cooldown in shared limiter, got {:?}",
                limiter.remaining_cooldown()
            );
        }
        let after_bytes = std::fs::read(&cache_path).expect("read cache after failed fetch");
        assert_eq!(
            after_bytes.as_slice(),
            original_bytes.as_slice(),
            "HTTP {expected_code} must never clobber or truncate existing cache"
        );
        assert_eq!(hex::encode(Sha256::digest(&after_bytes)), original_sha);
    }

    let _ = std::fs::remove_dir_all(&dir);
}

fn spawn_sequence_server(
    responses: Vec<(&'static str, &'static str, &'static str)>,
) -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind loopback mock HTTP server");
    let addr = listener.local_addr().expect("mock server local_addr");
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_clone = Arc::clone(&hits);
    thread::spawn(move || {
        for (status_line, extra_headers, body) in responses {
            if let Ok((mut stream, _)) = listener.accept() {
                hits_clone.fetch_add(1, Ordering::SeqCst);
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut req_buf = [0u8; 2048];
                let _ = stream.read(&mut req_buf);
                let response = format!(
                    "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{extra_headers}Connection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes());
                let _ = stream.flush();
            }
        }
    });
    (
        format!("http://{addr}/api/xbrl/companyfacts/CIK0000320193.json"),
        hits,
    )
}

#[test]
fn http_429_retries_with_retry_after_and_succeeds() {
    let dir = std::env::temp_dir().join(format!(
        "m3_edgar_http_429_retry_ok_{}_{}",
        std::process::id(),
        crate::store::now_ms()
    ));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let cache_path = dir.join("CIK0000320193.json");

    let valid_body = r#"{"entityName":"Apple Inc.","facts":{"us-gaap":{"Revenues":{"units":{"USD":[{"start":"2023-01-01","end":"2023-12-31","val":383285000000,"form":"10-K","filed":"2024-02-01"}]}},"GrossProfit":{"units":{"USD":[{"start":"2023-01-01","end":"2023-12-31","val":169148000000,"form":"10-K","filed":"2024-02-01"}]}},"OperatingIncomeLoss":{"units":{"USD":[{"start":"2023-01-01","end":"2023-12-31","val":114301000000,"form":"10-K","filed":"2024-02-01"}]}},"NetCashProvidedByUsedInOperatingActivities":{"units":{"USD":[{"start":"2023-01-01","end":"2023-12-31","val":110543000000,"form":"10-K","filed":"2024-02-01"}]}},"PaymentsToAcquirePropertyPlantAndEquipment":{"units":{"USD":[{"start":"2023-01-01","end":"2023-12-31","val":10959000000,"form":"10-K","filed":"2024-02-01"}]}},"CashCashEquivalentsAndShortTermInvestments":{"units":{"USD":[{"end":"2023-12-31","val":61555000000,"form":"10-K","filed":"2024-02-01"}]}},"StockholdersEquity":{"units":{"USD":[{"end":"2023-12-31","val":62146000000,"form":"10-K","filed":"2024-02-01"}]}},"WeightedAverageNumberOfDilutedSharesOutstanding":{"units":{"shares":[{"start":"2023-01-01","end":"2023-12-31","val":15812547000,"form":"10-K","filed":"2024-02-01"}]}}}}}"#;
    let (url, hits) = spawn_sequence_server(vec![
        (
            "429 Too Many Requests",
            "Retry-After: 0\r\n",
            r#"{"error":"rate limited"}"#,
        ),
        ("200 OK", "", valid_body),
    ]);

    let client = Client::builder()
        .timeout(Duration::from_secs(5))
        .user_agent("M3Test/0.1 (contact: test@thinksmart.systems)")
        .build()
        .expect("build reqwest client");
    let limiter = SecRateLimiter::new(Duration::from_millis(5));
    let policy = RetryPolicy {
        max_429_retries: 2,
        base_backoff: Duration::from_millis(5),
        max_retry_after: Duration::from_secs(2),
    };

    let summary = fetch_and_extract_from_url_with_policy(
        &client,
        "AAPL",
        "0000320193",
        &url,
        &cache_path,
        1_760_000_000_000,
        &limiter,
        &policy,
    )
    .expect("429 followed by 200 must succeed");

    assert_eq!(hits.load(Ordering::SeqCst), 2);
    assert_eq!(summary.entity_name, "Apple Inc.");
    assert_eq!(
        std::fs::read(&cache_path).expect("read cached bytes"),
        valid_body.as_bytes()
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn http_429_exhausted_retries_preserves_existing_cache() {
    let dir = std::env::temp_dir().join(format!(
        "m3_edgar_http_429_exhausted_{}_{}",
        std::process::id(),
        crate::store::now_ms()
    ));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    let cache_path = dir.join("CIK0000320193.json");
    let original_bytes = br#"{"entityName":"Apple Inc.","facts":{"us-gaap":{}}}"#;
    std::fs::write(&cache_path, original_bytes).expect("seed historical cache");
    let original_sha = hex::encode(Sha256::digest(original_bytes));

    let (url, hits) = spawn_sequence_server(vec![
        ("429 Too Many Requests", "", r#"{"error":"rate limited 1"}"#),
        ("429 Too Many Requests", "", r#"{"error":"rate limited 2"}"#),
        ("429 Too Many Requests", "", r#"{"error":"rate limited 3"}"#),
    ]);

    let client = Client::builder()
        .timeout(Duration::from_secs(5))
        .user_agent("M3Test/0.1 (contact: test@thinksmart.systems)")
        .build()
        .expect("build reqwest client");
    let limiter = SecRateLimiter::new(Duration::from_millis(5));
    let policy = RetryPolicy {
        max_429_retries: 2,
        base_backoff: Duration::from_millis(5),
        max_retry_after: Duration::from_millis(50),
    };

    let err = fetch_and_extract_from_url_with_policy(
        &client,
        "AAPL",
        "0000320193",
        &url,
        &cache_path,
        1_760_000_000_000,
        &limiter,
        &policy,
    )
    .expect_err("persistent 429 must fail after bounded retries");

    let msg = format!("{err:#}");
    assert!(msg.contains("429"), "expected HTTP 429 in error: {msg}");
    assert_eq!(hits.load(Ordering::SeqCst), 3);
    assert!(
        limiter.remaining_cooldown() > Duration::from_millis(5),
        "terminal 429 must record final cooldown in limiter before returning, got {:?}",
        limiter.remaining_cooldown()
    );
    let after_bytes = std::fs::read(&cache_path).expect("read cache after 429 exhaustion");
    assert_eq!(after_bytes.as_slice(), original_bytes.as_slice());
    assert_eq!(hex::encode(Sha256::digest(&after_bytes)), original_sha);

    let _ = std::fs::remove_dir_all(&dir);
}

mod hex {
    pub fn encode(bytes: impl AsRef<[u8]>) -> String {
        let mut out = String::with_capacity(bytes.as_ref().len() * 2);
        for b in bytes.as_ref() {
            use std::fmt::Write as _;
            let _ = write!(&mut out, "{b:02x}");
        }
        out
    }
}
