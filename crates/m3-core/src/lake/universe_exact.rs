//! Persist exact Universe metrics in the u1 encoding and read legacy JSON rows.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use super::{lake_decimal, lake_decimal_opt};

#[derive(Serialize, Deserialize)]
pub(super) struct UniverseExactDecimals {
    #[serde(with = "lake_decimal")]
    pub(super) quality_score: Decimal,
    #[serde(default, with = "lake_decimal_opt")]
    pub(super) latest_price: Option<Decimal>,
    #[serde(default, with = "lake_decimal_opt")]
    pub(super) strike_price: Option<Decimal>,
    #[serde(default, with = "lake_decimal_opt")]
    pub(super) distance_to_strike_pct: Option<Decimal>,
    #[serde(default, with = "lake_decimal_opt")]
    pub(super) strict_fcf_yield_pct: Option<Decimal>,
    #[serde(default)]
    pub(super) quote_market_time_ms: Option<u64>,
    #[serde(default, with = "lake_decimal_opt")]
    pub(super) roic_5y_avg_pct: Option<Decimal>,
    #[serde(default, with = "lake_decimal_opt")]
    pub(super) roic_5y_stddev_pct: Option<Decimal>,
    #[serde(default, with = "lake_decimal_opt")]
    pub(super) gross_margin_5y_avg_pct: Option<Decimal>,
    #[serde(default, with = "lake_decimal_opt")]
    pub(super) gross_margin_5y_stddev_pct: Option<Decimal>,
    #[serde(default, with = "lake_decimal_opt")]
    pub(super) share_change_3y_pct: Option<Decimal>,
    #[serde(default, with = "lake_decimal_opt")]
    pub(super) sbc_to_ocf_pct: Option<Decimal>,
    #[serde(default, with = "lake_decimal_opt")]
    pub(super) net_debt_to_oe: Option<Decimal>,
    #[serde(default, with = "lake_decimal_opt")]
    pub(super) strict_owner_earnings: Option<Decimal>,
}

fn push_hex_bytes(out: &mut String, bytes: &[u8]) {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn decode_hex_array<const N: usize>(bytes: &[u8]) -> Option<[u8; N]> {
    if bytes.len() != N * 2 {
        return None;
    }
    let mut out = [0u8; N];
    for (dst, pair) in out.iter_mut().zip(bytes.as_chunks::<2>().0) {
        let hi = hex_nibble(pair[0])?;
        let lo = hex_nibble(pair[1])?;
        *dst = (hi << 4) | lo;
    }
    Some(out)
}

pub(super) fn encode_universe_exact(ex: &UniverseExactDecimals) -> String {
    let opts = [
        ex.latest_price,
        ex.strike_price,
        ex.distance_to_strike_pct,
        ex.strict_fcf_yield_pct,
        ex.roic_5y_avg_pct,
        ex.roic_5y_stddev_pct,
        ex.gross_margin_5y_avg_pct,
        ex.gross_margin_5y_stddev_pct,
        ex.share_change_3y_pct,
        ex.sbc_to_ocf_pct,
        ex.net_debt_to_oe,
        ex.strict_owner_earnings,
    ];
    let mut mask: u16 = 0;
    for (idx, opt) in opts.iter().enumerate() {
        if opt.is_some() {
            mask |= 1u16 << idx;
        }
    }
    if ex.quote_market_time_ms.is_some() {
        mask |= 1u16 << 12;
    }
    let cap = 3
        + 4
        + 32
        + ((mask & 0x0FFF).count_ones() as usize) * 32
        + if ex.quote_market_time_ms.is_some() {
            16
        } else {
            0
        };
    let mut out = String::with_capacity(cap);
    out.push_str("u1:");
    push_hex_bytes(&mut out, &mask.to_be_bytes());
    push_hex_bytes(&mut out, &ex.quality_score.serialize());
    for dec in opts.into_iter().flatten() {
        push_hex_bytes(&mut out, &dec.serialize());
    }
    if let Some(mkt) = ex.quote_market_time_ms {
        push_hex_bytes(&mut out, &mkt.to_le_bytes());
    }
    out
}

pub(super) fn decode_universe_exact_bytes(raw: &[u8]) -> Option<UniverseExactDecimals> {
    let trimmed = raw.trim_ascii();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(body) = trimmed.strip_prefix(b"u1:") {
        if body.len() < 4 + 32 {
            return None;
        }
        let mask = u16::from_be_bytes(decode_hex_array::<2>(&body[..4])?);
        let expected_len = 4
            + 32
            + ((mask & 0x0FFF).count_ones() as usize) * 32
            + if (mask & (1 << 12)) != 0 { 16 } else { 0 };
        if body.len() != expected_len {
            return None;
        }
        let quality_score = Decimal::deserialize(decode_hex_array::<16>(&body[4..36])?);
        let mut pos = 36;
        let mut read_opt_dec = |bit: usize| -> Option<Option<Decimal>> {
            if (mask & (1 << bit)) != 0 {
                let d = Decimal::deserialize(decode_hex_array::<16>(&body[pos..pos + 32])?);
                pos += 32;
                Some(Some(d))
            } else {
                Some(None)
            }
        };
        let latest_price = read_opt_dec(0)?;
        let strike_price = read_opt_dec(1)?;
        let distance_to_strike_pct = read_opt_dec(2)?;
        let strict_fcf_yield_pct = read_opt_dec(3)?;
        let roic_5y_avg_pct = read_opt_dec(4)?;
        let roic_5y_stddev_pct = read_opt_dec(5)?;
        let gross_margin_5y_avg_pct = read_opt_dec(6)?;
        let gross_margin_5y_stddev_pct = read_opt_dec(7)?;
        let share_change_3y_pct = read_opt_dec(8)?;
        let sbc_to_ocf_pct = read_opt_dec(9)?;
        let net_debt_to_oe = read_opt_dec(10)?;
        let strict_owner_earnings = read_opt_dec(11)?;
        let quote_market_time_ms = if (mask & (1 << 12)) != 0 {
            Some(u64::from_le_bytes(decode_hex_array::<8>(
                &body[pos..pos + 16],
            )?))
        } else {
            None
        };
        return Some(UniverseExactDecimals {
            quality_score,
            latest_price,
            strike_price,
            distance_to_strike_pct,
            strict_fcf_yield_pct,
            quote_market_time_ms,
            roic_5y_avg_pct,
            roic_5y_stddev_pct,
            gross_margin_5y_avg_pct,
            gross_margin_5y_stddev_pct,
            share_change_3y_pct,
            sbc_to_ocf_pct,
            net_debt_to_oe,
            strict_owner_earnings,
        });
    }
    if trimmed.starts_with(b"{") {
        return std::str::from_utf8(trimmed)
            .ok()
            .and_then(|s| serde_json::from_str::<UniverseExactDecimals>(s).ok());
    }
    None
}
