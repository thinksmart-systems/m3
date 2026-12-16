//! Owner-selected counterexamples are independent of companion transcripts and later judgments.
use crate::{
    Ticker, WorkspacePaths,
    alan_companion::{self, CheckedCitation, ResearchRound, SourceText, TextStatus},
    latent::sha256_hex,
    store,
    understanding::{self, JudgmentOrigin, JudgmentStatus},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DisagreementDisposition {
    MaintainedOwnView,
    NeedsMoreEvidence,
    RevisedJudgment,
}

/// An observation with a source to revisit. Free text never implies verification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct QuarterFollowUp {
    pub quarter: String,
    pub business_evidence: String,
    pub source_ref: String,
}

impl QuarterFollowUp {
    fn validate(&self) -> Result<()> {
        let valid = self.quarter.split_once("-Q").is_some_and(|(year, q)| {
            year.len() == 4
                && year.bytes().all(|b| b.is_ascii_digit())
                && matches!(q, "1" | "2" | "3" | "4")
        });
        ensure!(
            valid
                && !self.business_evidence.trim().is_empty()
                && !self.source_ref.trim().is_empty(),
            "Expected YYYY-Q1 through YYYY-Q4, operating evidence and a source"
        );
        Ok(())
    }
}

/// A separate business review must establish both verification and direction.
/// Neither citation matching nor a free-form follow-up makes that determination.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BusinessEvidence {
    Unverified,
    VerifiedSupportsJudgment,
    VerifiedContradictsJudgment,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ResearchOutcome {
    Unresolved,
    VerifiedCorrect,
    Challenged,
}

/// Price movements and agreement are deliberately excluded from the verdict.
pub fn evaluate_research_outcome(
    evidence: BusinessEvidence,
    _stock_price_rose: bool,
    _user_agreed: bool,
) -> ResearchOutcome {
    match evidence {
        BusinessEvidence::Unverified => ResearchOutcome::Unresolved,
        BusinessEvidence::VerifiedSupportsJudgment => ResearchOutcome::VerifiedCorrect,
        BusinessEvidence::VerifiedContradictsJudgment => ResearchOutcome::Challenged,
    }
}

/// The same immutable comparison is shown before and after the owner chooses a disposition.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Comparison {
    pub ticker: Ticker,
    pub bound_judgment_version: u64,
    pub human_wording: String,
    pub human_evidence_refs: Vec<String>,
    pub alan_finding_id: String,
    pub alan_strongest_counterexample: String,
    pub alan_verified_citations: Vec<CheckedCitation>,
    pub missing_facts: Vec<String>,
}

