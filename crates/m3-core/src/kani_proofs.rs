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
    let trimmed = raw.trim();
    let expected = !trimmed.is_empty()
        && trimmed != "."
        && trimmed != ".."
        && !trimmed
            .bytes()
            .any(|b| b == b'/' || b == b'\\' || b.is_ascii_whitespace() || b.is_ascii_control());
    let parsed = Ticker::parse(raw);
    assert!(parsed.is_ok() == expected);
    if let Ok(ticker) = parsed {
        assert!(!ticker.as_str().is_empty());
        assert!(ticker.as_str() != "." && ticker.as_str() != "..");
        assert!(ticker.as_str().bytes().all(|b| {
            b != b'/'
                && b != b'\\'
                && !b.is_ascii_whitespace()
                && !b.is_ascii_control()
                && !b.is_ascii_lowercase()
        }));
    }
}

#[kani::proof]
#[kani::unwind(16)]
fn proof_cik_validation_and_ten_digit_padding() {
    let bytes = kani::any::<[u8; 3]>().map(|byte| byte & 0x7f);
    let Ok(raw) = std::str::from_utf8(&bytes) else {
        panic!("ASCII is always UTF-8");
    };
    let trimmed = raw.trim().as_bytes();
    let expected = !trimmed.is_empty()
        && trimmed.iter().all(|b| b.is_ascii_digit())
        && trimmed.iter().any(|b| matches!(b, b'1'..=b'9'));
    let parsed = Cik::parse(raw);
    assert!(parsed.is_ok() == expected);
    if let Ok(cik) = parsed {
        assert!(cik.as_str().len() == 10);
        assert!(cik.as_str().bytes().all(|b| b.is_ascii_digit()));
    }
}

#[kani::proof]
#[kani::unwind(8)]
fn proof_money_currency_guard_and_sign_predicates() {
    let a: i32 = kani::any();
    let b: i32 = kani::any();

    let usd = Currency::usd();
    let Ok(eur) = Currency::parse("EUR") else {
        panic!("EUR is valid");
    };

    let m_a = Money::new(Decimal::from(a), usd);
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

    // Sign predicates form a strict partition over all Decimal values.
    assert!(m_a.is_zero() == (a == 0));
    assert!(m_a.is_positive() == (a > 0));
    assert!(m_a.is_negative() == (a < 0));
    assert!((m_a.is_zero() as u8) + (m_a.is_positive() as u8) + (m_a.is_negative() as u8) == 1);
}
