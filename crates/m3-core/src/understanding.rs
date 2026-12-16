//! Versioned owner understanding & human sign-off records (P2).
//!
//! Persists per-company understanding drafts and immutable confirmed/superseded/revoked
//! judgment versions under protected `workbench/understanding/<TICKER>.json` using atomic
//! writes and cross-process file locking.
//!
//! Non-negotiable P2 invariants:
//! - Every write explicitly binds `(ticker, expected_version, origin)`. Stale writes are
//!   rejected with a version-conflict error and never silently overwrite newer state.
//! - Drafts (`save_understanding_draft`) ALWAYS strip `confirmed_at_ms` (`status = Draft`)
//!   and never mutate confirmed history.
//! - Only `JudgmentOrigin::HumanDirect` may confirm (`confirm_understanding`) or revoke
//!   (`revoke_understanding`) an understanding record; `AiDraft` and `ExternalTool` are
//!   structurally rejected from producing confirmed sign-off.
//! - `Understood` + `OwnershipWillingness::No` ("看懂了，但不愿意拥有") is valid, preserved
//!   forever in immutable history, and yields `is_owner_eligible() == false`.
//! - `is_owner_eligible` returns `true` ONLY when the latest history entry is `Confirmed`,
//!   `HumanDirect`, `Understood`, `OwnershipWillingness::Yes`, and has `confirmed_at_ms`.

use std::fmt;
use std::fs::{self, OpenOptions};
use std::path::PathBuf;
use std::str::FromStr;
use std::sync::Mutex;

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};

use crate::domain_types::Ticker;
use crate::evidence_snapshot;
use crate::store::{self, WorkspacePaths};
pub use crate::understanding_evidence::{
    BoundExcerptRef, BoundPrimaryExcerpt, ExcerptVerificationStatus, HistoricalJudgmentEvidence,
    JudgmentEvidenceSummary, PlanBoundEvidence, carry_judgment_evidence_to_plan,
    load_understanding_version_evidence, summarize_version_evidence, validate_bound_excerpts,
    validate_bound_excerpts_in_workspace, verify_excerpt_against_workspace,
};

/// Schema version for persisted `workbench/understanding/<TICKER>.json` files.
pub const UNDERSTANDING_SCHEMA_VERSION: u32 = 1;
/// Subdirectory inside `workbench/` holding versioned understanding records.
pub const UNDERSTANDING_SUBDIR: &str = "understanding";

static UNDERSTANDING_WRITE_MUTEX: Mutex<()> = Mutex::new(());

pub(crate) fn with_understanding_write_lock<T>(
    paths: &WorkspacePaths,
    op: impl FnOnce() -> Result<T>,
) -> Result<T> {
    let _in_proc_guard = UNDERSTANDING_WRITE_MUTEX
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let dir = understanding_dir(paths);
    fs::create_dir_all(&dir)
        .with_context(|| format!("failed to create understanding dir {}", dir.display()))?;
    let lock_path = dir.join(".understanding.lock");
    let lock_file = OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&lock_path)
        .with_context(|| format!("failed to open understanding lock {}", lock_path.display()))?;
    lock_file
        .lock()
        .with_context(|| format!("failed to lock understanding store {}", lock_path.display()))?;
    let result = op();
    let _ = lock_file.unlock();
    result
}

/// Directory holding durable per-company understanding records under protected `workbench/`.
pub fn understanding_dir(paths: &WorkspacePaths) -> PathBuf {
    paths.workbench_dir.join(UNDERSTANDING_SUBDIR)
}

/// Canonical validated file path `workbench/understanding/<TICKER>.json`.
pub fn understanding_path(paths: &WorkspacePaths, ticker: &str) -> Result<PathBuf> {
    let canonical = Ticker::parse(ticker).map_err(anyhow::Error::from)?;
    Ok(understanding_dir(paths).join(format!("{}.json", canonical.as_str())))
}

/// Whether the owner understands the business model and durability.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnderstandingLevel {
    #[default]
    Unknown,
    NotYet,
    Understood,
}

impl fmt::Display for UnderstandingLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown => f.write_str("unknown"),
            Self::NotYet => f.write_str("not_yet"),
            Self::Understood => f.write_str("understood"),
        }
    }
}

impl FromStr for UnderstandingLevel {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "unknown" => Ok(Self::Unknown),
            "not_yet" | "not-yet" => Ok(Self::NotYet),
            "understood" => Ok(Self::Understood),
            other => {
                bail!("invalid understanding level `{other}`; expected unknown|not_yet|understood")
            }
        }
    }
}

/// Whether the owner is willing to own the business long-term (independent from understanding).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OwnershipWillingness {
    #[default]
    Undecided,
    No,
    Yes,
}

impl fmt::Display for OwnershipWillingness {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Undecided => f.write_str("undecided"),
            Self::No => f.write_str("no"),
            Self::Yes => f.write_str("yes"),
        }
    }
}

impl FromStr for OwnershipWillingness {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "undecided" => Ok(Self::Undecided),
            "no" => Ok(Self::No),
            "yes" => Ok(Self::Yes),
            other => bail!("invalid ownership willingness `{other}`; expected undecided|no|yes"),
        }
    }
}

