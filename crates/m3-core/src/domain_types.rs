#![deny(clippy::float_arithmetic)]

//! Zero-cost domain newtypes and type-level human sovereignty boundaries for `m3-core`.
//!
//! All domain newtypes (`Ticker`, `Cik`, `Currency`) use `#[serde(transparent)]` so serialized
//! JSON remains 100% backwards-compatible with existing dossiers, watchlists, journals, and
//! snapshots.
//!
//! Human sovereignty over `Dossier.human_judgment` is enforced structurally via
//! [`DossierDraftUpdate`] (which cannot carry `human_judgment`) and [`HumanJudgmentConfirmation`]
//! (which requires explicit human sign-off), paired with [`save_ai_draft`] and
//! [`save_human_judgment`].

use std::borrow::Borrow;
use std::collections::HashSet;
use std::fmt;
use std::ops::Deref;
use std::str::FromStr;

use anyhow::Result;
use rust_decimal::Decimal;
use serde::{Deserialize, Deserializer, Serialize, de};

use crate::model::{
    Dossier, HumanJudgment, Latticework, MungerReport, PriceSnapshot, serde_decimal,
};
use crate::store::{self, WorkspacePaths};

/// Validation and arithmetic errors for strongly-typed M3 domain primitives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DomainTypeError {
    /// Ticker symbol is empty or contains disallowed path/whitespace/control characters.
    InvalidTicker(String),
    /// SEC CIK must be 1..=10 ASCII digits and not all zeros.
    InvalidCik(String),
    /// ISO-4217 currency code must be 3 ASCII letters (e.g. `USD`, `HKD`, `CNY`).
    InvalidCurrency(String),
    /// Attempted arithmetic between two [`Money`] values with different currencies.
    CurrencyMismatch { lhs: Currency, rhs: Currency },
    /// Decimal overflow during [`Money`] arithmetic.
    MoneyOverflow,
    /// Human confirmation timestamp is missing or blank.
    MissingConfirmationTimestamp,
}

impl fmt::Display for DomainTypeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DomainTypeError::InvalidTicker(raw) => {
                write!(f, "invalid ticker symbol: {raw:?}")
            }
            DomainTypeError::InvalidCik(raw) => {
                write!(
                    f,
                    "invalid SEC CIK (expected 1..=10 non-zero digits): {raw:?}"
                )
            }
            DomainTypeError::InvalidCurrency(raw) => {
                write!(
                    f,
                    "invalid ISO-4217 currency code (expected 3 ASCII letters): {raw:?}"
                )
            }
            DomainTypeError::CurrencyMismatch { lhs, rhs } => {
                write!(f, "currency mismatch: cannot combine {lhs} with {rhs}")
            }
            DomainTypeError::MoneyOverflow => write!(f, "decimal overflow in money arithmetic"),
            DomainTypeError::MissingConfirmationTimestamp => {
                write!(
                    f,
                    "human judgment confirmation requires a non-empty timestamp"
                )
            }
        }
    }
}

impl std::error::Error for DomainTypeError {}

/// Canonical uppercase stock ticker symbol (e.g. `AAPL`, `BRK.B`, `0700.HK`).
///
/// Serializes transparently as a JSON string (`#[serde(transparent)]`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct Ticker(String);

impl<'de> Deserialize<'de> for Ticker {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).map_err(de::Error::custom)
    }
}

impl Ticker {
    /// Parses, trims, uppercases, and validates a ticker symbol.
    ///
    /// Rejects empty strings, path traversal segments (`.`, `..`), path separators (`/`, `\`),
    /// whitespace, and ASCII control characters.
    pub fn parse(raw: &str) -> std::result::Result<Self, DomainTypeError> {
        let upper = raw.trim().to_ascii_uppercase();
        if upper.is_empty()
            || upper == "."
            || upper == ".."
            || upper.contains('/')
            || upper.contains('\\')
            || upper.chars().any(|c| c.is_whitespace() || c.is_control())
        {
            return Err(DomainTypeError::InvalidTicker(raw.to_owned()));
        }
        Ok(Self(upper))
    }

    /// Returns the canonical uppercase ticker as a string slice.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Consumes the wrapper and returns the inner `String`.
    pub fn into_inner(self) -> String {
        self.0
    }
}