impl Comparison {
    /// Bind UI actions to exactly what was shown, even if a workspace is restored.
    pub fn id(&self) -> Result<String> {
        Ok(sha256_hex(&serde_json::to_vec(self)?))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DisagreementRecord {
    pub id: String,
    #[serde(flatten)]
    pub comparison: Comparison,
    pub human_disposition: DisagreementDisposition,
    pub subsequent_quarter_updates: Vec<QuarterFollowUp>,
}

fn guard(path: &Path, directory: bool) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            let safe = if directory {
                meta.is_dir()
            } else {
                meta.is_file()
            };
            ensure!(safe, "unsafe disagreement path {}", path.display());
            Ok(true)
        }
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

fn directory(paths: &WorkspacePaths) -> Result<PathBuf> {
    let dir = paths.workbench_dir.join("disagreements");
    for path in [&paths.repo_root, &paths.workbench_dir, &dir] {
        guard(path, true)?;
    }
    Ok(dir)
}

/// Offer each counterexample separately. C1 does not assign a strength ranking.
pub fn available_comparisons(paths: &WorkspacePaths, ticker: &str) -> Result<Vec<Comparison>> {
    let ticker = Ticker::parse(ticker)?;
    directory(paths)?;
    guard(&understanding::understanding_dir(paths), true)?;
    let Some(record) = understanding::load_understanding(paths, ticker.as_str())? else {
        return Ok(vec![]);
    };
    let Some(owner) = record.history.last().filter(|v| {
        v.version > 0
            && v.ticker == ticker.as_str()
            && v.status == JudgmentStatus::Confirmed
            && v.origin == JudgmentOrigin::HumanDirect
            && v.confirmed_at_ms.is_some()
            && v.revoked_at_ms.is_none()
    }) else {
        return Ok(vec![]);
    };
    let notes = &owner.notes;
    let wording = [
        &owner.change_summary,
        &notes.how_it_makes_money,
        &notes.why_customers_stay,
        &notes.why_competitors_cant_replace,
        &notes.where_cash_goes,
        &notes.management_trust,
    ]
    .into_iter()
    .chain(&notes.rejection_reason)
    .chain(&notes.falsification_facts)
    .filter(|s| !s.trim().is_empty())
    .map(String::as_str)
    .collect::<Vec<_>>()
    .join("\n");
    if wording.is_empty() {
        return Ok(vec![]);
    }
    // Freeze the owner's filing passages alongside the optional calculation snapshot.
    let mut human_evidence_refs: Vec<_> = owner.evidence_snapshot_id.iter().cloned().collect();
    for excerpt in understanding::validate_bound_excerpts(ticker.as_str(), &owner.bound_excerpts)? {
        let mut reference = format!(
            "{} · {} · {}\n{}",
            excerpt.form_type, excerpt.filing_period, excerpt.section_label, excerpt.excerpt_text
        );
        if let Some(url) = excerpt.source_url {
            reference.push('\n');
            reference.push_str(&url);
        }
        human_evidence_refs.push(reference);
    }
    let mut choices = Vec::new();
    for finding in alan_companion::load_companion(paths, ticker.as_str())?.persisted_findings {
        let finding_id = if let Some(host) = &finding.host {
            if let ResearchRound::Comparison {
                judgment_version, ..
            } = host.round
                && judgment_version != owner.version
            {
                continue;
            }
            ensure!(
                !host.request_id.trim().is_empty(),
                "missing Alan request ID"
            );
            host.request_id.clone()
        } else {
            // Offline C1 imports have no host request ID.
            sha256_hex(&serde_json::to_vec(&finding)?)
        };
        let mut output = finding.output;
        output
            .citations
            .retain(|c| c.status == TextStatus::VerbatimVerified);
        for counter in output.counterevidence {
            ensure!(!counter.trim().is_empty(), "empty Alan counterexample");
            choices.push(Comparison {
                ticker: ticker.clone(),
                bound_judgment_version: owner.version,
                human_wording: wording.clone(),
                human_evidence_refs: human_evidence_refs.clone(),
                alan_finding_id: finding_id.clone(),
                alan_strongest_counterexample: counter,
                alan_verified_citations: output.citations.clone(),
                missing_facts: output.unknowns.clone(),
            });
        }
    }
    Ok(choices)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Dossier {
    schema_version: u32,
    records: Vec<DisagreementRecord>,
}

pub fn load_disagreements(paths: &WorkspacePaths, ticker: &str) -> Result<Vec<DisagreementRecord>> {
    let ticker = Ticker::parse(ticker)?;
    let path = directory(paths)?.join(format!("{ticker}.json"));
    if !guard(&path, false)? {
        return Ok(vec![]);
    }
    let data: Dossier = store::read_json(&path)?;
    ensure!(data.schema_version == 1, "unsupported disagreement schema");
    for record in &data.records {
        let c = &record.comparison;
        ensure!(
            c.ticker == ticker && c.bound_judgment_version > 0 && c.id()? == record.id,
            "invalid disagreement snapshot"
        );
        // Replay C1's checks using only the frozen excerpt, never today's chat or filing.
        for checked in &c.alan_verified_citations {
            let source = checked.source.as_ref().context("missing Alan source")?;
            let quote = &checked.citation;
            let text = SourceText {
                ticker: source.ticker.as_str(),
                period: &source.period,
                text: &source.text,
            };
            ensure!(
                checked.status == TextStatus::VerbatimVerified
                    && quote.ticker == ticker
                    && quote.excerpt_id == source.excerpt_id
                    && !source.source_ref.trim().is_empty()
                    && !source.excerpt_id.trim().is_empty()
                    && source.sha256 == sha256_hex(source.text.as_bytes())
                    && text.check(
                        ticker.as_str(),
                        &quote.period,
                        &quote.quote,
                        quote.paraphrase
                    ) == checked.status,
                "invalid disagreement citation"
            );
        }
        for update in &record.subsequent_quarter_updates {
            update.validate()?;
        }
    }
    Ok(data.records)
}

fn update(
    paths: &WorkspacePaths,
    ticker: &str,
    edit: impl FnOnce(&mut Vec<DisagreementRecord>) -> Result<()>,
) -> Result<()> {
    let ticker = Ticker::parse(ticker)?;
    let dir = directory(paths)?;
    fs::create_dir_all(&dir)?;
    let path = dir.join(".disagreements.lock");
    guard(&path, false)?;
    let lock = fs::File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    lock.lock()?;
    let mut records = load_disagreements(paths, ticker.as_str())?;
    edit(&mut records)?;
    store::write_json_atomic(
        &dir.join(format!("{ticker}.json")),
        &Dossier {
            schema_version: 1,
            records,
        },
    )
}

pub fn record_disagreement(
    paths: &WorkspacePaths,
    ticker: &str,
    id: &str,
    human_disposition: DisagreementDisposition,
) -> Result<()> {
    update(paths, ticker, |records| {
        ensure!(
            !records.iter().any(|r| r.id == id),
            "disagreement already recorded"
        );
        for comparison in available_comparisons(paths, ticker)? {
            if comparison.id()? == id {
                records.push(DisagreementRecord {
                    id: id.into(),
                    comparison,
                    human_disposition,
                    subsequent_quarter_updates: vec![],
                });
                return Ok(());
            }
        }
        anyhow::bail!("judgment or Alan finding changed, reload the comparison")
    })
}

pub fn append_quarter_follow_up(
    paths: &WorkspacePaths,
    ticker: &str,
    id: &str,
    follow_up: QuarterFollowUp,
) -> Result<()> {
    follow_up.validate()?;
    update(paths, ticker, |records| {
        let record = records
            .iter_mut()
            .find(|r| r.id == id)
            .context("unknown disagreement")?;
        record.subsequent_quarter_updates.push(follow_up);
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{alan_companion::*, backup, understanding::*};
    use DisagreementDisposition::*;
    use serde_json::json;

    fn confirm(
        paths: &WorkspacePaths,
        version: u64,
        excerpts: &[BoundPrimaryExcerpt],
    ) -> Result<()> {
        confirm_understanding_with_excerpts(
            paths,
            &ConfirmUnderstandingRequest {
                ticker: "QHMS".into(),
                expected_version: version,
                origin: JudgmentOrigin::HumanDirect,
                understanding: UnderstandingLevel::Understood,
                willing_to_own: OwnershipWillingness::No,
                notes: SixQuestionNotes {
                    why_customers_stay: "Low prices retain members".into(),
                    falsification_facts: vec!["Renewals fall twice".into()],
                    ..Default::default()
                },
                change_summary: format!("Thesis after v{version}"),
                evidence_snapshot_id: None,
            },
            excerpts,
        )?;
        Ok(())
    }

    fn fixture() -> Result<(WorkspacePaths, String)> {
        let paths =
            WorkspacePaths::from_root(store::atomic_temp_path(&std::env::temp_dir().join("c4")));
        let case: serde_json::Value =
            serde_json::from_str(include_str!("../tests/fixtures/xbrl_sample_case.json"))?;
        let mut company: crate::model::CompanyEntry =
            serde_json::from_value(case["company"].clone())?;
        company.ticker = "QHMS".into();
        company.cik = None;
        let report = crate::calculator::build_report(&company, None, None, 1);
        store::write_json_atomic(&paths.computed_report_path("QHMS"), &report)?;
        confirm(&paths, 0, &[])?;
        let text = "We opened new clubs.";
        let scope = serde_json::from_value(json!({
            "ticker":"QHMS","question":"What changed?",
            "approved_excerpts":[{"ticker":"QHMS","excerpt_id":"new","period":"FY2025",
                "source_ref":"10-K §1","text":text,"sha256":sha256_hex(text.as_bytes())}],
            "connection_policy":{"selected_profile":"offline"}
        }))?;
        let raw = json!({"supporting_points":[],"counterevidence":["Expansion masks churn","Discounts"],
            "unknowns":["Mature cohort renewals"],"next_question":"Same stores?",
            "citations":[{"ticker":"QHMS","excerpt_id":"new","period":"FY2025","quote":"opened new clubs"}]});
        verify_and_save_companion(&paths, &scope, raw.to_string())?;
        let id = available_comparisons(&paths, "qhms")?[0].id()?;
        Ok((paths, id))
    }

    fn follow_up(quarter: &str) -> QuarterFollowUp {
        QuarterFollowUp {
            quarter: quarter.into(),
            business_evidence: "Renewals declined".into(),
            source_ref: format!("10-Q {quarter}"),
        }
    }

    #[test]
    fn maintained_view_survives_chat_deletion_new_judgment_and_backup() -> Result<()> {
        let (paths, id) = fixture()?;
        record_disagreement(&paths, "qhms", &id, MaintainedOwnView)?;
        let path = paths.workbench_dir.join("disagreements/QHMS.json");
        let before = fs::read(&path)?;
        assert_eq!(load_companion(&paths, "QHMS")?.chat_history.len(), 1);
        assert!(
            clear_companion_chat_history(&paths, "QHMS")?
                .chat_history
                .is_empty()
        );
        assert_eq!(before, fs::read(&path)?);
        confirm(&paths, 1, &[])?;
        for q in ["2026-Q1", "2026-Q2"] {
            append_quarter_follow_up(&paths, "QHMS", &id, follow_up(q))?;
        }
        let bundle = paths.repo_root.join("bundle");
        let copy = WorkspacePaths::from_root(paths.repo_root.join("copy"));
        backup::create_workspace_backup(&paths, &bundle)?;
        backup::restore_workspace_backup(&bundle, &copy.repo_root, backup::RestoreMode::IntoCopy)?;
        let records = load_disagreements(&copy, "QHMS")?;
        assert_eq!(records.len(), 1);
        let r = &records[0];
        let c = &r.comparison;
        assert_eq!(c.bound_judgment_version, 1);
        let reference = c.human_evidence_refs.first().context("missing evidence")?;
        assert_eq!(
            crate::evidence_snapshot::verify_evidence_snapshot(&copy, reference)?.ticker,
            "QHMS"
        );
        assert_eq!(
            c.human_wording,
            "Thesis after v0\nLow prices retain members\nRenewals fall twice"
        );
        assert_eq!(c.alan_strongest_counterexample, "Expansion masks churn");
        assert_eq!(
            c.alan_verified_citations[0].status,
            TextStatus::VerbatimVerified
        );
        assert_eq!(c.missing_facts, ["Mature cohort renewals"]);
        assert_eq!(r.human_disposition, MaintainedOwnView);
        assert_eq!(
            r.subsequent_quarter_updates,
            [follow_up("2026-Q1"), follow_up("2026-Q2")]
        );
        fs::remove_dir_all(paths.repo_root)?;
        Ok(())
    }

    #[test]
    fn filing_passages_and_calculation_snapshot_stay_with_the_signed_version() -> Result<()> {
        let (paths, _) = fixture()?;
        let excerpt = BoundPrimaryExcerpt {
            ticker: "QHMS".into(),
            filing_period: "FY2025".into(),
            form_type: "10-K".into(),
            section_label: "Membership".into(),
            excerpt_text: "Most members renewed.".into(),
            surrounding_context: String::new(),
            source_url: Some("https://example.invalid/filing".into()),
            source_sha256: None,
            captured_at_ms: store::now_ms(),
            verification_status:
                crate::understanding_evidence::ExcerptVerificationStatus::HumanEnteredExcerpt,
        };
        confirm(&paths, 1, &[excerpt])?;
        let id = available_comparisons(&paths, "QHMS")?[0].id()?;
        record_disagreement(&paths, "QHMS", &id, MaintainedOwnView)?;
        confirm(&paths, 2, &[])?;
        let saved = load_disagreements(&paths, "QHMS")?;
        let comparison = &saved[0].comparison;
        assert_eq!(comparison.bound_judgment_version, 2);
        let refs = &comparison.human_evidence_refs;
        assert_eq!(refs.len(), 2);
        crate::evidence_snapshot::verify_evidence_snapshot(&paths, &refs[0])?;
        assert_eq!(
            refs[1],
            "10-K · FY2025 · Membership\nMost members renewed.\nhttps://example.invalid/filing"
        );
        fs::remove_dir_all(paths.repo_root)?;
        Ok(())
    }

    #[test]
    fn refuses_stale_or_cross_company_selection_and_forged_source_text() -> Result<()> {
        let (paths, id) = fixture()?;
        let save = |ticker: &str| record_disagreement(&paths, ticker, &id, NeedsMoreEvidence);
        assert!(save("OTHER").is_err());
        confirm(&paths, 1, &[])?;
        assert!(save("QHMS").is_err());
        let next = available_comparisons(&paths, "QHMS")?[0].id()?;
        let file = paths.workbench_dir.join("companion/QHMS.json");
        let mut companion = load_companion(&paths, "QHMS")?;
        companion.persisted_findings[0].output.citations[0]
            .citation
            .quote = "invented".into();
        store::write_json_atomic(&file, &companion)?;
        assert!(record_disagreement(&paths, "QHMS", &next, RevisedJudgment).is_err());
        assert!(load_disagreements(&paths, "QHMS")?.is_empty());
        fs::remove_dir_all(paths.repo_root)?;
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn refuses_symlinked_directory_lock_and_record() -> Result<()> {
        use std::os::unix::fs::symlink;
        let (paths, id) = fixture()?;
        let dir = paths.workbench_dir.join("disagreements");
        let save = || record_disagreement(&paths, "QHMS", &id, MaintainedOwnView);
        symlink(&paths.repo_root, &dir)?;
        assert!(save().is_err());
        fs::remove_file(&dir)?;
        fs::create_dir(&dir)?;
        for name in [".disagreements.lock", "QHMS.json"] {
            symlink(paths.repo_root.join("outside"), dir.join(name))?;
            assert!(save().is_err());
            fs::remove_file(dir.join(name))?;
        }
        assert!(!paths.repo_root.join("outside").exists());
        fs::remove_dir_all(paths.repo_root)?;
        Ok(())
    }

    #[test]
    fn price_and_agreement_cannot_grade_research() {
        use BusinessEvidence::*;
        use ResearchOutcome::*;
        for rose in [true, false] {
            for agreed in [true, false] {
                let evaluate = |evidence| evaluate_research_outcome(evidence, rose, agreed);
                assert_eq!(evaluate(Unverified), Unresolved);
                assert_eq!(evaluate(VerifiedContradictsJudgment), Challenged);
                assert_eq!(evaluate(VerifiedSupportsJudgment), VerifiedCorrect);
            }
        }
    }
}
