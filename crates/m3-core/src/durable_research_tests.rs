use super::*;
use crate::UiLang;
use crate::lake_l2::load_budget_status_report;
use crate::proactive::{TriageQuote, WatchdogHitItem};
use crate::storage::{StorageCategory, clean_storage_category};

fn temp_paths(tag: &str) -> WorkspacePaths {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let root = std::env::temp_dir().join(format!(
        "m3_durable_research_{tag}_{}_{}",
        std::process::id(),
        nanos
    ));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("workbench")).unwrap();
    WorkspacePaths::from_root(root)
}

#[test]
fn research_runs_triage_briefings_and_notes_survive_duckdb_cleanup_and_rebuild() {
    let paths = temp_paths("survive_cleanup");
    let now = store::now_ms();
    let month_start = proactive::utc_month_start_ms(now);

    let memo_path = paths.workbench_dir.join("memos/COST.md");
    fs::create_dir_all(memo_path.parent().unwrap()).unwrap();
    fs::write(
        &memo_path,
        "# COST\n\n## Human Notes\nMembership moat intact.\n",
    )
    .unwrap();

    let db = LakeDb::open(&paths).unwrap();
    fs::write(paths.lake_parquet_dir().join("universe.parquet"), b"pq").unwrap();

    let run = ResearchRunRow {
        run_id: "run-cost-1".to_owned(),
        ticker: "COST".to_owned(),
        trigger: "auto".to_owned(),
        focus: Some("Renewal rate".to_owned()),
        model: "claude-sonnet".to_owned(),
        input_tokens: 12_000,
        output_tokens: 3_000,
        cost_usd: Decimal::new(18, 2),
        started_at_ms: now,
        finished_at_ms: Some(now + 4_000),
        status: ResearchRunStatus::Completed,
        error: None,
        memo_path: Some("workbench/memos/COST.md".to_owned()),
        perspectives_json: "[{\"perspective\":\"moat\"}]".to_owned(),
        citations_json: "[{\"source\":\"10-K\"}]".to_owned(),
    };
    db.insert_research_run(&run).unwrap();

    let quote = TriageQuote {
        section: "Item 1A Risk Factors".to_owned(),
        filing_date: Some("2026-10-01".to_owned()),
        quote: "Renewal rates in US & Canada remained 92.9%.".to_owned(),
        source_url: "https://www.sec.gov/Archives/edgar/data/909832/cost-10k.htm".to_owned(),
        ..Default::default()
    };
    let triage = SignalTriageRecord {
        signal_id: "sig-cost-1".to_owned(),
        ticker: "COST".to_owned(),
        verdict: TriageVerdict::FalsificationAlert,
        inference: Default::default(),
        headline: "Renewal rate dip watch".to_owned(),
        rationale: "Check international renewal trend.".to_owned(),
        matched_metrics: vec!["renewal_rate".to_owned()],
        suggested_metrics: vec!["fee_income".to_owned()],
        quotes: vec![quote.clone()],
        fallback_no_metrics_warning: false,
        model_used: "gpt-5.4".to_owned(),
        tokens_used: 900,
        cost_usd: Decimal::new(5, 2),
        created_at_ms: now,
    };
    db.upsert_signal_triage(&triage).unwrap();

    let briefing = CircleBriefing {
        briefing_id: "brief-daily-2026".to_owned(),
        period: BriefingPeriod::Daily,
        period_key: "2026-11-15".to_owned(),
        generated_at_ms: now,
        lang: UiLang::En,
        is_quiet: false,
        pending_verification_count: 0,
        headline: "1 Watchdog Alert".to_owned(),
        executive_summary: Some("COST renewal rate requires verification.".to_owned()),
        summary_tokens_used: 350,
        summary_cost_usd: Decimal::new(2, 2),
        strike_radar: vec![],
        filing_deltas: vec![],
        watchdog_hits: vec![WatchdogHitItem {
            signal_id: triage.signal_id.clone(),
            ticker: "COST".to_owned(),
            verdict: TriageVerdict::FalsificationAlert,
            inference: Default::default(),
            headline: triage.headline.clone(),
            rationale: triage.rationale.clone(),
            fallback_no_metrics_warning: false,
            quotes: vec![quote],
            created_at_ms: now,
        }],
    };
    db.upsert_circle_briefing(&briefing).unwrap();
    drop(db);

    // Clean DuckDbLakehouse (removes m3.duckdb* and lake/parquet/).
    let freed = clean_storage_category(&paths, None, StorageCategory::DuckDbLakehouse).unwrap();
    assert!(freed > 0);
    assert!(!paths.lake_db_path().exists());
    assert!(!paths.lake_parquet_dir().exists());

    // Even before reopening DuckDB, standalone durable reads & budget totals stay intact.
    let standalone_budget = load_budget_status_report(&paths).unwrap();
    assert_eq!(standalone_budget.usage.total_runs, 1);
    assert_eq!(standalone_budget.usage.total_input_tokens, 12_000);
    assert_eq!(standalone_budget.usage.total_output_tokens, 3_000);
    assert_eq!(standalone_budget.usage.total_cost_usd, Decimal::new(18, 2));
    assert_eq!(
        list_signal_triages(&paths, None, Some("COST"), None, 10)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        latest_circle_briefing(&paths, None, Some(BriefingPeriod::Daily))
            .unwrap()
            .map(|b| b.briefing_id),
        Some("brief-daily-2026".to_owned())
    );

    // Reopen/rebuild LakeDb and verify every record, quote, summary, note, and usage total.
    let rebuilt = LakeDb::open(&paths).unwrap();
    let runs = rebuilt.list_research_runs(Some("COST"), 10).unwrap();
    assert_eq!(runs, vec![run]);

    let saved_triage = rebuilt.get_signal_triage("sig-cost-1").unwrap().unwrap();
    assert_eq!(saved_triage, triage);

    let saved_briefing = rebuilt
        .latest_circle_briefing(Some(BriefingPeriod::Daily))
        .unwrap()
        .unwrap();
    assert_eq!(saved_briefing, briefing);

    let (total_tokens, total_usd) = rebuilt.monthly_total_ai_usage(month_start).unwrap();
    assert_eq!(total_tokens, 12_000 + 3_000 + 900 + 350);
    assert_eq!(total_usd, Decimal::new(25, 2));

    assert_eq!(
        fs::read_to_string(&memo_path).unwrap(),
        "# COST\n\n## Human Notes\nMembership moat intact.\n"
    );

    let _ = fs::remove_dir_all(&paths.repo_root);
}

