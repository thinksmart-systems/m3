use super::*;
use crate::UiLang;
use crate::lake::LakeDb;
use crate::lake_l2::{DEFAULT_STALE_RESEARCH_RUN_MS, ResearchRunRow, ResearchRunStatus};
use crate::proactive::{BriefingPeriod, CircleBriefing, SignalTriageRecord, TriageVerdict};
use crate::storage::{StorageCategory, clean_storage_category};
use std::fs;

fn temp_paths(tag: &str) -> WorkspacePaths {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let root = std::env::temp_dir().join(format!(
        "m3_usage_ledger_{tag}_{}_{}",
        std::process::id(),
        nanos
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("workbench")).unwrap();
    WorkspacePaths::from_root(root)
}

fn sample_run(
    run_id: &str,
    ticker: &str,
    status: ResearchRunStatus,
    started: u64,
) -> ResearchRunRow {
    ResearchRunRow {
        run_id: run_id.to_owned(),
        ticker: ticker.to_owned(),
        trigger: "auto".to_owned(),
        focus: Some("Moat".to_owned()),
        model: "claude-sonnet".to_owned(),
        input_tokens: 0,
        output_tokens: 0,
        cost_usd: Decimal::ZERO,
        started_at_ms: started,
        finished_at_ms: None,
        status,
        error: None,
        memo_path: None,
        perspectives_json: "[]".to_owned(),
        citations_json: "[]".to_owned(),
    }
}

#[test]
fn duplicate_research_run_settlement_and_replay_never_double_count() {
    let paths = temp_paths("dup_research");
    let now = store::now_ms();
    let db = LakeDb::open(&paths).unwrap();

    // 1. Reserve -> Running -> Completed
    let reserved = sample_run("run-idem-1", "COST", ResearchRunStatus::Reserved, now);
    assert_eq!(
        db.reserve_research_run(&reserved).unwrap(),
        ReserveOutcome::ReservedNew
    );
    let running = sample_run("run-idem-1", "COST", ResearchRunStatus::Running, now + 50);
    assert_eq!(
        db.reserve_research_run(&running).unwrap(),
        ReserveOutcome::AlreadyActive
    );

    assert_eq!(
        db.finish_research_run_with_usage_unknown(
            "run-idem-1",
            ResearchRunStatus::Completed,
            10_000,
            2_500,
            Decimal::new(15, 2),
            now + 5_000,
            None,
            Some("workbench/memos/COST.md"),
            "[{\"perspective\":\"moat\"}]",
            "[]",
            false,
        )
        .unwrap(),
        SettleOutcome::Settled
    );

    // 2. Duplicate finish_research_run with same run_id is ignored (no double-counting or overwrite).
    assert!(
        !db.finish_research_run(
            "run-idem-1",
            ResearchRunStatus::Completed,
            99_999,
            88_888,
            Decimal::new(999, 2),
            now + 9_000,
            None,
            Some("workbench/memos/COST.md"),
            "[]",
            "[]",
        )
        .unwrap()
    );

    // 3. Replaying reserve/insert for the already-settled run_id does NOT reset it to Running.
    assert_eq!(
        db.reserve_research_run(&running).unwrap(),
        ReserveOutcome::AlreadySettled
    );
    db.insert_research_run(&running).unwrap();

    let runs = db.list_research_runs(Some("COST"), 10).unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].status, ResearchRunStatus::Completed);
    assert_eq!(runs[0].input_tokens, 10_000);
    assert_eq!(runs[0].output_tokens, 2_500);
    assert_eq!(runs[0].cost_usd, Decimal::new(15, 2));

    let monthly = db.monthly_budget_usage(now + 10_000).unwrap();
    assert_eq!(monthly.total_runs, 1);
    assert_eq!(monthly.completed_runs, 1);
    assert_eq!(monthly.weekly_auto_runs, 1);
    assert_eq!(monthly.total_input_tokens, 10_000);
    assert_eq!(monthly.total_output_tokens, 2_500);
    assert_eq!(monthly.total_cost_usd, Decimal::new(15, 2));

    let ledger_summary = summarize_monthly_ledger(&paths, now + 10_000).unwrap();
    assert_eq!(ledger_summary.total_entries, 1);
    assert_eq!(ledger_summary.settled_entries, 1);
    assert_eq!(ledger_summary.unknown_usage_entries, 0);
    assert_eq!(ledger_summary.total_input_tokens, 10_000);
    assert_eq!(ledger_summary.total_output_tokens, 2_500);
    assert_eq!(ledger_summary.total_cost_usd, Decimal::new(15, 2));

    let _ = fs::remove_dir_all(&paths.repo_root);
}