/// Six-question owner business research notes + open doubts and next review point.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SixQuestionNotes {
    #[serde(default)]
    pub how_it_makes_money: String,
    #[serde(default)]
    pub why_customers_stay: String,
    #[serde(default)]
    pub why_competitors_cant_replace: String,
    #[serde(default)]
    pub where_cash_goes: String,
    #[serde(default)]
    pub management_trust: String,
    #[serde(default)]
    pub falsification_facts: Vec<String>,
    #[serde(default)]
    pub missing_knowledge: Option<String>,
    #[serde(default)]
    pub rejection_reason: Option<String>,
    #[serde(default)]
    pub next_question: Option<String>,
    #[serde(default)]
    pub review_at_hint: Option<String>,
}

/// Author/source identity of a draft or judgment operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JudgmentOrigin {
    HumanDirect,
    AiDraft,
    ExternalTool,
}

impl fmt::Display for JudgmentOrigin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::HumanDirect => f.write_str("human_direct"),
            Self::AiDraft => f.write_str("ai_draft"),
            Self::ExternalTool => f.write_str("external_tool"),
        }
    }
}

impl FromStr for JudgmentOrigin {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "human_direct" | "human" => Ok(Self::HumanDirect),
            "ai_draft" | "ai" => Ok(Self::AiDraft),
            "external_tool" | "external" => Ok(Self::ExternalTool),
            other => {
                bail!(
                    "invalid judgment origin `{other}`; expected human_direct|ai_draft|external_tool"
                )
            }
        }
    }
}

/// Lifecycle state of a single understanding version.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JudgmentStatus {
    Draft,
    Confirmed,
    Superseded,
    Revoked,
}

impl fmt::Display for JudgmentStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Draft => f.write_str("draft"),
            Self::Confirmed => f.write_str("confirmed"),
            Self::Superseded => f.write_str("superseded"),
            Self::Revoked => f.write_str("revoked"),
        }
    }
}

/// One immutable snapshot (or active unconfirmed draft) of owner understanding for a company.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnderstandingVersion {
    pub version: u64,
    pub ticker: String,
    pub understanding: UnderstandingLevel,
    pub willing_to_own: OwnershipWillingness,
    pub notes: SixQuestionNotes,
    pub origin: JudgmentOrigin,
    pub status: JudgmentStatus,
    #[serde(default)]
    pub evidence_snapshot_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bound_excerpts: Vec<BoundPrimaryExcerpt>,
    pub created_at_ms: u64,
    #[serde(default)]
    pub confirmed_at_ms: Option<u64>,
    #[serde(default)]
    pub revoked_at_ms: Option<u64>,
    #[serde(default)]
    pub change_summary: String,
}

/// Per-company durable understanding record with active unconfirmed draft, append-only
/// archived draft history, and immutable confirmed/superseded/revoked judgment history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompanyUnderstandingRecord {
    pub schema_version: u32,
    pub ticker: String,
    pub current_version: u64,
    #[serde(default)]
    pub active_draft: Option<UnderstandingVersion>,
    #[serde(default)]
    pub draft_history: Vec<UnderstandingVersion>,
    #[serde(default)]
    pub history: Vec<UnderstandingVersion>,
}

impl CompanyUnderstandingRecord {
    fn empty(ticker: String) -> Self {
        Self {
            schema_version: UNDERSTANDING_SCHEMA_VERSION,
            ticker,
            current_version: 0,
            active_draft: None,
            draft_history: Vec::new(),
            history: Vec::new(),
        }
    }
}

/// Explicit write request for saving an unconfirmed understanding draft.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftUnderstandingRequest {
    pub ticker: String,
    pub expected_version: u64,
    pub origin: JudgmentOrigin,
    pub understanding: UnderstandingLevel,
    pub willing_to_own: OwnershipWillingness,
    pub notes: SixQuestionNotes,
    pub change_summary: String,
}

/// Explicit write request for recording a human-confirmed understanding version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfirmUnderstandingRequest {
    pub ticker: String,
    pub expected_version: u64,
    pub origin: JudgmentOrigin,
    pub understanding: UnderstandingLevel,
    pub willing_to_own: OwnershipWillingness,
    pub notes: SixQuestionNotes,
    pub change_summary: String,
    pub evidence_snapshot_id: Option<String>,
}

/// Loads a company's versioned understanding record strictly read-only.
/// Returns `Ok(None)` when no record has been saved for `ticker` yet.
pub fn load_understanding(
    paths: &WorkspacePaths,
    ticker: &str,
) -> Result<Option<CompanyUnderstandingRecord>> {
    let canonical = Ticker::parse(ticker).map_err(anyhow::Error::from)?;
    let ticker = canonical.as_str();
    let path = understanding_path(paths, ticker)?;
    load_validated_record(&path, ticker)
}

fn load_validated_record(
    path: &std::path::Path,
    expected_ticker: &str,
) -> Result<Option<CompanyUnderstandingRecord>> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            ensure!(
                !meta.file_type().is_symlink(),
                "refusing to read symlinked understanding record `{}`",
                path.display()
            );
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => {
            return Err(err)
                .with_context(|| format!("inspect understanding record `{}`", path.display()));
        }
    }
    let record: CompanyUnderstandingRecord = store::read_json(path)?;
    ensure!(
        record.schema_version == UNDERSTANDING_SCHEMA_VERSION,
        "unsupported understanding schema_version {} in `{}` (expected {})",
        record.schema_version,
        path.display(),
        UNDERSTANDING_SCHEMA_VERSION
    );
    ensure!(
        record.ticker.eq_ignore_ascii_case(expected_ticker),
        "understanding record ticker mismatch in `{}`: expected {}, found {}",
        path.display(),
        expected_ticker,
        record.ticker
    );
    Ok(Some(record))
}

