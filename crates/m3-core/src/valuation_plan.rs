//! Deterministic `Decimal` valuation scenarios, owner waiting plans, and immutable history (`m3-core::valuation_plan`).
//! Persisted atomically under protected `workbench/valuation_plans/<TICKER>.json`; never zero-fills
//! missing inputs or auto-fills owner-supplied `willing_price`/`alert_price` from scenario values.

use crate::domain_types::Ticker;
use crate::i18n::UiLang;
use crate::model::{PriceSnapshot, parse_decimal_token, serde_decimal_opt};
use crate::understanding::CompanyUnderstandingRecord;

mod serde_decimal_str {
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
use crate::store::{WorkspacePaths, now_ms, read_json, write_json_atomic};
use anyhow::{Context, Result, bail, ensure};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

/// Current schema version for persisted `workbench/valuation_plans/<TICKER>.json` files.
pub const VALUATION_PLAN_SCHEMA_VERSION: u32 = 1;
/// Subdirectory under `workbench/` storing versioned valuation plans.
pub const VALUATION_PLANS_SUBDIR: &str = "valuation_plans";
/// Default deterministic formula description recorded on each version.
pub const DEFAULT_FORMULA_DESCRIPTION: &str = "reference_price = per_share_owner_earnings * multiple (pure Decimal; missing inputs never zero-filled)";

static VALUATION_STORE_MUTEX: OnceLock<Mutex<()>> = OnceLock::new();

/// Owner-entered inputs for a single valuation scenario (for example `"conservative"` or `"base"`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValuationScenarioInput {
    pub label: String,
    #[serde(default, with = "serde_decimal_opt")]
    pub per_share_owner_earnings: Option<Decimal>,
    #[serde(default, with = "serde_decimal_opt")]
    pub multiple: Option<Decimal>,
    pub assumptions_source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maintenance_capex_note: Option<String>,
}

/// Deterministic calculation outcome for a [`ValuationScenarioInput`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ScenarioCalculation {
    Computed {
        #[serde(with = "serde_decimal_str")]
        reference_price: Decimal,
    },
    MissingInput {
        missing_fields: Vec<String>,
    },
}

/// Paired scenario input and deterministic calculation output frozen in a plan version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValuationScenarioResult {
    pub input: ValuationScenarioInput,
    pub calculation: ScenarioCalculation,
}

/// Owner's explicit waiting plan, strictly separated from calculated scenario reference prices.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct OwnerWaitingPlan {
    /// Strictly owner-supplied willing price; never auto-filled from scenario reference prices.
    #[serde(default, with = "serde_decimal_opt")]
    pub willing_price: Option<Decimal>,
    /// Optional price reminder; setting an alert never creates a paper trade order.
    #[serde(default, with = "serde_decimal_opt")]
    pub alert_price: Option<Decimal>,
    /// Owner's plain-language waiting reason or note when deferring valuation.
    #[serde(default)]
    pub waiting_reason: String,
    /// Optional plan expiration timestamp (epoch milliseconds).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at_ms: Option<u64>,
    /// Optional link to the owner's confirmed understanding judgment version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linked_judgment_version: Option<u64>,
    /// Optional immutable evidence snapshot ID captured at valuation time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence_snapshot_id: Option<String>,
    /// When `true`, the waiting plan is paused pending owner re-review of changed premises.
    #[serde(default)]
    pub needs_review: bool,
}

/// Immutable versioned snapshot of valuation scenarios and waiting plan for a company.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ValuationPlanVersion {
    pub version: u64,
    pub created_at_ms: u64,
    pub formula_description: String,
    pub scenarios: Vec<ValuationScenarioResult>,
    pub waiting_plan: OwnerWaitingPlan,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bound_evidence: Option<crate::understanding_evidence::PlanBoundEvidence>,
}

/// Append-only history of all valuation plan versions for a single company.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompanyValuationHistory {
    pub schema_version: u32,
    pub ticker: String,
    pub current_version: u64,
    pub versions: Vec<ValuationPlanVersion>,
}

/// Request to append a new immutable [`ValuationPlanVersion`] with optimistic concurrency control.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SaveValuationPlanRequest {
    pub ticker: String,
    /// Must equal the currently persisted `current_version` (`0` when creating version 1).
    pub expected_version: u64,
    pub scenarios: Vec<ValuationScenarioInput>,
    pub waiting_plan: OwnerWaitingPlan,
    #[serde(default)]
    pub formula_description: Option<String>,
}

/// Only the owner-supplied thresholds participate in price comparisons.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum WaitingTrigger {
    NoWillingPrice,
    MissingQuote,
    PausedNeedsReview {
        #[serde(serialize_with = "serde_decimal_opt::serialize")]
        willing_price: Option<Decimal>,
        #[serde(serialize_with = "serde_decimal_opt::serialize")]
        current_price: Option<Decimal>,
    },
    Expired {
        #[serde(serialize_with = "serde_decimal_opt::serialize")]
        willing_price: Option<Decimal>,
        expires_at_ms: u64,
    },
    Triggered {
        #[serde(with = "serde_decimal_str")]
        willing_price: Decimal,
        #[serde(with = "serde_decimal_str")]
        current_price: Decimal,
        #[serde(with = "serde_decimal_str")]
        margin_below_willing_pct: Decimal,
    },
    AlertReached {
        #[serde(serialize_with = "serde_decimal_opt::serialize")]
        willing_price: Option<Decimal>,
        #[serde(with = "serde_decimal_str")]
        alert_price: Decimal,
        #[serde(with = "serde_decimal_str")]
        current_price: Decimal,
        #[serde(serialize_with = "serde_decimal_opt::serialize")]
        distance_above_willing_pct: Option<Decimal>,
    },
    Waiting {
        #[serde(serialize_with = "serde_decimal_opt::serialize")]
        willing_price: Option<Decimal>,
        #[serde(with = "serde_decimal_str")]
        current_price: Decimal,
        #[serde(serialize_with = "serde_decimal_opt::serialize")]
        distance_above_willing_pct: Option<Decimal>,
    },
}

/// Explicit prices are as-of inputs, never assigned a fictitious market timestamp.
#[derive(Debug, Clone)]
pub enum PlanQuote {
    Current(Decimal),
    Cached(PriceSnapshot),
    Missing,
}