fn sample_triage(now: u64) -> SignalTriageRecord {
    SignalTriageRecord {
        signal_id: "sig-idem-1".to_owned(),
        ticker: "MCO".to_owned(),
        verdict: TriageVerdict::Material,
        inference: Default::default(),
        headline: "Rating volume rose".to_owned(),
        rationale: "Issuance grew.".to_owned(),
        matched_metrics: vec![],
        suggested_metrics: vec![],
        quotes: vec![],
        fallback_no_metrics_warning: false,
        model_used: "gpt-5.4".to_owned(),
        tokens_used: 400,
        cost_usd: Decimal::new(2, 2),
        created_at_ms: now,
    }
}

#[test]
fn unmetered_companion_holds_monthly_budget_for_research_and_proactive_calls() -> Result<()> {
    use crate::{budget, proactive};

    for (completed, usage, held_output) in [
        (false, None, 500),
        (true, None, 500),
        (true, Some((100, 0)), 500),
        (true, Some((0, 600)), 600),
    ] {
        let paths = temp_paths("unmetered_companion");
        let cfg = budget::BudgetConfig {
            monthly_token_limit: 2_500,
            ..Default::default()
        };
        budget::save_budget_config(&paths, &cfg)?;
        let reserve = |id| reserve_companion(&paths, id, "MCO", "reader", 2_000, 500);

        // A failure before dispatch releases the entire reservation.
        assert!(reserve("offline")?.is_some());
        settle_companion(&paths, "offline", &cfg, false, false, None)?;
        assert!(reserve("sent")?.is_some());
        let cost = budget::estimate_cost_usd(&cfg, 2_000, held_output);
        settle_companion(&paths, "sent", &cfg, true, completed, usage)?;

        let paths = WorkspacePaths::from_root(paths.repo_root);
        let pending = list_unknown_usage_entries(&paths)?;
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].request_id, "sent");
        assert_eq!(
            pending[0].usage_status,
            UsageStatus::UnknownPendingReconciliation
        );
        let now = store::now_ms();
        let research = durable_research::monthly_budget_usage(&paths, None, now)?;
        assert_eq!(
            (research.total_input_tokens, research.total_output_tokens),
            (2_000, held_output)
        );
        assert_eq!(research.total_cost_usd, cost);

        let db = LakeDb::open(&paths)?;
        let (tokens, usd) = proactive::combined_monthly_usage(&db, now)?;
        assert_eq!((tokens, usd), (2_000 + held_output, cost));
        assert!(!budget::evaluate_budget_gate(&cfg, tokens, usd, 0, false).allowed);
        assert!(!budget::evaluate_proactive_triage_gate(&cfg, tokens, usd, 0).allowed);
        assert!(!budget::evaluate_briefing_summary_gate(&cfg, tokens, usd, 0).allowed);
        drop(db);
        fs::remove_dir_all(paths.repo_root)?;
    }
    Ok(())
}

