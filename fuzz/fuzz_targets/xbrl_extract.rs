#![no_main]

use libfuzzer_sys::fuzz_target;
use m3_core::edgar::{normalize_cik, parse_companyfacts_bytes, parse_date_days};

fuzz_target!(|data: &[u8]| {
    let _ = parse_companyfacts_bytes(
        data,
        "FUZZ",
        "0000320193",
        "https://data.sec.gov/api/xbrl/companyfacts/CIK0000320193.json",
        0,
    );
    if let Ok(text) = std::str::from_utf8(data) {
        let _ = parse_date_days(text);
        let _ = normalize_cik(text);
    }
});