fn seed_legacy_usage(db: &LakeDb, now: u64) -> Result<(SignalTriageRecord, CircleBriefing)> {
    // Populate ONLY legacy DuckDB tables directly (simulating a pre-P0-02 workspace).
    db.ensure_l2_schema()?;
    proactive::ensure_proactive_schema(&db.conn)?;
    db.conn.execute(
        "INSERT INTO research_runs (
                run_id, ticker, trigger, focus, model, input_tokens, output_tokens,
                cost_usd, started_at_ms, finished_at_ms, status, error, memo_path,
                perspectives_json, citations_json
             ) VALUES ('legacy-run-1', 'AAPL', 'manual', 'Ecosystem', 'legacy-model', 5000, 1500,
                       '0.12', ?, ?, 'completed', NULL, 'workbench/memos/AAPL.md', '[]', '[]')",
        duckdb::params![i64::try_from(now)?, i64::try_from(now + 1000)?],
    )?;
    let legacy_triage = SignalTriageRecord {
        signal_id: "legacy-sig-1".to_owned(),
        ticker: "AAPL".to_owned(),
        verdict: TriageVerdict::Material,
        inference: Default::default(),
        headline: "Services margin expanded".to_owned(),
        rationale: "Gross margin rose 140 bps.".to_owned(),
        matched_metrics: vec!["gross_margin".to_owned()],
        suggested_metrics: vec![],
        quotes: vec![TriageQuote {
            section: "MD&A".to_owned(),
            filing_date: Some("2026-10-30".to_owned()),
            quote: "Services gross margin reached 74.1%.".to_owned(),
            source_url: "https://www.sec.gov/aapl".to_owned(),
            ..Default::default()
        }],
        fallback_no_metrics_warning: false,
        model_used: "legacy-model".to_owned(),
        tokens_used: 400,
        cost_usd: Decimal::new(3, 2),
        created_at_ms: now,
    };
    proactive::upsert_signal_triage(&db.conn, &legacy_triage)?;
    let legacy_briefing = CircleBriefing {
        briefing_id: "legacy-brief-1".to_owned(),
        period: BriefingPeriod::Weekly,
        period_key: "2026-W46".to_owned(),
        generated_at_ms: now,
        lang: UiLang::Zh,
        is_quiet: false,
        pending_verification_count: 0,
        headline: "1 项能力圈公告".to_owned(),
        executive_summary: Some("苹果服务毛利率继续改善。".to_owned()),
        summary_tokens_used: 250,
        summary_cost_usd: Decimal::new(1, 2),
        strike_radar: vec![],
        filing_deltas: vec![],
        watchdog_hits: vec![],
    };
    proactive::upsert_circle_briefing(&db.conn, &legacy_briefing)?;
    Ok((legacy_triage, legacy_briefing))
}

