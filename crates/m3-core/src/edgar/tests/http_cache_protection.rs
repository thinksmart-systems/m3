use super::super::fetch_and_extract_from_url;
use reqwest::blocking::Client;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::net::TcpListener;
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

    for (status_line, extra_headers, expected_code) in cases {
        let url = spawn_single_status_server(status_line, extra_headers);
        let err = fetch_and_extract_from_url(
            &client,
            "AAPL",
            "0000320193",
            &url,
            &cache_path,
            1_760_000_000_000,
        )
        .expect_err("non-2xx SEC response must fail");
        let msg = format!("{err:#}");
        assert!(
            msg.contains(expected_code),
            "expected diagnostic error to mention HTTP {expected_code}, got: {msg}"
        );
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
