//! Single-company companion. No workspace, file tools, credentials or chat replay at the model boundary.
mod host;
pub use host::{HostFinding, HostRequest, HostRun, ResearchRound, run_host_companion};

use crate::{
    Ticker, WorkspacePaths, evidence_snapshot, latent::sha256_hex, store,
    understanding::UnderstandingVersion,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum QuotaState {
    KnownAvailable,
    Exhausted,
    #[default]
    #[serde(alias = "unknown_pending_reconciliation")]
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectionPolicy {
    pub selected_profile: String,
    #[serde(default)]
    pub allow_paid_fallback: bool,
    #[serde(default)]
    pub quota_state: QuotaState,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovedExcerpt {
    pub excerpt_id: String,
    pub ticker: Ticker,
    #[serde(default)]
    pub period: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filing_date: Option<String>,
    pub source_ref: String,
    pub text: String,
    pub sha256: String,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum TextStatus {
    VerbatimVerified,
    Paraphrase,
    #[default]
    #[serde(alias = "verified_primary_source")] // Legacy findings lacked period checks.
    NeedsVerification,
}

/// Applies to all model conclusions, even when every citation matches.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum InferenceStatus {
    #[default]
    UnverifiedInference,
}

pub(crate) struct SourceText<'a> {
    pub ticker: &'a str,
    pub period: &'a str,
    pub text: &'a str,
}

impl SourceText<'_> {
    pub fn check(&self, ticker: &str, period: &str, quote: &str, paraphrase: bool) -> TextStatus {
        if !self.ticker.eq_ignore_ascii_case(ticker)
            || ticker.trim().is_empty()
            || self.period != period
            || period.trim().is_empty()
            || quote.trim().is_empty()
        {
            return TextStatus::NeedsVerification;
        }
        if paraphrase {
            TextStatus::Paraphrase
        } else if self.text.contains(quote) {
            TextStatus::VerbatimVerified
        } else {
            TextStatus::NeedsVerification
        }
    }
}

impl ApprovedExcerpt {
    fn check(&self, c: &ProposedCitation) -> TextStatus {
        if self.excerpt_id != c.excerpt_id {
            return TextStatus::NeedsVerification;
        }
        SourceText {
            ticker: self.ticker.as_str(),
            period: &self.period,
            text: &self.text,
        }
        .check(c.ticker.as_str(), &c.period, &c.quote, c.paraphrase)
    }

    fn valid(&self) -> bool {
        !self.excerpt_id.trim().is_empty()
            && !self.source_ref.trim().is_empty()
            && !self.text.trim().is_empty()
            && self.sha256 == sha256_hex(self.text.as_bytes())
    }
}

/// Only the explicitly selected summary, never the owner's full notes or signature.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UnderstandingSummary {
    pub ticker: Ticker,
    pub version: u64,
    pub change_summary: String,
}

