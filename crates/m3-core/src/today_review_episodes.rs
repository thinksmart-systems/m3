//! Price-crossing episode tracking and confirmed-judgment version resolution for `today_review`.
//!
//! Decouples price-crossing re-entry episodes (`39 -> 45 -> 38`) from unconfirmed understanding
//! draft edits and tracks `willing_price` vs `alert_price` episodes independently.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::Result;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::model::parse_decimal_token;
use crate::operating_monitor::{self, OperatingConditionVerdict};
use crate::store::WorkspacePaths;
use crate::today_review::{
    ConditionCheckOutcome, PriceVsWillingSummary, ReviewCategory, ReviewFilingSignal,
    ReviewResolutionRecord, TodayReviewItem, TodayReviewLedger, build_item_key,
};
use crate::understanding::{CompanyUnderstandingRecord, JudgmentStatus};
use crate::valuation_plan::{ValuationPlanVersion, WaitingTrigger};

/// Serde helper for required `Decimal` fields serialized as normalized strings.
pub(crate) mod serde_decimal_str {
    use super::parse_decimal_token;
    use rust_decimal::Decimal;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(val: &Decimal, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&val.normalize().to_string())
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Decimal, D::Error> {
        let raw = String::deserialize(d)?;
        parse_decimal_token(&raw).map_err(serde::de::Error::custom)
    }
}

/// Serde helper for optional `Decimal` fields serialized as normalized strings.
pub(crate) mod serde_opt_decimal_str {
    use super::parse_decimal_token;
    use rust_decimal::Decimal;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S: Serializer>(val: &Option<Decimal>, s: S) -> Result<S::Ok, S::Error> {
        match val {
            Some(v) => s.serialize_some(&v.normalize().to_string()),
            None => s.serialize_none(),
        }
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Decimal>, D::Error> {
        let raw = Option::<String>::deserialize(d)?;
        raw.map(|token| parse_decimal_token(&token).map_err(serde::de::Error::custom))
            .transpose()
    }
}

/// Independent price trigger channels tracked by the Today review engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum PriceTriggerKind {
    WillingPrice,
    AlertPrice,
}

impl PriceTriggerKind {
    pub(crate) const fn as_source_id(self) -> &'static str {
        match self {
            Self::WillingPrice => "willing_price",
            Self::AlertPrice => "alert_price",
        }
    }
}

/// Durable price-crossing episode state for a single `(ticker, plan_version, trigger_kind)` key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PriceEpisodeState {
    pub episode_seq: u64,
    pub currently_triggered: bool,
    #[serde(with = "serde_decimal_str")]
    pub last_observed_price: Decimal,
    #[serde(with = "serde_decimal_str")]
    pub triggered_price: Decimal,
    pub updated_at_ms: u64,
}

/// Single-pass price-crossing observation for one `(ticker, plan_version)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PriceEpisodeObservation {
    pub ticker: String,
    pub plan_version: u64,
    /// `Some(true)` = price at/below willing price; `Some(false)` = price recovered above willing price.
    pub willing_active: Option<bool>,
    /// `Some(true)` = price in alert zone (`willing < price <= alert`); `Some(false)` = price recovered above alert price.
    pub alert_active: Option<bool>,
    pub current_price: Decimal,
}

/// Canonical ledger key for a `(ticker, plan_version, trigger_kind)` episode tracker.
pub(crate) fn episode_key(ticker: &str, plan_version: u64, kind: PriceTriggerKind) -> String {
    format!(
        "{}:pv{}:{}",
        ticker.trim().to_ascii_uppercase(),
        plan_version,
        kind.as_source_id()
    )
}

/// Returns the version number of the latest **committed** understanding judgment (`Confirmed` or
/// `Revoked`) in `record.history`, or `0` if none has ever been committed.
///
/// Unconfirmed drafts (`active_draft`) intentionally do NOT advance this version so editing a
/// draft never spuriously re-triggers already-resolved price or operating-change review items,
/// while revocations DO advance it so pre-confirmation `jv0` acknowledgments cannot suppress
/// reviews after the owner withdraws understanding.
pub(crate) fn confirmed_judgment_version(record: Option<&CompanyUnderstandingRecord>) -> u64 {
    record
        .and_then(|u| {
            u.history
                .iter()
                .rev()
                .find(|v| {
                    matches!(
                        v.status,
                        JudgmentStatus::Confirmed | JudgmentStatus::Revoked
                    )
                })
                .map(|v| v.version)
        })
        .unwrap_or(0)
}

