//! Bounded symbolic checks of production domain validation and arithmetic bounds.
//! Decimal valuation arithmetic is also covered by the `proptest_arithmetic` suite.

use crate::domain_types::{Cik, Currency, DomainTypeError, Money, Ticker};
use rust_decimal::Decimal;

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

#[kani::proof]
#[kani::unwind(16)]
fn proof_ticker_rejects_path_traversal_and_normalizes_ascii() {
    let bytes = kani::any::<[u8; 3]>().map(|byte| byte & 0x7f);
    let Ok(raw) = std::str::from_utf8(&bytes) else {
        panic!("ASCII is always UTF-8");
    };
    let has_path_sep_or_dotdot = bytes.contains(&b'/')
        || bytes.contains(&b'\\')
        || (bytes[0] == b'.' && bytes[1] == b'.')
        || (bytes[1] == b'.' && bytes[2] == b'.');
    let parsed = Ticker::parse(raw);
    if has_path_sep_or_dotdot {
        assert!(parsed.is_err());
    }
    if let Ok(ticker) = parsed {
        assert!(!ticker.as_str().is_empty());
        assert!(
            ticker
                .as_str()
                .bytes()
                .all(|b| { matches!(b, b'A'..=b'Z' | b'0'..=b'9' | b'.' | b'-') })
        );
    }
}

#[kani::proof]
#[kani::unwind(16)]
fn proof_cik_validation_and_ten_digit_padding() {
    let bytes = kani::any::<[u8; 3]>().map(|byte| byte & 0x7f);
    let Ok(raw) = std::str::from_utf8(&bytes) else {
        panic!("ASCII is always UTF-8");
    };
    let all_digits = bytes.iter().all(|b| b.is_ascii_digit());
    let any_nonzero = bytes.iter().any(|b| matches!(b, b'1'..=b'9'));
    let parsed = Cik::parse(raw);
    assert!(parsed.is_ok() == (all_digits && any_nonzero));
    if let Ok(cik) = parsed {
        assert!(cik.as_str().len() == 10);
        assert!(cik.as_str().bytes().all(|b| b.is_ascii_digit()));
    }
}

#[kani::proof]
#[kani::unwind(16)]
fn proof_money_currency_guard_and_add_sub_roundtrip() {
    let a: i64 = kani::any();
    let b: i64 = kani::any();
    kani::assume(a > -1_000_000_000 && a < 1_000_000_000);
    kani::assume(b > -1_000_000_000 && b < 1_000_000_000);

    let usd = Currency::usd();
    let Ok(eur) = Currency::parse("EUR") else {
        panic!("EUR is valid");
    };

    let m_a = Money::new(Decimal::from(a), usd.clone());
    let m_b_usd = Money::new(Decimal::from(b), usd);
    let m_b_eur = Money::new(Decimal::from(b), eur);

    // Cross-currency arithmetic is always rejected.
    assert!(matches!(
        m_a.checked_add(&m_b_eur),
        Err(DomainTypeError::CurrencyMismatch { .. })
    ));
    assert!(matches!(
        m_a.checked_sub(&m_b_eur),
        Err(DomainTypeError::CurrencyMismatch { .. })
    ));

    // Same-currency bounded addition and subtraction roundtrip without overflow.
    let Ok(sum) = m_a.checked_add(&m_b_usd) else {
        panic!("bounded i64 sum cannot overflow Decimal");
    };
    let Ok(diff) = sum.checked_sub(&m_b_usd) else {
        panic!("bounded i64 diff cannot overflow Decimal");
    };
    assert!(diff.amount() == m_a.amount());
    assert!(diff.currency() == m_a.currency());
}