#[test]
fn usage_ledger_companion_gate_counts_migrated_and_mirrored_spending_once() -> Result<()> {
    use crate::budget::{BudgetConfig, estimate_cost_usd, save_budget_config};
    use usage_ledger::{list_usage_entries, reserve_companion, settle_companion};

    let paths = temp_paths("companion_migration");
    let db = LakeDb::open(&paths)?;
    let (triage, briefing) = seed_legacy_usage(&db, store::now_ms())?;
    let mut older = triage.clone();
    older.signal_id = "prior-month".into();
    older.created_at_ms = proactive::utc_month_start_ms(older.created_at_ms) - 1;
    proactive::upsert_signal_triage(&db.conn, &older)?;
    migrate_from_conn(&paths, &db.conn)?;
    drop(db);
    assert!(list_usage_entries(&paths)?.is_empty());

    // Migrated research (6,500), triage (400), and briefing (250) cost $0.16.
    let reserve = |id| reserve_companion(&paths, id, "AAPL", "reader", 100, 20);
    let mut cfg = BudgetConfig {
        monthly_token_limit: 7_150,
        ..Default::default()
    };
    save_budget_config(&paths, &cfg)?;
    assert!(reserve("token-limit")?.is_none());
    cfg.monthly_token_limit = 10_000;
    cfg.monthly_budget_usd = Decimal::new(16, 2);
    save_budget_config(&paths, &cfg)?;
    assert!(reserve("usd-limit")?.is_none());
    assert!(list_usage_entries(&paths)?.is_empty());

    // Mirror two of the migrated tasks, leaving research only in its durable store.
    upsert_signal_triage(&paths, None, &triage)?;
    upsert_circle_briefing(&paths, None, &briefing)?;
    assert_eq!(list_usage_entries(&paths)?.len(), 2);
    cfg.monthly_token_limit = 7_150 + 120;
    cfg.monthly_budget_usd += estimate_cost_usd(&cfg, 100, 20);
    save_budget_config(&paths, &cfg)?;
    assert!(reserve("exact-fit")?.is_some());
    settle_companion(&paths, "exact-fit", &cfg, true, true, Some((100, 20)))?;

    // The ledger-only companion cost and the durable-only research cost both count.
    assert!(reserve("over-limit")?.is_none());
    assert_eq!(list_usage_entries(&paths)?.len(), 3);
    fs::remove_dir_all(paths.repo_root)?;
    Ok(())
}

