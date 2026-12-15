use super::*;
use crate::understanding::{
    ConfirmUnderstandingRequest, JudgmentOrigin, OwnershipWillingness, SixQuestionNotes,
    UnderstandingLevel, confirm_understanding, revoke_understanding,
};
use crate::valuation_plan::{
    OwnerWaitingPlan, SaveValuationPlanRequest, ValuationScenarioInput, save_valuation_plan,
};
use std::fs;
use std::sync::atomic::{AtomicU64, Ordering};

static CMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn temp_ws(label: &str) -> WorkspacePaths {
    let seq = CMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!(
        "m3-capital-cmp-{label}-{}-{}-{seq}",
        std::process::id(),
        now_ms()
    ));
    let _ = fs::remove_dir_all(&root);
    let paths = WorkspacePaths::from_root(root);
    let _ = fs::create_dir_all(&paths.workbench_dir);
    paths
}

fn sample_notes() -> SixQuestionNotes {
    SixQuestionNotes {
        how_it_makes_money: "Membership renewals and wholesale scale".to_owned(),
        why_customers_stay: "Low markup trust".to_owned(),
        why_competitors_cant_replace: "Warehouse scale + buying power".to_owned(),
        where_cash_goes: "New clubs and special dividends".to_owned(),
        management_trust: "Long-tenured disciplined operators".to_owned(),
        missing_knowledge: Some("International saturation risk".to_owned()),
        ..SixQuestionNotes::default()
    }
}

fn seed_confirmed_company(
    paths: &WorkspacePaths,
    ticker: &str,
    snapshot_id: Option<&str>,
) -> Result<u64> {
    let rec = confirm_understanding(
        paths,
        &ConfirmUnderstandingRequest {
            ticker: ticker.to_owned(),
            expected_version: 0,
            understanding: UnderstandingLevel::Understood,
            willing_to_own: OwnershipWillingness::Yes,
            notes: sample_notes(),
            origin: JudgmentOrigin::HumanDirect,
            evidence_snapshot_id: snapshot_id.map(str::to_owned),
            change_summary: "Confirmed for capital comparison test".to_owned(),
        },
    )?;
    Ok(rec.current_version)
}

fn seed_bound_plan(paths: &WorkspacePaths, ticker: &str, judgment_version: u64) -> Result<u64> {
    let ver = save_valuation_plan(
        paths,
        &SaveValuationPlanRequest {
            ticker: ticker.to_owned(),
            expected_version: 0,
            scenarios: vec![ValuationScenarioInput {
                label: "conservative".to_owned(),
                per_share_owner_earnings: Some(Decimal::from(5)),
                multiple: Some(Decimal::from(15)),
                assumptions_source: "FY2025 10-K".to_owned(),
                maintenance_capex_note: None,
            }],
            waiting_plan: OwnerWaitingPlan {
                willing_price: Some(Decimal::from(100)),
                alert_price: Some(Decimal::from(105)),
                waiting_reason: "Margin of safety".to_owned(),
                linked_judgment_version: Some(judgment_version),
                ..OwnerWaitingPlan::default()
            },
            formula_description: None,
        },
    )?;
    Ok(ver.version)
}

fn asset_input(start: i64, end: i64, div: i64, fee_bps: i64) -> AssetPeriodInput {
    AssetPeriodInput {
        start_price: Some(Decimal::from(start)),
        end_price: Some(Decimal::from(end)),
        price_at_cashflow: BTreeMap::new(),
        dividends_per_share: Some(Decimal::from(div)),
        dividend_events: Vec::new(),
        entry_fee_bps: Decimal::from(fee_bps),
        entry_fee_flat_usd: Decimal::ZERO,
        exit_fee_bps: Decimal::from(fee_bps),
        exit_fee_flat_usd: Decimal::ZERO,
        end_quote_stale: false,
        end_quote_timestamp_ms: Some(1_767_225_600_000),
        source_note: Some("test fixture".to_owned()),
    }
}