/// Saves an unconfirmed understanding draft bound to `(ticker, expected_version, origin)`.
///
/// Always strips `confirmed_at_ms` (`status = Draft`), never modifies `history`, and rejects
/// stale `expected_version` with a conflict error. Empty fields inherit values from any
/// currently active draft (partial-update CLI semantics).
pub fn save_understanding_draft(
    paths: &WorkspacePaths,
    req: &DraftUnderstandingRequest,
) -> Result<CompanyUnderstandingRecord> {
    save_understanding_draft_with_mode(paths, req, false)
}

/// Saves an unconfirmed understanding draft using full-form replacement semantics:
/// cleared fields in `req.notes` are persisted as empty/absent rather than inherited from
/// any previous `active_draft`.
pub fn save_understanding_draft_replacing(
    paths: &WorkspacePaths,
    req: &DraftUnderstandingRequest,
) -> Result<CompanyUnderstandingRecord> {
    save_understanding_draft_with_mode(paths, req, true)
}

fn save_understanding_draft_with_mode(
    paths: &WorkspacePaths,
    req: &DraftUnderstandingRequest,
    replace_notes: bool,
) -> Result<CompanyUnderstandingRecord> {
    let canonical = Ticker::parse(&req.ticker).map_err(anyhow::Error::from)?;
    let ticker = canonical.as_str().to_owned();
    let path = understanding_path(paths, &ticker)?;

    with_understanding_write_lock(paths, || {
        let mut record = load_validated_record(&path, &ticker)?
            .unwrap_or_else(|| CompanyUnderstandingRecord::empty(ticker.clone()));
        ensure!(
            record.current_version == req.expected_version,
            "version conflict for {}: expected version {}, actual version {}",
            ticker,
            req.expected_version,
            record.current_version
        );

        let now = store::now_ms();
        let next_version = record.current_version.saturating_add(1);
        let merged_notes = match record.active_draft.take() {
            Some(mut outgoing) => {
                let notes = if replace_notes {
                    normalize_notes(&req.notes)
                } else {
                    merge_notes_with_draft(&req.notes, &outgoing.notes)
                };
                outgoing.status = JudgmentStatus::Superseded;
                record.draft_history.push(outgoing);
                notes
            }
            None => normalize_notes(&req.notes),
        };
        record.current_version = next_version;
        record.active_draft = Some(UnderstandingVersion {
            version: next_version,
            ticker: ticker.clone(),
            understanding: req.understanding,
            willing_to_own: req.willing_to_own,
            notes: merged_notes,
            origin: req.origin,
            status: JudgmentStatus::Draft,
            evidence_snapshot_id: None,
            bound_excerpts: Vec::new(),
            created_at_ms: now,
            confirmed_at_ms: None,
            revoked_at_ms: None,
            change_summary: req.change_summary.trim().to_owned(),
        });

        store::write_json_atomic(&path, &record)?;
        Ok(record)
    })
}

/// Records a new immutable `Confirmed` understanding version.
///
/// Requires `origin == JudgmentOrigin::HumanDirect`, validates `expected_version`, supersedes
/// any prior `Confirmed` version while keeping it immutable in `history`, captures an
/// `evidence_snapshot_id` when a computed report exists, and clears `active_draft`.
/// Empty fields inherit from any currently active draft (partial-update CLI semantics).
pub fn confirm_understanding(
    paths: &WorkspacePaths,
    req: &ConfirmUnderstandingRequest,
) -> Result<CompanyUnderstandingRecord> {
    confirm_understanding_with_mode(paths, req, false, &[])
}

/// Records a new immutable `Confirmed` understanding version with explicit viewed primary-source
/// excerpts bound to this version (`bound_excerpts`).
pub fn confirm_understanding_with_excerpts(
    paths: &WorkspacePaths,
    req: &ConfirmUnderstandingRequest,
    bound_excerpts: &[BoundPrimaryExcerpt],
) -> Result<CompanyUnderstandingRecord> {
    confirm_understanding_with_mode(paths, req, false, bound_excerpts)
}

/// Records a new immutable `Confirmed` understanding version using full-form replacement
/// semantics: cleared fields in `req.notes` are persisted as empty/absent so human sign-off
/// matches the exact reviewed form verbatim.
pub fn confirm_understanding_replacing(
    paths: &WorkspacePaths,
    req: &ConfirmUnderstandingRequest,
) -> Result<CompanyUnderstandingRecord> {
    confirm_understanding_with_mode(paths, req, true, &[])
}

/// Full-form replacement variant of [`confirm_understanding_with_excerpts`].
pub fn confirm_understanding_replacing_with_excerpts(
    paths: &WorkspacePaths,
    req: &ConfirmUnderstandingRequest,
    bound_excerpts: &[BoundPrimaryExcerpt],
) -> Result<CompanyUnderstandingRecord> {
    confirm_understanding_with_mode(paths, req, true, bound_excerpts)
}