#[test]
fn legacy_duckdb_rows_are_exported_before_cleanup_and_corrupt_db_refuses_delete() -> Result<()> {
    let paths = temp_paths("legacy_migration");
    let now = store::now_ms();

    let db = LakeDb::open(&paths)?;
    let (legacy_triage, legacy_briefing) = seed_legacy_usage(&db, now)?;
    drop(db);

    assert!(!research_store_dir(&paths).exists());

    // Cleaning DuckDbLakehouse migrates all 3 legacy tables BEFORE deleting m3.duckdb.
    clean_storage_category(&paths, None, StorageCategory::DuckDbLakehouse).unwrap();
    assert!(!paths.lake_db_path().exists());
    assert!(research_runs_path(&paths).exists());
    assert!(signal_triage_path(&paths).exists());
    assert!(circle_briefings_path(&paths).exists());

    // Reopen fresh LakeDb and confirm all legacy records survived intact.
    let rebuilt = LakeDb::open(&paths).unwrap();
    let runs = rebuilt.list_research_runs(Some("AAPL"), 10).unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].run_id, "legacy-run-1");
    assert_eq!(runs[0].cost_usd, Decimal::new(12, 2));
    assert_eq!(
        rebuilt.get_signal_triage("legacy-sig-1").unwrap(),
        Some(legacy_triage)
    );
    assert_eq!(
        rebuilt
            .latest_circle_briefing(Some(BriefingPeriod::Weekly))
            .unwrap(),
        Some(legacy_briefing)
    );
    drop(rebuilt);

    // Corrupt m3.duckdb must refuse deletion and keep original DB + parquet files intact.
    fs::create_dir_all(paths.lake_parquet_dir()).unwrap();
    fs::write(paths.lake_parquet_dir().join("keep.parquet"), b"keep").unwrap();
    fs::write(paths.lake_db_path(), b"corrupt-duckdb-bytes").unwrap();
    let err = clean_storage_category(&paths, None, StorageCategory::DuckDbLakehouse).unwrap_err();
    assert!(err.to_string().contains("refusing to clean DuckDB"));
    assert_eq!(
        fs::read(paths.lake_db_path()).unwrap(),
        b"corrupt-duckdb-bytes"
    );
    assert!(paths.lake_parquet_dir().join("keep.parquet").exists());

    fs::remove_dir_all(&paths.repo_root)?;
    Ok(())
}

