use crate::model::{RawCompanyFactsSummary, WarningFlag, WarningSeverity};

const COMMON_SHARE_CLASS_SUFFIXES: [&str; 4] = ["A", "B", "C", "V"];
const YAHOO_EXCHANGE_DOT_SUFFIXES: [&str; 53] = [
    "PA", "HK", "L", "TO", "CN", "NE", "DE", "F", "BE", "HM", "MU", "DU", "SW", "AS", "BR", "LS",
    "MI", "MC", "OL", "ST", "HE", "CO", "IC", "IR", "VI", "WA", "AT", "BD", "T", "SS", "SZ", "BJ",
    "AX", "NZ", "SI", "KS", "KQ", "TW", "TWO", "NS", "BO", "BK", "JK", "KL", "PS", "VN", "SA",
    "MX", "BA", "SN", "LM", "CR", "TA",
];

/// Returns `true` when `ticker` carries a known non-US Yahoo exchange suffix (e.g. `.HK`, `.PA`,
/// `.T`, `.L`), while returning `false` for US dual-class share tickers such as `BRK.B`, `BF.B`,
/// or `HEI.A`.
pub(crate) fn is_non_us_exchange_ticker(ticker: &str) -> bool {
    let upper = ticker.trim().to_ascii_uppercase();
    upper.rsplit_once('.').is_some_and(|(base, suffix)| {
        !base.is_empty() && YAHOO_EXCHANGE_DOT_SUFFIXES.contains(&suffix)
    })
}

fn split_common_class_base(upper: &str) -> (&str, Option<&str>) {
    if let Some((base, suffix)) = upper.split_once('-')
        && COMMON_SHARE_CLASS_SUFFIXES.contains(&suffix)
    {
        return (base, Some(suffix));
    }
    if let Some((base, suffix)) = upper.split_once('.')
        && COMMON_SHARE_CLASS_SUFFIXES.contains(&suffix)
    {
        return (base, Some(suffix));
    }
    (upper, None)
}

fn is_multi_series_note_or_pref(stem: &str, sibling_tickers: &[String]) -> bool {
    sibling_tickers.iter().any(|s| {
        let sib = s.trim().to_ascii_uppercase();
        matches!(
            sib.strip_prefix(stem).map(str::as_bytes),
            Some([b'C'..=b'J' | b'L'..=b'Z'])
        )
    })
}

/// Returns true only when two distinct tickers represent verified common-stock share classes of
/// the same issuer (e.g. `GOOG`/`GOOGL`, `BRK-A`/`BRK-B`, `KELYA`/`KELYB`), never baby-bonds,
/// exchange-traded debentures, preferred shares, or warrants (e.g. `CCZ` vs `CMCSA`).
pub(crate) fn are_verified_common_share_class_siblings(
    a: &str,
    b: &str,
    sibling_tickers: &[String],
) -> bool {
    let au = a.trim().to_ascii_uppercase();
    let bu = b.trim().to_ascii_uppercase();
    let pair = [au.as_str(), bu.as_str()];
    if au == bu
        || pair
            .iter()
            .any(|ticker| ticker.is_empty() || is_non_common_syntax_only(ticker))
    {
        return false;
    }

    let (a_base, a_cls) = split_common_class_base(&au);
    let (b_base, b_cls) = split_common_class_base(&bu);
    if (a_cls.is_some() || b_cls.is_some()) && a_base == b_base {
        return true;
    }
    if pair.iter().any(|ticker| ticker.contains(['-', '.'])) {
        return false;
    }

    const DUAL_CLASS_COMMON_PAIRS: [(&str, &str); 10] = [
        ("GOOG", "GOOGL"),
        ("FOX", "FOXA"),
        ("NWS", "NWSA"),
        ("Z", "ZG"),
        ("UA", "UAA"),
        ("CENT", "CENTA"),
        ("WLY", "WLYB"),
        ("RDI", "RDIB"),
        ("CWEN", "CWENA"),
        ("LILA", "LILAK"),
    ];
    if DUAL_CLASS_COMMON_PAIRS.contains(&(pair[0], pair[1]))
        || DUAL_CLASS_COMMON_PAIRS.contains(&(pair[1], pair[0]))
    {
        return true;
    }

    au.strip_suffix(['A', 'B', 'K']).is_some_and(|stem| {
        stem.len() >= 3
            && bu.strip_suffix(['A', 'B', 'K']) == Some(stem)
            && !is_multi_series_note_or_pref(stem, sibling_tickers)
    })
}