fn has_legacy_willing_resolution(
    resolutions: &BTreeMap<String, ReviewResolutionRecord>,
    ticker: &str,
    plan_version: u64,
) -> bool {
    let canonical = ticker.trim().to_ascii_uppercase();
    let prefix_active = format!("plan_due:{canonical}:valuation_plan:price_reached:jv");
    let prefix_paused = format!("plan_due:{canonical}:valuation_plan:price_reached_paused:jv");
    let suffix = format!(":pv{plan_version}");
    resolutions.keys().any(|k| {
        k.ends_with(&suffix) && (k.starts_with(&prefix_active) || k.starts_with(&prefix_paused))
    })
}

fn apply_single_channel(
    episodes: &mut BTreeMap<String, PriceEpisodeState>,
    key: String,
    active: bool,
    seed_closed_ep1_on_inactive: bool,
    current_price: Decimal,
    now_ms: u64,
) -> bool {
    if active {
        if let Some(state) = episodes.get_mut(&key) {
            if !state.currently_triggered {
                state.episode_seq = state.episode_seq.saturating_add(1);
                state.currently_triggered = true;
                state.triggered_price = current_price;
                state.last_observed_price = current_price;
                state.updated_at_ms = now_ms;
                true
            } else if state.last_observed_price != current_price {
                state.last_observed_price = current_price;
                state.updated_at_ms = now_ms;
                true
            } else {
                false
            }
        } else {
            episodes.insert(
                key,
                PriceEpisodeState {
                    episode_seq: 1,
                    currently_triggered: true,
                    last_observed_price: current_price,
                    triggered_price: current_price,
                    updated_at_ms: now_ms,
                },
            );
            true
        }
    } else if let Some(state) = episodes.get_mut(&key) {
        if state.currently_triggered {
            state.currently_triggered = false;
            state.last_observed_price = current_price;
            state.updated_at_ms = now_ms;
            true
        } else if state.last_observed_price != current_price {
            state.last_observed_price = current_price;
            state.updated_at_ms = now_ms;
            true
        } else {
            false
        }
    } else if seed_closed_ep1_on_inactive {
        episodes.insert(
            key,
            PriceEpisodeState {
                episode_seq: 1,
                currently_triggered: false,
                last_observed_price: current_price,
                triggered_price: current_price,
                updated_at_ms: now_ms,
            },
        );
        true
    } else {
        false
    }
}

/// Applies all observed price-crossing transitions in place, returning `true` if any state changed.
pub(crate) fn apply_price_episode_observations(
    episodes: &mut BTreeMap<String, PriceEpisodeState>,
    resolutions: &BTreeMap<String, ReviewResolutionRecord>,
    observations: &[PriceEpisodeObservation],
    now_ms: u64,
) -> bool {
    let mut changed = false;
    for obs in observations {
        if let Some(willing_active) = obs.willing_active {
            let key = episode_key(
                &obs.ticker,
                obs.plan_version,
                PriceTriggerKind::WillingPrice,
            );
            let seed_closed = !willing_active
                && has_legacy_willing_resolution(resolutions, &obs.ticker, obs.plan_version);
            changed |= apply_single_channel(
                episodes,
                key,
                willing_active,
                seed_closed,
                obs.current_price,
                now_ms,
            );
        }
        if let Some(alert_active) = obs.alert_active {
            let key = episode_key(&obs.ticker, obs.plan_version, PriceTriggerKind::AlertPrice);
            changed |= apply_single_channel(
                episodes,
                key,
                alert_active,
                false,
                obs.current_price,
                now_ms,
            );
        }
    }
    changed
}