#[tokio::test]
async fn same_day_daily_briefing_refresh_three_times_enforces_daily_cap_and_preserves_usage() {
    use crate::alan_client::{M3AlanBackend, M3MockReply};

    let paths = temp_paths("daily_refresh_3x");
    let now = store::now_ms();
    let month_start = proactive::utc_month_start_ms(now);

    let mut cfg = crate::budget::load_budget_config(&paths).unwrap();
    cfg.daily_briefing_summary_quota = 1;
    crate::budget::save_budget_config(&paths, &cfg).unwrap();

    let wl = crate::model::WatchlistFile {
        schema_version: 1,
        benchmark_symbol: "SPY".to_owned(),
        default_target_return_pct: Decimal::new(15, 0),
        companies: vec![crate::model::CompanyEntry {
            ticker: "COST".to_owned(),
            name: "Costco Wholesale".to_owned(),
            bucket: crate::model::Bucket::Core,
            source: crate::model::DataSource::SecEdgar,
            cik: Some("0000909832".to_owned()),
            currency: "USD".to_owned(),
            circle: "Retail".to_owned(),
            too_hard_reason: None,
            assumptions: crate::model::ValuationAssumptions {
                multiple_low: Decimal::from(15),
                multiple_high: Decimal::from(20),
                target_return_pct: Decimal::from(10),
                expected_growth_pct: Decimal::from(8),
                strike_price_override: None,
            },
        }],
    };
    store::write_json_atomic(&paths.watchlist_path(), &wl).unwrap();

    let lake = LakeDb::open(&paths).unwrap();
    // Seed one non-quiet triage hit so Daily briefings are active (non-quiet).
    lake.upsert_signal_triage(&SignalTriageRecord {
        signal_id: "sig-daily-cap-1".to_owned(),
        ticker: "COST".to_owned(),
        verdict: TriageVerdict::Material,
        inference: Default::default(),
        headline: "Membership fee update".to_owned(),
        rationale: "Pricing power confirmed.".to_owned(),
        matched_metrics: vec!["renewal_rate".to_owned()],
        suggested_metrics: vec![],
        quotes: vec![],
        fallback_no_metrics_warning: false,
        model_used: "dry_run".to_owned(),
        tokens_used: 0,
        cost_usd: Decimal::ZERO,
        created_at_ms: now,
    })
    .unwrap();

    let mk_backend = |text: &'static str| {
        M3AlanBackend::mock_fn(move |_| {
            Ok(M3MockReply {
                text: text.to_owned(),
                input_tokens: 1_000,
                output_tokens: 200,
                ..Default::default()
            })
        })
    };

    // Refresh #1: consumes the 1/day quota and records tokens/USD in briefing_usage.json.
    let b1 = proactive::generate_and_save_briefing_with_backend(
        &paths,
        &lake,
        BriefingPeriod::Daily,
        UiLang::En,
        true,
        Some(mk_backend("First daily summary.")),
    )
    .await
    .unwrap();
    assert!(!b1.is_quiet);
    assert!(b1.executive_summary.is_some());
    assert!(b1.summary_tokens_used > 0);
    let first_tokens = b1.summary_tokens_used;
    let first_cost = b1.summary_cost_usd;
    assert_eq!(lake.count_briefing_summaries_today(now).unwrap(), 1);

    // Refresh #2 (same Daily period & briefing_id): quota-blocked, writes executive_summary=None
    // to circle_briefings.json without erasing briefing_usage.json.
    let b2 = proactive::generate_and_save_briefing_with_backend(
        &paths,
        &lake,
        BriefingPeriod::Daily,
        UiLang::En,
        true,
        Some(mk_backend("Must NOT be called on refresh #2.")),
    )
    .await
    .unwrap();
    assert!(!b2.is_quiet);
    assert!(b2.executive_summary.is_none());
    assert_eq!(b2.summary_tokens_used, 0);
    assert_eq!(lake.count_briefing_summaries_today(now).unwrap(), 1);

    // Refresh #3 (same Daily period & briefing_id): MUST still be blocked (max 1 LLM call/day).
    let b3 = proactive::generate_and_save_briefing_with_backend(
        &paths,
        &lake,
        BriefingPeriod::Daily,
        UiLang::En,
        true,
        Some(mk_backend("Must NOT be called on refresh #3.")),
    )
    .await
    .unwrap();
    assert!(!b3.is_quiet);
    assert!(b3.executive_summary.is_none());
    assert_eq!(b3.summary_tokens_used, 0);
    assert_eq!(lake.count_briefing_summaries_today(now).unwrap(), 1);

    let (pro_tokens, pro_cost) = lake.monthly_proactive_usage(month_start).unwrap();
    assert_eq!(pro_tokens, first_tokens);
    assert_eq!(pro_cost, first_cost);
    drop(lake);

    // Clean DuckDbLakehouse, rebuild, and verify daily count & monthly usage remain intact.
    clean_storage_category(&paths, None, StorageCategory::DuckDbLakehouse).unwrap();
    assert!(!paths.lake_db_path().exists());
    assert!(briefing_usage_path(&paths).exists());

    let rebuilt = LakeDb::open(&paths).unwrap();
    assert_eq!(rebuilt.count_briefing_summaries_today(now).unwrap(), 1);
    let (rebuilt_tokens, rebuilt_cost) = rebuilt.monthly_proactive_usage(month_start).unwrap();
    assert_eq!(rebuilt_tokens, first_tokens);
    assert_eq!(rebuilt_cost, first_cost);

    let _ = fs::remove_dir_all(&paths.repo_root);
}