fn seed_evidence_snapshot(paths: &WorkspacePaths, ticker: &str) -> Result<String> {
    let report: crate::model::MungerReport = serde_json::from_value(serde_json::json!({
        "schema_version": crate::calculator::REPORT_SCHEMA_VERSION,
        "computed_at_ms": now_ms(),
        "ticker": ticker,
        "name": format!("{ticker} Corp"),
        "bucket": "core",
        "source": "sec_edgar",
        "currency": "USD",
        "circle": "Quality",
        "assumptions": {
            "multiple_low": "12",
            "multiple_high": "18",
            "target_return_pct": "15",
            "expected_growth_pct": "8"
        },
        "annual_rows": [],
        "warnings": [],
        "status": "wait",
        "provenance_summary": [],
    }))?;
    let snap = crate::evidence_snapshot::capture_evidence_snapshot(paths, &report)?;
    Ok(snap.snapshot_id)
}

#[test]
fn four_way_comparison_applies_identical_capital_cashflows_fees_dividends_and_stays_read_only()
-> Result<()> {
    let paths = temp_ws("four-way-complete");
    let snap_a = seed_evidence_snapshot(&paths, "COST")?;
    let snap_b = seed_evidence_snapshot(&paths, "BRK.B")?;
    let jv_a = seed_confirmed_company(&paths, "COST", Some(&snap_a))?;
    let pv_a = seed_bound_plan(&paths, "COST", jv_a)?;
    let jv_b = seed_confirmed_company(&paths, "BRK.B", Some(&snap_b))?;

    let journal_before = fs::read(paths.journal_path()).ok();
    let watchlist_before = fs::read(paths.watchlist_path()).ok();

    let mut cost_in = asset_input(100, 120, 0, 10); // 10 bps entry/exit
    cost_in.dividend_events = vec![
        DividendEvent {
            ex_date: "2025-04-01".to_owned(),
            amount_per_share: Decimal::from(2),
        },
        DividendEvent {
            ex_date: "2025-10-01".to_owned(),
            amount_per_share: Decimal::from(2),
        },
    ];
    cost_in
        .price_at_cashflow
        .insert("2025-07-01".to_owned(), Decimal::from(110));
    let mut brk_in = asset_input(200, 250, 0, 10);
    brk_in
        .price_at_cashflow
        .insert("2025-07-01".to_owned(), Decimal::from(220));
    let mut spy_in = asset_input(500, 550, 0, 5);
    spy_in.dividend_events = vec![DividendEvent {
        ex_date: "2025-06-15".to_owned(),
        amount_per_share: Decimal::from(6),
    }];
    spy_in
        .price_at_cashflow
        .insert("2025-07-01".to_owned(), Decimal::from(525));

    let mut assets = BTreeMap::new();
    assets.insert("COST".to_owned(), cost_in);
    assets.insert("BRK.B".to_owned(), brk_in);
    assets.insert("SPY".to_owned(), spy_in);

    let report = compare_four_way_capital(
        &paths,
        &CapitalCompareRequest {
            capital_amount_usd: Decimal::from(10_000),
            start_date: "2025-01-01".to_owned(),
            end_date: "2026-01-01".to_owned(),
            plan_a_ticker: "COST".to_owned(),
            alt_b_ticker: "BRK.B".to_owned(),
            benchmark_ticker: "SPY".to_owned(),
            inputs: CapitalCompareInputFile {
                cash: CashOptionInput {
                    annual_yield_pct: Decimal::from(4),
                    source_note: Some("T-bill 4%".to_owned()),
                },
                assets,
                cashflows: vec![CashflowEvent {
                    date: "2025-07-01".to_owned(),
                    amount_usd: Decimal::from(2_000),
                    note: Some("Mid-year contribution".to_owned()),
                }],
                max_quote_age_ms: Some(86_400_000),
                as_of_ms: Some(1_767_225_600_000),
            },
        },
    )?;

    assert!(report.mutually_exclusive);
    assert!(report.read_only_verified);
    assert!(report.combined_return_prohibited);
    assert_eq!(report.options.len(), 4);

    // Every option starts with the exact same 10,000 + 2,000 = 12,000 contributed capital.
    for opt in &report.options {
        match &opt.outcome {
            OptionOutcome::Complete {
                starting_capital_usd,
                gross_contributed_capital_usd,
                net_contributed_capital_usd,
                ending_value_usd,
                ..
            } => {
                assert_eq!(*starting_capital_usd, Decimal::from(10_000));
                assert_eq!(*gross_contributed_capital_usd, Decimal::from(12_000));
                assert_eq!(*net_contributed_capital_usd, Decimal::from(12_000));
                assert!(*ending_value_usd > Decimal::from(12_000));
            }
            OptionOutcome::Incomplete { data_gaps, .. } => {
                bail!(
                    "unexpected incomplete option {:?}: {:?}",
                    opt.kind,
                    data_gaps
                );
            }
        }
    }

    // Plan A carries bound plan version + snapshot + explicit fees & dividends.
    let plan_a = &report.options[1];
    assert_eq!(plan_a.kind, CapitalOptionKind::OriginalPlanA);
    assert!(plan_a.allocation_eligible);
    assert_eq!(plan_a.judgment_version, Some(jv_a));
    assert_eq!(plan_a.plan_version, Some(pv_a));
    assert_eq!(
        plan_a.evidence_snapshot_id.as_deref(),
        Some(snap_a.as_str())
    );
    if let OptionOutcome::Complete {
        fees_paid_usd,
        dividends_received_usd,
        ..
    } = &plan_a.outcome
    {
        assert!(
            *fees_paid_usd > Decimal::ZERO,
            "fees must be accounted separately"
        );
        assert!(
            *dividends_received_usd > Decimal::ZERO,
            "dividends must be accounted separately"
        );
    }

    // Company B carries confirmed understanding version + snapshot.
    let alt_b = &report.options[2];
    assert_eq!(alt_b.kind, CapitalOptionKind::AlternativeCompanyB);
    assert!(alt_b.allocation_eligible);
    assert_eq!(alt_b.judgment_version, Some(jv_b));
    assert_eq!(alt_b.evidence_snapshot_id.as_deref(), Some(snap_b.as_str()));

    // Benchmark is strictly NOT allocation-eligible.
    let bench = &report.options[3];
    assert_eq!(bench.kind, CapitalOptionKind::BroadIndexBenchmark);
    assert!(!bench.allocation_eligible);

    // Opportunity cost summary computes pairwise differences (never stacked sums).
    assert!(
        report
            .opportunity_cost_summary
            .plan_a_minus_cash_usd
            .is_some()
    );
    assert!(
        report
            .opportunity_cost_summary
            .alt_b_minus_plan_a_usd
            .is_some()
    );
    assert!(
        report
            .opportunity_cost_summary
            .plan_a_minus_benchmark_usd
            .is_some()
    );

    // Strict read-only invariant: journal and watchlist files are completely untouched.
    assert_eq!(fs::read(paths.journal_path()).ok(), journal_before);
    assert_eq!(fs::read(paths.watchlist_path()).ok(), watchlist_before);

    let _ = fs::remove_dir_all(&paths.repo_root);
    Ok(())
}