#[test]
fn durable_research_and_proactive_count_companion_once_in_shared_monthly_gates() -> Result<()> {
    use crate::{budget, lake_l2, proactive};

    let paths = temp_paths("shared_companion_budget");
    let db = LakeDb::open(&paths)?;
    budget::save_budget_config(&paths, &Default::default())?;
    let cfg = reserve_companion(&paths, "read", "MCO", "reader", 2_000, 500)?
        .ok_or_else(|| anyhow::anyhow!("reservation blocked"))?;
    let reserved = durable_research::monthly_budget_usage(&paths, None, store::now_ms())?;
    assert_eq!(
        (reserved.total_input_tokens, reserved.total_output_tokens),
        (2_000, 500)
    );
    assert_eq!(
        reserved.total_cost_usd,
        budget::estimate_cost_usd(&cfg, 2_000, 500)
    );
    assert_eq!(reserved.total_runs, 0);

    settle_companion(&paths, "read", &cfg, true, true, Some((1_000, 200)))?;
    let cost = budget::estimate_cost_usd(&cfg, 1_000, 200);
    let now = store::now_ms();
    let mut run = sample_run("research", "MCO", ResearchRunStatus::Completed, now);
    run.input_tokens = 10_000;
    run.output_tokens = 2_500;
    run.cost_usd = Decimal::new(15, 2);
    run.finished_at_ms = Some(now);
    db.insert_research_run(&run)?;
    db.upsert_signal_triage(&sample_triage(now))?;
    record_briefing_summary_usage(
        &paths,
        "summary",
        "daily",
        BriefingPeriod::Daily,
        "2026-11-15",
        now,
        600,
        Decimal::new(3, 2),
        false,
    )?;
    assert_eq!(list_usage_entries(&paths)?.len(), 4);

    // Research and CLI count one research run plus the settled companion call.
    let base = durable_research::monthly_budget_usage(&paths, None, now)?;
    assert_eq!(
        (base.total_runs, base.completed_runs, base.weekly_auto_runs),
        (1, 1, 1)
    );
    assert_eq!(
        (base.total_input_tokens, base.total_output_tokens),
        (11_000, 2_700)
    );
    assert_eq!(base.total_cost_usd, run.cost_usd + cost);
    let research_limit = budget::BudgetConfig {
        monthly_budget_usd: run.cost_usd + cost,
        ..cfg
    };
    assert!(
        !budget::evaluate_budget_gate(&research_limit, 13_700, base.total_cost_usd, 1, false)
            .allowed
    );

    // Triage (400 tokens) and briefing (600) already have their own usage stores.
    let (tokens, usd) = proactive::combined_monthly_usage(&db, now)?;
    assert_eq!((tokens, usd), (14_700, Decimal::new(20, 2) + cost));
    let limits = budget::BudgetConfig {
        monthly_token_limit: 14_700,
        ..cfg
    };
    assert!(!budget::evaluate_proactive_triage_gate(&limits, tokens, usd, 0).allowed);
    assert!(!budget::evaluate_briefing_summary_gate(&limits, tokens, usd, 0).allowed);
    let next_month = utc_month_bounds_ms(now).2;
    assert_eq!(
        proactive::combined_monthly_usage(&db, next_month)?,
        (0, Decimal::ZERO)
    );
    drop(db);

    let report = lake_l2::load_budget_status_report(&paths)?;
    assert_eq!(report.usage, base);
    assert_eq!(
        report.remaining_monthly_tokens,
        cfg.monthly_token_limit - 13_700
    );
    assert_eq!(
        report.remaining_monthly_usd,
        cfg.monthly_budget_usd - base.total_cost_usd
    );

    fs::remove_dir_all(paths.repo_root)?;
    Ok(())
}

#[test]
fn duplicate_briefing_and_triage_usage_by_request_id_counted_once() {
    let paths = temp_paths("dup_briefing");
    let now = store::now_ms();
    let month_start = crate::proactive::utc_month_start_ms(now);
    let db = LakeDb::open(&paths).unwrap();

    // Duplicate briefing usage recording with the same request_id is counted once.
    assert_eq!(
        record_briefing_summary_usage(
            &paths,
            "req-brief-2026-11-15",
            "daily-2026-11-15",
            BriefingPeriod::Daily,
            "2026-11-15",
            now,
            600,
            Decimal::new(3, 2),
            false,
        )
        .unwrap(),
        SettleOutcome::Settled
    );
    assert_eq!(
        record_briefing_summary_usage(
            &paths,
            "req-brief-2026-11-15",
            "daily-2026-11-15",
            BriefingPeriod::Daily,
            "2026-11-15",
            now + 5_000,
            600,
            Decimal::new(3, 2),
            false,
        )
        .unwrap(),
        SettleOutcome::DuplicateIgnored
    );

    // Duplicate signal triage upsert with same signal_id is counted once.
    let triage = sample_triage(now);
    db.upsert_signal_triage(&triage).unwrap();
    db.upsert_signal_triage(&triage).unwrap();

    assert_eq!(db.count_briefing_summaries_today(now + 1_000).unwrap(), 1);
    assert_eq!(db.count_triages_today(now + 1_000).unwrap(), 1);
    let (pro_tokens, pro_cost) = db.monthly_proactive_usage(month_start).unwrap();
    assert_eq!(pro_tokens, 1_000);
    assert_eq!(pro_cost, Decimal::new(5, 2));

    let summary = summarize_monthly_ledger(&paths, now + 1_000).unwrap();
    assert_eq!(summary.total_entries, 2);
    assert_eq!(summary.total_input_tokens, 1_000);
    assert_eq!(summary.total_cost_usd, Decimal::new(5, 2));

    let _ = fs::remove_dir_all(&paths.repo_root);
}

