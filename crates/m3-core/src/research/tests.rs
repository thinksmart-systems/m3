use super::*;
use crate::alan_client::{AppEvent, M3MockReply, M3WorkstreamKind};
use crate::budget::BudgetConfig;
use crate::lake_l1::{DocChunkRow, LakeEventRow, LakeFilingRow};
use crate::latent::local_embed;
use crate::model::{
    AnnualFinancials, Bucket, CompanyEntry, DataSource, DecisionJournal, Dossier, FieldProvenance,
    HumanJudgment, Latticework, PriceSnapshot, RawCompanyFactsSummary, ValuationAssumptions,
    WatchlistFile,
};
use std::collections::HashSet;
use std::sync::atomic::AtomicUsize;
use std::sync::mpsc;

fn temp_workspace(tag: &str) -> (PathBuf, WorkspacePaths) {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!(
        "m3-research-test-{tag}-{}-{nanos}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    let paths = WorkspacePaths::from_root(dir.clone());
    fs::create_dir_all(&paths.workbench_dir).unwrap();
    fs::create_dir_all(paths.workbench_dir.join("dossiers")).unwrap();
    fs::create_dir_all(paths.data_dir.join("raw/sec")).unwrap();
    fs::create_dir_all(paths.data_dir.join("raw/prices")).unwrap();
    fs::create_dir_all(paths.data_dir.join("computed")).unwrap();

    let wl = WatchlistFile {
        schema_version: 1,
        benchmark_symbol: "^GSPC".into(),
        default_target_return_pct: Decimal::from(10),
        companies: vec![CompanyEntry {
            ticker: "AAPL".into(),
            name: "Apple Inc.".into(),
            bucket: Bucket::Core,
            source: DataSource::SecEdgar,
            cik: Some("0000320193".into()),
            currency: "USD".into(),
            circle: "消费生态 / 硬件+服务".into(),
            too_hard_reason: None,
            assumptions: ValuationAssumptions {
                multiple_low: Decimal::from(18),
                multiple_high: Decimal::from(22),
                target_return_pct: Decimal::from(10),
                expected_growth_pct: Decimal::from(8),
                strike_price_override: None,
            },
        }],
    };
    store::save_watchlist(&paths, &wl).unwrap();

    let journal = DecisionJournal {
        schema_version: 1,
        account_note: "TEST".into(),
        currency: "USD".into(),
        starting_cash: Decimal::from(100_000),
        cash_balance: Decimal::from(100_000),
        benchmark_symbol: "^GSPC".into(),
        benchmark_start_price: None,
        positions: Vec::new(),
        entries: Vec::new(),
    };
    store::save_journal(&paths, &journal).unwrap();

    let facts = RawCompanyFactsSummary {
        schema_version: crate::edgar::SEC_FACTS_SCHEMA_VERSION,
        extractor_version: crate::edgar::SEC_EXTRACTOR_VERSION,
        ticker: "AAPL".into(),
        entity_name: "Apple Inc.".into(),
        cik: "0000320193".into(),
        source_url: "https://data.sec.gov/api/xbrl/companyfacts/CIK0000320193.json".into(),
        raw_sha256: "deadbeef12345678".into(),
        fetched_at_ms: 1_700_000_000_000,
        annuals: vec![AnnualFinancials {
            fiscal_year: 2025,
            period_end: "2025-09-27".into(),
            filed: Some("2025-11-01".into()),
            revenue: Decimal::from(400_000_000_000i64),
            gross_profit: Decimal::from(185_000_000_000i64),
            ebit: Decimal::from(125_000_000_000i64),
            tax_expense: Decimal::from(20_000_000_000i64),
            pretax_income: Decimal::from(124_000_000_000i64),
            ocf: Decimal::from(118_000_000_000i64),
            capex: Decimal::from(10_000_000_000i64),
            sbc: Decimal::from(12_000_000_000i64),
            buybacks: Decimal::from(90_000_000_000i64),
            cash_and_st: Some(Decimal::from(65_000_000_000i64)),
            total_debt: Decimal::from(100_000_000_000i64),
            equity: Decimal::from(60_000_000_000i64),
            diluted_shares: Decimal::from(15_200_000_000i64),
            ending_shares: Decimal::from(15_000_000_000i64),
            provenance: vec![FieldProvenance {
                field: "ocf".into(),
                source_tag: "us-gaap:NetCashProvidedByUsedInOperatingActivities".into(),
                filed: Some("2025-11-01".into()),
                period_end: "2025-09-27".into(),
                note: None,
            }],
        }],
        ttm: None,
        manual_note: None,
    };
    store::write_json_atomic(&paths.sec_facts_summary_path("AAPL"), &facts).unwrap();

    let price = PriceSnapshot {
        schema_version: 1,
        symbol: "AAPL".into(),
        price: Decimal::from(180),
        previous_close: Some(Decimal::from(179)),
        currency: "USD".into(),
        exchange: "NMS".into(),
        market_time_ms: Some(1_700_000_000_000),
        fetched_at_ms: 1_700_000_000_000,
        source_url: "https://query1.finance.yahoo.com/v8/finance/chart/AAPL".into(),
    };
    store::write_json_atomic(&paths.price_path("AAPL"), &price).unwrap();

    let dossier = Dossier::from_draft_and_preserved_judgment(
        1,
        "AAPL".into(),
        "Apple Inc.".into(),
        "2026-11-18".into(),
        "manual_seed".into(),
        "端到端软硬件生态锁定高留存用户并用回购放大每股股东盈余。".into(),
        Latticework {
            microeconomics: "生态转换成本高".into(),
            ecology: "端侧 AI 与服务黏性".into(),
            psychology_incentives: "以每股自由现金流为核心配资".into(),
            capital_allocation: "持续净回购压缩股本".into(),
        },
        vec!["硬件换机周期拉长叠加强监管拆分 App Store".into()],
        vec!["服务业务毛利率能否维持 70% 以上？".into()],
        HumanJudgment {
            pending_human_review: true,
            my_stance: Some("WAITING_FOR_STRIKE_150".into()),
            weight_rationale: Some("核心能力圈保留".into()),
            falsification_metrics: vec!["活跃设备增长转负".into()],
            feynman_checked_at: Some("2026-11-18".into()),
            evidence_snapshot_id: None,
        },
    );
    store::write_json_atomic(&paths.dossier_path("AAPL"), &dossier).unwrap();
    // Seed LakeDb with L0 universe_snapshot + L1 filings/events/doc_chunks for citations & peers.
    let db = LakeDb::open(&paths).unwrap();
    db.conn
        .execute_batch(
            "INSERT INTO companies (cik, ticker, name, exchange, sic, sic_description, is_financial, is_active)
             VALUES
               ('0000320193', 'AAPL', 'Apple Inc.', 'Nasdaq', 3571, 'Electronic Computers', false, true),
               ('0000789019', 'MSFT', 'Microsoft Corp.', 'Nasdaq', 7372, 'Prepackaged Software', false, true);
             INSERT INTO universe_snapshot (
               cik, ticker, name, exchange, sic, sic_description, is_financial,
               latest_filing_end, years_of_data, quality_score, in_price_pool, in_watchlist,
               bucket_opt, latest_price, strike_price, distance_to_strike_pct, strict_fcf_yield_pct,
               roic_5y_avg_pct, roic_5y_stddev_pct, gross_margin_5y_avg_pct, gross_margin_5y_stddev_pct,
               share_change_3y_pct, sbc_to_ocf_pct, net_debt_to_oe, strict_owner_earnings,
               warnings_count, warnings_json, raw_sha256, exact_decimals_json
             ) VALUES
               ('0000320193', 'AAPL', 'Apple Inc.', 'Nasdaq', 3571, 'Electronic Computers', false,
                '2025-09-27', 5, 92.5, true, true, 'core', 180.0, 150.0, 20.0, 4.2,
                48.5, 2.1, 46.2, 1.0, -8.5, 10.1, 0.4, 96000000000.0, 0, '[]', 'deadbeef', '{}'),
               ('0000789019', 'MSFT', 'Microsoft Corp.', 'Nasdaq', 7372, 'Prepackaged Software', false,
                '2025-06-30', 5, 90.0, true, false, NULL, 420.0, 380.0, 10.5, 3.1,
                32.0, 1.8, 69.0, 0.9, -2.0, 11.2, -0.3, 65000000000.0, 0, '[]', 'cafebabe', '{}');",
        )
        .unwrap();

    db.upsert_filings(&[LakeFilingRow {
        accession_no: "0000320193-25-000106".into(),
        cik: "0000320193".into(),
        ticker: "AAPL".into(),
        form: "10-K".into(),
        filing_date: "2025-11-01".into(),
        report_date: Some("2025-09-27".into()),
        primary_document: Some("aapl-20250927.htm".into()),
        primary_doc_description: Some("10-K".into()),
        items_json: "[]".into(),
        filing_url:
            "https://www.sec.gov/Archives/edgar/data/320193/000032019325000106/aapl-20250927.htm"
                .into(),
        ingested_at_ms: 1_700_000_000_000,
    }])
    .unwrap();

    db.upsert_events(&[LakeEventRow {
        event_id: "evt-aapl-10k".into(),
        source: "sec_edgar".into(),
        cik: Some("0000320193".into()),
        ticker: Some("AAPL".into()),
        event_type: "10-K".into(),
        occurred_at_ms: 1_700_000_000_000,
        filing_date: Some("2025-11-01".into()),
        title: "AAPL 10-K FY2025".into(),
        summary: "Apple ecosystem services and installed base disclosure.".into(),
        url: "https://www.sec.gov/Archives/edgar/data/320193/000032019325000106/aapl-20250927.htm"
            .into(),
        metadata_json: "{}".into(),
        processed_mask: 0,
    }])
    .unwrap();

    let aapl_text = "Apple ecosystem services recurring revenue installed base hardware software switching costs";
    let msft_text = "Microsoft enterprise cloud ecosystem recurring subscription software platform switching costs";
    let aapl_vec = serde_json::to_string(&local_embed(aapl_text)).unwrap();
    let msft_vec = serde_json::to_string(&local_embed(msft_text)).unwrap();

    db.upsert_doc_chunks(&[
        DocChunkRow {
            chunk_id: "aapl-item1-0".into(),
            cik: "0000320193".into(),
            ticker: "AAPL".into(),
            doc_type: "10-K".into(),
            source_id: "0000320193-25-000106".into(),
            period_end: Some("2025-09-27".into()),
            filing_date: Some("2025-11-01".into()),
            section: "item_1".into(),
            title: "Item 1. Business".into(),
            content: aapl_text.into(),
            content_sha256: "sha-aapl-1".into(),
            source_url: "https://www.sec.gov/Archives/edgar/data/320193/000032019325000106/aapl-20250927.htm".into(),
            embedding_model: "local-hashed-tfidf-v1".into(),
            embedding_dim: 256,
            embedding_json: aapl_vec,
        },
        DocChunkRow {
            chunk_id: "msft-item1-0".into(),
            cik: "0000789019".into(),
            ticker: "MSFT".into(),
            doc_type: "10-K".into(),
            source_id: "0000789019-25-000050".into(),
            period_end: Some("2025-06-30".into()),
            filing_date: Some("2025-07-30".into()),
            section: "item_1".into(),
            title: "Item 1. Business".into(),
            content: msft_text.into(),
            content_sha256: "sha-msft-1".into(),
            source_url: "https://www.sec.gov/Archives/edgar/data/789019/000078901925000050/msft-20250630.htm".into(),
            embedding_model: "local-hashed-tfidf-v1".into(),
            embedding_dim: 256,
            embedding_json: msft_vec,
        },
    ])
    .unwrap();

    (dir, paths)
}

#[test]
fn deep_research_runs_four_parallel_perspectives_streams_events_preserves_human_notes_and_logs_run()
{
    let (dir, paths) = temp_workspace("happy");

    // Pre-seed a Living Research Memo with custom `## Human Notes` that MUST be preserved verbatim.
    let existing_memo = "# Old Header\n\nStale AI summary.\n\n## Human Notes\n\n- 我自己的观察：必须紧盯服务毛利率是否跌破 68%。\n- 目标击球价：$150。\n";
    let memo_path = memo_path_for(&paths, "AAPL");
    fs::create_dir_all(memo_path.parent().unwrap()).unwrap();
    fs::write(&memo_path, existing_memo).unwrap();

    let backend = M3AlanBackend::mock_fn(|_| {
        Ok(M3MockReply {
            text: "已核对 AAPL 确定性报告 [report:AAPL]、XBRL 溯源 [xbrl:AAPL] 与审讯档案 [dossier:AAPL]。"
                .to_owned(),
            events: vec![
                AppEvent::ToolStarted {
                    call_id: "c1".into(),
                    name: "read_file".into(),
                    title: "/mnt/m3/computed/AAPL.json".into(),
                },
                AppEvent::ToolFinished {
                    call_id: "c1".into(),
                    name: "read_file".into(),
                    status: "completed".into(),
                    preview: Some("AAPL computed report".into()),
                },
            ],
            input_tokens: 35,
            output_tokens: 25,
            error: None,
        })
    });

    let (tx, rx) = mpsc::channel();
    let req = DeepResearchRequest {
        ticker: "aapl".into(),
        focus: Some("服务生态韧性与回购效率".into()),
        trigger: "manual".into(),
    };

    let result = run_deep_research_with_backend(&paths, &req, backend, Some(tx)).unwrap();

    assert_eq!(result.status, "completed");
    assert_eq!(result.ticker, "AAPL");
    assert_eq!(result.perspectives.len(), 4);
    assert_eq!(result.memo_path.as_deref(), Some("workbench/memos/AAPL.md"));
    assert!(result.input_tokens > 0);
    assert!(result.output_tokens > 0);
    assert!(result.cost_usd > Decimal::ZERO);
    assert!(!result.citations.is_empty());

    let events: Vec<DeepResearchEvent> = rx.try_iter().collect();
    assert!(
        events
            .iter()
            .any(|e| matches!(e, DeepResearchEvent::Started { ticker, .. } if ticker == "AAPL"))
    );
    let started_perspectives: HashSet<&str> = events
        .iter()
        .filter_map(|e| match e {
            DeepResearchEvent::PerspectiveStarted { perspective, .. } => Some(perspective.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(started_perspectives.len(), 4);
    assert!(
        events
            .iter()
            .any(|e| matches!(e, DeepResearchEvent::ToolStarted { .. }))
    );
    assert!(events.iter().any(
        |e| matches!(e, DeepResearchEvent::ToolFinished { status, .. } if status == "completed")
    ));
    assert!(
        events
            .iter()
            .any(|e| matches!(e, DeepResearchEvent::PerspectiveDelta { .. }))
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, DeepResearchEvent::PerspectiveFinished { .. }))
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, DeepResearchEvent::Synthesizing { ticker } if ticker == "AAPL"))
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, DeepResearchEvent::Completed { .. }))
    );

    // Verify memo on disk has deterministic figures + all 4 perspectives + preserved Human Notes.
    let written_memo = load_research_memo(&paths, "AAPL").unwrap();
    assert!(written_memo.contains("## Deterministic Financial Snapshot"));
    assert!(written_memo.contains("## 护城河 (moat)"));
    assert!(written_memo.contains("## 会计排雷 (accounting)"));
    assert!(written_memo.contains("## 隐空间同行 (latent_peers)"));
    assert!(written_memo.contains("## 5年逆向验尸 (premortem)"));
    assert!(written_memo.contains("## Evidence & Citations"));
    assert!(written_memo.contains("我自己的观察：必须紧盯服务毛利率是否跌破 68%。"));
    assert!(written_memo.contains("目标击球价：$150。"));

    // Verify research_runs table recorded `completed`.
    let db = LakeDb::open_read_only_if_exists(&paths).unwrap().unwrap();
    let runs = db.list_research_runs(Some("AAPL"), 10).unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].status, ResearchRunStatus::Completed);
    assert_eq!(runs[0].run_id, result.run_id);
    assert_eq!(
        runs[0].memo_path.as_deref(),
        Some("workbench/memos/AAPL.md")
    );
    assert_eq!(runs[0].input_tokens, result.input_tokens);
    assert_eq!(runs[0].output_tokens, result.output_tokens);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn deep_research_budget_hard_gate_blocks_before_booting_or_calling_llm() {
    // Case 1: monthly_budget_usd = 0.00
    let (dir1, paths1) = temp_workspace("budget-zero-usd");
    let cfg1 = BudgetConfig {
        monthly_budget_usd: Decimal::ZERO,
        ..Default::default()
    };
    budget::save_budget_config(&paths1, &cfg1).unwrap();

    let calls1 = std::sync::Arc::new(AtomicUsize::new(0));
    let calls1_c = std::sync::Arc::clone(&calls1);
    let backend1 = M3AlanBackend::mock_fn(move |_| {
        calls1_c.fetch_add(1, Ordering::SeqCst);
        Ok(M3MockReply::default())
    });
    let (tx1, rx1) = mpsc::channel();
    let res1 = run_deep_research_with_backend(
        &paths1,
        &DeepResearchRequest {
            ticker: "AAPL".into(),
            focus: None,
            trigger: "cli".into(),
        },
        backend1,
        Some(tx1),
    )
    .unwrap();

    assert_eq!(res1.status, "blocked_budget");
    assert_eq!(res1.input_tokens, 0);
    assert_eq!(res1.output_tokens, 0);
    assert_eq!(res1.cost_usd, Decimal::ZERO);
    assert_eq!(calls1.load(Ordering::SeqCst), 0);

    let events1: Vec<DeepResearchEvent> = rx1.try_iter().collect();
    assert!(
        events1.iter().any(
            |e| matches!(e, DeepResearchEvent::BudgetBlocked { ticker, .. } if ticker == "AAPL")
        )
    );
    assert!(
        !events1
            .iter()
            .any(|e| matches!(e, DeepResearchEvent::Started { .. }))
    );

    let db1 = LakeDb::open_read_only_if_exists(&paths1).unwrap().unwrap();
    let runs1 = db1.list_research_runs(Some("AAPL"), 10).unwrap();
    assert_eq!(runs1.len(), 1);
    assert_eq!(runs1[0].status, ResearchRunStatus::BlockedBudget);
    drop(db1);
    let _ = fs::remove_dir_all(&dir1);

    // Case 2: monthly_token_limit exceeded by prior run in same UTC month
    let (dir2, paths2) = temp_workspace("budget-token-limit");
    let cfg2 = BudgetConfig {
        monthly_token_limit: 500,
        ..Default::default()
    };
    budget::save_budget_config(&paths2, &cfg2).unwrap();

    let now = store::now_ms();
    {
        let db2 = LakeDb::open(&paths2).unwrap();
        db2.insert_research_run(&ResearchRunRow {
            run_id: "prior-heavy-run".into(),
            ticker: "MSFT".into(),
            trigger: "manual".into(),
            focus: None,
            model: "test".into(),
            input_tokens: 400,
            output_tokens: 150,
            cost_usd: Decimal::new(1, 2),
            started_at_ms: now,
            finished_at_ms: Some(now + 1000),
            status: ResearchRunStatus::Completed,
            error: None,
            memo_path: None,
            perspectives_json: "[]".into(),
            citations_json: "[]".into(),
        })
        .unwrap();
    }

    let calls2 = std::sync::Arc::new(AtomicUsize::new(0));
    let calls2_c = std::sync::Arc::clone(&calls2);
    let backend2 = M3AlanBackend::mock_fn(move |_| {
        calls2_c.fetch_add(1, Ordering::SeqCst);
        Ok(M3MockReply::default())
    });
    let (tx2, rx2) = mpsc::channel();
    let res2 = run_deep_research_with_backend(
        &paths2,
        &DeepResearchRequest {
            ticker: "AAPL".into(),
            focus: None,
            trigger: "inbox".into(),
        },
        backend2,
        Some(tx2),
    )
    .unwrap();

    assert_eq!(res2.status, "blocked_budget");
    assert!(res2.error.as_deref().unwrap_or("").contains("Token"));
    assert_eq!(calls2.load(Ordering::SeqCst), 0);
    let events2: Vec<DeepResearchEvent> = rx2.try_iter().collect();
    assert!(
        events2
            .iter()
            .any(|e| matches!(e, DeepResearchEvent::BudgetBlocked { .. }))
    );

    let db2_ro = LakeDb::open_read_only_if_exists(&paths2).unwrap().unwrap();
    let runs2 = db2_ro.list_research_runs(Some("AAPL"), 10).unwrap();
    assert_eq!(runs2.len(), 1);
    assert_eq!(runs2[0].status, ResearchRunStatus::BlockedBudget);
    let _ = fs::remove_dir_all(&dir2);
}