#[test]
fn rejects_unconfirmed_or_revoked_company_a_or_b() -> Result<()> {
    let paths = temp_ws("reject-unconfirmed");
    let jv_a = seed_confirmed_company(&paths, "COST", None)?;
    let _ = seed_bound_plan(&paths, "COST", jv_a)?;

    // Company B has NO confirmed understanding -> must fail closed.
    let mut assets = BTreeMap::new();
    assets.insert("COST".to_owned(), asset_input(100, 110, 1, 0));
    assets.insert("MSFT".to_owned(), asset_input(300, 330, 2, 0));
    assets.insert("SPY".to_owned(), asset_input(500, 520, 5, 0));

    let req = CapitalCompareRequest {
        capital_amount_usd: Decimal::from(5_000),
        start_date: "2025-01-01".to_owned(),
        end_date: "2025-12-31".to_owned(),
        plan_a_ticker: "COST".to_owned(),
        alt_b_ticker: "MSFT".to_owned(),
        benchmark_ticker: "SPY".to_owned(),
        inputs: CapitalCompareInputFile {
            assets: assets.clone(),
            ..CapitalCompareInputFile::default()
        },
    };
    let err_b = compare_four_way_capital(&paths, &req);
    assert!(err_b.is_err(), "unconfirmed alt_b must be rejected");

    // Confirm MSFT, then revoke COST -> Plan A must now be rejected.
    let _ = seed_confirmed_company(&paths, "MSFT", None)?;
    let _ = revoke_understanding(
        &paths,
        "COST",
        jv_a,
        JudgmentOrigin::HumanDirect,
        "Thesis invalidated",
    )?;
    let err_a = compare_four_way_capital(&paths, &req);
    assert!(err_a.is_err(), "revoked plan_a must be rejected");

    let _ = fs::remove_dir_all(&paths.repo_root);
    Ok(())
}