#[test]
fn crash_reclaim_preserves_partial_usage_flags_unknown_and_survives_duckdb_cleanup() {
    let paths = temp_paths("crash_reclaim_cleanup");
    let now = store::now_ms();
    let stale_started = now.saturating_sub(DEFAULT_STALE_RESEARCH_RUN_MS + 60_000);
    let db = LakeDb::open(&paths).unwrap();

    // 1. Mid-flight crash WITH partial recorded usage (must preserve tokens & USD on reclaim).
    let mut partial = sample_run(
        "run-crash-partial",
        "AAPL",
        ResearchRunStatus::Running,
        stale_started,
    );
    partial.input_tokens = 4_000;
    partial.output_tokens = 500;
    partial.cost_usd = Decimal::new(5, 2);
    db.insert_research_run(&partial).unwrap();

    // 2. Stale Reserved run with 0 telemetry (must be flagged UnknownPendingReconciliation).
    let stale_reserved = sample_run(
        "run-crash-unknown",
        "MSFT",
        ResearchRunStatus::Reserved,
        stale_started,
    );
    db.insert_research_run(&stale_reserved).unwrap();

    // 3. Explicit unknown-usage completed settlement (provider omitted token telemetry).
    let unknown_done = sample_run("run-unknown-done", "COST", ResearchRunStatus::Running, now);
    db.insert_research_run(&unknown_done).unwrap();
    assert_eq!(
        db.finish_research_run_with_usage_unknown(
            "run-unknown-done",
            ResearchRunStatus::Completed,
            0,
            0,
            Decimal::ZERO,
            now + 2_000,
            None,
            Some("workbench/memos/COST.md"),
            "[]",
            "[]",
            true,
        )
        .unwrap(),
        SettleOutcome::Settled
    );

    // Simulate crash recovery after restart.
    let reclaimed = db
        .reclaim_stale_running_runs(now, DEFAULT_STALE_RESEARCH_RUN_MS)
        .unwrap();
    assert_eq!(reclaimed, 2);

    // Replaying the reclaimed run_id does NOT double-count; retrying with a new run_id succeeds.
    assert_eq!(
        db.reserve_research_run(&partial).unwrap(),
        ReserveOutcome::AlreadySettled
    );
    let retry = sample_run(
        "run-crash-partial-retry-2",
        "AAPL",
        ResearchRunStatus::Running,
        now + 1_000,
    );
    db.insert_research_run(&retry).unwrap();
    assert!(
        db.finish_research_run(
            "run-crash-partial-retry-2",
            ResearchRunStatus::Completed,
            6_000,
            1_000,
            Decimal::new(8, 2),
            now + 3_000,
            None,
            None,
            "[]",
            "[]",
        )
        .unwrap()
    );

    // Also record an unknown-usage briefing summary.
    db.upsert_circle_briefing(&CircleBriefing {
        briefing_id: "brief-unknown-1".to_owned(),
        period: BriefingPeriod::Daily,
        period_key: "2026-11-16".to_owned(),
        generated_at_ms: now + 500,
        lang: UiLang::En,
        is_quiet: false,
        pending_verification_count: 0,
        headline: "1 Watchdog Hit".to_owned(),
        executive_summary: Some("Summary returned without provider usage headers.".to_owned()),
        summary_tokens_used: 0,
        summary_cost_usd: Decimal::ZERO,
        strike_radar: vec![],
        filing_deltas: vec![],
        watchdog_hits: vec![],
    })
    .unwrap();
    drop(db);

    // Clean DuckDbLakehouse, rebuild, and verify all ledger entries, totals, and unknown flags survive.
    clean_storage_category(&paths, None, StorageCategory::DuckDbLakehouse).unwrap();
    assert!(!paths.lake_db_path().exists());
    assert!(usage_ledger_path(&paths).exists());

    let rebuilt = LakeDb::open(&paths).unwrap();
    let monthly = rebuilt.monthly_budget_usage(now + 5_000).unwrap();
    assert_eq!(monthly.total_input_tokens, 10_000);
    assert_eq!(monthly.total_output_tokens, 1_500);
    assert_eq!(monthly.total_cost_usd, Decimal::new(13, 2));

    let partial_entry = get_usage_entry(&paths, "run-crash-partial")
        .unwrap()
        .unwrap();
    assert!(partial_entry.reclaimed_after_crash);
    assert_eq!(partial_entry.usage_status, UsageStatus::Settled);
    assert_eq!(partial_entry.input_tokens, 4_000);
    assert_eq!(partial_entry.cost_usd, Decimal::new(5, 2));

    let unknowns = list_unknown_usage_entries(&paths).unwrap();
    let unknown_ids: Vec<&str> = unknowns.iter().map(|e| e.request_id.as_str()).collect();
    assert!(unknown_ids.contains(&"run-crash-unknown"));
    assert!(unknown_ids.contains(&"run-unknown-done"));
    assert!(
        unknown_ids
            .iter()
            .any(|id| id.starts_with("brief-unknown-1@"))
    );

    let _ = fs::remove_dir_all(&paths.repo_root);
}

