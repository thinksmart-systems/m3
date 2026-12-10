#![no_main]

use libfuzzer_sys::fuzz_target;
use m3_core::{edgar::parse_companyfacts_bytes, model::parse_decimal_token};

fuzz_target!(|data: &[u8]| {
    if let Ok(text) = std::str::from_utf8(data) {
        let _ = parse_decimal_token(text);
    }
    let _ = parse_companyfacts_bytes(
        data,
        "FUZZ",
        "0000000000",
        "https://data.sec.gov/api/xbrl/companyfacts/CIK0000000000.json",
        0,
    );
});