pub(super) fn is_non_common_syntax_only(upper: &str) -> bool {
    if upper.contains(['+', '/']) {
        return true;
    }
    if let Some((_, suffix)) = upper.split_once('-') {
        return !COMMON_SHARE_CLASS_SUFFIXES.contains(&suffix);
    }
    if let Some((_, suffix)) = upper.split_once('.') {
        return !(COMMON_SHARE_CLASS_SUFFIXES.contains(&suffix)
            || YAHOO_EXCHANGE_DOT_SUFFIXES.contains(&suffix));
    }
    upper.is_ascii()
        && upper.len() >= 5
        && matches!(
            upper.as_bytes(),
            [.., b'W' | b'R' | b'U' | b'Z'] | [.., b'W', b'S' | b'T']
        )
}

/// Returns true when a ticker aligns with `issuer_name` as a common equity symbol (word,
/// prefix, ordered consonant stem, or initials), used to keep canonical common selection
/// independent of SEC row ordering when exchange-traded debentures share a CIK.
pub(crate) fn ticker_matches_issuer_name(ticker: &str, issuer_name: &str) -> bool {
    let raw = ticker.trim().to_ascii_uppercase();
    let (base, _) = split_common_class_base(&raw);
    let clean_ticker: String = base.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    if clean_ticker.is_empty() {
        return false;
    }
    let words: Vec<String> = issuer_name
        .split(|c: char| !c.is_ascii_alphanumeric())
        .map(|w| w.to_ascii_uppercase())
        .filter(|w| {
            !w.is_empty()
                && !matches!(
                    w.as_str(),
                    "CORP"
                        | "CORPORATION"
                        | "INC"
                        | "INCORPORATED"
                        | "CO"
                        | "COMPANY"
                        | "LTD"
                        | "LIMITED"
                        | "LLC"
                        | "LP"
                        | "PLC"
                        | "GROUP"
                        | "HOLDINGS"
                        | "HOLDING"
                        | "THE"
                        | "OF"
                        | "AND"
                )
        })
        .collect();
    if words.is_empty() {
        return false;
    }
    if words.iter().any(|w| w == &clean_ticker) {
        return true;
    }
    let first = &words[0];
    let stem =
        if clean_ticker.len() >= 4 && matches!(clean_ticker.as_bytes().last(), Some(b'A' | b'B')) {
            &clean_ticker[..clean_ticker.len() - 1]
        } else {
            clean_ticker.as_str()
        };
    if stem.len() >= 3 && first.starts_with(stem) {
        return true;
    }
    if words.len() >= clean_ticker.len()
        && clean_ticker.len() >= 2
        && words
            .iter()
            .zip(clean_ticker.bytes())
            .all(|(w, b)| w.as_bytes().first() == Some(&b))
    {
        return true;
    }
    if stem.len() >= 3 && first.as_bytes().first() == stem.as_bytes().first() {
        let mut idx = 0usize;
        let sb = stem.as_bytes();
        for &b in first.as_bytes() {
            if b == sb[idx] {
                idx += 1;
                if idx == sb.len() {
                    return true;
                }
            }
        }
    }
    false
}

pub(crate) fn is_non_common_ticker(ticker: &str, sibling_tickers: &[String]) -> bool {
    let upper = ticker.trim().to_ascii_uppercase();
    if is_non_common_syntax_only(&upper) {
        return true;
    }
    if upper.is_empty() || !upper.is_ascii() {
        return false;
    }
    let norm_siblings: Vec<String> = sibling_tickers
        .iter()
        .map(|s| s.trim().to_ascii_uppercase())
        .filter(|s| !s.is_empty())
        .collect();

    if norm_siblings.iter().any(|sib| {
        matches!(
            upper.strip_prefix(sib),
            Some("W" | "WW" | "WS" | "WT" | "WU" | "WZ" | "R" | "U" | "Z")
        )
    }) {
        return true;
    }

    if norm_siblings.iter().any(|sib| {
        upper.strip_prefix(sib).is_some_and(|suffix| {
            (2..=4).contains(&sib.len())
                && !is_non_common_syntax_only(sib)
                && matches!(suffix.len(), 1 | 2)
                && !are_verified_common_share_class_siblings(&upper, sib, &norm_siblings)
        })
    }) {
        return true;
    }

    // If a sibling is `<stem>-P*` or `<stem>-WT*` and `<stem>` itself is listed, non-`<stem>`
    // plain tickers not verified as common share-class siblings (e.g. AMJB vs JPM/JPM-PC) are
    // supplemental notes/ETNs.
    let has_pref_anchored_root = norm_siblings.iter().any(|root| {
        root != &upper
            && !is_non_common_syntax_only(root)
            && norm_siblings.iter().any(|s| {
                s.strip_prefix(root.as_str())
                    .and_then(|rest| rest.strip_prefix('-'))
                    .is_some_and(|suf| {
                        suf.starts_with('P') || suf.starts_with("WT") || suf.starts_with("WS")
                    })
            })
            && !are_verified_common_share_class_siblings(&upper, root, &norm_siblings)
    });
    if has_pref_anchored_root {
        return true;
    }

    // Exchange-traded debenture / baby-bond symbol ending in `'Z'` (e.g. CCZ vs CMCSA, RZC vs
    // RGA) alongside a non-`Z` plain common sibling under the same CIK.
    if upper.len() >= 3
        && upper.ends_with('Z')
        && norm_siblings.iter().any(|sib| {
            sib != &upper
                && !is_non_common_syntax_only(sib)
                && !sib.ends_with('Z')
                && !are_verified_common_share_class_siblings(&upper, sib, &norm_siblings)
        })
    {
        return true;
    }

    false
}