impl fmt::Display for Ticker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for Ticker {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl Borrow<str> for Ticker {
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl Deref for Ticker {
    type Target = str;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl FromStr for Ticker {
    type Err = DomainTypeError;

    fn from_str(s: &str) -> std::result::Result<Self, Self::Err> {
        Self::parse(s)
    }
}

impl TryFrom<&str> for Ticker {
    type Error = DomainTypeError;

    fn try_from(value: &str) -> std::result::Result<Self, Self::Error> {
        Self::parse(value)
    }
}

impl TryFrom<String> for Ticker {
    type Error = DomainTypeError;

    fn try_from(value: String) -> std::result::Result<Self, Self::Error> {
        Self::parse(&value)
    }
}

impl From<Ticker> for String {
    fn from(value: Ticker) -> Self {
        value.0
    }
}

impl PartialEq<str> for Ticker {
    fn eq(&self, other: &str) -> bool {
        self.0 == other
    }
}

impl PartialEq<&str> for Ticker {
    fn eq(&self, other: &&str) -> bool {
        self.0 == *other
    }
}

impl PartialEq<String> for Ticker {
    fn eq(&self, other: &String) -> bool {
        self.0 == *other
    }
}

/// Canonical zero-padded 10-digit SEC Central Index Key (e.g. `0000320193` for Apple Inc.).
///
/// Serializes transparently as a JSON string (`#[serde(transparent)]`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct Cik(String);

impl<'de> Deserialize<'de> for Cik {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).map_err(de::Error::custom)
    }
}

impl Cik {
    /// Parses and normalizes an SEC CIK to its canonical 10-digit zero-padded form.
    ///
    /// Accepts 1 to 10 ASCII digits (with optional surrounding whitespace) and rejects all-zero
    /// inputs.
    pub fn parse(raw: &str) -> std::result::Result<Self, DomainTypeError> {
        let trimmed = raw.trim();
        if trimmed.is_empty()
            || trimmed.len() > 10
            || !trimmed.bytes().all(|b| b.is_ascii_digit())
            || trimmed.bytes().all(|b| b == b'0')
        {
            return Err(DomainTypeError::InvalidCik(raw.to_owned()));
        }
        let mut padded = String::with_capacity(10);
        for _ in 0..(10 - trimmed.len()) {
            padded.push('0');
        }
        padded.push_str(trimmed);
        Ok(Self(padded))
    }

    /// Returns the 10-digit zero-padded CIK string.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Returns the CIK with leading zeros stripped (e.g. `"320193"`).
    pub fn unpadded(&self) -> &str {
        self.0.trim_start_matches('0')
    }

    /// Consumes the wrapper and returns the inner `String`.
    pub fn into_inner(self) -> String {
        self.0
    }
}

impl fmt::Display for Cik {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for Cik {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl Borrow<str> for Cik {
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl Deref for Cik {
    type Target = str;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl FromStr for Cik {
    type Err = DomainTypeError;

    fn from_str(s: &str) -> std::result::Result<Self, Self::Err> {
        Self::parse(s)
    }
}

impl TryFrom<&str> for Cik {
    type Error = DomainTypeError;

    fn try_from(value: &str) -> std::result::Result<Self, Self::Error> {
        Self::parse(value)
    }
}

impl TryFrom<String> for Cik {
    type Error = DomainTypeError;

    fn try_from(value: String) -> std::result::Result<Self, Self::Error> {
        Self::parse(&value)
    }
}

impl From<Cik> for String {
    fn from(value: Cik) -> Self {
        value.0
    }
}

impl PartialEq<str> for Cik {
    fn eq(&self, other: &str) -> bool {
        self.0 == other
    }
}

impl PartialEq<&str> for Cik {
    fn eq(&self, other: &&str) -> bool {
        self.0 == *other
    }
}

impl PartialEq<String> for Cik {
    fn eq(&self, other: &String) -> bool {
        self.0 == *other
    }
}

/// Canonical 3-letter uppercase ISO-4217 currency code (e.g. `USD`, `HKD`, `CNY`).
///
/// Serializes transparently as a JSON string (`#[serde(transparent)]`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(transparent)]
pub struct Currency(String);

impl<'de> Deserialize<'de> for Currency {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).map_err(de::Error::custom)
    }
}

impl Currency {
    /// Parses, trims, uppercases, and validates a 3-letter ISO-4217 currency code.
    pub fn parse(raw: &str) -> std::result::Result<Self, DomainTypeError> {
        let upper = raw.trim().to_ascii_uppercase();
        if upper.len() != 3 || !upper.bytes().all(|b| b.is_ascii_alphabetic()) {
            return Err(DomainTypeError::InvalidCurrency(raw.to_owned()));
        }
        Ok(Self(upper))
    }

    /// Convenience constructor for `USD`.
    pub fn usd() -> Self {
        Self("USD".to_owned())
    }

    /// Returns the 3-letter uppercase currency code.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Consumes the wrapper and returns the inner `String`.
    pub fn into_inner(self) -> String {
        self.0
    }
}

impl fmt::Display for Currency {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for Currency {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl Borrow<str> for Currency {
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl Deref for Currency {
    type Target = str;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl FromStr for Currency {
    type Err = DomainTypeError;

    fn from_str(s: &str) -> std::result::Result<Self, Self::Err> {
        Self::parse(s)
    }
}

impl TryFrom<&str> for Currency {
    type Error = DomainTypeError;

    fn try_from(value: &str) -> std::result::Result<Self, Self::Error> {
        Self::parse(value)
    }
}

impl TryFrom<String> for Currency {
    type Error = DomainTypeError;

    fn try_from(value: String) -> std::result::Result<Self, Self::Error> {
        Self::parse(&value)
    }
}

impl From<Currency> for String {
    fn from(value: Currency) -> Self {
        value.0
    }
}

impl PartialEq<str> for Currency {
    fn eq(&self, other: &str) -> bool {
        self.0 == other
    }
}

impl PartialEq<&str> for Currency {
    fn eq(&self, other: &&str) -> bool {
        self.0 == *other
    }
}

impl PartialEq<String> for Currency {
    fn eq(&self, other: &String) -> bool {
        self.0 == *other
    }
}

/// Currency-tagged exact [`Decimal`] monetary amount.
///
/// Prevents accidental cross-currency addition or subtraction at runtime while keeping all
/// arithmetic strictly deterministic (`rust_decimal::Decimal`, zero floating point).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Money {
    #[serde(with = "serde_decimal")]
    amount: Decimal,
    currency: Currency,
}

impl Money {
    /// Creates a new [`Money`] value from a [`Decimal`] amount and validated [`Currency`].
    pub fn new(amount: Decimal, currency: Currency) -> Self {
        Self { amount, currency }
    }