fn confirm_understanding_with_mode(
    paths: &WorkspacePaths,
    req: &ConfirmUnderstandingRequest,
    replace_notes: bool,
    raw_excerpts: &[BoundPrimaryExcerpt],
) -> Result<CompanyUnderstandingRecord> {
    ensure!(
        req.origin == JudgmentOrigin::HumanDirect,
        "only human_direct origin may confirm owner understanding (got {})",
        req.origin
    );
    let canonical = Ticker::parse(&req.ticker).map_err(anyhow::Error::from)?;
    let ticker = canonical.as_str().to_owned();
    let bound_excerpts = validate_bound_excerpts_in_workspace(paths, &ticker, raw_excerpts)?;
    let path = understanding_path(paths, &ticker)?;

    let explicit_snapshot = match req.evidence_snapshot_id.as_deref().map(str::trim) {
        Some(id) if !id.is_empty() => {
            let verified = evidence_snapshot::verify_evidence_snapshot(paths, id)?;
            ensure!(
                verified.ticker.eq_ignore_ascii_case(&ticker),
                "evidence snapshot `{id}` belongs to {}, not {}",
                verified.ticker,
                ticker
            );
            Some(id.to_owned())
        }
        _ => None,
    };

    let updated = with_understanding_write_lock(paths, || {
        let mut record = load_validated_record(&path, &ticker)?
            .unwrap_or_else(|| CompanyUnderstandingRecord::empty(ticker.clone()));
        ensure!(
            record.current_version == req.expected_version,
            "version conflict for {}: expected version {}, actual version {}",
            ticker,
            req.expected_version,
            record.current_version
        );

        let snapshot_id = match explicit_snapshot.clone() {
            Some(id) => Some(id),
            None => evidence_snapshot::capture_evidence_snapshot_for_ticker(paths, &ticker)?
                .map(|snap| snap.snapshot_id),
        };

        for entry in &mut record.history {
            if entry.status == JudgmentStatus::Confirmed {
                entry.status = JudgmentStatus::Superseded;
            }
        }

        let now = store::now_ms();
        let next_version = record.current_version.saturating_add(1);
        let merged_notes = match record.active_draft.take() {
            Some(mut draft) => {
                let notes = if replace_notes {
                    normalize_notes(&req.notes)
                } else {
                    merge_notes_with_draft(&req.notes, &draft.notes)
                };
                draft.status = JudgmentStatus::Superseded;
                record.draft_history.push(draft);
                notes
            }
            None => normalize_notes(&req.notes),
        };
        record.current_version = next_version;
        record.history.push(UnderstandingVersion {
            version: next_version,
            ticker: ticker.clone(),
            understanding: req.understanding,
            willing_to_own: req.willing_to_own,
            notes: merged_notes,
            origin: JudgmentOrigin::HumanDirect,
            status: JudgmentStatus::Confirmed,
            evidence_snapshot_id: snapshot_id,
            bound_excerpts: bound_excerpts.clone(),
            created_at_ms: now,
            confirmed_at_ms: Some(now),
            revoked_at_ms: None,
            change_summary: req.change_summary.trim().to_owned(),
        });

        store::write_json_atomic(&path, &record)?;
        Ok(record)
    })?;

    // Released understanding lock before touching valuation_plan lock (avoids lock-order inversion).
    // The judgment write is already durably committed: never conceal a committed judgment change
    // behind a best-effort valuation-plan pause error (and `evaluate_plan_trigger_checked` still
    // fails closed to `PausedNeedsReview` at evaluation time if the valuation file is unreadable).
    if req.understanding != UnderstandingLevel::Understood
        || req.willing_to_own != OwnershipWillingness::Yes
    {
        if let Err(err) = crate::valuation_plan::pause_valuation_plan_for_review(
            paths,
            &ticker,
            &format!(
                "Owner understanding changed to {}/{} (v{})",
                req.understanding, req.willing_to_own, updated.current_version
            ),
        ) {
            tracing::warn!(
                ticker = %ticker,
                version = updated.current_version,
                error = %err,
                "judgment committed but best-effort valuation plan pause failed"
            );
        }
    } else {
        match crate::valuation_plan::load_valuation_history(paths, &ticker) {
            Ok(Some(plan_hist)) => {
                if let Some(latest_plan) = plan_hist.versions.last()
                    && let Some(linked_ver) = latest_plan.waiting_plan.linked_judgment_version
                    && linked_ver != updated.current_version
                    && let Err(err) = crate::valuation_plan::pause_valuation_plan_for_review(
                        paths,
                        &ticker,
                        &format!(
                            "Linked understanding v{} was superseded by v{}",
                            linked_ver, updated.current_version
                        ),
                    )
                {
                    tracing::warn!(
                        ticker = %ticker,
                        version = updated.current_version,
                        error = %err,
                        "judgment committed but best-effort valuation plan pause failed"
                    );
                }
            }
            Ok(None) => {}
            Err(err) => {
                tracing::warn!(
                    ticker = %ticker,
                    version = updated.current_version,
                    error = %err,
                    "judgment committed but valuation history could not be inspected for pause"
                );
            }
        }
    }

    Ok(updated)
}