/// Builds a [`TodayReviewItem`] for a triggered, alert-reached, paused, or expired valuation plan.
pub(crate) fn build_plan_trigger_item(
    ticker: &str,
    latest: &ValuationPlanVersion,
    trigger: WaitingTrigger,
    price: Decimal,
    jv: u64,
    has_open_operating_change: bool,
    ledger: &TodayReviewLedger,
) -> Option<TodayReviewItem> {
    let pv = latest.version;
    let (source_id, rev_tag, headline, new_evidence, price_summary, paused) = match trigger {
        WaitingTrigger::Triggered {
            willing_price,
            current_price,
            ..
        } => {
            let paused = has_open_operating_change || latest.waiting_plan.needs_review;
            let ep_seq = ledger
                .price_episodes
                .get(&episode_key(ticker, pv, PriceTriggerKind::WillingPrice))
                .map(|e| e.episode_seq)
                .unwrap_or(1);
            let rev_tag = if paused {
                format!("ep{ep_seq}_paused")
            } else {
                format!("ep{ep_seq}")
            };
            let headline = if paused {
                format!(
                    "{ticker} reached {} (willing {}), PAUSED pending operating-change review",
                    current_price.normalize(),
                    willing_price.normalize()
                )
            } else {
                format!(
                    "{ticker} reached {} (at or below willing {})",
                    current_price.normalize(),
                    willing_price.normalize()
                )
            };
            (
                PriceTriggerKind::WillingPrice.as_source_id(),
                rev_tag,
                headline,
                Some(format!("current_price={}", current_price.normalize())),
                Some(PriceVsWillingSummary {
                    current_price,
                    willing_price,
                    trigger_state: if paused {
                        "paused_needs_review".to_owned()
                    } else {
                        "triggered".to_owned()
                    },
                }),
                paused,
            )
        }
        WaitingTrigger::AlertReached {
            willing_price,
            alert_price,
            current_price,
            ..
        } => {
            let paused = has_open_operating_change || latest.waiting_plan.needs_review;
            let ep_seq = ledger
                .price_episodes
                .get(&episode_key(ticker, pv, PriceTriggerKind::AlertPrice))
                .map(|e| e.episode_seq)
                .unwrap_or(1);
            let rev_tag = if paused {
                format!("ep{ep_seq}_paused")
            } else {
                format!("ep{ep_seq}")
            };
            let headline = if paused {
                format!(
                    "{ticker} alert price reached ({} <= {}, willing {}), PAUSED pending operating-change review",
                    current_price.normalize(),
                    alert_price.normalize(),
                    willing_price.normalize()
                )
            } else {
                format!(
                    "{ticker} alert price reached ({} <= {}, willing {})",
                    current_price.normalize(),
                    alert_price.normalize(),
                    willing_price.normalize()
                )
            };
            (
                PriceTriggerKind::AlertPrice.as_source_id(),
                rev_tag,
                headline,
                Some(format!(
                    "current_price={}, alert_price={}, willing_price={}",
                    current_price.normalize(),
                    alert_price.normalize(),
                    willing_price.normalize()
                )),
                Some(PriceVsWillingSummary {
                    current_price,
                    willing_price,
                    trigger_state: if paused {
                        "paused_needs_review".to_owned()
                    } else {
                        "alert_reached".to_owned()
                    },
                }),
                paused,
            )
        }
        WaitingTrigger::PausedNeedsReview {
            willing_price,
            current_price,
        } => (
            "valuation_plan",
            "paused_needs_review".to_owned(),
            format!(
                "{ticker} plan paused for review (price {}, prior willing {})",
                current_price.normalize(),
                willing_price.normalize()
            ),
            Some(format!("current_price={}", current_price.normalize())),
            Some(PriceVsWillingSummary {
                current_price,
                willing_price,
                trigger_state: "paused_needs_review".to_owned(),
            }),
            true,
        ),
        WaitingTrigger::Expired {
            willing_price,
            expires_at_ms,
        } => (
            "valuation_plan",
            "expired".to_owned(),
            format!(
                "{ticker} waiting plan expired (expires_at_ms={expires_at_ms}, willing {})",
                willing_price.normalize()
            ),
            Some(format!("current_price={}", price.normalize())),
            Some(PriceVsWillingSummary {
                current_price: price,
                willing_price,
                trigger_state: "expired".to_owned(),
            }),
            has_open_operating_change || latest.waiting_plan.needs_review,
        ),
        WaitingTrigger::NoWillingPrice | WaitingTrigger::Waiting { .. } => return None,
    };

    let item_key = build_item_key("plan_due", ticker, source_id, &rev_tag, jv, pv);
    let legacy_ep1_key = if source_id == PriceTriggerKind::WillingPrice.as_source_id()
        && matches!(rev_tag.as_str(), "ep1" | "ep1_paused")
    {
        let legacy_rev = if paused {
            "price_reached_paused"
        } else {
            "price_reached"
        };
        Some(build_item_key(
            "plan_due",
            ticker,
            "valuation_plan",
            legacy_rev,
            jv,
            pv,
        ))
    } else {
        None
    };
    let resolution = ledger
        .resolutions
        .get(&item_key)
        .or_else(|| {
            legacy_ep1_key
                .as_deref()
                .and_then(|k| ledger.resolutions.get(k))
        })
        .cloned();
    Some(TodayReviewItem {
        item_key,
        category: ReviewCategory::PlanDueOrPriceReached,
        ticker: ticker.to_owned(),
        source_id: source_id.to_owned(),
        source_revision: rev_tag,
        judgment_version: jv,
        plan_version: pv,
        condition_outcome: if paused {
            ConditionCheckOutcome::NeedsVerification {
                missing_items: vec![
                    "Re-confirm understanding and valuation premises before paper allocation"
                        .to_owned(),
                ],
            }
        } else {
            ConditionCheckOutcome::Triggered
        },
        headline,
        prior_assumption: if latest.waiting_plan.waiting_reason.is_empty() {
            None
        } else {
            Some(latest.waiting_plan.waiting_reason.clone())
        },
        new_evidence,
        price_vs_willing: price_summary,
        plan_paused_for_review: paused,
        resolution,
    })
}