    /// Returns the exact [`Decimal`] amount.
    pub fn amount(&self) -> Decimal {
        self.amount
    }

    /// Returns the associated [`Currency`].
    pub fn currency(&self) -> &Currency {
        &self.currency
    }

    /// Adds two [`Money`] values after verifying they share the same currency.
    pub fn checked_add(&self, rhs: &Self) -> std::result::Result<Self, DomainTypeError> {
        if self.currency != rhs.currency {
            return Err(DomainTypeError::CurrencyMismatch {
                lhs: self.currency.clone(),
                rhs: rhs.currency.clone(),
            });
        }
        let amount = self
            .amount
            .checked_add(rhs.amount)
            .ok_or(DomainTypeError::MoneyOverflow)?;
        Ok(Self {
            amount,
            currency: self.currency.clone(),
        })
    }

    /// Subtracts `rhs` from `self` after verifying they share the same currency.
    pub fn checked_sub(&self, rhs: &Self) -> std::result::Result<Self, DomainTypeError> {
        if self.currency != rhs.currency {
            return Err(DomainTypeError::CurrencyMismatch {
                lhs: self.currency.clone(),
                rhs: rhs.currency.clone(),
            });
        }
        let amount = self
            .amount
            .checked_sub(rhs.amount)
            .ok_or(DomainTypeError::MoneyOverflow)?;
        Ok(Self {
            amount,
            currency: self.currency.clone(),
        })
    }

    /// Multiplies the amount by a dimensionless [`Decimal`] factor, preserving currency.
    pub fn checked_scale(&self, factor: Decimal) -> std::result::Result<Self, DomainTypeError> {
        let amount = self
            .amount
            .checked_mul(factor)
            .ok_or(DomainTypeError::MoneyOverflow)?;
        Ok(Self {
            amount,
            currency: self.currency.clone(),
        })
    }

    /// Returns `true` when the amount is zero.
    pub fn is_zero(&self) -> bool {
        self.amount.is_zero()
    }

    /// Returns `true` when the amount is strictly positive.
    pub fn is_positive(&self) -> bool {
        self.amount.is_sign_positive() && !self.amount.is_zero()
    }

    /// Returns `true` when the amount is strictly negative.
    pub fn is_negative(&self) -> bool {
        self.amount.is_sign_negative() && !self.amount.is_zero()
    }
}

impl fmt::Display for Money {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.currency, self.amount.normalize())
    }
}

/// AI-editable draft fields of a [`Dossier`].
///
/// By construction this type omits `human_judgment`: AI / Alan interrogation workflows can only
/// submit a `DossierDraftUpdate` and can never fabricate or overwrite `Dossier.human_judgment`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DossierDraftUpdate {
    pub ticker: Ticker,
    #[serde(default)]
    pub name: Option<String>,
    pub draft_source: String,
    pub three_sentence_business: String,
    pub latticework: Latticework,
    pub premortem: Vec<String>,
    pub open_questions: Vec<String>,
    #[serde(default)]
    pub updated_at: Option<String>,
}

impl DossierDraftUpdate {
    /// Applies this AI draft update to an optional existing [`Dossier`], preserving
    /// `existing.human_judgment` verbatim.
    ///
    /// When no prior dossier exists, initializes `human_judgment` in the unreviewed pending state
    /// (`pending_human_review: true`, all human fields empty).
    pub fn apply_to(&self, existing: Option<Dossier>) -> Dossier {
        let updated_at = self
            .updated_at
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(store::civil_today_iso);

        let existing_name = existing
            .as_ref()
            .map(|d| d.name.clone())
            .filter(|n| !n.trim().is_empty());

        let name = self
            .name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .or(existing_name)
            .unwrap_or_else(|| self.ticker.as_str().to_owned());

        let preserved_human_judgment = existing
            .as_ref()
            .map(|d| d.human_judgment().clone())
            .unwrap_or_else(HumanJudgment::pending);

        let schema_version = existing.as_ref().map(|d| d.schema_version).unwrap_or(1);

        Dossier::from_draft_and_preserved_judgment(
            schema_version,
            self.ticker.as_str().to_owned(),
            name,
            updated_at,
            self.draft_source.clone(),
            self.three_sentence_business.clone(),
            self.latticework.clone(),
            self.premortem.clone(),
            self.open_questions.clone(),
            preserved_human_judgment,
        )
    }
}

/// Explicit, auditable human-confirmed payload required to mutate [`Dossier::human_judgment`].
///
/// Fields are private so callers must explicitly construct a human confirmation via
/// [`HumanJudgmentConfirmation::confirm_by_human`] or
/// [`HumanJudgmentConfirmation::feynman_sign_off`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HumanJudgmentConfirmation {
    confirmed_at: String,
    judgment: HumanJudgment,
}

impl HumanJudgmentConfirmation {
    /// Constructs a human-confirmed judgment update with an explicit non-empty confirmation
    /// timestamp.
    pub fn confirm_by_human(
        mut judgment: HumanJudgment,
        confirmed_at: impl Into<String>,
    ) -> std::result::Result<Self, DomainTypeError> {
        let confirmed_at = confirmed_at.into().trim().to_owned();
        if confirmed_at.is_empty() {
            return Err(DomainTypeError::MissingConfirmationTimestamp);
        }
        judgment.my_stance = judgment
            .my_stance
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        judgment.weight_rationale = judgment
            .weight_rationale
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        judgment.falsification_metrics = normalize_metrics(judgment.falsification_metrics);
        judgment.feynman_checked_at = judgment
            .feynman_checked_at
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        Ok(Self {
            confirmed_at,
            judgment,
        })
    }

