#![no_main]

use libfuzzer_sys::fuzz_target;
use m3_core::m3_fs::{DossierDraftPatch, LakeQueryRequest, validate_mnt_m3_path};

fuzz_target!(|data: &[u8]| {
    let _ = serde_json::from_slice::<LakeQueryRequest>(data);
    let _ = serde_json::from_slice::<DossierDraftPatch>(data);
    if let Ok(text) = std::str::from_utf8(data) {
        let _ = validate_mnt_m3_path(text);
    }
});
