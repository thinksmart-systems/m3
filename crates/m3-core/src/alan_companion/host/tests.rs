use super::*;
use crate::{
    alan_companion::tests::{RAW, fixture},
    budget,
    understanding::*,
};
use alan_app_sdk::ApClient;
use serde_json::Value;

#[derive(Default)]
struct MockHost {
    calls: Vec<(Vec<u8>, Vec<u8>, Vec<u8>)>,
    fail_on: Option<usize>,
    unmetered: bool,
    bad_quote: bool,
    inspect: Option<WorkspacePaths>,
}

impl Transport for MockHost {
    async fn generate(
        &mut self,
        turn: Turn<'_>,
        dispatched: &mut bool,
    ) -> Result<Reply, CompanionRunStatus> {
        assert_eq!((turn.profile, turn.model), ("chosen", "reader"));
        let ap = ApClient::new(turn.mount);
        let listing = ap.read_file("/").await.map_err(|_| PartialFailure)?;
        assert_eq!(listing, b"research.json");
        let body = ap
            .read_file("/research.json")
            .await
            .map_err(|_| PartialFailure)?;
        let payload: Value = serde_json::from_slice(&turn.payload).map_err(|_| PartialFailure)?;
        assert_eq!(payload["tools"], json!([]));
        assert_eq!(
            payload["messages"][0]["content"]
                .as_str()
                .map(str::as_bytes),
            Some(body.as_slice())
        );
        for path in [
            "watchlist.json",
            "journal.json",
            "understanding/QHMS.json",
            "lake/query",
            "../OTHER",
            "OTHER.json",
            "future.json",
        ] {
            assert!(ap.read_file(path).await.is_err());
        }
        assert!(ap.write_file("research.json", b"changed").await.is_err());
        assert!(
            ap.create_and_write("journal.json", b"changed")
                .await
                .is_err()
        );
        self.calls.push((listing, body, turn.payload));
        if self.calls.len() == 2
            && let Some(paths) = &self.inspect
        {
            let record = load_companion(paths, "QHMS").map_err(|_| PartialFailure)?;
            assert_eq!(record.persisted_findings.len(), 1);
            let comparison: Value =
                serde_json::from_slice(&self.calls[1].1).map_err(|_| PartialFailure)?;
            assert_eq!(
                comparison["comparison"]["independent"],
                json!(record.persisted_findings[0].output)
            );
            assert_eq!(comparison["comparison"]["judgment"]["willing_to_own"], "no");
            assert!(!comparison.to_string().contains("private"));
        }
        if self.fail_on == Some(self.calls.len()) {
            return Err(HostUnavailable);
        }
        *dispatched = true;
        Ok(Reply {
            raw: if self.bad_quote {
                RAW.replace("fees rose", "fees fell")
            } else {
                RAW.into()
            },
            usage: (!self.unmetered).then_some((100, 25)),
        })
    }
}

fn setup() -> Result<(WorkspacePaths, HostRequest)> {
    let (paths, mut scope, _) = fixture("scoped-host")?;
    budget::save_budget_config(&paths, &Default::default())?;
    scope.approved_excerpts[0].filing_date = Some("2026-03-01".into());
    let request = HostRequest {
        ticker: scope.ticker,
        as_of_date: "2026-03-01".into(),
        approved_excerpts: scope.approved_excerpts,
        connection_policy: scope.connection_policy,
        model: "reader".into(),
        evidence_snapshot_id: None,
        compare_with_human_judgment: false,
        judgment_version: Some(1),
    };
    Ok((paths, request))
}

fn confirm(
    paths: &WorkspacePaths,
    expected_version: u64,
    stance: OwnershipWillingness,
) -> Result<()> {
    confirm_understanding(
        paths,
        &ConfirmUnderstandingRequest {
            ticker: "QHMS".into(),
            expected_version,
            origin: JudgmentOrigin::HumanDirect,
            understanding: UnderstandingLevel::Understood,
            willing_to_own: stance,
            notes: SixQuestionNotes {
                how_it_makes_money: format!("private {stance}"),
                ..Default::default()
            },
            change_summary: format!("owner {stance}"),
            evidence_snapshot_id: None,
        },
    )?;
    Ok(())
}