    /// Constructs a completed Feynman sign-off confirmation (`pending_human_review = false`).
    pub fn feynman_sign_off(
        my_stance: Option<String>,
        weight_rationale: Option<String>,
        falsification_metrics: Vec<String>,
        feynman_checked_at: impl Into<String>,
    ) -> std::result::Result<Self, DomainTypeError> {
        let checked_at = feynman_checked_at.into().trim().to_owned();
        if checked_at.is_empty() {
            return Err(DomainTypeError::MissingConfirmationTimestamp);
        }
        let judgment = HumanJudgment {
            pending_human_review: false,
            my_stance,
            weight_rationale,
            falsification_metrics,
            feynman_checked_at: Some(checked_at.clone()),
            evidence_snapshot_id: None,
        };
        Self::confirm_by_human(judgment, checked_at)
    }

    /// Constructs a human-confirmed replacement of `falsification_metrics` while preserving all
    /// other fields of `existing`.
    pub fn with_falsification_metrics(
        existing: &HumanJudgment,
        falsification_metrics: Vec<String>,
        confirmed_at: impl Into<String>,
    ) -> std::result::Result<Self, DomainTypeError> {
        let mut judgment = existing.clone();
        judgment.falsification_metrics = falsification_metrics;
        Self::confirm_by_human(judgment, confirmed_at)
    }

    /// Constructs a human-confirmed addition of a single falsification metric while preserving all
    /// other fields of `existing`. Blank/duplicate metrics are normalized away.
    pub fn add_falsification_metric(
        existing: &HumanJudgment,
        metric: &str,
        confirmed_at: impl Into<String>,
    ) -> std::result::Result<Self, DomainTypeError> {
        let mut metrics = existing.falsification_metrics.clone();
        let trimmed = metric.trim();
        if !trimmed.is_empty() {
            metrics.push(trimmed.to_owned());
        }
        Self::with_falsification_metrics(existing, metrics, confirmed_at)
    }

    /// Constructs a human-confirmed removal of a falsification metric at `index` while preserving
    /// all other fields of `existing`. Out-of-bounds indices are a safe no-op.
    pub fn remove_falsification_metric(
        existing: &HumanJudgment,
        index: usize,
        confirmed_at: impl Into<String>,
    ) -> std::result::Result<Self, DomainTypeError> {
        let mut metrics = existing.falsification_metrics.clone();
        if index < metrics.len() {
            metrics.remove(index);
        }
        Self::with_falsification_metrics(existing, metrics, confirmed_at)
    }

    /// Returns the human confirmation timestamp.
    pub fn confirmed_at(&self) -> &str {
        &self.confirmed_at
    }

    /// Returns the confirmed [`HumanJudgment`].
    pub fn judgment(&self) -> &HumanJudgment {
        &self.judgment
    }