#[test]
fn active_replay_non_terminal_finish_and_dry_run_triage_replay_stay_consistent() {
    let paths = temp_paths("state_consistency");
    let now = store::now_ms();
    let month_start = crate::proactive::utc_month_start_ms(now);
    let db = LakeDb::open(&paths).unwrap();

    // 1. Replaying reserve/insert on an active Running run preserves started_at_ms & partial usage.
    let mut active = sample_run("run-active-1", "COST", ResearchRunStatus::Running, now);
    active.input_tokens = 3_000;
    active.cost_usd = Decimal::new(4, 2);
    assert_eq!(
        db.reserve_research_run(&active).unwrap(),
        ReserveOutcome::ReservedNew
    );

    let zero_replay = sample_run(
        "run-active-1",
        "COST",
        ResearchRunStatus::Running,
        now + 9_999,
    );
    assert_eq!(
        db.reserve_research_run(&zero_replay).unwrap(),
        ReserveOutcome::AlreadyActive
    );
    let runs = db.list_research_runs(Some("COST"), 10).unwrap();
    assert_eq!(runs[0].started_at_ms, now);
    assert_eq!(runs[0].input_tokens, 3_000);
    assert_eq!(runs[0].cost_usd, Decimal::new(4, 2));

    // 2. Non-terminal status passed to finish_research_run_with_usage_unknown is rejected.
    assert!(
        db.finish_research_run_with_usage_unknown(
            "run-active-1",
            ResearchRunStatus::Running,
            1_000,
            200,
            Decimal::new(1, 2),
            now + 1_000,
            None,
            None,
            "[]",
            "[]",
            false,
        )
        .is_err()
    );
    assert!(
        db.finish_research_run_with_usage_unknown(
            "run-active-1",
            ResearchRunStatus::Reserved,
            0,
            0,
            Decimal::ZERO,
            now + 1_000,
            None,
            None,
            "[]",
            "[]",
            false,
        )
        .is_err()
    );

    // 3. Settling an active run via insert_research_run with terminal status settles BOTH stores.
    let mut terminal = sample_run(
        "run-active-1",
        "COST",
        ResearchRunStatus::Completed,
        now + 5_000,
    );
    terminal.input_tokens = 7_000;
    terminal.output_tokens = 1_500;
    terminal.cost_usd = Decimal::new(9, 2);
    terminal.finished_at_ms = Some(now + 5_000);
    assert_eq!(
        db.reserve_research_run(&terminal).unwrap(),
        ReserveOutcome::AlreadySettled
    );
    let entry = get_usage_entry(&paths, "run-active-1").unwrap().unwrap();
    assert_eq!(entry.lifecycle, UsageLifecycleState::Completed);
    assert_eq!(entry.input_tokens, 7_000);
    assert_eq!(entry.cost_usd, Decimal::new(9, 2));

    // 4. Replaying a zero-usage dry_run upsert_signal_triage does not erase settled usage or quota.
    let real_triage = SignalTriageRecord {
        signal_id: "sig-replay-1".to_owned(),
        ticker: "MCO".to_owned(),
        verdict: TriageVerdict::Material,
        inference: Default::default(),
        headline: "Real LLM triage".to_owned(),
        rationale: "Confirmed.".to_owned(),
        matched_metrics: vec![],
        suggested_metrics: vec![],
        quotes: vec![],
        fallback_no_metrics_warning: false,
        model_used: "gpt-5.4".to_owned(),
        tokens_used: 550,
        cost_usd: Decimal::new(3, 2),
        created_at_ms: now,
    };
    db.upsert_signal_triage(&real_triage).unwrap();

    let mut dry_replay = real_triage;
    dry_replay.model_used = "dry_run".to_owned();
    dry_replay.tokens_used = 0;
    dry_replay.cost_usd = Decimal::ZERO;
    db.upsert_signal_triage(&dry_replay).unwrap();

    assert_eq!(db.count_triages_today(now + 1_000).unwrap(), 1);
    let (pro_tokens, pro_cost) = db.monthly_proactive_usage(month_start).unwrap();
    assert_eq!(pro_tokens, 550);
    assert_eq!(pro_cost, Decimal::new(3, 2));

    let _ = fs::remove_dir_all(&paths.repo_root);
}