/// Collision-free encoding of `condition_id` into a canonical `item_key` `source_id` segment
/// (escapes `%` and `:` bijectively so e.g. `renewal:drop` and `renewal_drop` never collide).
fn encode_condition_source_id(condition_id: &str) -> String {
    let mut out = String::with_capacity(condition_id.len());
    for ch in condition_id.chars() {
        match ch {
            '%' => out.push_str("%25"),
            ':' => out.push_str("%3A"),
            other => out.push(other),
        }
    }
    out
}

/// Deterministic `source_revision` fingerprint over all material fields of a `PremiseChallenged`
/// verdict so distinct observations from the same source document never collide.
pub(crate) fn operating_challenge_revision(verdict: &OperatingConditionVerdict) -> Option<String> {
    let OperatingConditionVerdict::PremiseChallenged {
        prior_assumption,
        observed_value,
        threshold,
        evidence_ref,
        source_sha256,
    } = verdict
    else {
        return None;
    };
    let mut hasher = Sha256::new();
    hasher.update(source_sha256.as_bytes());
    hasher.update(b"\0");
    hasher.update(observed_value.normalize().to_string().as_bytes());
    hasher.update(b"\0");
    if let Some(t) = threshold {
        hasher.update(t.normalize().to_string().as_bytes());
    }
    hasher.update(b"\0");
    hasher.update(evidence_ref.as_bytes());
    hasher.update(b"\0");
    hasher.update(prior_assumption.as_bytes());
    let digest = hasher.finalize();
    let mut fp_hex = String::with_capacity(16);
    for byte in &digest[..8] {
        use std::fmt::Write as _;
        let _ = write!(&mut fp_hex, "{byte:02x}");
    }
    Some(format!("verdict_{fp_hex}"))
}

/// Returns true when the exact `(ticker, condition_id, verdict_fingerprint)` operating challenge
/// already has a completed (non-pending-pause) owner resolution in `workbench/today_reviews.json`.
pub(crate) fn is_operating_challenge_resolved(
    paths: &WorkspacePaths,
    ticker: &str,
    condition_id: &str,
    verdict: &OperatingConditionVerdict,
) -> Result<bool> {
    let Some(source_revision) = operating_challenge_revision(verdict) else {
        return Ok(false);
    };
    let ledger = crate::today_review::load_today_review_ledger(paths)?;
    let source_id = encode_condition_source_id(condition_id);
    let prefix = format!(
        "operating_change:{}:{}:{}:jv",
        ticker.trim().to_ascii_uppercase(),
        source_id.trim(),
        source_revision.trim()
    );
    Ok(ledger
        .resolutions
        .keys()
        .any(|k| k.starts_with(&prefix) && !ledger.pending_plan_pauses.contains_key(k)))
}