#[test]
fn concurrent_finish_research_runs_preserve_all_updates_without_lost_writes() {
    let paths = temp_paths("concurrent_rmw");
    let now = store::now_ms();
    let workers = 8usize;

    for idx in 0..workers {
        insert_research_run(
            &paths,
            None,
            &ResearchRunRow {
                run_id: format!("concurrent-run-{idx}"),
                ticker: if idx % 2 == 0 {
                    "COST".to_owned()
                } else {
                    "IND:RETAIL".to_owned()
                },
                trigger: "manual".to_owned(),
                focus: None,
                model: "mock-model".to_owned(),
                input_tokens: 0,
                output_tokens: 0,
                cost_usd: Decimal::ZERO,
                started_at_ms: now + idx as u64,
                finished_at_ms: None,
                status: ResearchRunStatus::Running,
                error: None,
                memo_path: None,
                perspectives_json: "[]".to_owned(),
                citations_json: "[]".to_owned(),
            },
        )
        .unwrap();
    }

    let barrier = std::sync::Arc::new(std::sync::Barrier::new(workers));
    let handles: Vec<_> = (0..workers)
        .map(|idx| {
            let p = paths.clone();
            let b = std::sync::Arc::clone(&barrier);
            std::thread::spawn(move || {
                b.wait();
                let updated = finish_research_run(
                    &p,
                    None,
                    &format!("concurrent-run-{idx}"),
                    ResearchRunStatus::Completed,
                    1_000 + idx as u64,
                    200 + idx as u64,
                    Decimal::new(10 + idx as i64, 2),
                    now + 10_000 + idx as u64,
                    None,
                    Some(&format!("workbench/memos/RUN-{idx}.md")),
                    "[{\"perspective\":\"moat\"}]",
                    "[]",
                )
                .unwrap();
                assert!(updated);
            })
        })
        .collect();

    for h in handles {
        h.join().unwrap();
    }

    let all = list_research_runs(&paths, None, None, 20).unwrap();
    assert_eq!(all.len(), workers);
    for idx in 0..workers {
        let row = all
            .iter()
            .find(|r| r.run_id == format!("concurrent-run-{idx}"))
            .unwrap();
        assert_eq!(row.status, ResearchRunStatus::Completed);
        assert_eq!(row.input_tokens, 1_000 + idx as u64);
        assert_eq!(row.output_tokens, 200 + idx as u64);
        assert_eq!(row.cost_usd, Decimal::new(10 + idx as i64, 2));
    }

    let _ = fs::remove_dir_all(&paths.repo_root);
}

#[test]
fn user_triaged_inbox_signals_including_too_hard_survive_duckdb_cleanup_and_rebuild() {
    use crate::lake_l1::{SignalInboxRow, SignalKind, SignalStatus};

    let paths = temp_paths("inbox_triage_survive");
    let now = store::now_ms();

    let mk_sig = |id: &str, ticker: &str, title: &str| SignalInboxRow {
        signal_id: id.to_owned(),
        kind: SignalKind::RedFlag,
        score: 80.0,
        primary_ticker: ticker.to_owned(),
        tickers: vec![ticker.to_owned()],
        title: title.to_owned(),
        summary: format!("Summary for {ticker}"),
        evidence: vec![],
        status: SignalStatus::Unread,
        event_id: None,
        created_at_ms: now,
        updated_at_ms: now,
    };

    let sig_too_hard = mk_sig("sig-th-1", "NVDA", "Complex supply chain risk");
    let sig_watch = mk_sig("sig-watch-1", "COST", "Warehouse expansion");
    let sig_legacy_th = mk_sig("sig-legacy-th", "META", "Legacy too-hard rejection");

    let db = LakeDb::open(&paths).unwrap();
    db.upsert_signals(&[
        sig_too_hard.clone(),
        sig_watch.clone(),
        sig_legacy_th.clone(),
    ])
    .unwrap();
    assert!(
        db.triage_signal("sig-th-1", SignalStatus::TooHard, now + 100)
            .unwrap()
    );
    assert!(
        db.triage_signal("sig-watch-1", SignalStatus::Watch, now + 200)
            .unwrap()
    );
    // Simulate a pre-P0-02 legacy triaged row written only to DuckDB without inbox_triage.json.
    db.conn
        .execute(
            "UPDATE signal_inbox SET status = 'too_hard', updated_at_ms = ? WHERE signal_id = 'sig-legacy-th'",
            duckdb::params![now + 300],
        )
        .unwrap();
    drop(db);

    clean_storage_category(&paths, None, StorageCategory::DuckDbLakehouse).unwrap();
    assert!(!paths.lake_db_path().exists());
    assert!(inbox_triage_path(&paths).exists());

    // Even BEFORE reopening DuckDB, standalone filtered inbox reader retains all user decisions.
    let (pre_summary, pre_too_hard) =
        list_triaged_inbox_filtered(&paths, Some(SignalStatus::TooHard), None, 20);
    assert_eq!(pre_summary.total_signals, 3);
    assert_eq!(pre_too_hard.len(), 2);
    let (_, pre_watch) = list_triaged_inbox_filtered(&paths, Some(SignalStatus::Watch), None, 20);
    assert_eq!(pre_watch.len(), 1);
    assert_eq!(pre_watch[0].signal_id, "sig-watch-1");

    // Reopen fresh LakeDb: all 3 user-triaged inbox signals (including legacy TooHard) are restored.
    let rebuilt = LakeDb::open(&paths).unwrap();
    let too_hard = rebuilt
        .list_inbox_signals(Some(SignalStatus::TooHard), None, 20)
        .unwrap();
    assert_eq!(too_hard.len(), 2);
    assert!(too_hard.iter().any(|s| s.signal_id == "sig-th-1"));
    assert!(too_hard.iter().any(|s| s.signal_id == "sig-legacy-th"));

    let watched = rebuilt
        .list_inbox_signals(Some(SignalStatus::Watch), None, 20)
        .unwrap();
    assert_eq!(watched.len(), 1);
    assert_eq!(watched[0].signal_id, "sig-watch-1");

    // Re-upserting the same signals with Unread defaults preserves all user triage decisions.
    rebuilt
        .upsert_signals(&[sig_too_hard, sig_watch, sig_legacy_th])
        .unwrap();
    let too_hard_after = rebuilt
        .list_inbox_signals(Some(SignalStatus::TooHard), None, 20)
        .unwrap();
    assert_eq!(too_hard_after.len(), 2);

    let _ = fs::remove_dir_all(&paths.repo_root);
}