#[test]
fn crash_between_two_file_settlement_repairs_ledger_and_zero_token_failure_flags_unknown() {
    let paths = temp_paths("repair_and_failed_unknown");
    let now = store::now_ms();
    let db = LakeDb::open(&paths).unwrap();

    // 1. Reserve a running task, then simulate a crash where research_runs.json became Completed
    //    while usage_ledger.json was still left in Running with 0 tokens.
    let run = sample_run("run-split-1", "COST", ResearchRunStatus::Running, now);
    db.insert_research_run(&run).unwrap();

    let mut runs_file: serde_json::Value =
        store::read_json(&durable_research::research_runs_path(&paths)).unwrap();
    runs_file["runs"]["run-split-1"]["status"] = serde_json::json!("completed");
    runs_file["runs"]["run-split-1"]["input_tokens"] = serde_json::json!(8_000);
    runs_file["runs"]["run-split-1"]["output_tokens"] = serde_json::json!(1_200);
    runs_file["runs"]["run-split-1"]["cost_usd"] = serde_json::json!("0.11");
    runs_file["runs"]["run-split-1"]["finished_at_ms"] = serde_json::json!(now + 4_000);
    store::write_json_atomic(&durable_research::research_runs_path(&paths), &runs_file).unwrap();

    assert_eq!(
        get_usage_entry(&paths, "run-split-1")
            .unwrap()
            .unwrap()
            .lifecycle,
        UsageLifecycleState::Running
    );

    // Retrying settlement returns DuplicateIgnored AND repairs usage_ledger.json from the
    // persisted terminal row without double-counting.
    assert_eq!(
        db.finish_research_run_with_usage_unknown(
            "run-split-1",
            ResearchRunStatus::Completed,
            8_000,
            1_200,
            Decimal::new(11, 2),
            now + 4_000,
            None,
            None,
            "[]",
            "[]",
            false,
        )
        .unwrap(),
        SettleOutcome::DuplicateIgnored
    );
    let repaired = get_usage_entry(&paths, "run-split-1").unwrap().unwrap();
    assert_eq!(repaired.lifecycle, UsageLifecycleState::Completed);
    assert_eq!(repaired.usage_status, UsageStatus::Settled);
    assert_eq!(repaired.input_tokens, 8_000);
    assert_eq!(repaired.output_tokens, 1_200);
    assert_eq!(repaired.cost_usd, Decimal::new(11, 2));

    // 2. Failed real-LLM run with 0 telemetry is flagged UnknownPendingReconciliation.
    let failed_run = sample_run(
        "run-fail-notel",
        "AAPL",
        ResearchRunStatus::Running,
        now + 100,
    );
    db.insert_research_run(&failed_run).unwrap();
    assert!(
        db.finish_research_run(
            "run-fail-notel",
            ResearchRunStatus::Failed,
            0,
            0,
            Decimal::ZERO,
            now + 2_000,
            Some("stream disconnected before usage event"),
            None,
            "[]",
            "[]",
        )
        .unwrap()
    );
    let failed_entry = get_usage_entry(&paths, "run-fail-notel").unwrap().unwrap();
    assert_eq!(failed_entry.lifecycle, UsageLifecycleState::Failed);
    assert_eq!(
        failed_entry.usage_status,
        UsageStatus::UnknownPendingReconciliation
    );

    // 3. Split-brain briefing usage (ledger saved, briefing_usage.json missing) is repaired on retry.
    assert_eq!(
        record_briefing_summary_usage(
            &paths,
            "req-brief-split",
            "daily-2026-11-16",
            BriefingPeriod::Daily,
            "2026-11-16",
            now + 500,
            450,
            Decimal::new(2, 2),
            false,
        )
        .unwrap(),
        SettleOutcome::Settled
    );
    fs::remove_file(durable_research::briefing_usage_path(&paths)).unwrap();
    assert_eq!(db.count_briefing_summaries_today(now + 600).unwrap(), 0);
    assert_eq!(
        record_briefing_summary_usage(
            &paths,
            "req-brief-split",
            "daily-2026-11-16",
            BriefingPeriod::Daily,
            "2026-11-16",
            now + 600,
            450,
            Decimal::new(2, 2),
            false,
        )
        .unwrap(),
        SettleOutcome::DuplicateIgnored
    );
    assert_eq!(db.count_briefing_summaries_today(now + 600).unwrap(), 1);

    // 4. Split-brain settlement with partial consumption + usage_unknown=true preserves
    //    UnknownPendingReconciliation when repaired via reclaim/retry.
    let partial_unknown = sample_run(
        "run-split-unknown",
        "MSFT",
        ResearchRunStatus::Running,
        now + 700,
    );
    db.insert_research_run(&partial_unknown).unwrap();
    assert_eq!(
        db.finish_research_run_with_usage_unknown(
            "run-split-unknown",
            ResearchRunStatus::Completed,
            4_000,
            900,
            Decimal::new(7, 2),
            now + 5_000,
            None,
            None,
            "[]",
            "[]",
            true,
        )
        .unwrap(),
        SettleOutcome::Settled
    );
    // Simulate crash after research_runs.json saved but before usage_ledger.json updated.
    let mut ledger_file: serde_json::Value = store::read_json(&usage_ledger_path(&paths)).unwrap();
    ledger_file["entries"]["run-split-unknown"]["lifecycle"] = serde_json::json!("running");
    ledger_file["entries"]["run-split-unknown"]["usage_status"] = serde_json::json!("reserved");
    ledger_file["entries"]["run-split-unknown"]["input_tokens"] = serde_json::json!(0);
    ledger_file["entries"]["run-split-unknown"]["output_tokens"] = serde_json::json!(0);
    ledger_file["entries"]["run-split-unknown"]["cost_usd"] = serde_json::json!("0");
    store::write_json_atomic(&usage_ledger_path(&paths), &ledger_file).unwrap();

    assert_eq!(
        db.reclaim_stale_running_runs(now + 60_000, 1_000).unwrap(),
        0
    );
    let repaired_unknown = get_usage_entry(&paths, "run-split-unknown")
        .unwrap()
        .unwrap();
    assert_eq!(repaired_unknown.lifecycle, UsageLifecycleState::Completed);
    assert_eq!(
        repaired_unknown.usage_status,
        UsageStatus::UnknownPendingReconciliation
    );
    assert_eq!(repaired_unknown.input_tokens, 4_000);
    assert_eq!(repaired_unknown.output_tokens, 900);
    assert_eq!(repaired_unknown.cost_usd, Decimal::new(7, 2));

    let _ = fs::remove_dir_all(&paths.repo_root);
}