fn challenged_verdict_to_signal(
    ticker: &str,
    condition_id: &str,
    checked_at_ms: u64,
    verdict: &OperatingConditionVerdict,
) -> Option<ReviewFilingSignal> {
    let OperatingConditionVerdict::PremiseChallenged {
        prior_assumption,
        observed_value,
        threshold,
        evidence_ref,
        source_sha256,
    } = verdict
    else {
        return None;
    };
    let source_id = encode_condition_source_id(condition_id);
    let sha_prefix: String = source_sha256.chars().take(16).collect();
    let source_revision = operating_challenge_revision(verdict)?;
    let evidence = match threshold {
        Some(t) => format!(
            "observed={} vs threshold={} ({evidence_ref}; sha256={sha_prefix})",
            observed_value.normalize(),
            t.normalize()
        ),
        None => format!(
            "observed={} ({evidence_ref}; sha256={sha_prefix})",
            observed_value.normalize()
        ),
    };
    Some(ReviewFilingSignal {
        ticker: ticker.to_owned(),
        source_id,
        source_revision,
        headline: format!(
            "{ticker} operating premise challenged ({condition_id}): {prior_assumption}"
        ),
        new_evidence: evidence,
        prior_assumption: Some(prior_assumption.clone()),
        undermines_assumption: true,
        missing_fields: Vec::new(),
        global_rank: None,
        published_at_ms: checked_at_ms,
    })
}

/// Returns true when the exact `(ticker, source_id, source_revision)` operating challenge was
/// already resolved by the owner on an earlier `(jv, pv)` before the owner revised their
/// judgment or valuation plan, so revising a plan does not re-trigger and re-pause in a loop.
fn already_resolved_on_prior_version(
    ledger: &TodayReviewLedger,
    ticker: &str,
    source_id: &str,
    source_revision: &str,
    current_jv: u64,
    current_pv: u64,
) -> bool {
    let prefix = format!(
        "operating_change:{}:{}:{}:jv",
        ticker.trim().to_ascii_uppercase(),
        source_id.trim(),
        source_revision.trim()
    );
    let current_key = build_item_key(
        "operating_change",
        ticker,
        source_id,
        source_revision,
        current_jv,
        current_pv,
    );
    if ledger.resolutions.contains_key(&current_key) {
        return false;
    }
    ledger
        .resolutions
        .keys()
        .any(|k| k.starts_with(&prefix) && !ledger.pending_plan_pauses.contains_key(k))
}

/// Loads active `PremiseChallenged` verdicts (`active_challenges`, which survive subsequent
/// missing-data checks while clearing on `Intact`, separate from immutable `challenged_history`)
/// for all scoped tickers and projects them into deterministic `OperatingChange` review signals.
pub(crate) fn load_operating_monitor_signals(
    paths: &WorkspacePaths,
    scoped_tickers: &BTreeSet<String>,
) -> Result<Vec<ReviewFilingSignal>> {
    let ledger = crate::today_review::load_today_review_ledger(paths)?;
    let mut signals = Vec::new();
    for ticker in scoped_tickers {
        let Some(report) = operating_monitor::load_latest_operating_report(paths, ticker)? else {
            continue;
        };
        let current_jv = confirmed_judgment_version(
            crate::understanding::load_understanding(paths, ticker)?.as_ref(),
        );
        let current_pv = crate::valuation_plan::load_valuation_history(paths, ticker)?
            .map(|h| h.current_version)
            .unwrap_or(0);
        for record in report.active_challenges.values() {
            if let Some(sig) = challenged_verdict_to_signal(
                ticker,
                &record.condition_id,
                record.checked_at_ms,
                &record.verdict,
            ) && !already_resolved_on_prior_version(
                &ledger,
                ticker,
                &sig.source_id,
                &sig.source_revision,
                current_jv,
                current_pv,
            ) {
                signals.push(sig);
            }
        }
    }
    Ok(signals)
}
