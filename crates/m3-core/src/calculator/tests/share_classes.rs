use super::{
    are_verified_common_share_class_siblings as siblings, is_non_common_syntax_only,
    ticker_matches_issuer_name,
};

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
        ("", ".A"),
        ("FOX", "GOOGL"),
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
fn only_single_note_series_letters_on_the_same_stem_disqualify_common_classes() {
    let unrelated = ["ZZZC", "AB", "ABC", "ABCC1", "ABCK", "ABCÇ"].map(String::from);
    assert!(siblings("ABCA", "ABCB", &unrelated));
    for note in [" abcc ", "ABCJ", "ABCL", "ABCZ"] {
        assert!(!siblings("ABCA", "ABCB", &[note.into()]), "{note}");
    }
    assert!(siblings("LSXMA", "LSXMB", &["LSXMK".into()]));
}

#[test]
fn syntax_distinguishes_security_suffixes_from_listing_and_class_suffixes() {
    for ticker in [
        "ABC+W", "ABC/W", "ABC.W", "ABC-P", "ABCDW", "ABCDR", "ABCDU", "ABCDZ", "ABCWW", "ABCWS",
        "ABCWT",
    ] {
        assert!(is_non_common_syntax_only(ticker), "{ticker}");
    }
    for ticker in ["", "ABCW", "ABCST", "ABÉWW", "ABC.A", "ABC-B", "ABC.HK"] {
        assert!(!is_non_common_syntax_only(ticker), "{ticker}");
    }
}

#[test]
fn issuer_alignment_distinguishes_abbreviations_from_partial_matches() {
    for (ticker, issuer) in [
        ("TEXA", "Texas Instruments Inc."),
        ("TEX", "Texas Instruments Inc."),
        ("TI", "The Technology Instruments Co."),
        ("TXS", "Texas Instruments Inc."),
    ] {
        assert!(
            ticker_matches_issuer_name(ticker, issuer),
            "{ticker}/{issuer}"
        );
    }
    for (ticker, issuer) in [
        ("CORP", "Corp."),
        ("TEXX", "Texas Instruments Inc."),
        ("A", "Alpha Research"),
        ("ARX", "Alpha Research"),
        ("AB", "AcmeBeta"),
        ("BTA", "Alberta Instruments"),
    ] {
        assert!(
            !ticker_matches_issuer_name(ticker, issuer),
            "{ticker}/{issuer}"
        );
    }
}