pub(crate) const UNRESOLVED_SHARE_BASIS_TITLE: &str = "权威普通股代码待确认";

pub(crate) fn is_unresolved_facts_ticker(ticker: &str) -> bool {
    let trimmed = ticker.trim();
    trimmed.is_empty() || trimmed.eq_ignore_ascii_case(crate::edgar::UNRESOLVED_CANONICAL_TICKER)
}

pub(crate) fn is_supplemental_security_ticker(ticker: &str, common_ticker: &str) -> bool {
    let upper = ticker.trim().to_ascii_uppercase();
    let base = common_ticker.trim().to_ascii_uppercase();
    if base.eq_ignore_ascii_case(crate::edgar::UNRESOLVED_CANONICAL_TICKER) {
        return true;
    }
    if upper.is_empty() || upper == base {
        return false;
    }
    if upper.contains('+') || upper.contains('/') {
        return true;
    }
    if let Some((_, suffix)) = upper.split_once('-') {
        if suffix.starts_with('P')
            || suffix.starts_with("WT")
            || suffix.starts_with("WS")
            || matches!(suffix, "W" | "WW" | "U" | "UN" | "R" | "RT" | "Z")
        {
            return true;
        }
        if COMMON_SHARE_CLASS_SUFFIXES.contains(&suffix) || suffix == "NEW" {
            return false;
        }
    } else if let Some((_, suffix)) = upper.split_once('.') {
        if YAHOO_EXCHANGE_DOT_SUFFIXES.contains(&suffix) {
            return !base.is_empty()
                && !are_verified_common_share_class_siblings(&upper, &base, &[]);
        }
        if suffix.starts_with("PR")
            || suffix.starts_with("PF")
            || suffix.starts_with("WT")
            || suffix.starts_with("WS")
            || matches!(suffix, "W" | "WW" | "U" | "UN" | "R" | "RT" | "Z")
        {
            return true;
        }
    }
    if !base.is_empty() {
        return is_non_common_ticker(&upper, std::slice::from_ref(&base))
            || !are_verified_common_share_class_siblings(&upper, &base, &[]);
    }
    upper.is_ascii()
        && upper.len() >= 5
        && (upper.ends_with("WW") || upper.ends_with("WS") || upper.ends_with("WT"))
}

pub(crate) fn is_share_basis_mismatched(ticker: &str, is_non_common_listing: bool) -> bool {
    is_non_common_listing
        || ticker.eq_ignore_ascii_case("BRK-B")
        || ticker.eq_ignore_ascii_case("BRK.B")
        || is_non_common_ticker(ticker, &[])
}

pub(crate) fn latest_summary_filing_end(facts: &RawCompanyFactsSummary) -> Option<&str> {
    facts
        .ttm
        .as_ref()
        .map(|t| t.as_of_end.as_str())
        .or_else(|| facts.annuals.last().map(|a| a.period_end.as_str()))
}

pub(crate) fn share_basis_mismatch_warning(ticker: &str, non_common: bool) -> WarningFlag {
    WarningFlag {
        code: "SHARE_BASIS_MISMATCH".to_owned(),
        severity: WarningSeverity::Amber,
        title: if non_common {
            "股本口径与报价类别不一致".to_owned()
        } else {
            "财报稀释股本与流通股本口径异常".to_owned()
        },
        detail: if non_common {
            format!(
                "{ticker} 属于非普通股或与财报稀释股本口径不一致（如 BRK-B/权证），已抑制每股估值"
            )
        } else {
            "稀释股本与期末普通股本存在量级差异（可能为千股/普通股混用），已抑制每股估值".to_owned()
        },
    }
}

pub(crate) fn unresolved_share_basis_warning(ticker: &str) -> WarningFlag {
    WarningFlag {
        code: "SHARE_BASIS_MISMATCH".to_owned(),
        severity: WarningSeverity::Amber,
        title: UNRESOLVED_SHARE_BASIS_TITLE.to_owned(),
        detail: format!(
            "{ticker} 暂无法从 SEC 索引或湖仓确认所属发行人权威普通股代码，已暂时抑制每股估值"
        ),
    }
}