/// Revokes the latest confirmed understanding version while preserving full immutable history.
///
/// Requires `origin == JudgmentOrigin::HumanDirect` and matching `expected_version`.
pub fn revoke_understanding(
    paths: &WorkspacePaths,
    ticker: &str,
    expected_version: u64,
    origin: JudgmentOrigin,
    reason: &str,
) -> Result<CompanyUnderstandingRecord> {
    ensure!(
        origin == JudgmentOrigin::HumanDirect,
        "only human_direct origin may revoke owner understanding (got {origin})"
    );
    let reason_trimmed = reason.trim();
    ensure!(
        !reason_trimmed.is_empty(),
        "revoking owner understanding requires a non-empty reason"
    );
    let canonical = Ticker::parse(ticker).map_err(anyhow::Error::from)?;
    let ticker = canonical.as_str().to_owned();
    let path = understanding_path(paths, &ticker)?;

    let updated = with_understanding_write_lock(paths, || {
        let mut record = load_validated_record(&path, &ticker)?
            .with_context(|| format!("no understanding record exists for {ticker} to revoke"))?;
        ensure!(
            record.current_version == expected_version,
            "version conflict for {}: expected version {}, actual version {}",
            ticker,
            expected_version,
            record.current_version
        );
        let prior = record
            .history
            .last()
            .filter(|v| v.status == JudgmentStatus::Confirmed)
            .cloned()
            .context("latest understanding version is not confirmed; nothing to revoke")?;

        for entry in &mut record.history {
            if entry.status == JudgmentStatus::Confirmed {
                entry.status = JudgmentStatus::Superseded;
            }
        }

        let now = store::now_ms();
        let next_version = record.current_version.saturating_add(1);
        let mut revoked_notes = match record.active_draft.as_ref() {
            Some(draft) => merge_notes_with_draft(&draft.notes, &prior.notes),
            None => prior.notes.clone(),
        };
        revoked_notes.rejection_reason = Some(reason_trimmed.to_owned());

        record.current_version = next_version;
        record.history.push(UnderstandingVersion {
            version: next_version,
            ticker: ticker.clone(),
            understanding: prior.understanding,
            willing_to_own: OwnershipWillingness::No,
            notes: revoked_notes,
            origin: JudgmentOrigin::HumanDirect,
            status: JudgmentStatus::Revoked,
            evidence_snapshot_id: prior.evidence_snapshot_id,
            bound_excerpts: prior.bound_excerpts,
            created_at_ms: now,
            confirmed_at_ms: None,
            revoked_at_ms: Some(now),
            change_summary: reason_trimmed.to_owned(),
        });

        store::write_json_atomic(&path, &record)?;
        Ok(record)
    })?;

    // Pause any active valuation plan for this ticker now that owner understanding was revoked.
    // Never fail an already-committed revocation if the valuation file is corrupt/unwritable.
    if let Err(err) = crate::valuation_plan::pause_valuation_plan_for_review(
        paths,
        &ticker,
        &format!(
            "Owner understanding revoked (v{}): {}",
            updated.current_version, reason_trimmed
        ),
    ) {
        tracing::warn!(
            ticker = %ticker,
            version = updated.current_version,
            error = %err,
            "understanding revocation committed but best-effort valuation plan pause failed"
        );
    }

    Ok(updated)
}

/// Returns `true` ONLY when the latest immutable version is `Confirmed` by `HumanDirect`
/// with `UnderstandingLevel::Understood`, `OwnershipWillingness::Yes`, and a confirmation timestamp.
pub fn is_owner_eligible(record: &CompanyUnderstandingRecord) -> bool {
    record.history.last().is_some_and(|latest| {
        latest.status == JudgmentStatus::Confirmed
            && latest.origin == JudgmentOrigin::HumanDirect
            && latest.understanding == UnderstandingLevel::Understood
            && latest.willing_to_own == OwnershipWillingness::Yes
            && latest.confirmed_at_ms.is_some()
    })
}

