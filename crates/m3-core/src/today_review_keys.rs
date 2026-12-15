//! Canonical `item_key` construction, parsing, and resolution action parsing for `today_review`.

use anyhow::{Context, Result, bail, ensure};

use crate::domain_types::Ticker;
use crate::today_review::ReviewResolution;

/// Parsed canonical components of a review `item_key`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedItemKey {
    pub kind: String,
    pub ticker: String,
    pub judgment_version: u64,
    pub plan_version: u64,
}

/// Builds the canonical deduplication key binding
/// `(kind, ticker, source_id, source_revision, judgment_version, plan_version)`.
pub fn build_item_key(
    kind: &str,
    ticker: &str,
    source_id: &str,
    source_revision: &str,
    judgment_version: u64,
    plan_version: u64,
) -> String {
    format!(
        "{}:{}:{}:{}:jv{}:pv{}",
        kind.trim(),
        ticker.trim().to_ascii_uppercase(),
        source_id.trim(),
        source_revision.trim(),
        judgment_version,
        plan_version
    )
}

/// Parses and validates a canonical `item_key` produced by [`build_item_key`].
pub fn parse_item_key(item_key: &str) -> Result<ParsedItemKey> {
    let trimmed = item_key.trim();
    ensure!(!trimmed.is_empty(), "item_key must not be empty");
    let (prefix_without_pv, pv_part) = trimmed
        .rsplit_once(":pv")
        .with_context(|| format!("invalid item_key `{trimmed}`: missing `:pv<version>` suffix"))?;
    let plan_version = pv_part.parse::<u64>().with_context(|| {
        format!("invalid item_key `{trimmed}`: invalid plan version `{pv_part}`")
    })?;
    let (prefix_without_jv, jv_part) = prefix_without_pv
        .rsplit_once(":jv")
        .with_context(|| format!("invalid item_key `{trimmed}`: missing `:jv<version>` segment"))?;
    let judgment_version = jv_part.parse::<u64>().with_context(|| {
        format!("invalid item_key `{trimmed}`: invalid judgment version `{jv_part}`")
    })?;
    let mut head = prefix_without_jv.splitn(4, ':');
    let mut part = |label: &str| {
        head.next()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .with_context(|| format!("invalid item_key `{trimmed}`: missing {label}"))
    };
    let kind = part("review kind")?;
    ensure!(
        matches!(
            kind,
            "operating_change"
                | "data_gap"
                | "coverage_gap"
                | "price_gap"
                | "plan_due"
                | "open_question"
                | "discovery"
        ),
        "invalid item_key `{trimmed}`: unknown review item kind `{kind}`"
    );
    let raw_ticker = part("ticker")?;
    let _ = (part("source_id")?, part("source_revision")?);
    let canonical_ticker = Ticker::parse(raw_ticker).map_err(|e| {
        anyhow::anyhow!("invalid ticker `{raw_ticker}` in item_key `{trimmed}`: {e}")
    })?;
    Ok(ParsedItemKey {
        kind: kind.to_owned(),
        ticker: canonical_ticker.as_str().to_owned(),
        judgment_version,
        plan_version,
    })
}

/// Parses a CLI resolution action string (`maintain|revise|reject|wait`).
pub fn parse_resolution_action(action: &str, reason: &str) -> Result<ReviewResolution> {
    match action.trim().to_ascii_lowercase().as_str() {
        "maintain" => Ok(ReviewResolution::Maintain),
        "revise" => Ok(ReviewResolution::Revise),
        "reject" => Ok(ReviewResolution::Reject),
        "wait" | "wait_next_filing" => {
            ensure!(
                !reason.trim().is_empty(),
                "--action wait requires --note <REASON> explaining what filing/event to wait for"
            );
            Ok(ReviewResolution::WaitNextFiling {
                reason: reason.trim().to_owned(),
            })
        }
        other => bail!("invalid resolution action `{other}`; expected maintain|revise|reject|wait"),
    }
}
