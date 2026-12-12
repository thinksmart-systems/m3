use super::are_verified_common_share_class_siblings as siblings;

#[test]
fn verifies_known_pairs_and_common_class_suffixes_in_both_directions() {
    for (a, b) in [
        (" foxa ", "FOX"),
        ("brk-a", "BRK.B"),
        ("HEI", "HEI.A"),
        ("KELYA", "KELYB"),
        ("LILAK", "LILA"),
    ] {
        assert!(siblings(a, b, &[]), "{a}/{b}");
        assert!(siblings(b, a, &[]), "{b}/{a}");
    }
}

#[test]
fn rejects_invalid_or_unverified_pairs_without_splitting_utf8() {
    for (a, b) in [
        ("ABπ", "XYπ"),
        ("", "KELYB"),
        ("kelYa", " KELYA "),
        ("KEL/YA", "KEL/YB"),
        ("KEL+YA", "KEL+YB"),
        ("KELYC", "KELYB"),
        ("KELYA", "KELY"),
        ("KELYA", "CELYA"),
        ("KELY.A", "KEL.A"),
        ("XAA", "XAB"),
        ("ALB-PA", "ALB"),
        ("KELYA.L", "KELYB.L"),
    ] {
        assert!(!siblings(a, b, &[]), "{a}/{b}");
        assert!(!siblings(b, a, &[]), "{b}/{a}");
    }
}

#[test]
fn refuses_pairs_when_same_stem_has_note_series_but_preserves_known_exceptions() {
    assert!(siblings("ACMEA", "ACMEB", &["UNRELATED".into()]));
    assert!(!siblings("ACMEA", "ACMEB", &[" acmec ".into()]));
    assert!(siblings("LSXMA", "LSXMB", &["LSXMK".into()]));
}
