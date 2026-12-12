//! Bounded symbolic checks of production domain validation.
//! Decimal valuation arithmetic is covered by the `proptest_arithmetic` suite.

use crate::domain_types::Currency;

#[kani::proof]
#[kani::unwind(16)]
fn proof_three_ascii_byte_currency_acceptance_and_normalization() {
    let bytes = kani::any::<[u8; 3]>().map(|byte| byte & 0x7f);
    let Ok(raw) = std::str::from_utf8(&bytes) else {
        panic!("ASCII is always UTF-8");
    };
    let expected = bytes
        .iter()
        .all(|byte| matches!(byte, b'A'..=b'Z' | b'a'..=b'z'));
    let actual = Currency::parse(raw);
    assert!(actual.is_ok() == expected);
    if let Ok(code) = actual {
        assert!(code.as_str().as_bytes() == bytes.map(|byte| byte & !0x20));
    }
}