#[test]
fn alan_mount_and_briefing_context_survive_duckdb_cleanup_without_rebuilding_db() {
    let paths = temp_paths("alan_context_survive");
    let now = store::now_ms();

    let db = LakeDb::open(&paths).unwrap();
    db.upsert_signal_triage(&SignalTriageRecord {
        signal_id: "sig-alan-1".to_owned(),
        ticker: "COST".to_owned(),
        verdict: TriageVerdict::Material,
        inference: Default::default(),
        headline: "Costco fee update".to_owned(),
        rationale: "Positive moat check.".to_owned(),
        matched_metrics: vec![],
        suggested_metrics: vec![],
        quotes: vec![],
        fallback_no_metrics_warning: false,
        model_used: "gpt-5.4".to_owned(),
        tokens_used: 300,
        cost_usd: Decimal::new(1, 2),
        created_at_ms: now,
    })
    .unwrap();
    db.upsert_circle_briefing(&CircleBriefing {
        briefing_id: "brief-alan-1".to_owned(),
        period: BriefingPeriod::Daily,
        period_key: "2026-11-16".to_owned(),
        generated_at_ms: now,
        lang: UiLang::En,
        is_quiet: false,
        pending_verification_count: 0,
        headline: "1 Watchdog Hit".to_owned(),
        executive_summary: Some("COST fee update confirmed.".to_owned()),
        summary_tokens_used: 150,
        summary_cost_usd: Decimal::new(1, 2),
        strike_radar: vec![],
        filing_deltas: vec![],
        watchdog_hits: vec![],
    })
    .unwrap();
    drop(db);

    // Clean DuckDB cache and DO NOT reopen it yet.
    clean_storage_category(&paths, None, StorageCategory::DuckDbLakehouse).unwrap();
    assert!(!paths.lake_db_path().exists());

    let (briefing_payload, events_payload) = load_alan_mount_briefing_and_events(&paths, 25);
    assert_eq!(briefing_payload["available"], true);
    assert_eq!(briefing_payload["briefing"]["briefing_id"], "brief-alan-1");
    assert_eq!(events_payload["available"], true);
    assert_eq!(events_payload["triage_count"], 1);

    let (ctx_briefing, _sig_count, triages_count) =
        load_alan_briefing_context(&paths, "latest", 25);
    assert_eq!(
        ctx_briefing.map(|b| b.briefing_id),
        Some("brief-alan-1".to_owned())
    );
    assert_eq!(triages_count, 1);

    let _ = fs::remove_dir_all(&paths.repo_root);
}