#[test]
fn deep_research_enforces_ro_mount_and_never_mutates_forbidden_files() {
    let (dir, paths) = temp_workspace("redline");
    let budget_cfg = BudgetConfig::default();
    budget::save_budget_config(&paths, &budget_cfg).unwrap();

    // Deep Research enforces query-only `/mnt/m3` policy (allows `/mnt/m3/lake/query`, denies all draft/fact writes).
    assert_eq!(
        M3WorkstreamKind::CompanyDeepResearch.recommended_fs_write_policy(),
        crate::m3_fs::M3FsWritePolicy::LakeQueryOnly
    );

    let wl_before = fs::read_to_string(paths.watchlist_path()).unwrap();
    let journal_before = fs::read_to_string(paths.journal_path()).unwrap();
    let budget_before = fs::read_to_string(budget::budget_path(&paths)).unwrap();
    let dossier_before = store::load_dossier(&paths, "AAPL").unwrap().unwrap();

    let backend = M3AlanBackend::mock_fn(|_| {
        Ok(M3MockReply {
            text: "严格只读核对完成 [report:AAPL]。".to_owned(),
            input_tokens: 35,
            output_tokens: 25,
            ..Default::default()
        })
    });

    let res = run_deep_research_with_backend(
        &paths,
        &DeepResearchRequest {
            ticker: "AAPL".into(),
            focus: None,
            trigger: "manual".into(),
        },
        backend,
        None,
    )
    .unwrap();

    assert_eq!(res.status, "completed");

    // Verify forbidden files & human_judgment remained byte-for-byte intact.
    assert_eq!(
        fs::read_to_string(paths.watchlist_path()).unwrap(),
        wl_before
    );
    assert_eq!(
        fs::read_to_string(paths.journal_path()).unwrap(),
        journal_before
    );
    assert_eq!(
        fs::read_to_string(budget::budget_path(&paths)).unwrap(),
        budget_before
    );
    let dossier_after = store::load_dossier(&paths, "AAPL").unwrap().unwrap();
    assert_eq!(
        dossier_after.human_judgment().my_stance,
        dossier_before.human_judgment().my_stance
    );
    assert_eq!(
        dossier_after.human_judgment().pending_human_review,
        dossier_before.human_judgment().pending_human_review
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn deep_research_records_failed_runs_on_boot_error_and_per_run_ceiling() {
    // Case 1: failing backend records Failed row & emits Failed event.
    let (dir1, paths1) = temp_workspace("boot-fail");
    let (tx1, rx1) = mpsc::channel();
    let fail_backend =
        M3AlanBackend::mock_fn(|_| anyhow::bail!("no connection service profile configured"));
    let res1 = run_deep_research_with_backend(
        &paths1,
        &DeepResearchRequest {
            ticker: "AAPL".into(),
            focus: None,
            trigger: "manual".into(),
        },
        fail_backend,
        Some(tx1),
    )
    .unwrap();
    assert_eq!(res1.status, "failed");
    assert!(res1.error.is_some());
    let events1: Vec<DeepResearchEvent> = rx1.try_iter().collect();
    assert!(
        events1
            .iter()
            .any(|e| matches!(e, DeepResearchEvent::Started { .. }))
    );
    assert!(
        events1
            .iter()
            .any(|e| matches!(e, DeepResearchEvent::Failed { .. }))
    );
    let db1 = LakeDb::open_read_only_if_exists(&paths1).unwrap().unwrap();
    let runs1 = db1.list_research_runs(Some("AAPL"), 10).unwrap();
    assert_eq!(runs1.len(), 1);
    assert_eq!(runs1[0].status, ResearchRunStatus::Failed);
    drop(db1);
    let _ = fs::remove_dir_all(&dir1);

    // Case 2: per-run token ceiling exceeded records Failed with accurate token usage & cost.
    let (dir2, paths2) = temp_workspace("per-run-ceiling");
    let cfg2 = BudgetConfig {
        per_run_token_limit: 50,
        ..Default::default()
    };
    budget::save_budget_config(&paths2, &cfg2).unwrap();

    let backend2 = M3AlanBackend::mock_fn(|_| {
        Ok(M3MockReply {
            text: "ok".to_owned(),
            input_tokens: 35,
            output_tokens: 25,
            ..Default::default()
        })
    });
    let (tx2, rx2) = mpsc::channel();
    let res2 = run_deep_research_with_backend(
        &paths2,
        &DeepResearchRequest {
            ticker: "AAPL".into(),
            focus: None,
            trigger: "cli".into(),
        },
        backend2,
        Some(tx2),
    )
    .unwrap();
    assert_eq!(res2.status, "failed");
    assert!(res2.input_tokens + res2.output_tokens > 50);
    assert!(res2.cost_usd > Decimal::ZERO);
    assert!(res2.error.as_deref().unwrap_or("").contains("超过单次上限"));
    let events2: Vec<DeepResearchEvent> = rx2.try_iter().collect();
    assert!(
        events2
            .iter()
            .any(|e| matches!(e, DeepResearchEvent::Failed { .. }))
    );
    let db2 = LakeDb::open_read_only_if_exists(&paths2).unwrap().unwrap();
    let runs2 = db2.list_research_runs(Some("AAPL"), 10).unwrap();
    assert_eq!(runs2.len(), 1);
    assert_eq!(runs2[0].status, ResearchRunStatus::Failed);
    assert_eq!(runs2[0].input_tokens, res2.input_tokens);
    assert_eq!(runs2[0].output_tokens, res2.output_tokens);
    let _ = fs::remove_dir_all(&dir2);
}

#[test]
fn deep_research_preflight_reclaims_stale_zombie_running_runs() {
    let (dir, paths) = temp_workspace("preflight-reclaim");
    let stale_started = store::now_ms().saturating_sub(DEFAULT_STALE_RESEARCH_RUN_MS + 60_000);
    {
        let db = LakeDb::open(&paths).unwrap();
        db.insert_research_run(&ResearchRunRow {
            run_id: "zombie-run".to_owned(),
            ticker: "AAPL".to_owned(),
            trigger: "manual".to_owned(),
            focus: None,
            model: "test".to_owned(),
            input_tokens: 0,
            output_tokens: 0,
            cost_usd: Decimal::ZERO,
            started_at_ms: stale_started,
            finished_at_ms: None,
            status: ResearchRunStatus::Running,
            error: None,
            memo_path: None,
            perspectives_json: "[]".to_owned(),
            citations_json: "[]".to_owned(),
        })
        .unwrap();
    }

    // Even when blocked by budget, pre-flight reclaims the zombie running row.
    let cfg = BudgetConfig {
        monthly_budget_usd: Decimal::ZERO,
        ..Default::default()
    };
    budget::save_budget_config(&paths, &cfg).unwrap();

    let res = run_deep_research_with_backend(
        &paths,
        &DeepResearchRequest {
            ticker: "AAPL".into(),
            focus: None,
            trigger: "manual".into(),
        },
        M3AlanBackend::mock_fn(|_| Ok(M3MockReply::default())),
        None,
    )
    .unwrap();
    assert_eq!(res.status, "blocked_budget");

    let db_ro = LakeDb::open_read_only_if_exists(&paths).unwrap().unwrap();
    let runs = db_ro.list_research_runs(Some("AAPL"), 10).unwrap();
    let zombie = runs.iter().find(|r| r.run_id == "zombie-run").unwrap();
    assert_eq!(zombie.status, ResearchRunStatus::Failed);
    assert!(zombie.finished_at_ms.is_some());

    let _ = fs::remove_dir_all(&dir);
}