#[tokio::test]
async fn first_read_is_byte_identical_across_owner_reversals_and_chat() -> Result<()> {
    let (paths, request) = setup()?;
    let mut host = MockHost::default();
    for file in [
        "watchlist.json",
        "journal.json",
        "OTHER.json",
        "future.json",
    ] {
        fs::write(paths.workbench_dir.join(file), "secret")?;
    }
    for (version, stance) in [
        (0, OwnershipWillingness::Yes),
        (1, OwnershipWillingness::No),
    ] {
        confirm(&paths, version, stance)?;
        let report = request.run(&paths, &mut host).await?;
        assert_eq!(report.independent.status, Completed);
        assert!(report.comparison.is_none() && !report.live_verified);
    }
    assert_eq!(host.calls.len(), 2);
    assert_eq!(host.calls[0], host.calls[1]);
    let input: Value = serde_json::from_slice(&host.calls[0].1)?;
    assert_eq!(
        input,
        json!({"question":QUESTION,"ticker":"QHMS","as_of_date":"2026-03-01",
        "approved_excerpts":request.approved_excerpts})
    );
    assert_eq!(load_companion(&paths, "QHMS")?.persisted_findings.len(), 2);
    fs::remove_dir_all(paths.repo_root)?;
    Ok(())
}

#[tokio::test]
async fn no_transport_for_future_undated_foreign_or_unbudgeted_material() -> Result<()> {
    let (paths, mut req) = setup()?;
    let mut host = MockHost::default();
    for date in [None, Some("2026-02-29".into()), Some("2026-03-02".into())] {
        req.approved_excerpts[0].filing_date = date;
        assert_eq!(
            req.run(&paths, &mut host).await?.independent.status,
            NeedsVerification
        );
    }
    req.approved_excerpts[0].filing_date = Some(req.as_of_date.clone());
    req.approved_excerpts[0].ticker = Ticker::parse("OTHER")?;
    assert_eq!(
        req.run(&paths, &mut host).await?.independent.rejected_read,
        Some(CrossCompanyRejected)
    );
    req.approved_excerpts[0].ticker = req.ticker.clone();
    budget::save_budget_config(
        &paths,
        &budget::BudgetConfig {
            monthly_token_limit: 0,
            ..Default::default()
        },
    )?;
    assert_eq!(
        req.run(&paths, &mut host).await?.independent.status,
        BlockedQuotaExhausted
    );
    fs::remove_file(budget::budget_path(&paths))?;
    assert_eq!(
        req.run(&paths, &mut host).await?.independent.status,
        BlockedQuotaUnknown
    );
    assert!(host.calls.is_empty());
    fs::remove_dir_all(paths.repo_root)?;
    Ok(())
}

#[tokio::test]
async fn comparison_reads_only_the_bound_version_after_verified_save() -> Result<()> {
    for fail_on in [Some(2), None] {
        let (paths, mut req) = setup()?;
        confirm(&paths, 0, OwnershipWillingness::No)?;
        let owner = understanding_path(&paths, "QHMS")?;
        let original = fs::read(&owner)?;
        req.compare_with_human_judgment = true;
        let mut host = MockHost {
            inspect: Some(paths.clone()),
            fail_on,
            ..Default::default()
        };
        let report = req.run(&paths, &mut host).await?;
        assert_eq!(report.independent.status, Completed);
        assert_eq!(
            report.comparison.context("comparison")?.status,
            if fail_on.is_some() {
                HostUnavailable
            } else {
                Completed
            }
        );
        let saved = clear_companion_chat_history(&paths, "QHMS")?.persisted_findings;
        assert_eq!(saved.len(), if fail_on.is_some() { 1 } else { 2 });
        let first = saved[0].host.as_ref().context("missing host evidence")?;
        assert!(matches!(first.round, ResearchRound::IndependentFirstRead));
        if fail_on.is_none() {
            assert!(
                matches!(&saved[1].host.as_ref().context("comparison")?.round,
                ResearchRound::Comparison { independent_request_id, judgment_version:1 } if independent_request_id == &first.request_id)
            );
        }
        assert_eq!(fs::read(owner)?, original);
        fs::remove_dir_all(paths.repo_root)?;
    }
    Ok(())
}

#[tokio::test]
async fn unknown_usage_blocks_comparison_and_restart_even_with_explicit_quota() -> Result<()> {
    let (paths, mut req) = setup()?;
    confirm(&paths, 0, OwnershipWillingness::No)?;
    req.compare_with_human_judgment = true;
    let mut host = MockHost {
        unmetered: true,
        ..Default::default()
    };
    let report = req.run(&paths, &mut host).await?;
    assert_eq!(
        report.comparison.context("blocked")?.status,
        BlockedQuotaUnknown
    );
    assert_eq!(usage_ledger::list_unknown_usage_entries(&paths)?.len(), 1);
    assert_eq!(
        req.run(&paths, &mut host).await?.independent.status,
        BlockedQuotaUnknown
    );
    assert_eq!(host.calls.len(), 1);
    assert_eq!(load_companion(&paths, "QHMS")?.persisted_findings.len(), 1);
    fs::remove_dir_all(paths.repo_root)?;
    Ok(())
}

