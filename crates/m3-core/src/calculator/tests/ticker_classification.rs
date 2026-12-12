use super::{is_non_common_ticker, is_supplemental_security_ticker};

#[test]
fn listing_classification_requires_the_right_sibling_evidence() {
    for (ticker, siblings, expected) in [
        ("", &["ACME", "ACME-PB"][..], false),
        ("ΩA", &["ACME", "ACME-PB"], false),
        (" xw ", &[" x "], true),
        ("XW", &[], false),
        ("XYQ", &["XY"], true),
        ("XYQ", &["XYQ"], false),
        ("XYQQQ", &["XY"], false),
        ("XYQ", &["XZ"], false),
        ("AMJB", &["JPM", "JPM-PC"], true),
        ("AMJB", &["JPM", "JPM-WT1"], true),
        ("AMJB", &["JPM", "JPM-WS"], true),
        ("AMJB", &["JPM", "JPM-QC"], false),
        ("NOTE", &["X-P", "X-P-PA"], false),
        ("JPM", &["JPM", "JPM-PC"], false),
        ("BRK.B", &["BRK", "BRK-PB"], false),
        ("CCZ", &["CMCSA"], true),
        ("CCZ", &["CCZ", "RRZ", "AA-P"], false),
        ("CCX", &["CMCSA"], false),
        ("RZ", &["RGA"], false),
    ] {
        let siblings: Vec<_> = siblings.iter().map(|s| (*s).to_owned()).collect();
        assert_eq!(
            is_non_common_ticker(ticker, &siblings),
            expected,
            "{ticker:?} among {siblings:?}"
        );
    }
}

#[test]
fn supplemental_symbols_distinguish_exchange_suffixes_from_security_suffixes() {
    for (ticker, base, expected) in [
        ("", "ACME", false),
        ("acme", "ACME", false),
        ("ACME+", "", true),
        ("ACME/U", "", true),
        ("ACME-PB", "", true),
        ("ACME-WT1", "", true),
        ("ACME-WS", "", true),
        ("ACME-U", "", true),
        ("ACME.PR", "", true),
        ("ACME.PF", "", true),
        ("ACME.WT1", "", true),
        ("ACME.WS", "", true),
        ("ACME.U", "", true),
        ("ACME-NEW", "ACME", false),
        (" brk.b ", "brk-a", false),
        ("BNS.TO", "", false),
        ("BNS.TO", "BNS", true),
        ("FRST", "ACME", true),
        ("ABCWW", "", true),
        ("ABCWS", "", true),
        ("ABCWT", "", true),
        ("ABWW", "", false),
        ("ΩAWW", "", false),
        ("ABCDX", "", false),
    ] {
        assert_eq!(
            is_supplemental_security_ticker(ticker, base),
            expected,
            "{ticker:?} vs {base:?}"
        );
    }
}