impl TryFrom<&UnderstandingVersion> for UnderstandingSummary {
    type Error = anyhow::Error;
    fn try_from(v: &UnderstandingVersion) -> Result<Self> {
        Ok(Self {
            ticker: Ticker::parse(&v.ticker)?,
            version: v.version,
            change_summary: v.change_summary.clone(),
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ApprovedCompanionScope {
    pub ticker: Ticker,
    pub question: String,
    pub evidence_snapshot_id: Option<String>,
    pub approved_excerpts: Vec<ApprovedExcerpt>,
    pub prior_understanding: Option<UnderstandingSummary>,
    pub connection_policy: ConnectionPolicy,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ReadRejection {
    UnverifiedNeedsCheck,
    CrossCompanyRejected,
}

use ReadRejection::*;

impl ApprovedCompanionScope {
    fn validate(&self) -> Result<(), ReadRejection> {
        let mut ids = HashSet::new();
        if self.question.trim().is_empty() || self.approved_excerpts.is_empty() {
            return Err(UnverifiedNeedsCheck);
        }
        if let Some(v) = &self.prior_understanding
            && v.ticker != self.ticker
        {
            return Err(CrossCompanyRejected);
        }
        for e in &self.approved_excerpts {
            if e.ticker != self.ticker {
                return Err(CrossCompanyRejected);
            }
            if !ids.insert(&e.excerpt_id) || !e.valid() {
                return Err(UnverifiedNeedsCheck);
            }
        }
        Ok(())
    }

    /// The only lookup available to a backend. IDs and references are opaque, never paths.
    pub fn read_excerpt(
        &self,
        ticker: &Ticker,
        id: &str,
    ) -> Result<&ApprovedExcerpt, ReadRejection> {
        if ticker != &self.ticker {
            return Err(CrossCompanyRejected);
        }
        let excerpt = self
            .approved_excerpts
            .iter()
            .find(|e| e.excerpt_id == id)
            .ok_or(UnverifiedNeedsCheck)?;
        if &excerpt.ticker != ticker {
            return Err(CrossCompanyRejected);
        }
        Ok(excerpt)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProposedCitation {
    pub ticker: Ticker,
    pub excerpt_id: String,
    #[serde(default)]
    pub period: String,
    pub quote: String,
    #[serde(default)]
    pub paraphrase: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckedCitation {
    pub citation: ProposedCitation,
    pub status: TextStatus,
    pub source: Option<ApprovedExcerpt>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompanionOutput<C = ProposedCitation> {
    pub supporting_points: Vec<String>,
    pub counterevidence: Vec<String>,
    pub unknowns: Vec<String>,
    pub next_question: String,
    pub citations: Vec<C>,
    #[serde(default)]
    pub inference: InferenceStatus,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CompanionRunStatus {
    Completed,
    NeedsVerification,
    Cancelled,
    TimedOut,
    PartialFailure,
    BlockedQuotaUnknown,
    BlockedQuotaExhausted,
    BlockedConnectionRetired,
    HostUnavailable,
    JudgmentVersionUnavailable,
}

use CompanionRunStatus::*;

#[derive(Debug, Serialize)]
pub struct CompanionRun {
    pub status: CompanionRunStatus,
    pub rejected_read: Option<ReadRejection>,
    pub output: Option<CompanionOutput<CheckedCitation>>,
}

impl CompanionRun {
    fn stopped(status: CompanionRunStatus) -> Self {
        Self {
            status,
            rejected_read: None,
            output: None,
        }
    }

    fn rejected(reason: ReadRejection) -> Self {
        Self {
            rejected_read: Some(reason),
            ..Self::stopped(NeedsVerification)
        }
    }
}

// Serde also decodes named structs from positional arrays. Require keyed objects on the wire.
pub(crate) fn model_object<'a, T: Deserialize<'a>>(raw: &'a str) -> Option<T> {
    if !raw.trim_start().starts_with('{') {
        return None;
    }
    serde_json::from_str(raw).ok()
}

pub fn verify_companion_output(scope: &ApprovedCompanionScope, raw_output: &str) -> CompanionRun {
    if let Err(reason) = scope.validate() {
        return CompanionRun::rejected(reason);
    }
    let Some(output) = model_object::<CompanionOutput<&serde_json::value::RawValue>>(raw_output)
    else {
        return CompanionRun::stopped(NeedsVerification);
    };
    let mut status = Completed;
    if output.next_question.trim().is_empty()
        || output.citations.is_empty()
        || output
            .supporting_points
            .iter()
            .chain(&output.counterevidence)
            .chain(&output.unknowns)
            .any(|s| s.trim().is_empty())
    {
        status = NeedsVerification;
    }
    let mut citations = Vec::new();
    let mut rejected_read = None;
    for raw in output.citations {
        let Some(citation) = model_object::<ProposedCitation>(raw.get()) else {
            return CompanionRun::stopped(NeedsVerification);
        };
        let (verdict, source) = match scope.read_excerpt(&citation.ticker, &citation.excerpt_id) {
            Ok(e) => match e.check(&citation) {
                TextStatus::VerbatimVerified => (TextStatus::VerbatimVerified, Some(e.clone())),
                other => (other, None),
            },
            Err(reason) => {
                if rejected_read != Some(CrossCompanyRejected) {
                    rejected_read = Some(reason);
                }
                (TextStatus::NeedsVerification, None)
            }
        };
        if verdict != TextStatus::VerbatimVerified {
            status = NeedsVerification;
        }
        citations.push(CheckedCitation {
            citation,
            status: verdict,
            source,
        });
    }
    CompanionRun {
        status,
        rejected_read,
        output: Some(CompanionOutput {
            supporting_points: output.supporting_points,
            counterevidence: output.counterevidence,
            unknowns: output.unknowns,
            next_question: output.next_question,
            citations,
            inference: InferenceStatus::UnverifiedInference,
        }),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConnectionState {
    Active,
    RetiredConnection,
}

#[derive(Debug, Clone, Copy)]
pub enum CompanionFailure {
    Cancelled,
    TimedOut,
    PartialFailure,
    RetiredConnection,
    CrossCompanyRejected,
}

pub trait CompanionModelBackend {
    /// Local metadata only. No login, network probe or implicit default selection.
    fn connection_state(&self, selected_profile: &str) -> ConnectionState;
    /// One cancellable turn on the selected profile only. Never return a partial stream as success.
    fn submit(&mut self, scope: &ApprovedCompanionScope) -> Result<String, CompanionFailure>;
}

pub struct MockCompanionBackend {
    pub state: ConnectionState,
    pub reply: Result<String, CompanionFailure>,
    pub calls: Vec<String>,
}

impl CompanionModelBackend for MockCompanionBackend {
    fn connection_state(&self, _: &str) -> ConnectionState {
        self.state
    }
    fn submit(&mut self, scope: &ApprovedCompanionScope) -> Result<String, CompanionFailure> {
        self.calls
            .push(scope.connection_policy.selected_profile.clone());
        self.reply.clone()
    }
}

fn check_snapshot(
    paths: &WorkspacePaths,
    scope: &ApprovedCompanionScope,
) -> Result<(), ReadRejection> {
    if let Some(id) = &scope.evidence_snapshot_id {
        let snapshot = evidence_snapshot::verify_evidence_snapshot(paths, id)
            .map_err(|_| UnverifiedNeedsCheck)?;
        if snapshot.ticker != scope.ticker.as_str() {
            return Err(CrossCompanyRejected);
        }
    }
    Ok(())
}

impl ConnectionPolicy {
    fn checked_profile(&self) -> Result<&str, CompanionRunStatus> {
        match self.quota_state {
            QuotaState::Unknown => return Err(BlockedQuotaUnknown),
            QuotaState::Exhausted => return Err(BlockedQuotaExhausted),
            QuotaState::KnownAvailable => {}
        }
        let profile = self.selected_profile.as_str();
        if self.allow_paid_fallback
            || profile.trim() != profile
            || profile == "."
            || crate::alan_connection::sanitize_profile_id(profile).is_err()
        {
            return Err(NeedsVerification);
        }
        Ok(profile)
    }
}

pub fn run_companion(
    paths: &WorkspacePaths,
    scope: &ApprovedCompanionScope,
    backend: &mut dyn CompanionModelBackend,
) -> Result<CompanionRun> {
    let profile = match scope.connection_policy.checked_profile() {
        Ok(profile) => profile,
        Err(status) => return Ok(CompanionRun::stopped(status)),
    };
    if backend.connection_state(profile) == ConnectionState::RetiredConnection {
        return Ok(CompanionRun::stopped(BlockedConnectionRetired));
    }
    if let Err(reason) = scope.validate().and_then(|_| check_snapshot(paths, scope)) {
        return Ok(CompanionRun::rejected(reason));
    }
    let status = match backend.submit(scope) {
        Ok(raw) => return verify_and_save_companion(paths, scope, &raw),
        Err(CompanionFailure::Cancelled) => Cancelled,
        Err(CompanionFailure::TimedOut) => TimedOut,
        Err(CompanionFailure::PartialFailure) => PartialFailure,
        Err(CompanionFailure::RetiredConnection) => BlockedConnectionRetired,
        Err(CompanionFailure::CrossCompanyRejected) => {
            return Ok(CompanionRun::rejected(CrossCompanyRejected));
        }
    };
    Ok(CompanionRun::stopped(status))
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PersistedFinding {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<HostFinding>,
    pub evidence_snapshot_id: Option<String>,
    pub output: CompanionOutput<CheckedCitation>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatTurn {
    pub question: String,
    pub response: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CompanionRecord {
    pub schema_version: u32,
    pub ticker: Ticker,
    pub persisted_findings: Vec<PersistedFinding>,
    pub chat_history: Vec<ChatTurn>,
}

fn guard(path: &Path, directory: bool) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            let valid = if directory {
                meta.is_dir()
            } else {
                meta.is_file()
            };
            ensure!(valid, "unsafe companion path {}", path.display());
            Ok(true)
        }
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

fn companion_dir(paths: &WorkspacePaths) -> Result<PathBuf> {
    let dir = paths.workbench_dir.join("companion");
    guard(&paths.repo_root, true)?;
    guard(&paths.workbench_dir, true)?;
    guard(&dir, true)?;
    Ok(dir)
}

pub fn load_companion(paths: &WorkspacePaths, ticker: &str) -> Result<CompanionRecord> {
    let ticker = Ticker::parse(ticker)?;
    let path = companion_dir(paths)?.join(format!("{ticker}.json"));
    if !guard(&path, false)? {
        return Ok(CompanionRecord {
            schema_version: 1,
            ticker,
            persisted_findings: vec![],
            chat_history: vec![],
        });
    }
    let record: CompanionRecord = store::read_json(&path)?;
    ensure!(
        record.schema_version == 1 && record.ticker == ticker,
        "invalid companion record"
    );
    for finding in &record.persisted_findings {
        let citations = &finding.output.citations;
        ensure!(!citations.is_empty(), "missing stored citations");
        for c in citations {
            let e = c.source.as_ref().context("missing stored source")?;
            // Preserve pre-period records for review without granting a verified label.
            let legacy = c.status == TextStatus::NeedsVerification
                && e.period.is_empty()
                && c.citation.period.is_empty()
                && e.ticker == ticker
                && e.excerpt_id == c.citation.excerpt_id
                && !c.citation.quote.trim().is_empty()
                && e.text.contains(&c.citation.quote);
            ensure!(
                e.valid()
                    && c.citation.ticker == ticker
                    && (legacy
                        || (c.status == TextStatus::VerbatimVerified
                            && e.check(&c.citation) == c.status)),
                "invalid stored citation"
            );
        }
    }
    Ok(record)
}

fn update(
    paths: &WorkspacePaths,
    ticker: &Ticker,
    edit: impl FnOnce(&mut CompanionRecord),
) -> Result<CompanionRecord> {
    let dir = companion_dir(paths)?;
    fs::create_dir_all(&dir)?;
    let path = dir.join(".companion.lock");
    guard(&path, false)?;
    let lock = fs::File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    lock.lock()?;
    let mut record = load_companion(paths, ticker.as_str())?;
    edit(&mut record);
    store::write_json_atomic(&dir.join(format!("{ticker}.json")), &record)?;
    Ok(record)
}

pub fn clear_companion_chat_history(
    paths: &WorkspacePaths,
    ticker: &str,
) -> Result<CompanionRecord> {
    update(paths, &Ticker::parse(ticker)?, |r| r.chat_history.clear())
}

/// Offline import. Quota applies to inference only, never to local verification.
pub fn verify_and_save_companion(
    paths: &WorkspacePaths,
    scope: &ApprovedCompanionScope,
    raw: impl AsRef<[u8]>,
) -> Result<CompanionRun> {
    save_finding(paths, scope, raw.as_ref(), None)
}

fn save_finding(
    paths: &WorkspacePaths,
    scope: &ApprovedCompanionScope,
    raw: &[u8],
    host: Option<HostFinding>,
) -> Result<CompanionRun> {
    let Ok(raw) = std::str::from_utf8(raw) else {
        return Ok(CompanionRun::stopped(NeedsVerification));
    };
    let run = verify_companion_output(scope, raw);
    if run.status == Completed
        && let Some(output) = &run.output
    {
        if let Err(reason) = check_snapshot(paths, scope) {
            return Ok(CompanionRun::rejected(reason));
        }
        update(paths, &scope.ticker, |record| {
            record.persisted_findings.push(PersistedFinding {
                host,
                evidence_snapshot_id: scope.evidence_snapshot_id.clone(),
                output: output.clone(),
            });
            record.chat_history.push(ChatTurn {
                question: scope.question.clone(),
                response: raw.to_owned(),
            });
        })?;
    }
    Ok(run)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::understanding::*;
    use serde_json::json;

    pub(super) const RAW: &str = r#"{"supporting_points":["Renewals"],"counterevidence":["New clubs"],
        "unknowns":["Mature cohort"],"next_question":"Does the old cohort renew?",
        "citations":[{"ticker":"QHMS","excerpt_id":"s1","period":"FY2025","quote":"fees rose"}]}"#;

    pub(super) fn fixture(
        label: &str,
    ) -> Result<(WorkspacePaths, ApprovedCompanionScope, MockCompanionBackend)> {
        let root = store::atomic_temp_path(&std::env::temp_dir().join(label));
        fs::create_dir(&root)?;
        let text = "Membership fees rose.";
        let scope = serde_json::from_value(json!({
            "ticker":"QHMS","question":"Why?",
            "approved_excerpts":[{"excerpt_id":"s1","period":"FY2025","ticker":"QHMS","source_ref":"10-K §1",
                "text":text,"sha256":sha256_hex(text.as_bytes())}],
            "connection_policy":{"selected_profile":"chosen","quota_state":"known_available"}
        }))?;
        let backend = MockCompanionBackend {
            state: ConnectionState::Active,
            reply: Ok(RAW.into()),
            calls: vec![],
        };
        Ok((WorkspacePaths::from_root(root), scope, backend))
    }

    #[test]
    fn exact_only_even_in_mixed_response() -> Result<()> {
        let (paths, scope, mut backend) = fixture("quotes")?;
        let mut out: serde_json::Value = serde_json::from_str(RAW)?;
        let cases = [
            ("QHMS", "s1", "Membership rose."),
            ("QHMS", "s1", "fees fell"),
            ("QHMS", "s1", "fees  rose"),
            ("QHMS", "s1", " "),
            ("QHMS", "s2", "fees rose"),
            ("OTHER", "s1", "fees rose"),
        ];
        let proposals = out["citations"].as_array_mut().context("proposals")?;
        for (ticker, id, quote) in cases {
            proposals
                .push(json!({"ticker":ticker,"excerpt_id":id,"period":"FY2025","quote":quote}));
        }
        proposals
            .push(json!({"ticker":"QHMS","excerpt_id":"s1","period":"FY2024","quote":"fees rose"}));
        proposals.push(json!({"ticker":"QHMS","excerpt_id":"s1","quote":"fees rose"}));
        backend.reply = Ok(out.to_string());
        let run = run_companion(&paths, &scope, &mut backend)?;
        assert_eq!(run.status, NeedsVerification);
        let citations = run.output.context("missing checks")?.citations;
        assert_eq!(citations[0].status, TextStatus::VerbatimVerified);
        assert!(
            citations[1..]
                .iter()
                .all(|c| c.status == TextStatus::NeedsVerification && c.source.is_none())
        );
        assert_eq!(run.rejected_read, Some(CrossCompanyRejected));
        out["citations"] = json!([["QHMS", "s1", "fees rose"]]);
        for raw in ["VERIFIED buy", "{}", &out.to_string()] {
            let run = verify_companion_output(&scope, raw);
            assert_eq!(run.status, NeedsVerification);
        }
        assert!(!paths.workbench_dir.exists());
        fs::remove_dir_all(paths.repo_root)?;
        Ok(())
    }

    #[test]
    fn matching_text_does_not_confirm_the_conclusion_or_promote_a_paraphrase() -> Result<()> {
        let (paths, scope, _) = fixture("inference")?;
        let mut out: serde_json::Value = serde_json::from_str(RAW)?;
        out["supporting_points"] = json!(["Membership fees fell."]);
        let run = verify_and_save_companion(&paths, &scope, out.to_string())?;
        assert_eq!(run.status, Completed);
        let saved = load_companion(&paths, "QHMS")?;
        let output = &saved.persisted_findings[0].output;
        assert_eq!(output.citations[0].status, TextStatus::VerbatimVerified);
        assert_eq!(output.inference, InferenceStatus::UnverifiedInference);

        out["citations"][0]["paraphrase"] = json!(true);
        let run = verify_and_save_companion(&paths, &scope, out.to_string())?;
        assert_eq!(run.status, NeedsVerification);
        let output = run.output.context("missing paraphrase")?;
        assert_eq!(output.citations[0].status, TextStatus::Paraphrase);
        assert!(output.citations[0].source.is_none());
        assert_eq!(load_companion(&paths, "QHMS")?.persisted_findings.len(), 1);
        fs::remove_dir_all(paths.repo_root)?;
        Ok(())
    }

    #[test]
    fn legacy_findings_remain_readable_without_a_verified_label() -> Result<()> {
        let (paths, scope, _) = fixture("legacy")?;
        verify_and_save_companion(&paths, &scope, RAW)?;
        let file = companion_dir(&paths)?.join("QHMS.json");
        let mut stored: serde_json::Value = store::read_json(&file)?;
        let output = &mut stored["persisted_findings"][0]["output"];
        output
            .as_object_mut()
            .context("output")?
            .remove("inference");
        let c = &mut output["citations"][0];
        c["status"] = json!("verified_primary_source");
        for key in ["source", "citation"] {
            c[key].as_object_mut().context("citation")?.remove("period");
        }
        store::write_json_atomic(&file, &stored)?;
        let record = clear_companion_chat_history(&paths, "QHMS")?;
        let output = &record.persisted_findings[0].output;
        assert_eq!(output.citations[0].status, TextStatus::NeedsVerification);
        assert_eq!(output.inference, InferenceStatus::UnverifiedInference);
        assert!(load_companion(&paths, "QHMS")?.chat_history.is_empty());
        fs::remove_dir_all(paths.repo_root)?;
        Ok(())
    }

    #[test]
    fn no_call_or_fallback_on_unsafe_input() -> Result<()> {
        let (paths, mut scope, mut backend) = fixture("gate")?;
        assert!(!scope.connection_policy.allow_paid_fallback);
        let mut run = |s: &ApprovedCompanionScope| run_companion(&paths, s, &mut backend);
        scope.connection_policy.quota_state = QuotaState::Unknown;
        assert_eq!(run(&scope)?.status, BlockedQuotaUnknown);
        scope.connection_policy.quota_state = QuotaState::Exhausted;
        assert_eq!(run(&scope)?.status, BlockedQuotaExhausted);
        scope.connection_policy.quota_state = QuotaState::KnownAvailable;
        let other = Ticker::parse("OTHER")?;
        assert_eq!(
            scope.read_excerpt(&other, "s1").err(),
            Some(CrossCompanyRejected)
        );
        scope.approved_excerpts[0].ticker = other;
        assert_eq!(run(&scope)?.rejected_read, Some(CrossCompanyRejected));
        scope.approved_excerpts[0].ticker = scope.ticker.clone();
        scope.approved_excerpts[0].text.push('!');
        assert_eq!(run(&scope)?.rejected_read, Some(UnverifiedNeedsCheck));
        assert!(backend.calls.is_empty());
        fs::remove_dir_all(paths.repo_root)?;
        Ok(())
    }

    #[test]
    fn interrupted_turns_leave_prior_record_untouched() -> Result<()> {
        let (paths, scope, mut backend) = fixture("fail")?;
        let run = run_companion(&paths, &scope, &mut backend)?;
        assert_eq!(run.status, Completed);
        let path = companion_dir(&paths)?.join("QHMS.json");
        let before = fs::read(&path)?;
        for (failure, status) in [
            (CompanionFailure::TimedOut, TimedOut),
            (CompanionFailure::Cancelled, Cancelled),
            (CompanionFailure::PartialFailure, PartialFailure),
        ] {
            backend.reply = Err(failure);
            assert_eq!(run_companion(&paths, &scope, &mut backend)?.status, status);
        }
        backend.state = ConnectionState::RetiredConnection;
        assert_eq!(
            run_companion(&paths, &scope, &mut backend)?.status,
            BlockedConnectionRetired
        );
        assert_eq!(backend.calls, ["chosen"; 4]);
        assert_eq!(fs::read(path)?, before);
        fs::remove_dir_all(paths.repo_root)?;
        Ok(())
    }

    #[test]
    fn restart_and_clear_preserve_sources_next_question_and_owner_signature() -> Result<()> {
        let (paths, mut scope, mut backend) = fixture("restart")?;
        let report = serde_json::from_value(json!({
            "schema_version":1,"computed_at_ms":0,"ticker":"QHMS","name":"Club","bucket":"watch",
            "source":"manual","currency":"USD","circle":"Retail","annual_rows":[],
            "warnings":[],"status":"no_financials","provenance_summary":[],
            "assumptions":{"multiple_low":"0","multiple_high":"0","target_return_pct":"0","expected_growth_pct":"0"}
        }))?;
        let snapshot = evidence_snapshot::capture_evidence_snapshot(&paths, &report)?;
        scope.evidence_snapshot_id = Some(snapshot.snapshot_id);
        let owner = confirm_understanding(
            &paths,
            &ConfirmUnderstandingRequest {
                ticker: "QHMS".into(),
                expected_version: 0,
                origin: JudgmentOrigin::HumanDirect,
                understanding: UnderstandingLevel::NotYet,
                willing_to_own: OwnershipWillingness::No,
                notes: SixQuestionNotes::default(),
                change_summary: "Need more evidence".into(),
                evidence_snapshot_id: scope.evidence_snapshot_id.clone(),
            },
        )?;
        scope.prior_understanding = Some((&owner.history[0]).try_into()?);
        let file = understanding_path(&paths, "QHMS")?;
        let original = fs::read(&file)?;
        let run = run_companion(&paths, &scope, &mut backend)?;
        assert_eq!(run.status, Completed);
        let paths = WorkspacePaths::from_root(paths.repo_root);
        assert_eq!(load_companion(&paths, "QHMS")?.chat_history.len(), 1);
        clear_companion_chat_history(&paths, "qhms")?;
        let saved = load_companion(&paths, "QHMS")?;
        assert!(saved.chat_history.is_empty());
        let f = &saved.persisted_findings[0];
        assert_eq!(f.evidence_snapshot_id, scope.evidence_snapshot_id);
        assert_eq!(f.output.next_question, "Does the old cohort renew?");
        let source = f.output.citations[0].source.as_ref().context("source")?;
        assert_eq!(source.source_ref, "10-K §1");
        assert_eq!(fs::read(file)?, original);
        assert_eq!(load_understanding(&paths, "QHMS")?, Some(owner));
        fs::remove_dir_all(paths.repo_root)?;
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn refuses_symlinked_directory_lock_and_record() -> Result<()> {
        let (paths, _, _) = fixture("symlink")?;
        let dir = companion_dir(&paths)?;
        fs::create_dir_all(&dir)?;
        for link in [
            dir.join(".companion.lock"),
            dir.join("QHMS.json"),
            dir.clone(),
        ] {
            if link == dir {
                fs::remove_dir_all(&dir)?;
            }
            std::os::unix::fs::symlink(paths.repo_root.join("outside"), &link)?;
            assert!(clear_companion_chat_history(&paths, "QHMS").is_err());
            fs::remove_file(link)?;
        }
        fs::remove_dir_all(paths.repo_root)?;
        Ok(())
    }
}