/// Returns the next open question to resume from (preferring active draft, falling back to latest history).
pub fn resume_next_question(record: &CompanyUnderstandingRecord) -> Option<&str> {
    if let Some(q) = record
        .active_draft
        .as_ref()
        .and_then(|d| d.notes.next_question.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return Some(q);
    }
    record
        .history
        .last()
        .and_then(|v| v.notes.next_question.as_deref())
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn merge_notes_with_draft(
    override_notes: &SixQuestionNotes,
    draft_notes: &SixQuestionNotes,
) -> SixQuestionNotes {
    let over = normalize_notes(override_notes);
    let base = normalize_notes(draft_notes);
    let pick_str = |o: String, b: String| if o.is_empty() { b } else { o };
    SixQuestionNotes {
        how_it_makes_money: pick_str(over.how_it_makes_money, base.how_it_makes_money),
        why_customers_stay: pick_str(over.why_customers_stay, base.why_customers_stay),
        why_competitors_cant_replace: pick_str(
            over.why_competitors_cant_replace,
            base.why_competitors_cant_replace,
        ),
        where_cash_goes: pick_str(over.where_cash_goes, base.where_cash_goes),
        management_trust: pick_str(over.management_trust, base.management_trust),
        falsification_facts: if over.falsification_facts.is_empty() {
            base.falsification_facts
        } else {
            over.falsification_facts
        },
        missing_knowledge: over.missing_knowledge.or(base.missing_knowledge),
        rejection_reason: over.rejection_reason.or(base.rejection_reason),
        next_question: over.next_question.or(base.next_question),
        review_at_hint: over.review_at_hint.or(base.review_at_hint),
    }
}

fn normalize_notes(notes: &SixQuestionNotes) -> SixQuestionNotes {
    let clean_opt = |opt: &Option<String>| {
        opt.as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
    };
    SixQuestionNotes {
        how_it_makes_money: notes.how_it_makes_money.trim().to_owned(),
        why_customers_stay: notes.why_customers_stay.trim().to_owned(),
        why_competitors_cant_replace: notes.why_competitors_cant_replace.trim().to_owned(),
        where_cash_goes: notes.where_cash_goes.trim().to_owned(),
        management_trust: notes.management_trust.trim().to_owned(),
        falsification_facts: notes
            .falsification_facts
            .iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .collect(),
        missing_knowledge: clean_opt(&notes.missing_knowledge),
        rejection_reason: clean_opt(&notes.rejection_reason),
        next_question: clean_opt(&notes.next_question),
        review_at_hint: clean_opt(&notes.review_at_hint),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_paths(label: &str) -> WorkspacePaths {
        let seq = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "m3_understanding_test_{label}_{}_{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        WorkspacePaths::from_root(root)
    }

    fn sample_notes(next_q: &str) -> SixQuestionNotes {
        SixQuestionNotes {
            how_it_makes_money: "Membership fees + thin retail markup.".to_owned(),
            why_customers_stay: "Scale economies shared through low prices.".to_owned(),
            why_competitors_cant_replace: "High-volume SKU curation and warehouse discipline."
                .to_owned(),
            where_cash_goes: "New clubs, maintenance, and special dividends.".to_owned(),
            management_trust: "Consistent long-term capital allocation.".to_owned(),
            falsification_facts: vec![
                "Same-cohort member renewal falls for 2 consecutive periods.".to_owned(),
            ],
            missing_knowledge: None,
            rejection_reason: None,
            next_question: Some(next_q.to_owned()),
            review_at_hint: Some("Next 10-K filing".to_owned()),
        }
    }

    #[test]
    fn p2_switching_between_two_companies_isolates_writes_and_resumes_next_question() {
        let paths = temp_paths("two_companies");

        let draft_a = save_understanding_draft(
            &paths,
            &DraftUnderstandingRequest {
                ticker: "cost".to_owned(),
                expected_version: 0,
                origin: JudgmentOrigin::HumanDirect,
                understanding: UnderstandingLevel::NotYet,
                willing_to_own: OwnershipWillingness::Undecided,
                notes: sample_notes("Do existing clubs renew at the same rate as new clubs?"),
                change_summary: "Initial COST reading notes".to_owned(),
            },
        )
        .unwrap();
        assert_eq!(draft_a.ticker, "COST");
        assert!(!is_owner_eligible(&draft_a));

        let draft_b = save_understanding_draft(
            &paths,
            &DraftUnderstandingRequest {
                ticker: "MCO".to_owned(),
                expected_version: 0,
                origin: JudgmentOrigin::HumanDirect,
                understanding: UnderstandingLevel::NotYet,
                willing_to_own: OwnershipWillingness::Undecided,
                notes: sample_notes("How sensitive is issuance volume to 200bps rate hikes?"),
                change_summary: "Initial MCO reading notes".to_owned(),
            },
        )
        .unwrap();
        assert_eq!(draft_b.ticker, "MCO");

        // Reopen both companies from disk and confirm strict isolation + resume point.
        let reloaded_cost = load_understanding(&paths, "COST").unwrap().unwrap();
        let reloaded_mco = load_understanding(&paths, "MCO").unwrap().unwrap();
        assert_eq!(
            resume_next_question(&reloaded_cost),
            Some("Do existing clubs renew at the same rate as new clubs?")
        );
        assert_eq!(
            resume_next_question(&reloaded_mco),
            Some("How sensitive is issuance volume to 200bps rate hikes?")
        );
        assert!(
            reloaded_cost
                .active_draft
                .as_ref()
                .unwrap()
                .confirmed_at_ms
                .is_none()
        );
        assert!(
            reloaded_mco
                .active_draft
                .as_ref()
                .unwrap()
                .confirmed_at_ms
                .is_none()
        );

        let _ = fs::remove_dir_all(&paths.repo_root);
    }

    #[test]
    fn p2_stale_expected_version_rejected_and_ai_external_cannot_confirm_or_extend_signoff() {
        let paths = temp_paths("concurrency_and_origin");

        // 1. Human confirms v1.
        let v1 = confirm_understanding(
            &paths,
            &ConfirmUnderstandingRequest {
                ticker: "COST".to_owned(),
                expected_version: 0,
                origin: JudgmentOrigin::HumanDirect,
                understanding: UnderstandingLevel::Understood,
                willing_to_own: OwnershipWillingness::Yes,
                notes: sample_notes("Watch renewal cohort disclosure."),
                change_summary: "Human v1 confirmation".to_owned(),
                evidence_snapshot_id: None,
            },
        )
        .unwrap();
        assert_eq!(v1.current_version, 1);
        assert!(is_owner_eligible(&v1));
        let v1_confirmed_at = v1.history[0].confirmed_at_ms.unwrap();

        // 2. Stale expected_version = 0 write is rejected without corrupting v1.
        let stale_draft = save_understanding_draft(
            &paths,
            &DraftUnderstandingRequest {
                ticker: "COST".to_owned(),
                expected_version: 0,
                origin: JudgmentOrigin::HumanDirect,
                understanding: UnderstandingLevel::NotYet,
                willing_to_own: OwnershipWillingness::Undecided,
                notes: sample_notes("Stale window edit"),
                change_summary: "Should fail".to_owned(),
            },
        );
        assert!(stale_draft.is_err());

        let stale_confirm = confirm_understanding(
            &paths,
            &ConfirmUnderstandingRequest {
                ticker: "COST".to_owned(),
                expected_version: 0,
                origin: JudgmentOrigin::HumanDirect,
                understanding: UnderstandingLevel::Understood,
                willing_to_own: OwnershipWillingness::No,
                notes: sample_notes("Stale confirm"),
                change_summary: "Should fail".to_owned(),
                evidence_snapshot_id: None,
            },
        );
        assert!(stale_confirm.is_err());

        // 3. AiDraft and ExternalTool are structurally blocked from confirming.
        for forbidden_origin in [JudgmentOrigin::AiDraft, JudgmentOrigin::ExternalTool] {
            let err = confirm_understanding(
                &paths,
                &ConfirmUnderstandingRequest {
                    ticker: "COST".to_owned(),
                    expected_version: 1,
                    origin: forbidden_origin,
                    understanding: UnderstandingLevel::Understood,
                    willing_to_own: OwnershipWillingness::Yes,
                    notes: sample_notes("Forged confirmation attempt"),
                    change_summary: "Attempted hijack".to_owned(),
                    evidence_snapshot_id: None,
                },
            );
            assert!(err.is_err());
        }

        // 4. AiDraft saving a draft produces an UNCONFIRMED draft (never extends old sign-off).
        let with_ai_draft = save_understanding_draft(
            &paths,
            &DraftUnderstandingRequest {
                ticker: "COST".to_owned(),
                expected_version: 1,
                origin: JudgmentOrigin::AiDraft,
                understanding: UnderstandingLevel::Understood,
                willing_to_own: OwnershipWillingness::Yes,
                notes: sample_notes("AI counter-question"),
                change_summary: "AI suggested revision".to_owned(),
            },
        )
        .unwrap();
        let draft = with_ai_draft.active_draft.as_ref().unwrap();
        assert_eq!(with_ai_draft.current_version, 2);
        assert_eq!(draft.version, 2);
        assert_eq!(draft.status, JudgmentStatus::Draft);
        assert_eq!(draft.origin, JudgmentOrigin::AiDraft);
        assert!(draft.confirmed_at_ms.is_none());
        // A competing stale draft using expected_version = 1 is rejected!
        assert!(
            save_understanding_draft(
                &paths,
                &DraftUnderstandingRequest {
                    ticker: "COST".to_owned(),
                    expected_version: 1,
                    origin: JudgmentOrigin::HumanDirect,
                    understanding: UnderstandingLevel::NotYet,
                    willing_to_own: OwnershipWillingness::Undecided,
                    notes: sample_notes("Stale competing draft"),
                    change_summary: "Should fail stale draft".to_owned(),
                },
            )
            .is_err()
        );
        // Confirming with empty notes preserves the version-checked draft's saved notes!
        let confirmed_from_draft = confirm_understanding(
            &paths,
            &ConfirmUnderstandingRequest {
                ticker: "COST".to_owned(),
                expected_version: 2,
                origin: JudgmentOrigin::HumanDirect,
                understanding: UnderstandingLevel::Understood,
                willing_to_own: OwnershipWillingness::Yes,
                notes: SixQuestionNotes::default(),
                change_summary: "Confirm preserving draft notes".to_owned(),
                evidence_snapshot_id: None,
            },
        )
        .unwrap();
        assert_eq!(confirmed_from_draft.current_version, 3);
        let latest = confirmed_from_draft.history.last().unwrap();
        assert_eq!(
            latest.notes.how_it_makes_money,
            "Membership fees + thin retail markup."
        );
        assert_eq!(
            latest.notes.next_question.as_deref(),
            Some("AI counter-question")
        );
        assert_eq!(latest.notes.falsification_facts.len(), 1);
        // History v1 remains untouched with its original confirmation timestamp.
        assert_eq!(
            confirmed_from_draft.history[0].confirmed_at_ms,
            Some(v1_confirmed_at)
        );

        let _ = fs::remove_dir_all(&paths.repo_root);
    }

    #[test]
    fn p2_understood_but_unwilling_and_revoked_preserve_history_and_block_eligibility() {
        let paths = temp_paths("understood_no_and_revoke");

        // 1. "看懂了，但不愿意拥有" (Understood + No) is valid, preserved, and NOT eligible.
        let mut notes = sample_notes("Revisit only if capital intensity drops.");
        notes.rejection_reason =
            Some("Understood the model, but dislike heavy lease leverage.".to_owned());
        let understood_no = confirm_understanding(
            &paths,
            &ConfirmUnderstandingRequest {
                ticker: "AAL".to_owned(),
                expected_version: 0,
                origin: JudgmentOrigin::HumanDirect,
                understanding: UnderstandingLevel::Understood,
                willing_to_own: OwnershipWillingness::No,
                notes,
                change_summary: "Understood but unwilling to own".to_owned(),
                evidence_snapshot_id: None,
            },
        )
        .unwrap();
        assert_eq!(understood_no.current_version, 1);
        assert_eq!(
            understood_no.history[0].understanding,
            UnderstandingLevel::Understood
        );
        assert_eq!(
            understood_no.history[0].willing_to_own,
            OwnershipWillingness::No
        );
        assert!(!is_owner_eligible(&understood_no));

        // 2. Confirm eligible v1 for MCO, then revoke -> eligibility drops to false while v1 remains immutable.
        let mco_v1 = confirm_understanding(
            &paths,
            &ConfirmUnderstandingRequest {
                ticker: "MCO".to_owned(),
                expected_version: 0,
                origin: JudgmentOrigin::HumanDirect,
                understanding: UnderstandingLevel::Understood,
                willing_to_own: OwnershipWillingness::Yes,
                notes: sample_notes("Check regulatory changes."),
                change_summary: "Confirmed MCO v1".to_owned(),
                evidence_snapshot_id: None,
            },
        )
        .unwrap();
        assert!(is_owner_eligible(&mco_v1));

        // ExternalTool cannot revoke.
        assert!(
            revoke_understanding(
                &paths,
                "MCO",
                1,
                JudgmentOrigin::ExternalTool,
                "unauthorized revoke"
            )
            .is_err()
        );

        // Save an in-progress draft with newly discovered counterevidence before revoking.
        let counter_notes = SixQuestionNotes {
            falsification_facts: vec!["New regulator caps rating fees".to_owned()],
            next_question: Some("Quantify fee cap impact on EBIT".to_owned()),
            ..SixQuestionNotes::default()
        };
        let with_counter_draft = save_understanding_draft(
            &paths,
            &DraftUnderstandingRequest {
                ticker: "MCO".to_owned(),
                expected_version: 1,
                origin: JudgmentOrigin::HumanDirect,
                understanding: UnderstandingLevel::NotYet,
                willing_to_own: OwnershipWillingness::Undecided,
                notes: counter_notes,
                change_summary: "Counterevidence draft before revoke".to_owned(),
            },
        )
        .unwrap();
        assert_eq!(with_counter_draft.current_version, 2);

        // Saving a follow-up draft with only a new next_question archives the prior draft
        // in draft_history AND preserves its counterevidence in the new active_draft.
        let follow_up_draft = save_understanding_draft(
            &paths,
            &DraftUnderstandingRequest {
                ticker: "MCO".to_owned(),
                expected_version: 2,
                origin: JudgmentOrigin::HumanDirect,
                understanding: UnderstandingLevel::NotYet,
                willing_to_own: OwnershipWillingness::Undecided,
                notes: SixQuestionNotes {
                    next_question: Some("Verify European fee-cap precedent".to_owned()),
                    ..SixQuestionNotes::default()
                },
                change_summary: "Updated next question".to_owned(),
            },
        )
        .unwrap();
        assert_eq!(follow_up_draft.current_version, 3);
        assert_eq!(follow_up_draft.draft_history.len(), 1);
        assert_eq!(
            follow_up_draft.draft_history[0].status,
            JudgmentStatus::Superseded
        );
        assert_eq!(
            follow_up_draft.draft_history[0].notes.falsification_facts,
            vec!["New regulator caps rating fees".to_owned()]
        );
        assert_eq!(
            follow_up_draft
                .active_draft
                .as_ref()
                .unwrap()
                .notes
                .falsification_facts,
            vec!["New regulator caps rating fees".to_owned()]
        );

        let mco_revoked = revoke_understanding(
            &paths,
            "MCO",
            3,
            JudgmentOrigin::HumanDirect,
            "Need to re-verify moat after new filing",
        )
        .unwrap();
        assert_eq!(mco_revoked.current_version, 4);
        assert_eq!(mco_revoked.history.len(), 2);
        assert_eq!(mco_revoked.history[0].status, JudgmentStatus::Superseded);
        assert!(mco_revoked.history[0].confirmed_at_ms.is_some());
        assert_eq!(mco_revoked.history[1].status, JudgmentStatus::Revoked);
        assert!(mco_revoked.history[1].revoked_at_ms.is_some());
        assert!(mco_revoked.history[1].confirmed_at_ms.is_none());
        assert_eq!(
            mco_revoked.history[1].notes.falsification_facts,
            vec!["New regulator caps rating fees".to_owned()]
        );
        assert_eq!(
            mco_revoked.history[1].notes.next_question.as_deref(),
            Some("Verify European fee-cap precedent")
        );
        assert!(mco_revoked.active_draft.is_some());
        assert!(!is_owner_eligible(&mco_revoked));

        // 3. Explicit evidence_snapshot_id must exist, verify, and match the target ticker.
        assert!(
            confirm_understanding(
                &paths,
                &ConfirmUnderstandingRequest {
                    ticker: "COST".to_owned(),
                    expected_version: 0,
                    origin: JudgmentOrigin::HumanDirect,
                    understanding: UnderstandingLevel::Understood,
                    willing_to_own: OwnershipWillingness::Yes,
                    notes: sample_notes("Missing snapshot test"),
                    change_summary: "Should fail missing snapshot".to_owned(),
                    evidence_snapshot_id: Some("missing-snapshot-0001".to_owned()),
                },
            )
            .is_err()
        );

        // 4. Corrupted schema_version or mismatched ticker on disk is rejected on load.
        let mco_path = understanding_path(&paths, "MCO").unwrap();
        let mut tampered: serde_json::Value = store::read_json(&mco_path).unwrap();
        tampered["ticker"] = serde_json::json!("OTHER");
        store::write_json_atomic(&mco_path, &tampered).unwrap();
        assert!(load_understanding(&paths, "MCO").is_err());

        let _ = fs::remove_dir_all(&paths.repo_root);
    }
}