impl PlanQuote {
    /// Keep rejected sessions for diagnostics. Only the evaluator may use a quote for comparison.
    pub fn load(paths: &WorkspacePaths, ticker: &str) -> Self {
        read_json::<PriceSnapshot>(&paths.price_path(ticker))
            .ok()
            .filter(|q| q.symbol.eq_ignore_ascii_case(ticker))
            .map_or(Self::Missing, Self::Cached)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvaluatedPlanStatus {
    pub trigger: WaitingTrigger,
    pub investment_eligible: bool,
    #[serde(serialize_with = "serde_decimal_opt::serialize")]
    pub quote_price: Option<Decimal>,
    pub quote_timestamp_ms: Option<u64>,
    pub quote_fresh: Option<bool>,
    pub validity_reason: PlanValidityReason,
    pub plan_version: u64,
    pub linked_judgment_version: Option<u64>,
}

impl EvaluatedPlanStatus {
    pub(crate) fn hold_for_review(&mut self, plan: &OwnerWaitingPlan) {
        if !matches!(self.trigger, WaitingTrigger::PausedNeedsReview { .. }) {
            self.trigger = WaitingTrigger::PausedNeedsReview {
                willing_price: plan.willing_price,
                current_price: self.evaluated_price(),
            };
            self.investment_eligible = false;
            self.validity_reason = PlanValidityReason::NeedsReview;
        }
    }

    pub fn evaluated_price(&self) -> Option<Decimal> {
        self.quote_price.filter(|_| self.quote_fresh != Some(false))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanValidityReason {
    InvalidJudgment,
    NeedsReview,
    Expired,
    NoThreshold,
    MissingQuote,
    InvalidSession,
    AlertOnly,
    AlertReached,
    Waiting,
    Unlinked,
    Eligible,
}

impl PlanValidityReason {
    pub fn message(self, l: UiLang) -> &'static str {
        match self {
            Self::InvalidJudgment => l.t(
                "关联判断已失效，请重新确认理解与持有意愿",
                "Linked judgment is no longer valid. Reconfirm understanding and ownership.",
            ),
            Self::NeedsReview => l.t(
                "计划已暂停，请复查原有假设",
                "Plan paused. Review the original assumptions.",
            ),
            Self::Expired => l.t(
                "计划已过期，请复查有效期",
                "Plan expired. Review its expiry date.",
            ),
            Self::NoThreshold => l.t("未设定愿付价或提醒价", "No willing price or alert set."),
            Self::MissingQuote => l.t("缺少报价，等待行情更新", "Waiting for a quote."),
            Self::InvalidSession => l.t(
                "报价已过期或无效，等待行情更新",
                "Quote stale or invalid. Waiting for an update.",
            ),
            Self::AlertOnly => l.t(
                "提醒已到，尚未设定愿付价，不具备模拟投入资格",
                "Alert reached. No willing price set. Ineligible for paper allocation.",
            ),
            Self::AlertReached => l.t(
                "提醒已到，尚未触及愿付价，不具备模拟投入资格",
                "Alert only. Willing price has not been reached.",
            ),
            Self::Waiting => l.t(
                "尚未触及设定价格",
                "Price thresholds have not been reached.",
            ),
            Self::Unlinked => l.t(
                "未关联本人确认看懂且愿意拥有的判断",
                "No linked confirmation of understanding and willingness to own.",
            ),
            Self::Eligible => l.t(
                "已触及愿付价，关联的本人确认仍有效",
                "Willing price reached with an active owner confirmation.",
            ),
        }
    }
}

/// Directory storing versioned valuation plan histories inside protected `workbench/`.
pub fn valuation_plans_dir(paths: &WorkspacePaths) -> PathBuf {
    paths.workbench_dir.join(VALUATION_PLANS_SUBDIR)
}

/// Returns the canonical protected path `workbench/valuation_plans/<TICKER>.json`.
pub fn valuation_plan_path(paths: &WorkspacePaths, ticker: &str) -> Result<PathBuf> {
    let parsed = Ticker::parse(ticker).map_err(|e| anyhow::anyhow!("{e}"))?;
    let safe = crate::market::safe_symbol_filename(parsed.as_str());
    Ok(valuation_plans_dir(paths).join(format!("{safe}.json")))
}

pub(crate) fn check_no_symlink_components(base: &Path, rel: &Path) -> Result<()> {
    let mut cursor = base.to_path_buf();
    for component in rel.components() {
        cursor.push(component);
        match fs::symlink_metadata(&cursor) {
            Ok(meta) => {
                ensure!(
                    !meta.file_type().is_symlink(),
                    "refusing to follow symlink at {}",
                    cursor.display()
                );
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => break,
            Err(err) => return Err(err).with_context(|| format!("inspect {}", cursor.display())),
        }
    }
    Ok(())
}

pub(crate) fn with_valuation_lock<T>(
    paths: &WorkspacePaths,
    op: impl FnOnce() -> Result<T>,
) -> Result<T> {
    let _in_proc = VALUATION_STORE_MUTEX
        .get_or_init(|| Mutex::new(()))
        .lock()
        .map_err(|_| anyhow::anyhow!("valuation plan store mutex poisoned"))?;
    let dir = valuation_plans_dir(paths);
    let rel = Path::new("workbench").join(VALUATION_PLANS_SUBDIR);
    check_no_symlink_components(&paths.repo_root, &rel)?;
    fs::create_dir_all(&dir)
        .with_context(|| format!("create valuation plans dir {}", dir.display()))?;
    let lock_path = dir.join(".store.lock");
    let lock_file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&lock_path)
        .with_context(|| format!("open valuation plan lock {}", lock_path.display()))?;
    lock_file
        .lock()
        .with_context(|| format!("lock valuation plan store {}", lock_path.display()))?;
    let res = op();
    let _ = lock_file.unlock();
    res
}

/// Evaluates a single [`ValuationScenarioInput`] deterministically using `rust_decimal::Decimal`.
///
/// Missing inputs yield [`ScenarioCalculation::MissingInput`] rather than defaulting to zero.
pub fn evaluate_scenario(input: &ValuationScenarioInput) -> Result<ValuationScenarioResult> {
    let label = input.label.trim();
    ensure!(
        !label.is_empty(),
        "valuation scenario label must not be empty"
    );

    let mut missing_fields = Vec::new();
    if input.per_share_owner_earnings.is_none() {
        missing_fields.push("per_share_owner_earnings".to_owned());
    }
    if input.multiple.is_none() {
        missing_fields.push("multiple".to_owned());
    }

    let calculation = if !missing_fields.is_empty() {
        ScenarioCalculation::MissingInput { missing_fields }
    } else if let (Some(oe), Some(mult)) = (input.per_share_owner_earnings, input.multiple) {
        ensure!(
            oe > Decimal::ZERO,
            "scenario `{label}` per_share_owner_earnings must be positive (got {oe})"
        );
        ensure!(
            mult > Decimal::ZERO,
            "scenario `{label}` multiple must be positive (got {mult})"
        );
        let reference_price = oe
            .checked_mul(mult)
            .with_context(|| {
                format!("decimal overflow computing scenario `{label}` ({oe} * {mult})")
            })?
            .normalize();
        ScenarioCalculation::Computed { reference_price }
    } else {
        bail!("unreachable missing input branch for scenario `{label}`");
    };

    let mut normalized_input = input.clone();
    normalized_input.label = label.to_owned();
    Ok(ValuationScenarioResult {
        input: normalized_input,
        calculation,
    })
}

/// Deterministically recomputes all scenarios in a historical [`ValuationPlanVersion`] from its
/// frozen inputs, allowing past decisions to be re-verified independently of newer revisions.
pub fn recompute_version_scenarios(
    version: &ValuationPlanVersion,
) -> Result<Vec<ValuationScenarioResult>> {
    version
        .scenarios
        .iter()
        .map(|s| evaluate_scenario(&s.input))
        .collect()
}

/// One decision for Company, Today and CLI. Callers supply ticker-bound workspace
/// snapshots so rendering never performs I/O. Only a confirmed willing-price hit qualifies.
pub fn evaluate_plan_status(
    version: &ValuationPlanVersion,
    record: Option<&CompanyUnderstandingRecord>,
    quote: &PlanQuote,
    now: u64,
) -> Result<EvaluatedPlanStatus> {
    use PlanValidityReason as Reason;
    let linked = version.waiting_plan.linked_judgment_version;
    let valid =
        linked.is_some_and(|v| record.is_some_and(|r| is_active_confirmed_eligible_judgment(r, v)));
    let (quote_price, quote_timestamp_ms, quote_fresh) = match quote {
        PlanQuote::Current(p) => (Some(*p), None, None),
        PlanQuote::Missing => (None, None, None),
        PlanQuote::Cached(q) => (
            Some(q.price),
            q.market_time_ms,
            Some(crate::market::validate_quote_session(q, now).is_ok()),
        ),
    };
    let usable = quote_price.filter(|_| quote_fresh != Some(false));
    let invalid_link = linked.is_some() && !valid;
    let trigger = evaluate_trigger(&version.waiting_plan, usable, now, invalid_link)?;
    let validity_reason = match trigger {
        WaitingTrigger::PausedNeedsReview { .. } if invalid_link => Reason::InvalidJudgment,
        WaitingTrigger::PausedNeedsReview { .. } => Reason::NeedsReview,
        WaitingTrigger::Expired { .. } => Reason::Expired,
        WaitingTrigger::NoWillingPrice => Reason::NoThreshold,
        WaitingTrigger::MissingQuote if quote_fresh == Some(false) => Reason::InvalidSession,
        WaitingTrigger::MissingQuote => Reason::MissingQuote,
        WaitingTrigger::AlertReached {
            willing_price: None,
            ..
        } => Reason::AlertOnly,
        WaitingTrigger::AlertReached { .. } => Reason::AlertReached,
        WaitingTrigger::Waiting { .. } => Reason::Waiting,
        WaitingTrigger::Triggered { .. } if valid => Reason::Eligible,
        WaitingTrigger::Triggered { .. } => Reason::Unlinked,
    };
    Ok(EvaluatedPlanStatus {
        trigger,
        investment_eligible: validity_reason == Reason::Eligible,
        quote_price,
        quote_timestamp_ms,
        quote_fresh,
        validity_reason,
        plan_version: version.version,
        linked_judgment_version: linked,
    })
}

fn evaluate_trigger(
    plan: &OwnerWaitingPlan,
    price: Option<Decimal>,
    now: u64,
    invalid_link: bool,
) -> Result<WaitingTrigger> {
    let willing_price = plan.willing_price;
    if plan.needs_review || invalid_link {
        return Ok(WaitingTrigger::PausedNeedsReview {
            willing_price,
            current_price: price,
        });
    }
    if let Some(expires_at_ms) = plan.expires_at_ms
        && now >= expires_at_ms
    {
        return Ok(WaitingTrigger::Expired {
            willing_price,
            expires_at_ms,
        });
    }
    if willing_price.is_none() && plan.alert_price.is_none() {
        return Ok(WaitingTrigger::NoWillingPrice);
    }
    let Some(current_price) = price else {
        return Ok(WaitingTrigger::MissingQuote);
    };
    ensure!(
        current_price > Decimal::ZERO,
        "current_price must be positive (got {current_price})"
    );
    // Compare unrounded prices. Only the reported percentage is rounded to two decimals.
    let mut distance_above_willing_pct = None;
    if let Some(willing_price) = willing_price {
        ensure!(
            willing_price > Decimal::ZERO,
            "willing_price must be positive (got {willing_price})"
        );
        let pct = current_price
            .checked_sub(willing_price)
            .and_then(|v| v.abs().checked_mul(Decimal::from(100)))
            .and_then(|v| v.checked_div(willing_price))
            .context("decimal overflow computing willing price percentage")?
            .round_dp(2)
            .normalize();
        if current_price <= willing_price {
            return Ok(WaitingTrigger::Triggered {
                willing_price,
                current_price,
                margin_below_willing_pct: pct,
            });
        }
        distance_above_willing_pct = Some(pct);
    }
    if let Some(alert_price) = plan.alert_price
        && current_price <= alert_price
    {
        return Ok(WaitingTrigger::AlertReached {
            willing_price,
            alert_price,
            current_price,
            distance_above_willing_pct,
        });
    }
    Ok(WaitingTrigger::Waiting {
        willing_price,
        current_price,
        distance_above_willing_pct,
    })
}

/// Historical threshold comparison only. Does not assert investment eligibility.
pub fn evaluate_plan_trigger(
    version: &ValuationPlanVersion,
    current_price: Decimal,
    now: u64,
) -> Result<WaitingTrigger> {
    evaluate_trigger(&version.waiting_plan, Some(current_price), now, false)
}

/// Evaluate a supplied price against the workspace's current confirmation.
pub fn evaluate_plan_trigger_checked(
    paths: &WorkspacePaths,
    ticker: &str,
    version: &ValuationPlanVersion,
    current_price: Decimal,
    now: u64,
) -> Result<WaitingTrigger> {
    let record = crate::understanding::load_understanding(paths, ticker)?;
    Ok(evaluate_plan_status(
        version,
        record.as_ref(),
        &PlanQuote::Current(current_price),
        now,
    )?
    .trigger)
}

fn is_active_confirmed_eligible_judgment(
    rec: &crate::understanding::CompanyUnderstandingRecord,
    version: u64,
) -> bool {
    crate::understanding::is_owner_eligible(rec)
        && rec.history.last().is_some_and(|v| v.version == version)
}

fn validate_linked_judgment_version(
    paths: &WorkspacePaths,
    ticker: &str,
    linked_version: u64,
    allow_historical_for_pause: bool,
) -> Result<()> {
    let rec = crate::understanding::load_understanding(paths, ticker)?.with_context(|| {
        format!(
            "cannot link valuation plan for {ticker} to judgment v{linked_version}: no understanding record exists"
        )
    })?;
    if allow_historical_for_pause {
        ensure!(
            rec.history.iter().any(|v| v.version == linked_version),
            "cannot link paused valuation plan for {ticker} to non-existent judgment v{linked_version}"
        );
        return Ok(());
    }
    let matched = rec
        .history
        .iter()
        .find(|v| v.version == linked_version)
        .with_context(|| {
            format!(
                "cannot link valuation plan for {ticker} to non-existent judgment v{linked_version}"
            )
        })?;
    ensure!(
        matched.status == crate::understanding::JudgmentStatus::Confirmed,
        "cannot link valuation plan for {ticker} to judgment v{linked_version} with status `{}` (must be `confirmed`)",
        matched.status
    );
    ensure!(
        matched.origin == crate::understanding::JudgmentOrigin::HumanDirect
            && matched.confirmed_at_ms.is_some(),
        "cannot link valuation plan for {ticker} to judgment v{linked_version}: requires human_direct confirmation"
    );
    ensure!(
        matched.understanding == crate::understanding::UnderstandingLevel::Understood
            && matched.willing_to_own == crate::understanding::OwnershipWillingness::Yes,
        "cannot link valuation plan for {ticker} to judgment v{linked_version} ({}/{}); requires understood + yes",
        matched.understanding,
        matched.willing_to_own
    );
    ensure!(
        rec.history
            .last()
            .is_some_and(|latest| latest.version == linked_version),
        "cannot link valuation plan for {ticker} to superseded judgment v{linked_version}"
    );
    Ok(())
}

/// Flags an active valuation waiting plan with `needs_review = true` by appending a new immutable
/// version, pausing it while preserving all prior versions verbatim.
pub fn pause_valuation_plan_for_review(
    paths: &WorkspacePaths,
    ticker: &str,
    reason: &str,
) -> Result<Option<ValuationPlanVersion>> {
    let parsed = Ticker::parse(ticker).map_err(|e| anyhow::anyhow!("{e}"))?;
    with_valuation_lock(paths, || {
        let Some(mut history) = load_valuation_history(paths, parsed.as_str())? else {
            return Ok(None);
        };
        let Some(latest) = history.versions.last().cloned() else {
            return Ok(None);
        };
        if latest.waiting_plan.needs_review {
            return Ok(Some(latest));
        }

        let mut waiting_plan = latest.waiting_plan.clone();
        waiting_plan.needs_review = true;
        let trimmed_reason = reason.trim();
        if !trimmed_reason.is_empty() {
            if waiting_plan.waiting_reason.is_empty() {
                waiting_plan.waiting_reason = format!("Paused for review: {trimmed_reason}");
            } else if !waiting_plan.waiting_reason.contains(trimmed_reason) {
                waiting_plan.waiting_reason = format!(
                    "{} [Paused for review: {}]",
                    waiting_plan.waiting_reason, trimmed_reason
                );
            }
        }

        let next_version = history
            .current_version
            .checked_add(1)
            .context("valuation plan version overflow")?;
        let version = ValuationPlanVersion {
            version: next_version,
            created_at_ms: now_ms(),
            formula_description: latest.formula_description,
            scenarios: latest.scenarios,
            waiting_plan,
            bound_evidence: latest.bound_evidence,
        };
        history.current_version = next_version;
        history.versions.push(version.clone());

        let path = valuation_plan_path(paths, parsed.as_str())?;
        write_json_atomic(&path, &history)?;
        Ok(Some(version))
    })
}

/// Loads the append-only [`CompanyValuationHistory`] for `ticker` without mutating disk state.
pub fn load_valuation_history(
    paths: &WorkspacePaths,
    ticker: &str,
) -> Result<Option<CompanyValuationHistory>> {
    let parsed = Ticker::parse(ticker).map_err(|e| anyhow::anyhow!("{e}"))?;
    let safe = crate::market::safe_symbol_filename(parsed.as_str());
    let rel = PathBuf::from("workbench")
        .join(VALUATION_PLANS_SUBDIR)
        .join(format!("{safe}.json"));
    check_no_symlink_components(&paths.repo_root, &rel)?;
    let path = paths.repo_root.join(&rel);
    match fs::symlink_metadata(&path) {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err).with_context(|| format!("inspect {}", path.display())),
        Ok(meta) => {
            ensure!(
                !meta.file_type().is_symlink() && meta.is_file(),
                "valuation plan path {} must be a regular file",
                path.display()
            );
            let history: CompanyValuationHistory = read_json(&path)?;
            ensure!(
                history.schema_version == VALUATION_PLAN_SCHEMA_VERSION,
                "unsupported valuation plan schema_version {} (expected {})",
                history.schema_version,
                VALUATION_PLAN_SCHEMA_VERSION
            );
            ensure!(
                history.ticker.eq_ignore_ascii_case(parsed.as_str()),
                "valuation plan file {} ticker mismatch: expected {}, found {}",
                path.display(),
                parsed.as_str(),
                history.ticker
            );
            Ok(Some(history))
        }
    }
}

/// Appends a new immutable [`ValuationPlanVersion`] for `req.ticker` after verifying
/// `req.expected_version`, preserving all prior versions verbatim.
pub fn save_valuation_plan(
    paths: &WorkspacePaths,
    req: &SaveValuationPlanRequest,
) -> Result<ValuationPlanVersion> {
    let ticker = Ticker::parse(&req.ticker).map_err(|e| anyhow::anyhow!("{e}"))?;
    if let Some(wp) = req.waiting_plan.willing_price {
        ensure!(
            wp > Decimal::ZERO,
            "willing_price must be positive (got {wp})"
        );
    }
    if let Some(ap) = req.waiting_plan.alert_price {
        ensure!(
            ap > Decimal::ZERO,
            "alert_price must be positive (got {ap})"
        );
    }

    let scenarios: Vec<ValuationScenarioResult> = req
        .scenarios
        .iter()
        .map(evaluate_scenario)
        .collect::<Result<Vec<_>>>()?;

    let mut waiting_plan = req.waiting_plan.clone();
    if let Some(linked_ver) = waiting_plan.linked_judgment_version {
        validate_linked_judgment_version(
            paths,
            ticker.as_str(),
            linked_ver,
            waiting_plan.needs_review,
        )?;
    }
    let mut bound_evidence = crate::understanding_evidence::carry_judgment_evidence_to_plan(
        paths,
        ticker.as_str(),
        &mut waiting_plan,
    )?;
    if let Some(id) = waiting_plan.evidence_snapshot_id.as_deref() {
        let verified = crate::evidence_snapshot::verify_evidence_snapshot(paths, id)
            .with_context(|| format!("verify explicit evidence_snapshot_id `{id}`"))?;
        ensure!(
            verified.ticker.eq_ignore_ascii_case(ticker.as_str()),
            "evidence snapshot `{id}` belongs to {}, not {}",
            verified.ticker,
            ticker.as_str()
        );
    } else if let Some(snap) =
        crate::evidence_snapshot::capture_evidence_snapshot_for_ticker(paths, ticker.as_str())?
    {
        waiting_plan.evidence_snapshot_id = Some(snap.snapshot_id.clone());
        if let Some(ref mut ev) = bound_evidence {
            ev.evidence_snapshot_id = Some(snap.snapshot_id);
            ev.has_primary_evidence = true;
        }
    }

    let formula_description = req
        .formula_description
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(DEFAULT_FORMULA_DESCRIPTION)
        .to_owned();

    with_valuation_lock(paths, || {
        let mut history = load_valuation_history(paths, ticker.as_str())?.unwrap_or_else(|| {
            CompanyValuationHistory {
                schema_version: VALUATION_PLAN_SCHEMA_VERSION,
                ticker: ticker.as_str().to_owned(),
                current_version: 0,
                versions: Vec::new(),
            }
        });
        ensure!(
            history.current_version == req.expected_version,
            "valuation plan version conflict for {}: expected version {}, actual version {}",
            ticker.as_str(),
            req.expected_version,
            history.current_version
        );

        let next_version = history
            .current_version
            .checked_add(1)
            .context("valuation plan version overflow")?;
        let version = ValuationPlanVersion {
            version: next_version,
            created_at_ms: now_ms(),
            formula_description,
            scenarios,
            waiting_plan,
            bound_evidence,
        };
        history.current_version = next_version;
        history.versions.push(version.clone());

        let path = valuation_plan_path(paths, ticker.as_str())?;
        write_json_atomic(&path, &history)?;
        Ok(version)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_ws(label: &str) -> WorkspacePaths {
        let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "m3-valuation-{label}-{}-{}-{seq}",
            std::process::id(),
            now_ms()
        ));
        let _ = fs::remove_dir_all(&root);
        let paths = WorkspacePaths::from_root(root);
        let _ = fs::create_dir_all(&paths.workbench_dir);
        paths
    }

    #[test]
    fn qinghe_membership_store_scenarios_willing_price_and_immutable_history() -> Result<()> {
        let paths = temp_ws("qinghe");

        // Seed confirmed owner-eligible understanding v1 for QINGHE before linking `Some(1)`.
        let _ = crate::understanding::confirm_understanding(
            &paths,
            &crate::understanding::ConfirmUnderstandingRequest {
                ticker: "QINGHE".to_owned(),
                expected_version: 0,
                origin: crate::understanding::JudgmentOrigin::HumanDirect,
                understanding: crate::understanding::UnderstandingLevel::Understood,
                willing_to_own: crate::understanding::OwnershipWillingness::Yes,
                notes: crate::understanding::SixQuestionNotes::default(),
                change_summary: "Initial confirmed understanding".to_owned(),
                evidence_snapshot_id: None,
            },
        )?;

        // 1. Qinghe Membership Store: 3 * 15 = 45 (conservative), 4 * 18 = 72 (base), no willing_price yet.
        let v1 = save_valuation_plan(
            &paths,
            &SaveValuationPlanRequest {
                ticker: "QINGHE".to_owned(),
                expected_version: 0,
                scenarios: vec![
                    ValuationScenarioInput {
                        label: "conservative".to_owned(),
                        per_share_owner_earnings: Some(Decimal::from(3)),
                        multiple: Some(Decimal::from(15)),
                        assumptions_source: "FY2025 10-K conservative owner estimate".to_owned(),
                        maintenance_capex_note: Some(
                            "Assumes expansion CapEx separable".to_owned(),
                        ),
                    },
                    ValuationScenarioInput {
                        label: "base".to_owned(),
                        per_share_owner_earnings: Some(Decimal::from(4)),
                        multiple: Some(Decimal::from(18)),
                        assumptions_source: "FY2025 10-K base owner estimate".to_owned(),
                        maintenance_capex_note: None,
                    },
                ],
                waiting_plan: OwnerWaitingPlan {
                    willing_price: None,
                    alert_price: None,
                    waiting_reason: "Still studying store renovation costs.".to_owned(),
                    expires_at_ms: None,
                    linked_judgment_version: Some(1),
                    evidence_snapshot_id: None,
                    needs_review: false,
                },
                formula_description: None,
            },
        )?;
        assert_eq!(v1.version, 1);
        assert_eq!(
            v1.scenarios[0].calculation,
            ScenarioCalculation::Computed {
                reference_price: Decimal::from(45)
            }
        );
        assert_eq!(
            v1.scenarios[1].calculation,
            ScenarioCalculation::Computed {
                reference_price: Decimal::from(72)
            }
        );
        // Without owner willing_price, even a price of 35 (< 45 and < 72) MUST NOT trigger!
        assert_eq!(
            evaluate_plan_trigger(&v1, Decimal::from(35), now_ms())?,
            WaitingTrigger::NoWillingPrice
        );

        // 2. Owner explicitly sets willing_price = 40; at 80 it waits calmly, at 39 it triggers.
        let v2 = save_valuation_plan(
            &paths,
            &SaveValuationPlanRequest {
                ticker: "QINGHE".to_owned(),
                expected_version: 1,
                scenarios: v1.scenarios.iter().map(|s| s.input.clone()).collect(),
                waiting_plan: OwnerWaitingPlan {
                    willing_price: Some(Decimal::from(40)),
                    alert_price: Some(Decimal::from(42)),
                    waiting_reason: "Require margin of safety for store renovation uncertainty."
                        .to_owned(),
                    expires_at_ms: Some(now_ms() + 86_400_000),
                    linked_judgment_version: Some(1),
                    evidence_snapshot_id: None,
                    needs_review: false,
                },
                formula_description: None,
            },
        )?;
        assert_eq!(v2.version, 2);
        assert!(matches!(
            evaluate_plan_trigger(&v2, Decimal::from(80), now_ms())?,
            WaitingTrigger::Waiting { .. }
        ));
        assert_eq!(
            evaluate_plan_trigger(&v2, Decimal::from(39), now_ms())?,
            WaitingTrigger::Triggered {
                willing_price: Decimal::from(40),
                current_price: Decimal::from(39),
                margin_below_willing_pct: Decimal::new(250, 2),
            }
        );

        // 3. Stale expected_version = 1 is rejected without mutating version 2.
        let conflict = save_valuation_plan(
            &paths,
            &SaveValuationPlanRequest {
                ticker: "QINGHE".to_owned(),
                expected_version: 1,
                scenarios: Vec::new(),
                waiting_plan: OwnerWaitingPlan::default(),
                formula_description: None,
            },
        );
        assert!(conflict.is_err());
        assert!(
            conflict
                .err()
                .map(|e| e.to_string())
                .unwrap_or_default()
                .contains("version conflict")
        );

        // 4. Next quarter: owner revises conservative scenario from 3*15=45 to 2*15=30 and flags needs_review.
        // Old v1 & v2 MUST still preserve 45 and recompute to 45!
        let v3 = save_valuation_plan(
            &paths,
            &SaveValuationPlanRequest {
                ticker: "QINGHE".to_owned(),
                expected_version: 2,
                scenarios: vec![
                    ValuationScenarioInput {
                        label: "conservative".to_owned(),
                        per_share_owner_earnings: Some(Decimal::from(2)),
                        multiple: Some(Decimal::from(15)),
                        assumptions_source: "New 10-K shows higher store renovation CapEx"
                            .to_owned(),
                        maintenance_capex_note: Some(
                            "Renovation CapEx treated as maintenance".to_owned(),
                        ),
                    },
                    v2.scenarios[1].input.clone(),
                ],
                waiting_plan: OwnerWaitingPlan {
                    needs_review: true,
                    ..v2.waiting_plan.clone()
                },
                formula_description: None,
            },
        )?;
        assert_eq!(v3.version, 3);
        assert_eq!(
            v3.scenarios[0].calculation,
            ScenarioCalculation::Computed {
                reference_price: Decimal::from(30)
            }
        );
        assert!(matches!(
            evaluate_plan_trigger(&v3, Decimal::from(39), now_ms())?,
            WaitingTrigger::PausedNeedsReview { .. }
        ));

        let history =
            load_valuation_history(&paths, "QINGHE")?.context("expected valuation history")?;
        assert_eq!(history.current_version, 3);
        assert_eq!(history.versions.len(), 3);
        let recomputed_v1 = recompute_version_scenarios(&history.versions[0])?;
        assert_eq!(
            recomputed_v1[0].calculation,
            ScenarioCalculation::Computed {
                reference_price: Decimal::from(45)
            }
        );

        let _ = fs::remove_dir_all(&paths.repo_root);
        Ok(())
    }

    #[test]
    fn missing_inputs_never_zero_fill_and_research_without_valuation_is_valid() -> Result<()> {
        let paths = temp_ws("missing");

        let v1 = save_valuation_plan(
            &paths,
            &SaveValuationPlanRequest {
                ticker: "COST".to_owned(),
                expected_version: 0,
                scenarios: vec![ValuationScenarioInput {
                    label: "conservative".to_owned(),
                    per_share_owner_earnings: None,
                    multiple: Some(Decimal::from(15)),
                    assumptions_source: "CapEx breakdown not disclosed".to_owned(),
                    maintenance_capex_note: Some("Maintenance vs expansion unknown".to_owned()),
                }],
                waiting_plan: OwnerWaitingPlan {
                    willing_price: None,
                    alert_price: None,
                    waiting_reason: "Research only; deferring valuation until CapEx clarified."
                        .to_owned(),
                    expires_at_ms: None,
                    linked_judgment_version: None,
                    evidence_snapshot_id: None,
                    needs_review: false,
                },
                formula_description: None,
            },
        )?;
        assert_eq!(
            v1.scenarios[0].calculation,
            ScenarioCalculation::MissingInput {
                missing_fields: vec!["per_share_owner_earnings".to_owned()]
            }
        );
        assert_eq!(
            evaluate_plan_trigger(&v1, Decimal::from(1), now_ms())?,
            WaitingTrigger::NoWillingPrice
        );

        // Empty scenarios + no willing_price (research-only) is also valid.
        let v2 = save_valuation_plan(
            &paths,
            &SaveValuationPlanRequest {
                ticker: "COST".to_owned(),
                expected_version: 1,
                scenarios: Vec::new(),
                waiting_plan: OwnerWaitingPlan {
                    waiting_reason: "Paused valuation while reading competitor filings.".to_owned(),
                    ..OwnerWaitingPlan::default()
                },
                formula_description: None,
            },
        )?;
        assert!(v2.scenarios.is_empty());
        assert_eq!(
            evaluate_plan_trigger(&v2, Decimal::from(500), now_ms())?,
            WaitingTrigger::NoWillingPrice
        );

        let _ = fs::remove_dir_all(&paths.repo_root);
        Ok(())
    }

    #[test]
    fn rejects_invalid_snapshot_id_and_swapped_ticker_on_load() -> Result<()> {
        let paths = temp_ws("integrity");

        // Explicit non-existent evidence_snapshot_id must be rejected.
        let missing_snap = save_valuation_plan(
            &paths,
            &SaveValuationPlanRequest {
                ticker: "AAPL".to_owned(),
                expected_version: 0,
                scenarios: Vec::new(),
                waiting_plan: OwnerWaitingPlan {
                    evidence_snapshot_id: Some("ev-missing-12345678".to_owned()),
                    ..OwnerWaitingPlan::default()
                },
                formula_description: None,
            },
        );
        assert!(missing_snap.is_err());

        // Save valid v1 for AAPL, then corrupt its ticker field on disk -> load must reject.
        let _ = save_valuation_plan(
            &paths,
            &SaveValuationPlanRequest {
                ticker: "AAPL".to_owned(),
                expected_version: 0,
                scenarios: Vec::new(),
                waiting_plan: OwnerWaitingPlan::default(),
                formula_description: None,
            },
        )?;
        let path = valuation_plan_path(&paths, "AAPL")?;
        let raw = fs::read_to_string(&path)?;
        fs::write(&path, raw.replace("\"AAPL\"", "\"MSFT\""))?;
        let err = load_valuation_history(&paths, "AAPL");
        assert!(err.is_err());

        let _ = fs::remove_dir_all(&paths.repo_root);
        Ok(())
    }

    #[test]
    fn linked_judgment_version_rejects_missing_revoked_and_non_eligible() -> Result<()> {
        use crate::understanding::{
            self, ConfirmUnderstandingRequest, DraftUnderstandingRequest, JudgmentOrigin,
            OwnershipWillingness, SixQuestionNotes, UnderstandingLevel,
        };
        let paths = temp_ws("linked_judgment_validation");

        // 1. Non-existent judgment v999 on an empty workspace MUST be rejected.
        let missing = save_valuation_plan(
            &paths,
            &SaveValuationPlanRequest {
                ticker: "QHMS".to_owned(),
                expected_version: 0,
                scenarios: Vec::new(),
                waiting_plan: OwnerWaitingPlan {
                    willing_price: Some(Decimal::from(40)),
                    linked_judgment_version: Some(999),
                    ..OwnerWaitingPlan::default()
                },
                formula_description: None,
            },
        );
        assert!(missing.is_err());

        // 2. Unconfirmed draft v1 MUST be rejected.
        let _ = understanding::save_understanding_draft(
            &paths,
            &DraftUnderstandingRequest {
                ticker: "QHMS".to_owned(),
                expected_version: 0,
                origin: JudgmentOrigin::HumanDirect,
                understanding: UnderstandingLevel::Understood,
                willing_to_own: OwnershipWillingness::Yes,
                notes: SixQuestionNotes::default(),
                change_summary: "draft".to_owned(),
            },
        )?;
        assert!(
            save_valuation_plan(
                &paths,
                &SaveValuationPlanRequest {
                    ticker: "QHMS".to_owned(),
                    expected_version: 0,
                    scenarios: Vec::new(),
                    waiting_plan: OwnerWaitingPlan {
                        willing_price: Some(Decimal::from(40)),
                        linked_judgment_version: Some(1),
                        ..OwnerWaitingPlan::default()
                    },
                    formula_description: None,
                },
            )
            .is_err()
        );

        // 3. Confirmed Understood + No (v2) MUST be rejected.
        let _ = understanding::confirm_understanding(
            &paths,
            &ConfirmUnderstandingRequest {
                ticker: "QHMS".to_owned(),
                expected_version: 1,
                origin: JudgmentOrigin::HumanDirect,
                understanding: UnderstandingLevel::Understood,
                willing_to_own: OwnershipWillingness::No,
                notes: SixQuestionNotes::default(),
                change_summary: "not willing".to_owned(),
                evidence_snapshot_id: None,
            },
        )?;
        assert!(
            save_valuation_plan(
                &paths,
                &SaveValuationPlanRequest {
                    ticker: "QHMS".to_owned(),
                    expected_version: 0,
                    scenarios: Vec::new(),
                    waiting_plan: OwnerWaitingPlan {
                        willing_price: Some(Decimal::from(40)),
                        linked_judgment_version: Some(2),
                        ..OwnerWaitingPlan::default()
                    },
                    formula_description: None,
                },
            )
            .is_err()
        );

        // 4. Confirmed Understood + Yes (v3) succeeds; revoked v3 later rejected.
        let _ = understanding::confirm_understanding(
            &paths,
            &ConfirmUnderstandingRequest {
                ticker: "QHMS".to_owned(),
                expected_version: 2,
                origin: JudgmentOrigin::HumanDirect,
                understanding: UnderstandingLevel::Understood,
                willing_to_own: OwnershipWillingness::Yes,
                notes: SixQuestionNotes::default(),
                change_summary: "confirmed eligible".to_owned(),
                evidence_snapshot_id: None,
            },
        )?;
        let saved = save_valuation_plan(
            &paths,
            &SaveValuationPlanRequest {
                ticker: "QHMS".to_owned(),
                expected_version: 0,
                scenarios: Vec::new(),
                waiting_plan: OwnerWaitingPlan {
                    willing_price: Some(Decimal::from(40)),
                    linked_judgment_version: Some(3),
                    ..OwnerWaitingPlan::default()
                },
                formula_description: None,
            },
        )?;
        assert_eq!(saved.waiting_plan.linked_judgment_version, Some(3));

        // 5. Revoke v3 -> v4; linking a new plan to revoked/superseded v3 MUST fail.
        let _ = understanding::revoke_understanding(
            &paths,
            "QHMS",
            3,
            JudgmentOrigin::HumanDirect,
            "Core margin broke",
        )?;
        assert!(
            save_valuation_plan(
                &paths,
                &SaveValuationPlanRequest {
                    ticker: "QHMS".to_owned(),
                    expected_version: 2,
                    scenarios: Vec::new(),
                    waiting_plan: OwnerWaitingPlan {
                        willing_price: Some(Decimal::from(40)),
                        linked_judgment_version: Some(3),
                        ..OwnerWaitingPlan::default()
                    },
                    formula_description: None,
                },
            )
            .is_err()
        );

        let _ = fs::remove_dir_all(&paths.repo_root);
        Ok(())
    }

    #[test]
    fn revoking_or_changing_understanding_pauses_linked_valuation_plan() -> Result<()> {
        use crate::understanding::{
            self, ConfirmUnderstandingRequest, JudgmentOrigin, OwnershipWillingness,
            SixQuestionNotes, UnderstandingLevel,
        };
        let paths = temp_ws("revoke_pauses_plan");

        let _ = understanding::confirm_understanding(
            &paths,
            &ConfirmUnderstandingRequest {
                ticker: "QHMS".to_owned(),
                expected_version: 0,
                origin: JudgmentOrigin::HumanDirect,
                understanding: UnderstandingLevel::Understood,
                willing_to_own: OwnershipWillingness::Yes,
                notes: SixQuestionNotes::default(),
                change_summary: "initial".to_owned(),
                evidence_snapshot_id: None,
            },
        )?;
        let v1 = save_valuation_plan(
            &paths,
            &SaveValuationPlanRequest {
                ticker: "QHMS".to_owned(),
                expected_version: 0,
                scenarios: Vec::new(),
                waiting_plan: OwnerWaitingPlan {
                    willing_price: Some(Decimal::from(40)),
                    linked_judgment_version: Some(1),
                    ..OwnerWaitingPlan::default()
                },
                formula_description: None,
            },
        )?;
        assert!(matches!(
            evaluate_plan_trigger_checked(&paths, "QHMS", &v1, Decimal::from(39), now_ms())?,
            WaitingTrigger::Triggered { .. }
        ));

        // Revoking understanding auto-pauses the valuation plan on disk AND checked eval returns PausedNeedsReview.
        let _ = understanding::revoke_understanding(
            &paths,
            "QHMS",
            1,
            JudgmentOrigin::HumanDirect,
            "Unit economics deteriorated",
        )?;
        let hist = load_valuation_history(&paths, "QHMS")?.context("history exists")?;
        let latest = hist.versions.last().context("latest version")?;
        assert!(latest.waiting_plan.needs_review);
        assert!(matches!(
            evaluate_plan_trigger_checked(&paths, "QHMS", latest, Decimal::from(39), now_ms())?,
            WaitingTrigger::PausedNeedsReview { .. }
        ));
        assert!(matches!(
            evaluate_plan_trigger_checked(&paths, "QHMS", &v1, Decimal::from(39), now_ms())?,
            WaitingTrigger::PausedNeedsReview { .. }
        ));

        // Confirming willing_to_own = No also pauses an active plan.
        let _ = understanding::confirm_understanding(
            &paths,
            &ConfirmUnderstandingRequest {
                ticker: "COST".to_owned(),
                expected_version: 0,
                origin: JudgmentOrigin::HumanDirect,
                understanding: UnderstandingLevel::Understood,
                willing_to_own: OwnershipWillingness::Yes,
                notes: SixQuestionNotes::default(),
                change_summary: "eligible".to_owned(),
                evidence_snapshot_id: None,
            },
        )?;
        let _ = save_valuation_plan(
            &paths,
            &SaveValuationPlanRequest {
                ticker: "COST".to_owned(),
                expected_version: 0,
                scenarios: Vec::new(),
                waiting_plan: OwnerWaitingPlan {
                    willing_price: Some(Decimal::from(500)),
                    linked_judgment_version: Some(1),
                    ..OwnerWaitingPlan::default()
                },
                formula_description: None,
            },
        )?;
        let _ = understanding::confirm_understanding(
            &paths,
            &ConfirmUnderstandingRequest {
                ticker: "COST".to_owned(),
                expected_version: 1,
                origin: JudgmentOrigin::HumanDirect,
                understanding: UnderstandingLevel::Understood,
                willing_to_own: OwnershipWillingness::No,
                notes: SixQuestionNotes::default(),
                change_summary: "changed mind".to_owned(),
                evidence_snapshot_id: None,
            },
        )?;
        let cost_hist = load_valuation_history(&paths, "COST")?.context("cost history")?;
        let cost_latest = cost_hist.versions.last().context("cost latest")?;
        assert!(cost_latest.waiting_plan.needs_review);
        assert!(matches!(
            evaluate_plan_trigger_checked(
                &paths,
                "COST",
                cost_latest,
                Decimal::from(450),
                now_ms()
            )?,
            WaitingTrigger::PausedNeedsReview { .. }
        ));

        let _ = fs::remove_dir_all(&paths.repo_root);
        Ok(())
    }

    #[test]
    fn alert_price_triggers_independently_between_willing_and_alert() -> Result<()> {
        let paths = temp_ws("alert_price_trigger");
        let v1 = save_valuation_plan(
            &paths,
            &SaveValuationPlanRequest {
                ticker: "QHMS".to_owned(),
                expected_version: 0,
                scenarios: Vec::new(),
                waiting_plan: OwnerWaitingPlan {
                    willing_price: Some(Decimal::from(40)),
                    alert_price: Some(Decimal::from(42)),
                    ..OwnerWaitingPlan::default()
                },
                formula_description: None,
            },
        )?;

        // 41 is above willing (40) but <= alert (42) -> AlertReached!
        assert_eq!(
            evaluate_plan_trigger(&v1, Decimal::from(41), now_ms())?,
            WaitingTrigger::AlertReached {
                willing_price: Some(Decimal::from(40)),
                alert_price: Decimal::from(42),
                current_price: Decimal::from(41),
                distance_above_willing_pct: Some(Decimal::new(250, 2)),
            }
        );
        // 40 <= willing (40) -> Triggered!
        assert!(matches!(
            evaluate_plan_trigger(&v1, Decimal::from(40), now_ms())?,
            WaitingTrigger::Triggered { .. }
        ));
        // 43 > alert (42) -> Waiting!
        assert!(matches!(
            evaluate_plan_trigger(&v1, Decimal::from(43), now_ms())?,
            WaitingTrigger::Waiting { .. }
        ));

        // An independent reminder never manufactures a willing price or its distance.
        let mut v2 = v1;
        v2.waiting_plan.willing_price = None;
        for price in [41, 39] {
            let status = evaluate_plan_status(
                &v2,
                None,
                &PlanQuote::Current(Decimal::from(price)),
                now_ms(),
            )?;
            assert!(matches!(
                status.trigger,
                WaitingTrigger::AlertReached {
                    willing_price: None,
                    distance_above_willing_pct: None,
                    ..
                }
            ));
            assert!(!status.investment_eligible);
            assert_eq!(status.validity_reason, PlanValidityReason::AlertOnly);
        }

        let _ = fs::remove_dir_all(&paths.repo_root);
        Ok(())
    }

    #[test]
    fn revoke_understanding_returns_committed_result_even_if_valuation_file_is_corrupt()
    -> Result<()> {
        use crate::understanding::{
            self, ConfirmUnderstandingRequest, JudgmentOrigin, JudgmentStatus,
            OwnershipWillingness, SixQuestionNotes, UnderstandingLevel,
        };
        let paths = temp_ws("corrupt_val_revoke");
        let _ = understanding::confirm_understanding(
            &paths,
            &ConfirmUnderstandingRequest {
                ticker: "QHMS".to_owned(),
                expected_version: 0,
                origin: JudgmentOrigin::HumanDirect,
                understanding: UnderstandingLevel::Understood,
                willing_to_own: OwnershipWillingness::Yes,
                notes: SixQuestionNotes::default(),
                change_summary: "initial".to_owned(),
                evidence_snapshot_id: None,
            },
        )?;
        let val_path = valuation_plan_path(&paths, "QHMS")?;
        if let Some(parent) = val_path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&val_path, "{corrupt json")?;

        // Revocation must still succeed and return committed v2 even if valuation file is corrupt.
        let revoked = understanding::revoke_understanding(
            &paths,
            "QHMS",
            1,
            JudgmentOrigin::HumanDirect,
            "Thesis broken",
        )?;
        assert_eq!(revoked.current_version, 2);
        assert_eq!(
            revoked.history.last().map(|v| v.status),
            Some(JudgmentStatus::Revoked)
        );
        let _ = fs::remove_dir_all(&paths.repo_root);
        Ok(())
    }
}
