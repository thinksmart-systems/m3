use super::super::sync::merge_resolved_ciks_into_watchlist;
use super::super::*;
use crate::alan_client::{AppEvent, M3AlanBackend, M3MockReply, M3MockResponder};
use crate::alan_interrogator::{InterrogatorEvent, M3InterrogatorHandle};
use crate::domain_types::{
    DossierDraftUpdate, HumanJudgmentConfirmation, Ticker, save_ai_draft, save_human_judgment,
};
use anyhow::Result;
use rust_decimal::Decimal;
use std::sync::{Arc, Barrier};
use std::thread;

fn temp_workspace(label: &str) -> (PathBuf, WorkspacePaths) {
    let dir = std::env::temp_dir().join(format!(
        "m3_audit_rem_{label}_{}_{}",
        std::process::id(),
        now_ms()
    ));
    let _ = fs::remove_dir_all(&dir);
    let paths = WorkspacePaths::from_root(dir.clone());
    fs::create_dir_all(paths.dossiers_dir()).unwrap();
    fs::create_dir_all(paths.data_dir.join("computed")).unwrap();

    let wl = WatchlistFile {
        schema_version: 1,
        benchmark_symbol: "^GSPC".to_owned(),
        default_target_return_pct: Decimal::from(10),
        companies: vec![CompanyEntry {
            ticker: "AAPL".to_owned(),
            name: "Apple Inc.".to_owned(),
            bucket: Bucket::Watch,
            source: DataSource::SecEdgar,
            cik: None,
            currency: "USD".to_owned(),
            circle: "Tech".to_owned(),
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
    save_watchlist(&paths, &wl).unwrap();
    save_journal(
        &paths,
        &DecisionJournal {
            schema_version: 1,
            account_note: "PAPER".to_owned(),
            currency: "USD".to_owned(),
            starting_cash: Decimal::from(100_000),
            cash_balance: Decimal::from(100_000),
            benchmark_symbol: "^GSPC".to_owned(),
            benchmark_start_price: None,
            positions: Vec::new(),
            entries: Vec::new(),
        },
    )
    .unwrap();
    (dir, paths)
}

#[test]
fn concurrent_journal_records_preserve_every_immutable_entry() {
    let (dir, paths) = temp_workspace("concurrent_journal");
    let threads = 6usize;
    let per_thread = 5usize;
    let barrier = Arc::new(Barrier::new(threads));

    let mut handles = Vec::with_capacity(threads);
    for t in 0..threads {
        let p = paths.clone();
        let b = Arc::clone(&barrier);
        handles.push(thread::spawn(move || {
            b.wait();
            for i in 0..per_thread {
                let note = format!("thread-{t}-entry-{i}");
                record_journal_entry(
                    &p,
                    "AAPL",
                    JournalAction::Wait,
                    &note,
                    None,
                    Some("ROIC < 15%"),
                )
                .expect("concurrent record_journal_entry must succeed");
            }
        }));
    }
    for h in handles {
        h.join().expect("worker panicked");
    }

    let journal = load_journal(&paths).unwrap();
    assert_eq!(
        journal.entries.len(),
        threads * per_thread,
        "concurrent writers must never lose an immutable journal entry"
    );
    for t in 0..threads {
        for i in 0..per_thread {
            let expected = format!("thread-{t}-entry-{i}");
            assert!(
                journal.entries.iter().any(|e| e.rationale == expected),
                "missing journal entry `{expected}`"
            );
        }
    }

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn concurrent_ai_draft_writes_never_wipe_human_judgment_sign_off() {
    let (dir, paths) = temp_workspace("concurrent_dossier");
    let ticker = Ticker::parse("AAPL").unwrap();

    // Seed initial AI draft.
    save_ai_draft(
        &paths,
        &DossierDraftUpdate {
            ticker: ticker.clone(),
            name: Some("Apple Inc.".to_owned()),
            updated_at: Some("2026-12-01".to_owned()),
            draft_source: "seed".to_owned(),
            three_sentence_business: "Initial draft".to_owned(),
            latticework: Latticework {
                microeconomics: "m".to_owned(),
                ecology: "e".to_owned(),
                psychology_incentives: "p".to_owned(),
                capital_allocation: "c".to_owned(),
            },
            premortem: vec!["risk-0".to_owned()],
            open_questions: vec!["q-0".to_owned()],
        },
    )
    .unwrap();

    let draft_threads = 4usize;
    let iterations = 15usize;
    let barrier = Arc::new(Barrier::new(draft_threads + 1));
    let mut handles = Vec::new();

    for t in 0..draft_threads {
        let p = paths.clone();
        let tk = ticker.clone();
        let b = Arc::clone(&barrier);
        handles.push(thread::spawn(move || {
            b.wait();
            for i in 0..iterations {
                save_ai_draft(
                    &p,
                    &DossierDraftUpdate {
                        ticker: tk.clone(),
                        name: Some("Apple Inc.".to_owned()),
                        updated_at: None,
                        draft_source: format!("alan-thread-{t}-{i}"),
                        three_sentence_business: format!("Draft t{t}-i{i}"),
                        latticework: Latticework {
                            microeconomics: format!("micro-{t}-{i}"),
                            ecology: "eco".to_owned(),
                            psychology_incentives: "psy".to_owned(),
                            capital_allocation: "cap".to_owned(),
                        },
                        premortem: vec![format!("pm-{t}-{i}")],
                        open_questions: vec![format!("oq-{t}-{i}")],
                    },
                )
                .expect("save_ai_draft must succeed under lock");
            }
        }));
    }

    let p_human = paths.clone();
    let tk_human = ticker.clone();
    let b_human = Arc::clone(&barrier);
    let human_handle = thread::spawn(move || {
        b_human.wait();
        let confirmation = HumanJudgmentConfirmation::feynman_sign_off(
            Some("Core compounder confirmed by owner".to_owned()),
            Some("Up to 10% weight".to_owned()),
            vec!["Services gross margin < 65%".to_owned()],
            "2026-12-25".to_owned(),
        )
        .unwrap();
        save_human_judgment(&p_human, &tk_human, &confirmation)
            .expect("save_human_judgment must succeed under lock");
    });

    human_handle.join().expect("human thread panicked");
    for h in handles {
        h.join().expect("draft thread panicked");
    }

    let final_dossier = load_dossier(&paths, "AAPL")
        .unwrap()
        .expect("dossier exists");
    let hj = final_dossier.human_judgment();
    assert!(!hj.pending_human_review, "human confirmation was wiped!");
    assert_eq!(
        hj.my_stance.as_deref(),
        Some("Core compounder confirmed by owner")
    );
    assert_eq!(hj.weight_rationale.as_deref(), Some("Up to 10% weight"));
    assert_eq!(hj.feynman_checked_at.as_deref(), Some("2026-12-25"));
    assert_eq!(
        hj.falsification_metrics,
        vec!["Services gross margin < 65%".to_owned()]
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn sync_cik_merge_preserves_concurrent_watchlist_additions() {
    let (dir, paths) = temp_workspace("concurrent_watchlist");
    let barrier = Arc::new(Barrier::new(2));

    let p1 = paths.clone();
    let b1 = Arc::clone(&barrier);
    let t_add = thread::spawn(move || {
        b1.wait();
        for idx in 0..8 {
            let sym = format!("TST{idx}");
            add_or_update_company_with_cik(
                &p1,
                &sym,
                Bucket::Watch,
                Some(&sym),
                Some("0000320193"),
                Some("Circle"),
                None,
            )
            .expect("add company must succeed under lock");
        }
    });

    let p2 = paths.clone();
    let b2 = Arc::clone(&barrier);
    let t_merge = thread::spawn(move || {
        b2.wait();
        for _ in 0..4 {
            let _ = merge_resolved_ciks_into_watchlist(
                &p2,
                &[("AAPL".to_owned(), "0000320193".to_owned())],
            )
            .expect("merge resolved CIK must succeed");
        }
    });

    t_add.join().unwrap();
    t_merge.join().unwrap();

    let wl = load_watchlist(&paths).unwrap();
    assert_eq!(wl.companies.len(), 9, "no concurrent watchlist adds lost");
    let aapl = wl
        .companies
        .iter()
        .find(|c| c.ticker == "AAPL")
        .expect("AAPL present");
    assert_eq!(aapl.cik.as_deref(), Some("0000320193"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn dual_class_us_dot_tickers_stay_sec_edgar_and_resolve_hyphenated_cik() {
    let (dir, paths) = temp_workspace("dual_class_dot");

    // Seed local SEC company_tickers.json using SEC's hyphenated convention (`BRK-B`, `BF-B`, `HEI-A`).
    let tickers_json = serde_json::json!({
        "0": { "cik_str": 1067983, "ticker": "BRK-B", "title": "BERKSHIRE HATHAWAY INC" },
        "1": { "cik_str": 14693, "ticker": "BF-B", "title": "BROWN FORMAN CORP" },
        "2": { "cik_str": 46619, "ticker": "HEI-A", "title": "HEICO CORP" }
    });
    write_json_atomic(&paths.sec_tickers_cache(), &tickers_json).unwrap();

    for (dot_ticker, expected_cik) in [
        ("BRK.B", "0001067983"),
        ("BF.B", "0000014693"),
        ("HEI.A", "0000046619"),
    ] {
        assert!(!calculator::is_non_us_exchange_ticker(dot_ticker));
        let found = edgar::find_cik_in_company_tickers_json(&tickers_json, dot_ticker)
            .unwrap()
            .expect("must resolve hyphenated SEC ticker");
        assert_eq!(found.as_str(), expected_cik);

        let entry = add_or_update_company(&paths, dot_ticker, Bucket::Watch, None, None, None)
            .expect("dual-class US dot ticker must resolve via SEC cache");
        assert_eq!(entry.source, DataSource::SecEdgar);
        assert_eq!(entry.cik.as_deref(), Some(expected_cik));
        assert_eq!(entry.currency, "USD");
    }

    // Non-US exchange suffix tickers remain Manual with no SEC CIK.
    for (non_us, expected_cur) in [
        ("0700.HK", "HKD"),
        ("MC.PA", "EUR"),
        ("7203.T", "JPY"),
        ("ULVR.L", "GBP"),
    ] {
        assert!(calculator::is_non_us_exchange_ticker(non_us));
        let entry = add_or_update_company(&paths, non_us, Bucket::Watch, None, None, None)
            .expect("non-US ticker add succeeds");
        assert_eq!(entry.source, DataSource::Manual);
        assert_eq!(entry.cik, None);
        assert_eq!(entry.currency, expected_cur);
    }

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn parse_date_days_rejects_impossible_calendar_dates_and_handles_leap_years() {
    assert_eq!(edgar::parse_date_days("1970-01-01").unwrap(), 0);
    assert_eq!(edgar::parse_date_days("2024-02-29").unwrap(), 19_782);
    assert!(edgar::parse_date_days("2025-02-29").is_err());
    assert!(edgar::parse_date_days("2025-02-31").is_err());
    assert!(edgar::parse_date_days("2025-04-31").is_err());
    assert!(edgar::parse_date_days("2025-13-01").is_err());
}

#[test]
fn annual_financials_filed_tracks_max_across_all_provenance_fields() {
    let make_flow = |val: i64, filed: &str| {
        serde_json::json!([{
            "start": "2024-01-01",
            "end": "2024-12-31",
            "val": val,
            "form": "10-K",
            "filed": filed,
            "fp": "FY"
        }])
    };
    let make_inst = |val: i64, filed: &str| {
        serde_json::json!([{
            "end": "2024-12-31",
            "val": val,
            "form": "10-K",
            "filed": filed,
            "fp": "FY"
        }])
    };
    let payload = serde_json::json!({
        "entityName": "Restate Corp",
        "facts": {
            "us-gaap": {
                "Revenues": { "units": { "USD": make_flow(1_000_000, "2025-02-15") } },
                "GrossProfit": { "units": { "USD": make_flow(600_000, "2025-02-15") } },
                "OperatingIncomeLoss": { "units": { "USD": make_flow(300_000, "2025-02-15") } },
                "IncomeTaxExpenseBenefit": { "units": { "USD": make_flow(60_000, "2025-02-15") } },
                "IncomeLossFromContinuingOperationsBeforeIncomeTaxesExtraordinaryItemsNoncontrollingInterest": {
                    "units": { "USD": make_flow(290_000, "2025-02-15") }
                },
                "NetCashProvidedByUsedInOperatingActivities": { "units": { "USD": make_flow(320_000, "2025-02-15") } },
                "PaymentsToAcquirePropertyPlantAndEquipment": { "units": { "USD": make_flow(40_000, "2025-02-15") } },
                // Only SBC is amended later in a 10-K/A:
                "ShareBasedCompensation": {
                    "units": {
                        "USD": [{
                            "start": "2024-01-01",
                            "end": "2024-12-31",
                            "val": 25_000,
                            "form": "10-K/A",
                            "filed": "2025-06-30",
                            "fp": "FY"
                        }]
                    }
                },
                "CashAndCashEquivalentsAtCarryingValue": { "units": { "USD": make_inst(200_000, "2025-02-15") } },
                "StockholdersEquity": { "units": { "USD": make_inst(800_000, "2025-02-15") } },
                "WeightedAverageNumberOfDilutedSharesOutstanding": { "units": { "shares": make_flow(10_000, "2025-02-15") } }
            }
        }
    });
    let bytes = serde_json::to_vec(&payload).unwrap();
    let summary = edgar::parse_companyfacts_bytes(
        &bytes,
        "RST",
        "0000123456",
        "https://data.sec.gov/test",
        100,
    )
    .unwrap();
    assert_eq!(summary.annuals.len(), 1);
    assert_eq!(
        summary.annuals[0].filed.as_deref(),
        Some("2025-06-30"),
        "AnnualFinancials.filed must reflect 10-K/A restatement of non-rev/ocf/equity fields"
    );
}

#[test]
fn market_trade_date_respects_dst_transitions_for_us_uk_and_eu() {
    // 2026-07-15T04:30:00Z -> in EDT (UTC-4) it is 00:30 on 2026-07-15; under fixed EST (UTC-5) it would be 2026-07-14.
    let summer_utc_ms = chrono::NaiveDate::from_ymd_opt(2026, 7, 15)
        .unwrap()
        .and_hms_opt(4, 30, 0)
        .unwrap()
        .and_utc()
        .timestamp_millis() as u64;
    assert_eq!(
        market::trade_date_from_symbol_and_market_time("AAPL", Some(summer_utc_ms)).as_deref(),
        Some("2026-07-15")
    );

    // 2026-01-15T04:30:00Z -> in EST (UTC-5) it is 23:30 on 2026-01-14.
    let winter_utc_ms = chrono::NaiveDate::from_ymd_opt(2026, 1, 15)
        .unwrap()
        .and_hms_opt(4, 30, 0)
        .unwrap()
        .and_utc()
        .timestamp_millis() as u64;
    assert_eq!(
        market::trade_date_from_symbol_and_market_time("AAPL", Some(winter_utc_ms)).as_deref(),
        Some("2026-01-14")
    );

    // 2026-07-15T23:30:00Z -> in BST (UTC+1) London is 00:30 on 2026-07-16; in CEST (UTC+2) Paris is 01:30 on 2026-07-16.
    let eu_summer_ms = chrono::NaiveDate::from_ymd_opt(2026, 7, 15)
        .unwrap()
        .and_hms_opt(23, 30, 0)
        .unwrap()
        .and_utc()
        .timestamp_millis() as u64;
    assert_eq!(
        market::trade_date_from_symbol_and_market_time("ULVR.L", Some(eu_summer_ms)).as_deref(),
        Some("2026-07-16")
    );
    assert_eq!(
        market::trade_date_from_symbol_and_market_time("MC.PA", Some(eu_summer_ms)).as_deref(),
        Some("2026-07-16")
    );
}

#[test]
fn interrogator_surfaces_policy_rejection_on_pending_request() {
    struct PendingReqResponder;
    impl M3MockResponder for PendingReqResponder {
        fn respond(&self, _prompt: &str) -> Result<M3MockReply> {
            Ok(M3MockReply {
                text: "Denied external write".to_owned(),
                input_tokens: 10,
                output_tokens: 5,
                error: None,
                events: vec![AppEvent::PendingRequest {
                    request_id: "req-42".to_owned(),
                    kind: "approval".to_owned(),
                    title: Some("Write outside /mnt/m3".to_owned()),
                    prompt: "Approve?".to_owned(),
                    options: vec!["approve".to_owned(), "reject".to_owned()],
                    default_option: Some("reject".to_owned()),
                    questions: None,
                    capability: Some("fs.write".to_owned()),
                    reason: Some("Outside /mnt/m3".to_owned()),
                }],
            })
        }
    }

    let (dir, paths) = temp_workspace("interrogator_pending");
    let handle = M3InterrogatorHandle::start_with_backend(
        paths,
        M3AlanBackend::Mock(Arc::new(PendingReqResponder)),
    );
    handle.submit("AAPL", "Apple", Bucket::Watch, "Check moat");

    let mut seen = Vec::new();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    while std::time::Instant::now() < deadline {
        seen.extend(handle.drain_events());
        if seen
            .iter()
            .any(|e| matches!(e, InterrogatorEvent::TurnDone { .. }))
        {
            break;
        }
        thread::sleep(std::time::Duration::from_millis(15));
    }
    handle.shutdown();

    assert!(
        seen.iter().any(|e| matches!(
            e,
            InterrogatorEvent::ToolFinished {
                call_id,
                name,
                status,
                preview,
            } if call_id == "req-42"
                && name == "policy"
                && status == "rejected"
                && preview.contains("红线拦截")
        )),
        "expected visible policy rejection event, got: {seen:?}"
    );
    assert_eq!(handle.session_usage(), (10, 5));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn alan_connection_saves_secrets_toml_with_0600_permissions() {
    let dir = std::env::temp_dir().join(format!(
        "m3_secret_perm_{}_{}",
        std::process::id(),
        now_ms()
    ));
    let _ = fs::remove_dir_all(&dir);
    let system_root = dir.join("System Store");
    let host_root = dir.join("Host Store");

    let req = crate::alan_connection::SaveAlanConnectionRequest {
        profile_id: "openrouter-test".to_owned(),
        provider: crate::alan_connection::AlanConnectionProvider::OpenRouter,
        model: "anthropic/claude-sonnet-4".to_owned(),
        api_key: Some("sk-or-test-1234567890".to_owned()),
        base_url: None,
        project_id: None,
        location: None,
        set_as_default: true,
    };
    crate::alan_connection::save_alan_connection_in(&system_root, &host_root, &req).unwrap();

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let secrets_path = host_root.join("credentials/secrets.toml");
        let mode = fs::metadata(&secrets_path).unwrap().permissions().mode() & 0o777;
        assert_eq!(
            mode, 0o600,
            "secrets.toml must be written with 0o600 permissions"
        );
    }

    let _ = fs::remove_dir_all(&dir);
}
