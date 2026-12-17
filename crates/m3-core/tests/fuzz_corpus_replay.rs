use m3_core::{edgar::parse_companyfacts_bytes, model::parse_decimal_token};
use rust_decimal::Decimal;
use std::fs;
use std::path::PathBuf;

fn corpus_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("fuzz")
        .join("corpus")
        .join("decimal_parser")
}

#[test]
fn replay_decimal_parser_fuzz_corpus_without_panics() {
    let dir = corpus_dir();
    let mut entries: Vec<PathBuf> = fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("failed to read fuzz corpus {}: {e}", dir.display()))
        .map(|entry| entry.expect("dir entry").path())
        .filter(|path| path.is_file())
        .collect();
    entries.sort();

    assert!(
        entries.len() >= 10,
        "expected at least 10 deterministic fuzz corpus seeds in {}, found {}",
        dir.display(),
        entries.len()
    );

    let mut valid_decimal_hits = 0usize;
    let mut valid_companyfacts_hits = 0usize;

    for path in &entries {
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .expect("UTF-8 seed filename");
        let bytes = fs::read(path)
            .unwrap_or_else(|e| panic!("failed to read fuzz seed {}: {e}", path.display()));

        if let Ok(text) = std::str::from_utf8(&bytes) {
            let decimal_res = parse_decimal_token(text);
            if name.starts_with("valid_") {
                let parsed = decimal_res
                    .unwrap_or_else(|e| panic!("expected valid decimal seed {name} to parse: {e}"));
                if name == "valid_zero.txt" {
                    assert_eq!(parsed, Decimal::ZERO);
                }
                valid_decimal_hits += 1;
            } else if name.starts_with("malformed_") {
                assert!(
                    decimal_res.is_err(),
                    "expected malformed seed {name} to be rejected by parse_decimal_token"
                );
            }
        }

        let facts_res = parse_companyfacts_bytes(
            &bytes,
            "FUZZ",
            "0000320193",
            "https://data.sec.gov/api/xbrl/companyfacts/CIK0000320193.json",
            0,
        );
        if name == "companyfacts_minimal.json" {
            let summary = facts_res
                .unwrap_or_else(|e| panic!("expected {name} to parse as valid companyfacts: {e}"));
            assert_eq!(summary.entity_name, "Corpus Test Corp");
            valid_companyfacts_hits += 1;
        } else if name == "companyfacts_malformed.json" {
            assert!(
                facts_res.is_err(),
                "expected malformed JSON seed {name} to fail parse_companyfacts_bytes"
            );
        }
    }

    assert!(
        valid_decimal_hits >= 4,
        "expected >= 4 valid decimal seeds replayed, got {valid_decimal_hits}"
    );
    assert_eq!(
        valid_companyfacts_hits, 1,
        "expected minimal companyfacts seed to replay and succeed"
    );
}