#[test]
fn missing_or_stale_quote_returns_incomplete_with_explicit_gaps_without_substituting_cost()
-> Result<()> {
    let paths = temp_ws("incomplete-gaps");
    let jv_a = seed_confirmed_company(&paths, "COST", None)?;
    let _ = seed_bound_plan(&paths, "COST", jv_a)?;
    let _ = seed_confirmed_company(&paths, "BRK.B", None)?;

    let mut stale_cost = asset_input(100, 115, 2, 0);
    stale_cost.end_quote_timestamp_ms = Some(1_000); // far older than max_quote_age_ms
    let missing_end_brk = AssetPeriodInput {
        start_price: Some(Decimal::from(200)),
        end_price: None,
        dividends_per_share: None,
        ..AssetPeriodInput::default()
    };
    let mut assets = BTreeMap::new();
    assets.insert("COST".to_owned(), stale_cost);
    assets.insert("BRK.B".to_owned(), missing_end_brk);
    assets.insert("SPY".to_owned(), asset_input(500, 540, 5, 0));

    let report = compare_four_way_capital(
        &paths,
        &CapitalCompareRequest {
            capital_amount_usd: Decimal::from(10_000),
            start_date: "2025-01-01".to_owned(),
            end_date: "2025-12-31".to_owned(),
            plan_a_ticker: "COST".to_owned(),
            alt_b_ticker: "BRK.B".to_owned(),
            benchmark_ticker: "SPY".to_owned(),
            inputs: CapitalCompareInputFile {
                assets,
                max_quote_age_ms: Some(3_600_000),
                as_of_ms: Some(1_767_225_600_000),
                ..CapitalCompareInputFile::default()
            },
        },
    )?;

    match &report.options[1].outcome {
        OptionOutcome::Incomplete { data_gaps, .. } => {
            assert!(
                data_gaps.iter().any(|g| g.contains("stale_end_quote:COST")),
                "expected stale_end_quote gap, got {data_gaps:?}"
            );
        }
        OptionOutcome::Complete { .. } => bail!("stale COST quote must be Incomplete"),
    }
    match &report.options[2].outcome {
        OptionOutcome::Incomplete { data_gaps, .. } => {
            assert!(
                data_gaps
                    .iter()
                    .any(|g| g.contains("missing_end_price:BRK.B"))
            );
            assert!(
                data_gaps
                    .iter()
                    .any(|g| g.contains("missing_dividend_data:BRK.B"))
            );
        }
        OptionOutcome::Complete { .. } => bail!("missing BRK.B quote must be Incomplete"),
    }
    assert!(
        report
            .opportunity_cost_summary
            .alt_b_minus_plan_a_usd
            .is_none()
    );

    let _ = fs::remove_dir_all(&paths.repo_root);
    Ok(())
}