    /// Consumes the confirmation and returns the inner [`HumanJudgment`].
    pub fn into_judgment(self) -> HumanJudgment {
        self.judgment
    }
}

fn normalize_metrics(metrics: Vec<String>) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for item in metrics {
        let trimmed = item.trim();
        if !trimmed.is_empty() && seen.insert(trimmed.to_owned()) {
            out.push(trimmed.to_owned());
        }
    }
    out
}

/// Persists an AI-authored [`DossierDraftUpdate`] atomically while preserving any existing
/// `Dossier.human_judgment` verbatim.
///
/// This is the canonical write boundary for Alan / agent interrogation drafts: even if an existing
/// dossier already has human-confirmed judgment, calling `save_ai_draft` acquires the per-dossier
/// advisory lock across read-merge-write and can never alter or clear `human_judgment`.
pub fn save_ai_draft(paths: &WorkspacePaths, draft: &DossierDraftUpdate) -> Result<Dossier> {
    store::with_dossier_lock(paths, draft.ticker.as_str(), || {
        let existing = store::load_dossier(paths, draft.ticker.as_str())?;
        let merged = draft.apply_to(existing);
        store::save_dossier_unlocked(paths, &merged)?;
        Ok(merged)
    })
}

/// Persists an explicitly confirmed [`HumanJudgmentConfirmation`] for `ticker` atomically without
/// disturbing AI draft sections (`three_sentence_business`, `latticework`, `premortem`,
/// `open_questions`).
pub fn save_human_judgment(
    paths: &WorkspacePaths,
    ticker: &Ticker,
    confirmation: &HumanJudgmentConfirmation,
) -> Result<Dossier> {
    let snapshot_id = if confirmation.judgment().evidence_snapshot_id.is_none() {
        crate::evidence_snapshot::capture_evidence_snapshot_for_ticker(paths, ticker.as_str())?
            .map(|snap| snap.snapshot_id)
    } else {
        None
    };
    store::with_dossier_lock(paths, ticker.as_str(), || {
        let mut dossier = store::load_or_init_dossier(paths, ticker.as_str())?;
        dossier.apply_confirmed_judgment_with_snapshot(confirmation, snapshot_id);
        dossier.updated_at = store::civil_today_iso();
        store::save_dossier_unlocked(paths, &dossier)?;
        Ok(dossier)
    })
}

/// Loads an existing dossier for a validated [`Ticker`].
pub fn load_dossier_by_ticker(paths: &WorkspacePaths, ticker: &Ticker) -> Result<Option<Dossier>> {
    store::load_dossier(paths, ticker.as_str())
}

/// Loads or initializes a dossier for a validated [`Ticker`].
pub fn load_or_init_dossier_by_ticker(paths: &WorkspacePaths, ticker: &Ticker) -> Result<Dossier> {
    store::load_or_init_dossier(paths, ticker.as_str())
}

/// Loads a cached [`PriceSnapshot`] for a validated [`Ticker`].
pub fn load_cached_price_by_ticker(
    paths: &WorkspacePaths,
    ticker: &Ticker,
) -> Option<PriceSnapshot> {
    store::load_cached_price(paths, ticker.as_str())
}

/// Recomputes a deterministic [`MungerReport`] for a validated [`Ticker`].
pub fn recompute_by_ticker(paths: &WorkspacePaths, ticker: &Ticker) -> Result<MungerReport> {
    store::recompute_ticker(paths, ticker.as_str())
}

/// Deterministic `Decimal` signal score for strike-zone inbox items, rounded to 2 decimal places.
pub(crate) fn strike_signal_score_f64(dist: Decimal, quality_score: Decimal) -> f64 {
    let d_zero = Decimal::ZERO;
    let d_100 = Decimal::from(100);
    let score_dec = if dist <= d_zero {
        (Decimal::from(86)
            + (-dist).clamp(d_zero, Decimal::from(10))
            + (quality_score / d_100) * Decimal::from(4))
        .clamp(Decimal::from(60), Decimal::new(995, 1))
    } else {
        (Decimal::from(74)
            + (Decimal::from(5) - dist).clamp(d_zero, Decimal::from(5)) * Decimal::from(2)
            + (quality_score / d_100) * Decimal::from(3))
        .clamp(Decimal::from(55), Decimal::from(88))
    };
    score_dec
        .round_dp(2)
        .to_string()
        .parse::<f64>()
        .unwrap_or(0.0)
}

/// Deterministic `Decimal` signal score for discovery inbox items, rounded to 2 decimal places.
pub(crate) fn discovery_signal_score_f64(
    quality_score: Decimal,
    roic_5y_avg_pct: Option<Decimal>,
    strict_fcf_yield_pct: Option<Decimal>,
) -> f64 {
    let d_zero = Decimal::ZERO;
    let roic = roic_5y_avg_pct.unwrap_or(d_zero);
    let fcf = strict_fcf_yield_pct.unwrap_or(d_zero);
    let score_dec = (Decimal::from(55)
        + (quality_score.clamp(d_zero, Decimal::from(100)) / Decimal::from(100))
            * Decimal::from(25)
        + (roic.clamp(Decimal::from(15), Decimal::from(60)) - Decimal::from(15))
            * Decimal::new(25, 2)
        + fcf.clamp(d_zero, Decimal::from(12)) * Decimal::new(5, 1))
    .clamp(Decimal::from(55), Decimal::from(96));
    score_dec
        .round_dp(2)
        .to_string()
        .parse::<f64>()
        .unwrap_or(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn dec(raw: &str) -> Decimal {
        Decimal::from_str_exact(raw).expect("valid decimal literal")
    }

    fn temp_workspace(label: &str) -> WorkspacePaths {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root: PathBuf = std::env::temp_dir().join(format!(
            "m3-domain-types-{label}-{}-{nanos}",
            std::process::id()
        ));
        let paths = WorkspacePaths::from_root(root);
        let _ = std::fs::create_dir_all(paths.dossiers_dir());
        paths
    }

    fn sample_draft(ticker: &str, source: &str, summary: &str) -> DossierDraftUpdate {
        DossierDraftUpdate {
            ticker: Ticker::parse(ticker).expect("valid ticker"),
            name: Some("Apple Inc.".to_owned()),
            draft_source: source.to_owned(),
            three_sentence_business: summary.to_owned(),
            latticework: Latticework {
                microeconomics: "Ecosystem switching costs".to_owned(),
                ecology: "Closed hardware-software loop".to_owned(),
                psychology_incentives: "Buyback discipline".to_owned(),
                capital_allocation: "High ROIC reinvestment + buybacks".to_owned(),
            },
            premortem: vec!["Platform regulation erodes services margin".to_owned()],
            open_questions: vec!["AI hardware upgrade cycle durability?".to_owned()],
            updated_at: Some("2026-12-11".to_owned()),
        }
    }

    #[test]
    fn ticker_validates_normalizes_and_serializes_transparently() {
        let ticker = Ticker::parse("  brk.b ").expect("valid ticker");
        assert_eq!(ticker.as_str(), "BRK.B");
        assert_eq!(ticker, "BRK.B");
        assert_eq!(ticker.to_string(), "BRK.B");

        let json = serde_json::to_string(&ticker).expect("serialize");
        assert_eq!(json, "\"BRK.B\"");
        let roundtrip: Ticker = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(roundtrip, ticker);

        for invalid in [
            "", "   ", ".", "..", "AAPL/US", "AAPL\\US", "AA PL", "AA\nPL",
        ] {
            assert!(
                Ticker::parse(invalid).is_err(),
                "expected invalid ticker for {invalid:?}"
            );
        }
    }

    #[test]
    fn cik_zero_pads_and_serializes_transparently() {
        let cik = Cik::parse(" 320193 ").expect("valid cik");
        assert_eq!(cik.as_str(), "0000320193");
        assert_eq!(cik.unpadded(), "320193");
        assert_eq!(cik, "0000320193");

        let json = serde_json::to_string(&cik).expect("serialize");
        assert_eq!(json, "\"0000320193\"");
        let roundtrip: Cik = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(roundtrip, cik);

        for invalid in ["", "0", "0000000000", "12345678901", "32019A", "-320193"] {
            assert!(
                Cik::parse(invalid).is_err(),
                "expected invalid cik for {invalid:?}"
            );
        }
    }

    #[test]
    fn currency_validates_and_serializes_transparently() {
        let usd = Currency::parse(" usd ").expect("valid currency");
        assert_eq!(usd, Currency::usd());
        assert_eq!(usd.as_str(), "USD");

        let json = serde_json::to_string(&usd).expect("serialize");
        assert_eq!(json, "\"USD\"");
        let roundtrip: Currency = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(roundtrip, usd);

        for invalid in ["", "US", "USDD", "U$D", "123"] {
            assert!(
                Currency::parse(invalid).is_err(),
                "expected invalid currency for {invalid:?}"
            );
        }
    }

    #[test]
    fn money_enforces_currency_safety_and_exact_decimal_math() {
        let usd_100 = Money::new(dec("100.25"), Currency::usd());
        let usd_50 = Money::new(dec("50.75"), Currency::usd());
        let hkd_50 = Money::new(dec("50.00"), Currency::parse("HKD").expect("HKD"));

        let sum = usd_100.checked_add(&usd_50).expect("same currency add");
        assert_eq!(sum.amount(), dec("151.00"));
        assert_eq!(sum.currency().as_str(), "USD");
        assert_eq!(sum.to_string(), "USD 151");

        let diff = usd_100.checked_sub(&usd_50).expect("same currency sub");
        assert_eq!(diff.amount(), dec("49.50"));
        assert!(diff.is_positive());

        let scaled = usd_50.checked_scale(dec("2")).expect("scale");
        assert_eq!(scaled.amount(), dec("101.50"));

        let err = usd_100
            .checked_add(&hkd_50)
            .expect_err("cross-currency add must fail");
        assert_eq!(
            err,
            DomainTypeError::CurrencyMismatch {
                lhs: Currency::usd(),
                rhs: Currency::parse("HKD").expect("HKD"),
            }
        );

        let json = serde_json::to_string(&usd_100).expect("serialize money");
        let parsed: Money = serde_json::from_str(&json).expect("deserialize money");
        assert_eq!(parsed, usd_100);
    }

    #[test]
    fn ai_draft_update_never_mutates_existing_human_judgment() {
        let paths = temp_workspace("sovereignty");
        let ticker = Ticker::parse("AAPL").expect("valid ticker");

        // 1. Initial AI draft creates dossier with pending_human_review = true.
        let draft_v1 = sample_draft("aapl", "alan_interrogator_v1", "First AI summary");
        let saved_v1 = save_ai_draft(&paths, &draft_v1).expect("save draft v1");
        assert!(saved_v1.human_judgment().pending_human_review);
        assert_eq!(saved_v1.human_judgment().my_stance, None);
        assert_eq!(saved_v1.human_judgment().feynman_checked_at, None);

        // 2. Human explicitly signs off via HumanJudgmentConfirmation.
        let confirmation = HumanJudgmentConfirmation::feynman_sign_off(
            Some("  Inside circle of competence; wait for 20x owner earnings  ".to_owned()),
            Some("  Max 15% position weight  ".to_owned()),
            vec![
                "Services gross margin < 65%".to_owned(),
                "  Services gross margin < 65%  ".to_owned(),
                "   ".to_owned(),
                "Active installed base declines YoY".to_owned(),
            ],
            "2026-12-11",
        )
        .expect("valid confirmation");

        let after_human =
            save_human_judgment(&paths, &ticker, &confirmation).expect("save human judgment");
        let expected_judgment = HumanJudgment {
            pending_human_review: false,
            my_stance: Some("Inside circle of competence; wait for 20x owner earnings".to_owned()),
            weight_rationale: Some("Max 15% position weight".to_owned()),
            falsification_metrics: vec![
                "Services gross margin < 65%".to_owned(),
                "Active installed base declines YoY".to_owned(),
            ],
            feynman_checked_at: Some("2026-12-11".to_owned()),
            evidence_snapshot_id: None,
        };
        assert_eq!(after_human.human_judgment(), &expected_judgment);
        assert_eq!(after_human.three_sentence_business, "First AI summary");

        // 3. Subsequent AI draft re-writes AI fields, but human_judgment stays 100% intact.
        let draft_v2 = sample_draft(
            "AAPL",
            "alan_interrogator_v2",
            "Updated AI summary after Q4 10-K",
        );
        let after_ai_v2 = save_ai_draft(&paths, &draft_v2).expect("save draft v2");
        assert_eq!(
            after_ai_v2.three_sentence_business,
            "Updated AI summary after Q4 10-K"
        );
        assert_eq!(after_ai_v2.draft_source, "alan_interrogator_v2");
        assert_eq!(
            after_ai_v2.human_judgment(),
            &expected_judgment,
            "AI draft must never mutate human_judgment"
        );

        // 4. Reload from disk to verify persistence preserves human_judgment verbatim.
        let reloaded = store::load_dossier(&paths, "AAPL")
            .expect("load dossier")
            .expect("dossier exists");
        assert_eq!(reloaded.human_judgment(), &expected_judgment);
        assert_eq!(
            reloaded.three_sentence_business,
            "Updated AI summary after Q4 10-K"
        );

        let _ = std::fs::remove_dir_all(&paths.repo_root);
    }

    #[test]
    fn human_judgment_confirmation_rejects_empty_timestamp() {
        let err = HumanJudgmentConfirmation::feynman_sign_off(
            Some("Watch".to_owned()),
            None,
            vec!["ROIC < 15%".to_owned()],
            "   ",
        )
        .expect_err("blank timestamp must be rejected");
        assert_eq!(err, DomainTypeError::MissingConfirmationTimestamp);
    }

    #[test]
    fn deserializing_domain_types_validates_and_normalizes_and_preserves_human_judgment() {
        // Lowercase / unpadded JSON inputs normalize during deserialization.
        let ticker: Ticker = serde_json::from_str("\"  aapl \"").expect("valid ticker json");
        assert_eq!(ticker.as_str(), "AAPL");

        let cik: Cik = serde_json::from_str("\"320193\"").expect("valid cik json");
        assert_eq!(cik.as_str(), "0000320193");

        let currency: Currency = serde_json::from_str("\"usd\"").expect("valid currency json");
        assert_eq!(currency.as_str(), "USD");

        // Invalid JSON inputs fail deserialization instead of bypassing invariants.
        assert!(serde_json::from_str::<Ticker>("\"../AAPL\"").is_err());
        assert!(serde_json::from_str::<Cik>("\"0000000000\"").is_err());
        assert!(serde_json::from_str::<Currency>("\"US\"").is_err());

        // Regression test: deserializing a lowercase JSON DossierDraftUpdate against an
        // existing uppercase AAPL dossier preserves human_judgment verbatim even on
        // case-sensitive filesystems.
        let paths = temp_workspace("lowercase-json-sovereignty");
        let canonical = Ticker::parse("AAPL").expect("valid ticker");
        let confirmation = HumanJudgmentConfirmation::feynman_sign_off(
            Some("Confirmed human thesis".to_owned()),
            Some("10% max".to_owned()),
            vec!["Gross margin < 40%".to_owned()],
            "2026-12-11",
        )
        .expect("valid confirmation");
        let saved_human =
            save_human_judgment(&paths, &canonical, &confirmation).expect("save human judgment");

        let lowercase_draft_json = r#"{
            "ticker": "aapl",
            "name": "Apple Inc.",
            "draft_source": "alan_json_draft",
            "three_sentence_business": "Deserialized AI summary",
            "latticework": {
                "microeconomics": "Moat",
                "ecology": "Ecosystem",
                "psychology_incentives": "Aligned",
                "capital_allocation": "Buybacks"
            },
            "premortem": ["Risk"],
            "open_questions": ["Question"],
            "updated_at": "2026-12-11"
        }"#;
        let draft: DossierDraftUpdate =
            serde_json::from_str(lowercase_draft_json).expect("deserialize draft");
        assert_eq!(draft.ticker.as_str(), "AAPL");

        let merged = save_ai_draft(&paths, &draft).expect("save deserialized ai draft");
        assert_eq!(merged.ticker, "AAPL");
        assert_eq!(merged.three_sentence_business, "Deserialized AI summary");
        assert_eq!(
            merged.human_judgment(),
            saved_human.human_judgment(),
            "lowercase JSON draft must never erase existing uppercase dossier human_judgment"
        );

        let _ = std::fs::remove_dir_all(&paths.repo_root);
    }

    #[test]
    fn strike_and_discovery_signal_scores_cover_branches_clamps_and_rounding() {
        // Strike branch 1: dist <= 0 (in strike zone)
        // dist = -4, quality = 75 -> 86 + 4 + 0.75*4 = 93.0
        assert_eq!(
            strike_signal_score_f64(Decimal::from(-4), Decimal::from(75)),
            93.0
        );
        // Boundary dist == 0 takes the <= 0 branch: 86 + 0 + 0.5*4 = 88.0
        assert_eq!(
            strike_signal_score_f64(Decimal::ZERO, Decimal::from(50)),
            88.0
        );
        // Clamp (-dist) at 10 and ceiling at 99.5: 86 + 10 + 1.0*4 = 100 -> 99.5
        assert_eq!(
            strike_signal_score_f64(Decimal::from(-25), Decimal::from(100)),
            99.5
        );
        // Floor clamp at 60.0 when quality is deeply negative
        assert_eq!(
            strike_signal_score_f64(Decimal::ZERO, Decimal::from(-1000)),
            60.0
        );
        // Rounding to 2 decimal places: 86 + 1.234 + (33.333/100)*4 = 88.56732 -> 88.57
        assert_eq!(
            strike_signal_score_f64(Decimal::new(-1234, 3), Decimal::new(33333, 3)),
            88.57
        );

        // Strike branch 2: dist > 0 (approaching strike zone)
        // dist = 2, quality = 80 -> 74 + (5-2)*2 + 0.8*3 = 82.4
        assert_eq!(
            strike_signal_score_f64(Decimal::from(2), Decimal::from(80)),
            82.4
        );
        // dist > 5 clamps (5 - dist) to 0: 74 + 0 + 0.5*3 = 75.5
        assert_eq!(
            strike_signal_score_f64(Decimal::from(8), Decimal::from(50)),
            75.5
        );
        // Ceiling clamp at 88.0: 74 + 10 + 6 = 90 -> 88.0
        assert_eq!(
            strike_signal_score_f64(Decimal::new(1, 2), Decimal::from(200)),
            88.0
        );
        // Floor clamp at 55.0
        assert_eq!(
            strike_signal_score_f64(Decimal::from(10), Decimal::from(-1000)),
            55.0
        );

        // Discovery scoring: 55 + (q_clamped/100)*25 + (roic_clamped-15)*0.25 + fcf_clamped*0.5
        // Mid-range: q=80 (+20), roic=35 (+5), fcf=6 (+3) -> 83.0
        assert_eq!(
            discovery_signal_score_f64(
                Decimal::from(80),
                Some(Decimal::from(35)),
                Some(Decimal::from(6)),
            ),
            83.0
        );
        // None roic/fcf default to 0 (clamped to 15 and 0): 55 + 0 + 0 + 0 = 55.0
        assert_eq!(discovery_signal_score_f64(Decimal::ZERO, None, None), 55.0);
        // Ceiling clamp at 96.0: q=150->100 (+25), roic=90->60 (+11.25), fcf=20->12 (+6) -> 97.25 -> 96.0
        assert_eq!(
            discovery_signal_score_f64(
                Decimal::from(150),
                Some(Decimal::from(90)),
                Some(Decimal::from(20)),
            ),
            96.0
        );
        // Rounding to 2 decimal places: q=50 (+12.5), roic=20.111 (+1.27775), fcf=3.333 (+1.6665) -> 70.44425 -> 70.44
        assert_eq!(
            discovery_signal_score_f64(
                Decimal::from(50),
                Some(Decimal::new(20111, 3)),
                Some(Decimal::new(3333, 3)),
            ),
            70.44
        );
    }

    #[test]
    fn human_judgment_confirmation_metric_editing_preserves_other_fields() {
        let base = HumanJudgment {
            pending_human_review: false,
            my_stance: Some("Long-term compounder".to_owned()),
            weight_rationale: Some("Core 10%".to_owned()),
            falsification_metrics: vec!["Gross margin < 40%".to_owned()],
            feynman_checked_at: Some("2026-12-01".to_owned()),
            evidence_snapshot_id: Some("snap-1".to_owned()),
        };

        // with_falsification_metrics normalizes, trims, deduplicates, and preserves other fields.
        let replaced = HumanJudgmentConfirmation::with_falsification_metrics(
            &base,
            vec![
                "  ROIC < 15%  ".to_owned(),
                " ".to_owned(),
                "ROIC < 15%".to_owned(),
                "SBC / OCF > 20%".to_owned(),
            ],
            "2026-12-12",
        )
        .expect("replace metrics");
        assert_eq!(
            replaced.judgment().falsification_metrics,
            vec!["ROIC < 15%", "SBC / OCF > 20%"]
        );
        assert_eq!(replaced.judgment().my_stance, base.my_stance);
        assert_eq!(replaced.judgment().weight_rationale, base.weight_rationale);
        assert_eq!(
            replaced.judgment().feynman_checked_at,
            base.feynman_checked_at
        );
        assert_eq!(
            replaced.judgment().evidence_snapshot_id,
            base.evidence_snapshot_id
        );
        assert!(!replaced.judgment().pending_human_review);

        // add_falsification_metric appends non-blank unique entries and ignores blanks/duplicates.
        let added = HumanJudgmentConfirmation::add_falsification_metric(
            replaced.judgment(),
            "  Net debt / OE > 2x ",
            "2026-12-13",
        )
        .expect("add metric");
        assert_eq!(
            added.judgment().falsification_metrics,
            vec!["ROIC < 15%", "SBC / OCF > 20%", "Net debt / OE > 2x"]
        );
        let blank_noop = HumanJudgmentConfirmation::add_falsification_metric(
            added.judgment(),
            "   ",
            "2026-12-13",
        )
        .expect("blank noop");
        assert_eq!(
            blank_noop.judgment().falsification_metrics,
            added.judgment().falsification_metrics
        );

        // remove_falsification_metric removes in-bounds index and no-ops out-of-bounds.
        let removed = HumanJudgmentConfirmation::remove_falsification_metric(
            added.judgment(),
            1,
            "2026-12-14",
        )
        .expect("remove metric");
        assert_eq!(
            removed.judgment().falsification_metrics,
            vec!["ROIC < 15%", "Net debt / OE > 2x"]
        );
        let oob = HumanJudgmentConfirmation::remove_falsification_metric(
            removed.judgment(),
            99,
            "2026-12-14",
        )
        .expect("oob noop");
        assert_eq!(
            oob.judgment().falsification_metrics,
            removed.judgment().falsification_metrics
        );

        // Empty confirmation timestamp is always rejected.
        assert!(matches!(
            HumanJudgmentConfirmation::with_falsification_metrics(&base, vec![], "  "),
            Err(DomainTypeError::MissingConfirmationTimestamp)
        ));
    }
}
