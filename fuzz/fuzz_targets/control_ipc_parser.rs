#![no_main]

use libfuzzer_sys::fuzz_target;
use m3_core::app_control::{AppControlRequest, AppControlResponse};

fuzz_target!(|data: &[u8]| {
    let _ = serde_json::from_slice::<AppControlRequest>(data);
    let _ = serde_json::from_slice::<AppControlResponse>(data);
});