#[test]
fn dated_dividends_decoupled_cash_yield_and_grossed_up_withdrawal_fees_are_exact() -> Result<()> {
    let paths = temp_ws("math-edge-cases");
    let jv_a = seed_confirmed_company(&paths, "COST", None)?;
    let _ = seed_bound_plan(&paths, "COST", jv_a)?;
    let _ = seed_confirmed_company(&paths, "BRK.B", None)?;

    // 1. Dated dividends on 100 initial shares ($10/sh) before end-date contribution buys 100
    //    more shares must credit $1,000 (not $2,000); aggregate non-zero dividend with
    //    cashflows must return Incomplete.
    let mut cost_in = asset_input(100, 100, 0, 0);
    cost_in.dividend_events = vec![DividendEvent {
        ex_date: "2025-06-01".to_owned(),
        amount_per_share: Decimal::from(10),
    }];
    cost_in
        .price_at_cashflow
        .insert("2025-12-31".to_owned(), Decimal::from(100));
    let mut brk_in = asset_input(100, 100, 5, 0); // aggregate non-zero with cashflows -> Incomplete
    brk_in
        .price_at_cashflow
        .insert("2025-12-31".to_owned(), Decimal::from(100));
    let mut spy_in = asset_input(100, 100, 0, 0);
    spy_in
        .price_at_cashflow
        .insert("2025-12-31".to_owned(), Decimal::from(100));

    let mut assets = BTreeMap::new();
    assets.insert("COST".to_owned(), cost_in);
    assets.insert("BRK.B".to_owned(), brk_in);
    assets.insert("SPY".to_owned(), spy_in);

    let rep = compare_four_way_capital(
        &paths,
        &CapitalCompareRequest {
            capital_amount_usd: Decimal::from(10_000),
            start_date: "2025-01-01".to_owned(),
            end_date: "2026-01-01".to_owned(),
            plan_a_ticker: "COST".to_owned(),
            alt_b_ticker: "BRK.B".to_owned(),
            benchmark_ticker: "SPY".to_owned(),
            inputs: CapitalCompareInputFile {
                assets,
                cashflows: vec![CashflowEvent {
                    date: "2025-12-31".to_owned(),
                    amount_usd: Decimal::from(10_000),
                    note: None,
                }],
                ..CapitalCompareInputFile::default()
            },
        },
    )?;
    match &rep.options[1].outcome {
        OptionOutcome::Complete {
            dividends_received_usd,
            ..
        } => assert_eq!(*dividends_received_usd, Decimal::from(1_000)),
        other => bail!("expected Complete COST with $1,000 dividends, got {other:?}"),
    }
    match &rep.options[2].outcome {
        OptionOutcome::Incomplete { data_gaps, .. } => assert!(
            data_gaps
                .iter()
                .any(|g| g.contains("missing_dated_dividend_schedule:BRK.B"))
        ),
        other => bail!("expected Incomplete BRK.B for undated dividends, got {other:?}"),
    }

    // 2. Decoupled cash yield: +$1 and -$1 on July 1 at 10% APR over 365 days earns exact $1,000.
    let cash_no_cf = evaluate_cash_option(
        Decimal::from(10_000),
        parse_canonical_date("2025-01-01", "s")?,
        parse_canonical_date("2026-01-01", "e")?,
        &[],
        Decimal::from(10),
    );
    let cash_roundtrip = evaluate_cash_option(
        Decimal::from(10_000),
        parse_canonical_date("2025-01-01", "s")?,
        parse_canonical_date("2026-01-01", "e")?,
        &[
            CashflowEvent {
                date: "2025-07-01".to_owned(),
                amount_usd: Decimal::from(1),
                note: None,
            },
            CashflowEvent {
                date: "2025-07-01".to_owned(),
                amount_usd: Decimal::from(-1),
                note: None,
            },
        ],
        Decimal::from(10),
    );
    if let (
        OptionOutcome::Complete {
            cash_yield_earned_usd: y0,
            ..
        },
        OptionOutcome::Complete {
            cash_yield_earned_usd: y1,
            ..
        },
    ) = (cash_no_cf, cash_roundtrip)
    {
        assert_eq!(y0, Decimal::from(1_000));
        assert_eq!(y1, Decimal::from(1_000));
    } else {
        bail!("expected Complete cash outcomes");
    }

    // 3. Grossed-up withdrawal fee: $1,000 withdrawal at 10% (1000 bps) exit fee sells
    //    1000 / 0.9 = 1111.1111... gross proceeds (111.1111... fee), leaving 88.888889 shares;
    //    100% (10000 bps) exit fee on withdrawal is Incomplete (infeasible).
    let mut wd_in = asset_input(100, 100, 0, 0);
    wd_in.exit_fee_bps = Decimal::from(1_000); // 10%
    wd_in
        .price_at_cashflow
        .insert("2025-07-01".to_owned(), Decimal::from(100));
    let wd_out = evaluate_equity_option(
        "COST",
        Decimal::from(10_000),
        parse_canonical_date("2025-01-01", "s")?,
        parse_canonical_date("2026-01-01", "e")?,
        &[CashflowEvent {
            date: "2025-07-01".to_owned(),
            amount_usd: Decimal::from(-1_000),
            note: None,
        }],
        Some(&wd_in),
        None,
        0,
    )?;
    match wd_out {
        OptionOutcome::Complete {
            shares_held: Some(sh),
            ..
        } => {
            // 100 - 11.111111... = 88.888889 (NOT 89.0 from naive 1100 sale)
            assert_eq!(sh.to_string(), "88.888889");
        }
        other => bail!("expected Complete withdrawal outcome, got {other:?}"),
    }
    wd_in.exit_fee_bps = Decimal::from(10_000); // 100%
    let infeasible = evaluate_equity_option(
        "COST",
        Decimal::from(10_000),
        parse_canonical_date("2025-01-01", "s")?,
        parse_canonical_date("2026-01-01", "e")?,
        &[CashflowEvent {
            date: "2025-07-01".to_owned(),
            amount_usd: Decimal::from(-1_000),
            note: None,
        }],
        Some(&wd_in),
        None,
        0,
    )?;
    match infeasible {
        OptionOutcome::Incomplete { data_gaps, .. } => assert!(
            data_gaps
                .iter()
                .any(|g| g.contains("withdrawal_fee_infeasible:COST:2025-07-01"))
        ),
        other => bail!("expected Incomplete for 100% exit fee withdrawal, got {other:?}"),
    }

    // 4. Full cash withdrawal preserves lifetime cash_yield_earned_usd ($1,000, not $0).
    let cash_full_wd = evaluate_cash_option(
        Decimal::from(10_000),
        parse_canonical_date("2025-01-01", "s")?,
        parse_canonical_date("2026-01-01", "e")?,
        &[CashflowEvent {
            date: "2026-01-01".to_owned(),
            amount_usd: Decimal::from(-11_000),
            note: None,
        }],
        Decimal::from(10),
    );
    match cash_full_wd {
        OptionOutcome::Complete {
            cash_yield_earned_usd,
            ending_value_usd,
            net_gain_usd,
            ..
        } => {
            assert_eq!(cash_yield_earned_usd, Decimal::from(1_000));
            assert_eq!(ending_value_usd, Decimal::ZERO);
            assert_eq!(net_gain_usd, Decimal::from(1_000));
        }
        other => bail!("expected Complete full cash withdrawal, got {other:?}"),
    }

    // 5. Full share liquidation skips final flat exit fee (fees=$10, ending=$0, not fees=$20 / -$10).
    let mut flat_in = asset_input(100, 100, 0, 0);
    flat_in.exit_fee_flat_usd = Decimal::from(10);
    flat_in
        .price_at_cashflow
        .insert("2025-07-01".to_owned(), Decimal::from(100));
    let flat_out = evaluate_equity_option(
        "COST",
        Decimal::from(10_000),
        parse_canonical_date("2025-01-01", "s")?,
        parse_canonical_date("2026-01-01", "e")?,
        &[CashflowEvent {
            date: "2025-07-01".to_owned(),
            amount_usd: Decimal::from(-9_990),
            note: None,
        }],
        Some(&flat_in),
        None,
        0,
    )?;
    match flat_out {
        OptionOutcome::Complete {
            fees_paid_usd,
            ending_value_usd,
            shares_held: Some(sh),
            ..
        } => {
            assert_eq!(sh, Decimal::ZERO);
            assert_eq!(fees_paid_usd, Decimal::from(10));
            assert_eq!(ending_value_usd, Decimal::ZERO);
        }
        other => bail!("expected Complete full liquidation without double flat fee, got {other:?}"),
    }

    // 6. Credited dividend cash ($1,000) funds an $11,000 withdrawal alongside 100 shares @ $100.
    let mut div_wd_in = asset_input(100, 100, 0, 0);
    div_wd_in.dividend_events = vec![DividendEvent {
        ex_date: "2025-06-01".to_owned(),
        amount_per_share: Decimal::from(10),
    }];
    div_wd_in
        .price_at_cashflow
        .insert("2025-07-01".to_owned(), Decimal::from(100));
    let div_wd_out = evaluate_equity_option(
        "COST",
        Decimal::from(10_000),
        parse_canonical_date("2025-01-01", "s")?,
        parse_canonical_date("2026-01-01", "e")?,
        &[CashflowEvent {
            date: "2025-07-01".to_owned(),
            amount_usd: Decimal::from(-11_000),
            note: None,
        }],
        Some(&div_wd_in),
        None,
        0,
    )?;
    match div_wd_out {
        OptionOutcome::Complete {
            dividends_received_usd,
            ending_value_usd,
            net_gain_usd,
            shares_held: Some(sh),
            ..
        } => {
            assert_eq!(sh, Decimal::ZERO);
            assert_eq!(dividends_received_usd, Decimal::from(1_000));
            assert_eq!(ending_value_usd, Decimal::ZERO);
            assert_eq!(net_gain_usd, Decimal::from(1_000));
        }
        other => bail!("expected Complete dividend-funded withdrawal, got {other:?}"),
    }

    let _ = fs::remove_dir_all(&paths.repo_root);
    Ok(())
}