#[tokio::test]
async fn usage_ledger_recovers_interrupted_companion_without_authorizing_another_call() -> Result<()>
{
    use usage_ledger::{
        UsageLifecycleState, UsageStatus, get_usage_entry, list_unknown_usage_entries,
    };

    for (report_first, recorded_tokens) in [(false, 0), (true, 17)] {
        let (paths, req) = setup()?;
        let mut host = MockHost::default();
        let id = "companion:interrupted";
        usage_ledger::reserve_companion(&paths, id, "QHMS", "chosen/reader", 100, 25)?
            .context("reservation blocked")?;
        let fresh = get_usage_entry(&paths, id)?.context("missing reservation")?;
        assert_eq!(fresh.usage_status, UsageStatus::Reserved);
        assert!(list_unknown_usage_entries(&paths)?.is_empty());
        assert_eq!(
            req.run(&paths, &mut host).await?.independent.status,
            BlockedQuotaUnknown
        );
        assert_eq!(get_usage_entry(&paths, id)?, Some(fresh));

        // Simulate a crash before settlement and a restart in a later month.
        let file = usage_ledger::usage_ledger_path(&paths);
        let mut ledger: Value = store::read_json(&file)?;
        ledger["entries"][id]["reserved_at_ms"] = json!(store::now_ms() - 32 * 86_400_000);
        ledger["entries"][id]["input_tokens"] = json!(recorded_tokens);
        store::write_json_atomic(&file, &ledger)?;
        let paths = WorkspacePaths::from_root(paths.repo_root);
        if report_first {
            assert_eq!(list_unknown_usage_entries(&paths)?.len(), 1);
        } else {
            assert_eq!(
                req.run(&paths, &mut host).await?.independent.status,
                BlockedQuotaUnknown
            );
        }
        let row = get_usage_entry(&paths, id)?.context("lost interrupted reservation")?;
        assert_eq!(row.lifecycle, UsageLifecycleState::Failed);
        assert_eq!(row.usage_status, UsageStatus::UnknownPendingReconciliation);
        assert!(row.reclaimed_after_crash);
        assert_eq!(row.input_tokens, recorded_tokens);
        assert_eq!(
            list_unknown_usage_entries(&paths)?,
            std::slice::from_ref(&row)
        );
        assert_eq!(
            req.run(&paths, &mut host).await?.independent.status,
            BlockedQuotaUnknown
        );
        assert!(host.calls.is_empty());
        assert_eq!(usage_ledger::list_usage_entries(&paths)?, [row]);
        fs::remove_dir_all(paths.repo_root)?;
    }
    Ok(())
}

#[tokio::test]
async fn stale_consent_disconnect_and_misquote_preserve_first_read() -> Result<()> {
    let (paths, mut req) = setup()?;
    confirm(&paths, 0, OwnershipWillingness::Yes)?;
    confirm(&paths, 1, OwnershipWillingness::No)?;
    req.compare_with_human_judgment = true;
    let mut host = MockHost {
        fail_on: Some(2),
        ..Default::default()
    };
    assert_eq!(
        req.run(&paths, &mut host)
            .await?
            .comparison
            .context("stale")?
            .status,
        JudgmentVersionUnavailable
    );
    let path = companion_dir(&paths)?.join("QHMS.json");
    let original = fs::read(&path)?;
    let report = req.run(&paths, &mut host).await?;
    assert_eq!(report.independent.status, HostUnavailable);
    assert_eq!(report.manual_reading[0].text, "Membership fees rose.");
    host.bad_quote = true;
    let report = req.run(&paths, &mut host).await?;
    assert_eq!(report.independent.status, NeedsVerification);
    assert_eq!(
        report.independent.output.context("checks")?.citations[0].status,
        TextStatus::NeedsVerification
    );
    assert!(report.comparison.is_none());
    assert_eq!(fs::read(path)?, original);
    fs::remove_dir_all(paths.repo_root)?;
    Ok(())
}

#[tokio::test]
async fn settled_usage_consumes_the_monthly_allowance() -> Result<()> {
    let (paths, req) = setup()?;
    let mut host = MockHost::default();
    assert_eq!(
        req.run(&paths, &mut host).await?.independent.status,
        Completed
    );
    let summary = usage_ledger::summarize_monthly_ledger(&paths, store::now_ms())?;
    assert_eq!(
        (summary.total_input_tokens, summary.total_output_tokens),
        (100, 25)
    );
    let mut cfg = budget::load_budget_config(&paths)?;
    assert_eq!(
        summary.total_cost_usd,
        budget::estimate_cost_usd(&cfg, 100, 25)
    );
    cfg.monthly_budget_usd = summary.total_cost_usd;
    budget::save_budget_config(&paths, &cfg)?;
    assert_eq!(
        req.run(&paths, &mut host).await?.independent.status,
        BlockedQuotaExhausted
    );
    assert_eq!(host.calls.len(), 1);
    fs::remove_dir_all(paths.repo_root)?;
    Ok(())
}
