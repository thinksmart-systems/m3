use super::*;
use crate::valuation_plan::OwnerWaitingPlan;
use std::sync::atomic::{AtomicU64, Ordering};

static TEST_SEQ: AtomicU64 = AtomicU64::new(0);

fn temp_ws(label: &str) -> WorkspacePaths {
    let seq = TEST_SEQ.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!(
        "m3-today-review-{label}-{}-{}-{seq}",
        std::process::id(),
        now_ms()
    ));
    let _ = fs::remove_dir_all(&root);
    let paths = WorkspacePaths::from_root(root);
    let _ = fs::create_dir_all(&paths.workbench_dir);
    paths
}

fn seed_qinghe_plan(paths: &WorkspacePaths) -> Result<ValuationPlanVersion> {
    valuation_plan::save_valuation_plan(
        paths,
        &SaveValuationPlanRequest {
            ticker: "QINGHE".to_owned(),
            expected_version: 0,
            scenarios: vec![ValuationScenarioInput {
                label: "conservative".to_owned(),
                per_share_owner_earnings: Some(Decimal::from(3)),
                multiple: Some(Decimal::from(15)),
                assumptions_source: "FY2025 10-K".to_owned(),
                maintenance_capex_note: Some("Assumed new CapEx is expansion".to_owned()),
            }],
            waiting_plan: OwnerWaitingPlan {
                willing_price: Some(Decimal::from(40)),
                alert_price: Some(Decimal::from(40)),
                waiting_reason: "Wait for 40".to_owned(),
                ..OwnerWaitingPlan::default()
            },
            formula_description: None,
        },
    )
}

#[test]
fn qinghe_operating_change_precedes_price_trigger_and_pauses_plan() -> Result<()> {
    let paths = temp_ws("qinghe-order");
    let _ = seed_qinghe_plan(&paths)?;

    let mut prices = BTreeMap::new();
    prices.insert("QINGHE".to_owned(), Decimal::from(39));

    let now = 2_000_000_000_000u64;
    let input = TodayReviewInput {
        now_ms: now,
        scoped_tickers: vec!["QINGHE".to_owned()],
        corpus_filings: vec![ReviewFilingSignal {
            ticker: "QINGHE".to_owned(),
            source_id: "10-K-2026".to_owned(),
            source_revision: "rev1".to_owned(),
            headline: "Older store renovation CapEx sharply higher".to_owned(),
            new_evidence: "Maintenance CapEx now consumes 40% of OCF".to_owned(),
            prior_assumption: Some("Assumed new CapEx is mostly expansion".to_owned()),
            undermines_assumption: true,
            missing_fields: Vec::new(),
            global_rank: Some(1),
            published_at_ms: now - 1000,
        }],
        current_prices: prices,
        source_coverage: vec![SourceCoverageStatus {
            source_name: "sec_filings".to_owned(),
            checked_scope: "watched tickers".to_owned(),
            last_success_ms: Some(now - 500),
            required: true,
            stale_after_ms: Some(86_400_000),
            gap_reason: None,
        }],
        ..TodayReviewInput::default()
    };

    let queue = build_today_review_queue(&paths, &input)?;
    assert_eq!(queue.pending_items.len(), 2);
    // OperatingChange MUST precede PlanDueOrPriceReached.
    assert_eq!(
        queue.pending_items[0].category,
        ReviewCategory::OperatingChange
    );
    assert_eq!(
        queue.pending_items[1].category,
        ReviewCategory::PlanDueOrPriceReached
    );
    assert!(queue.pending_items[0].plan_paused_for_review);
    assert!(queue.pending_items[1].plan_paused_for_review);

    // Durable helper flags the valuation plan with needs_review = true without mutating v1.
    let paused_ver = pause_valuation_plan_for_review(
        &paths,
        "QINGHE",
        "Maintenance CapEx undermines conservative scenario",
    )?
    .context("expected paused plan version")?;
    assert_eq!(paused_ver.version, 2);
    assert!(paused_ver.waiting_plan.needs_review);
    let trigger = valuation_plan::evaluate_plan_trigger(&paused_ver, Decimal::from(39), now)?;
    assert!(matches!(trigger, WaitingTrigger::PausedNeedsReview { .. }));

    let _ = fs::remove_dir_all(&paths.repo_root);
    Ok(())
}

#[test]
fn scoped_query_surfaces_rank_201_filing_and_dedups_until_revision_or_version_bump() -> Result<()> {
    let paths = temp_ws("rank-201-dedup");
    let _ = seed_qinghe_plan(&paths)?;
    let now = 2_000_000_000_000u64;

    // Build 250 global filings; the ONLY relevant QINGHE filing is at global index 200 (rank #201).
    let mut filings = Vec::with_capacity(250);
    for idx in 1..=250usize {
        let is_target = idx == 201;
        filings.push(ReviewFilingSignal {
            ticker: if is_target {
                "QINGHE".to_owned()
            } else {
                format!("OTH{idx}")
            },
            source_id: format!("8-K-{idx}"),
            source_revision: "rev1".to_owned(),
            headline: if is_target {
                "Sole relevant QINGHE filing at global rank #201".to_owned()
            } else {
                format!("Unrelated filing #{idx}")
            },
            new_evidence: "Evidence body".to_owned(),
            prior_assumption: Some("Prior assumption".to_owned()),
            undermines_assumption: true,
            missing_fields: Vec::new(),
            global_rank: Some(idx),
            published_at_ms: now - 1000,
        });
    }
    // Duplicate the target filing to verify deduplication on repeated syncs.
    let dup = filings[200].clone();
    filings.push(dup);

    let mut prices = BTreeMap::new();
    prices.insert("QINGHE".to_owned(), Decimal::from(80));
    let input = TodayReviewInput {
        now_ms: now,
        scoped_tickers: vec!["QINGHE".to_owned()],
        corpus_filings: filings.clone(),
        page_offset: 0,
        page_limit: Some(20), // Small page limit AFTER scoping must still include rank #201!
        current_prices: prices,
        source_coverage: vec![SourceCoverageStatus {
            source_name: "sec_filings".to_owned(),
            checked_scope: "QINGHE".to_owned(),
            last_success_ms: Some(now - 100),
            required: true,
            stale_after_ms: Some(86_400_000),
            gap_reason: None,
        }],
        ..TodayReviewInput::default()
    };

    let q1 = build_today_review_queue(&paths, &input)?;
    assert_eq!(q1.pending_items.len(), 1);
    assert_eq!(q1.pending_items[0].ticker, "QINGHE");
    assert_eq!(q1.pending_items[0].source_id, "8-K-201");
    let first_key = q1.pending_items[0].item_key.clone();

    // Resolve the item -> persists across reload; re-syncing same revision stays resolved.
    let _ = resolve_today_review_item_in_queue(
        &paths,
        &q1,
        &first_key,
        "QINGHE",
        ReviewResolution::WaitNextFiling {
            reason: "Wait for Q2 footnote breakdown".to_owned(),
        },
        "Checked footnote 12",
    )?;
    let q2 = build_today_review_queue(&paths, &input)?;
    assert!(q2.pending_items.is_empty());
    assert_eq!(q2.resolved_items.len(), 1);
    assert!(matches!(
        q2.quiet_state,
        TodayQuietState::AllQuietVerified { .. }
    ));

    // Amended filing (source_revision changes to rev2) MUST produce a fresh pending item.
    let mut amended_input = input.clone();
    amended_input.corpus_filings[200].source_revision = "rev2".to_owned();
    amended_input.corpus_filings.pop();
    let q3 = build_today_review_queue(&paths, &amended_input)?;
    assert_eq!(q3.pending_items.len(), 1);
    assert_ne!(q3.pending_items[0].item_key, first_key);
    assert_eq!(q3.pending_items[0].source_revision, "rev2");

    // Bumping valuation plan version on original revision ALSO produces a fresh pending item.
    let _ = pause_valuation_plan_for_review(&paths, "QINGHE", "Re-check after revision")?;
    let q4 = build_today_review_queue(&paths, &input)?;
    assert!(
        q4.pending_items
            .iter()
            .any(|i| i.source_id == "8-K-201" && i.plan_version == 2 && i.item_key != first_key)
    );

    let _ = fs::remove_dir_all(&paths.repo_root);
    Ok(())
}

#[test]
fn incomplete_or_stale_coverage_never_claims_all_quiet() -> Result<()> {
    let paths = temp_ws("honest-quiet");
    let now = 2_000_000_000_000u64;

    let input = TodayReviewInput {
        now_ms: now,
        scoped_tickers: vec!["COST".to_owned()],
        source_coverage: vec![
            SourceCoverageStatus {
                source_name: "sec_filings".to_owned(),
                checked_scope: "COST".to_owned(),
                last_success_ms: Some(now - 1_000),
                required: true,
                stale_after_ms: Some(86_400_000),
                gap_reason: None,
            },
            SourceCoverageStatus {
                source_name: "market_prices".to_owned(),
                checked_scope: "COST".to_owned(),
                last_success_ms: None,
                required: true,
                stale_after_ms: Some(86_400_000),
                gap_reason: Some("Yahoo quote feed timed out".to_owned()),
            },
        ],
        ..TodayReviewInput::default()
    };

    let queue = build_today_review_queue(&paths, &input)?;
    match &queue.quiet_state {
        TodayQuietState::CoverageIncomplete {
            missing_or_stale_sources,
        } => {
            assert_eq!(missing_or_stale_sources.len(), 1);
            assert!(missing_or_stale_sources[0].contains("market_prices"));
        }
        other => bail!("expected CoverageIncomplete, got {other:?}"),
    }

    let _ = fs::remove_dir_all(&paths.repo_root);
    Ok(())
}

#[test]
fn enforces_immutable_resolutions_missing_quote_gap_and_per_ticker_sync_coverage() -> Result<()> {
    let paths = temp_ws("codex-hardening");
    let _ = seed_qinghe_plan(&paths)?;
    let now = 2_000_000_000_000u64;

    // 1. Active waiting plan without usable quote must emit DataGapOrStale and never AllQuietVerified.
    let no_quote = build_today_review_queue(
        &paths,
        &TodayReviewInput {
            now_ms: now,
            scoped_tickers: vec!["QINGHE".to_owned()],
            source_coverage: vec![SourceCoverageStatus {
                source_name: "sec_filings".to_owned(),
                checked_scope: "QINGHE".to_owned(),
                last_success_ms: Some(now - 1_000),
                required: true,
                stale_after_ms: Some(86_400_000),
                gap_reason: None,
            }],
            ..TodayReviewInput::default()
        },
    )?;
    assert!(matches!(
        no_quote.quiet_state,
        TodayQuietState::CoverageIncomplete { .. }
    ));
    assert!(
        no_quote
            .pending_items
            .iter()
            .any(|i| i.category == ReviewCategory::DataGapOrStale && i.ticker == "QINGHE")
    );

    // 2. Pure data/price gaps cannot be resolved with investment Reject, and resolutions are
    //    immutable: identical retry is idempotent, conflicting overwrite fails.
    let key = no_quote
        .pending_items
        .iter()
        .find(|i| i.category == ReviewCategory::DataGapOrStale && i.ticker == "QINGHE")
        .context("expected QINGHE price gap item")?
        .item_key
        .clone();
    let resolve = |res, note| {
        resolve_today_review_item_in_queue(&paths, &no_quote, &key, "QINGHE", res, note)
    };
    assert!(resolve(ReviewResolution::Reject, "gap").is_err());
    let first = resolve(ReviewResolution::Maintain, "Acknowledged")?;
    let retry = resolve(ReviewResolution::Maintain, "Acknowledged")?;
    assert_eq!(first.resolved_at_ms, retry.resolved_at_ms);
    let wait_res = ReviewResolution::WaitNextFiling {
        reason: "Changed".to_owned(),
    };
    assert!(resolve(wait_res, "Changed").is_err());
    let ledger = load_today_review_ledger(&paths)?;
    assert_eq!(ledger.resolution_history.len(), 1);
    assert_eq!(
        ledger.resolution_history[0].resolution,
        ReviewResolution::Maintain
    );

    // 3. Per-ticker failed sync + missing L1 filing index never claims AllQuietVerified.
    write_json_atomic(
        &paths.sync_status_path(),
        &SyncStatusFile {
            schema_version: 1,
            synced_at_ms: now - 1_000,
            benchmark_ok: true,
            benchmark_error: None,
            tickers: vec![crate::model::SyncTickerStatus {
                ticker: "QINGHE".to_owned(),
                financials_ok: false,
                price_ok: true,
                error: Some("SEC 429 rate limited".to_owned()),
            }],
        },
    )?;
    let ws_queue = build_today_review_from_workspace(&paths, now)?;
    match ws_queue.quiet_state {
        TodayQuietState::CoverageIncomplete {
            missing_or_stale_sources,
        } => {
            assert!(
                missing_or_stale_sources
                    .iter()
                    .any(|s| s.contains("QINGHE"))
            );
            assert!(
                missing_or_stale_sources
                    .iter()
                    .any(|s| s.contains("sec_filing_events"))
            );
        }
        other => bail!("expected CoverageIncomplete, got {other:?}"),
    }

    let _ = fs::remove_dir_all(&paths.repo_root);
    Ok(())
}

#[test]
fn workspace_adapter_surfaces_sec_edgar_10k_events_and_requires_sec_watermark() -> Result<()> {
    let paths = temp_ws("l1-sec-events");
    let plan_v1 = seed_qinghe_plan(&paths)?;
    let now = plan_v1.created_at_ms + 10_000;

    // Seed an L1 DuckDB with a real `sec_edgar` `10-K` filing event.
    let db = crate::lake::LakeDb::open(&paths)?;
    db.ensure_l1_schema(&paths)?;
    db.upsert_events(&[crate::lake_l1::LakeEventRow {
        event_id: "sec:0000123456:0000123456-26-000001".to_owned(),
        source: "sec_edgar".to_owned(),
        cik: Some("0000123456".to_owned()),
        ticker: Some("QINGHE".to_owned()),
        event_type: "10-K".to_owned(),
        occurred_at_ms: plan_v1.created_at_ms + 5_000,
        filing_date: Some("2026-03-01".to_owned()),
        title: "QINGHE FY2025 10-K".to_owned(),
        summary: "New annual report filed after plan creation".to_owned(),
        url: "https://www.sec.gov/Archives/edgar/data/123456/10k-2025.htm".to_owned(),
        metadata_json: "{}".to_owned(),
        processed_mask: 0,
    }])?;
    drop(db);

    let queue = build_today_review_from_workspace(&paths, now)?;
    // Uncompared SEC filing MUST surface as NeedsVerification (not falsely auto-pausing).
    let newer = queue
        .pending_items
        .iter()
        .find(|i| i.source_id == "sec:0000123456:0000123456-26-000001")
        .context("expected newer 10-K review item")?;
    assert_eq!(newer.category, ReviewCategory::DataGapOrStale);
    assert!(matches!(
        newer.condition_outcome,
        ConditionCheckOutcome::NeedsVerification { .. }
    ));

    // Ordinary plan edit (e.g., adjusting willing_price in v2) MUST NOT hide the unresolved filing.
    let _ = valuation_plan::save_valuation_plan(
        &paths,
        &SaveValuationPlanRequest {
            ticker: "QINGHE".to_owned(),
            expected_version: 1,
            scenarios: plan_v1.scenarios.iter().map(|s| s.input.clone()).collect(),
            waiting_plan: OwnerWaitingPlan {
                willing_price: Some(Decimal::from(38)),
                ..plan_v1.waiting_plan.clone()
            },
            formula_description: None,
        },
    )?;
    let queue_after_edit = build_today_review_from_workspace(&paths, now + 10_000)?;
    assert!(
        queue_after_edit
            .pending_items
            .iter()
            .any(|i| i.source_id == "sec:0000123456:0000123456-26-000001")
    );

    // And without per-ticker SEC verification, `sec_filing_events` coverage MUST remain incomplete.
    let sec_cov = queue_after_edit
        .checked_sources
        .iter()
        .find(|s| s.source_name == "sec_filing_events")
        .context("expected sec_filing_events coverage entry")?;
    assert!(sec_cov.gap_reason.is_some());

    let _ = fs::remove_dir_all(&paths.repo_root);
    Ok(())
}

#[test]
fn audit_rejects_wrong_ticker_or_fabricated_key_and_pauses_plan_on_reject() -> Result<()> {
    let paths = temp_ws("audit-02");
    let _ = seed_qinghe_plan(&paths)?;
    let now = 2_000_000_000_000u64;

    let mut prices = BTreeMap::new();
    prices.insert("QINGHE".to_owned(), Decimal::from(39));
    let queue = build_today_review_queue(
        &paths,
        &TodayReviewInput {
            now_ms: now,
            scoped_tickers: vec!["QINGHE".to_owned()],
            current_prices: prices,
            source_coverage: vec![SourceCoverageStatus {
                source_name: "sec_filings".to_owned(),
                checked_scope: "QINGHE".to_owned(),
                last_success_ms: Some(now - 500),
                required: true,
                stale_after_ms: Some(86_400_000),
                gap_reason: None,
            }],
            ..TodayReviewInput::default()
        },
    )?;
    let price_item = queue
        .pending_items
        .iter()
        .find(|i| i.category == ReviewCategory::PlanDueOrPriceReached && i.ticker == "QINGHE")
        .context("expected QINGHE price-reached item")?;

    // 1. OTHER attempting to resolve QINGHE's item MUST fail; QINGHE's item stays pending.
    let wrong_ticker = resolve_today_review_item_in_queue(
        &paths,
        &queue,
        &price_item.item_key,
        "OTHER",
        ReviewResolution::Maintain,
        "cross-company hijack attempt",
    );
    assert!(wrong_ticker.is_err());
    assert!(
        !load_today_review_ledger(&paths)?
            .resolutions
            .contains_key(&price_item.item_key)
    );

    // 2. Fabricated non-existent item_key MUST fail (both via workspace API and queue API).
    assert!(
        resolve_today_review_item(
            &paths,
            "operating_change:QINGHE:fabricated-filing:rev1:jv0:pv1",
            "QINGHE",
            ReviewResolution::Maintain,
            "fake item",
        )
        .is_err()
    );
    assert!(
        resolve_today_review_item(
            &paths,
            "not-even-a-valid-key",
            "QINGHE",
            ReviewResolution::Maintain,
            "malformed key",
        )
        .is_err()
    );

    // 3. Rejecting QINGHE's price-reached item with the right ticker MUST durably pause the
    //    active valuation plan so price 39 returns PausedNeedsReview instead of Triggered.
    let resolved = resolve_today_review_item_in_queue(
        &paths,
        &queue,
        &price_item.item_key,
        "QINGHE",
        ReviewResolution::Reject,
        "Store economics deteriorated",
    )?;
    assert_eq!(resolved.resolution, ReviewResolution::Reject);

    let history = valuation_plan::load_valuation_history(&paths, "QINGHE")?
        .context("expected QINGHE valuation history")?;
    let latest = history.versions.last().context("expected latest version")?;
    assert_eq!(latest.version, 2);
    assert!(latest.waiting_plan.needs_review);
    let trigger = valuation_plan::evaluate_plan_trigger(latest, Decimal::from(39), now)?;
    assert!(matches!(trigger, WaitingTrigger::PausedNeedsReview { .. }));

    // 4. Stale rejection targeting an older plan version must fail with version conflict and not
    //    pause a newer plan version saved concurrently.
    let stale_paths = temp_ws("audit-02-stale-reject");
    let v1 = seed_qinghe_plan(&stale_paths)?;
    let mut stale_prices = BTreeMap::new();
    stale_prices.insert("QINGHE".to_owned(), Decimal::from(39));
    let stale_q = build_today_review_queue(
        &stale_paths,
        &TodayReviewInput {
            now_ms: now,
            scoped_tickers: vec!["QINGHE".to_owned()],
            current_prices: stale_prices,
            ..TodayReviewInput::default()
        },
    )?;
    let stale_item = stale_q
        .pending_items
        .iter()
        .find(|i| i.category == ReviewCategory::PlanDueOrPriceReached)
        .context("expected stale plan item")?;
    // Concurrently save plan v2 (still active, needs_review = false).
    let _ = valuation_plan::save_valuation_plan(
        &stale_paths,
        &SaveValuationPlanRequest {
            ticker: "QINGHE".to_owned(),
            expected_version: 1,
            scenarios: v1.scenarios.iter().map(|s| s.input.clone()).collect(),
            waiting_plan: OwnerWaitingPlan {
                willing_price: Some(Decimal::from(38)),
                ..v1.waiting_plan.clone()
            },
            formula_description: None,
        },
    )?;
    assert!(
        resolve_today_review_item_in_queue(
            &stale_paths,
            &stale_q,
            &stale_item.item_key,
            "QINGHE",
            ReviewResolution::Reject,
            "stale v1 reject",
        )
        .is_err()
    );
    let current_v2 = valuation_plan::load_valuation_history(&stale_paths, "QINGHE")?
        .context("expected v2 history")?;
    assert_eq!(current_v2.current_version, 2);
    assert!(
        !current_v2
            .versions
            .last()
            .context("expected v2")?
            .waiting_plan
            .needs_review
    );
    let _ = fs::remove_dir_all(&stale_paths.repo_root);

    // 5. Interrupted rejection (ledger + pending_plan_pauses written, process died before plan
    //    pause ran) recovers cleanly on retry without losing the rejection audit record.
    let crash_paths = temp_ws("audit-02-crash-recover");
    let _ = seed_qinghe_plan(&crash_paths)?;
    let crash_key = "plan_due:QINGHE:willing_price:ep1:jv0:pv1";
    let mut partial = TodayReviewLedger::default();
    let rec = ReviewResolutionRecord {
        item_key: crash_key.to_owned(),
        ticker: "QINGHE".to_owned(),
        resolution: ReviewResolution::Reject,
        note: "crash before pause".to_owned(),
        resolved_at_ms: now,
        observed_price: Some(Decimal::from(39)),
        revised_understanding_version: None,
        revised_valuation_plan_version: None,
        wait_condition: None,
    };
    partial
        .resolutions
        .insert(crash_key.to_owned(), rec.clone());
    partial.resolution_history.push(rec);
    partial.pending_plan_pauses.insert(
        crash_key.to_owned(),
        PendingPlanPause {
            ticker: "QINGHE".to_owned(),
            expected_plan_version: 1,
            reason: "Owner rejected review item: crash before pause".to_owned(),
        },
    );
    write_json_atomic(&today_reviews_path(&crash_paths), &partial)?;
    // Reopening the workspace (`build_today_review_from_workspace`) MUST automatically replay
    // the pending pause intent without requiring a manual retry of `resolve_today_review_item`.
    let _ = build_today_review_from_workspace(&crash_paths, now + 1_000)?;
    let after_ledger = load_today_review_ledger(&crash_paths)?;
    assert!(after_ledger.pending_plan_pauses.is_empty());
    assert!(after_ledger.resolutions.contains_key(crash_key));
    let after_plan = valuation_plan::load_valuation_history(&crash_paths, "QINGHE")?
        .context("expected paused QINGHE plan")?;
    assert_eq!(after_plan.current_version, 2);
    assert!(
        after_plan
            .versions
            .last()
            .context("expected v2")?
            .waiting_plan
            .needs_review
    );
    let _ = fs::remove_dir_all(&crash_paths.repo_root);

    let _ = fs::remove_dir_all(&paths.repo_root);
    Ok(())
}

fn seed_confirmed_qhms_and_plan(paths: &WorkspacePaths) -> Result<()> {
    let confirmed = understanding::confirm_understanding(
        paths,
        &understanding::ConfirmUnderstandingRequest {
            ticker: "QHMS".to_owned(),
            expected_version: 0,
            origin: understanding::JudgmentOrigin::HumanDirect,
            understanding: understanding::UnderstandingLevel::Understood,
            willing_to_own: understanding::OwnershipWillingness::Yes,
            notes: understanding::SixQuestionNotes {
                how_it_makes_money: "Membership fees + curated private-label staples".to_owned(),
                why_customers_stay: "High member renewal and scale purchasing".to_owned(),
                why_competitors_cant_replace: "Direct sourcing scale".to_owned(),
                where_cash_goes: "Disciplined store openings".to_owned(),
                management_trust: "Long-term operator".to_owned(),
                falsification_facts: vec![
                    "Old-member renewal drops 2 consecutive periods".to_owned(),
                ],
                ..understanding::SixQuestionNotes::default()
            },
            change_summary: "Initial confirmed understanding".to_owned(),
            evidence_snapshot_id: None,
        },
    )?;
    assert_eq!(confirmed.current_version, 1);

    let plan = valuation_plan::save_valuation_plan(
        paths,
        &SaveValuationPlanRequest {
            ticker: "QHMS".to_owned(),
            expected_version: 0,
            scenarios: vec![ValuationScenarioInput {
                label: "conservative".to_owned(),
                per_share_owner_earnings: Some(Decimal::from(3)),
                multiple: Some(Decimal::from(15)),
                assumptions_source: "FY2025 10-K".to_owned(),
                maintenance_capex_note: None,
            }],
            waiting_plan: OwnerWaitingPlan {
                willing_price: Some(Decimal::from(40)),
                alert_price: Some(Decimal::from(42)),
                waiting_reason: "Wait for 40, alert at 42".to_owned(),
                linked_judgment_version: Some(confirmed.current_version),
                ..OwnerWaitingPlan::default()
            },
            formula_description: None,
        },
    )?;
    assert_eq!(plan.version, 1);
    Ok(())
}

#[test]
fn audit_04_price_reentry_draft_isolation_and_independent_alert_price() -> Result<()> {
    let paths = temp_ws("audit-04-price-episodes");
    seed_confirmed_qhms_and_plan(&paths)?;
    let now = 2_000_000_000_000u64;

    let queue_at_price =
        |price: i64, ts: u64, filings: Vec<ReviewFilingSignal>| -> Result<TodayReviewQueue> {
            let mut prices = BTreeMap::new();
            prices.insert("QHMS".to_owned(), Decimal::from(price));
            build_today_review_queue(
                &paths,
                &TodayReviewInput {
                    now_ms: ts,
                    scoped_tickers: vec!["QHMS".to_owned()],
                    current_prices: prices,
                    corpus_filings: filings,
                    ..TodayReviewInput::default()
                },
            )
        };

    // 1. Bug C: price 41 (between willing 40 and alert 42) surfaces an independent `alert_price`
    //    item without conflating it with `willing_price`.
    let q_alert = queue_at_price(41, now, Vec::new())?;
    assert!(!q_alert.plan_statuses["QHMS"].investment_eligible);
    assert_eq!(q_alert.pending_items.len(), 1);
    let alert_item = q_alert
        .pending_items
        .iter()
        .find(|i| i.category == ReviewCategory::PlanDueOrPriceReached)
        .context("expected independent alert_price item at 41")?;
    assert_eq!(alert_item.source_id, "alert_price");
    assert_eq!(alert_item.source_revision, "ep1");
    assert_eq!(alert_item.item_key, "plan_due:QHMS:alert_price:ep1:jv1:pv1");
    assert_eq!(
        alert_item
            .price_vs_willing
            .as_ref()
            .map(|p| p.trigger_state.as_str()),
        Some("alert_reached")
    );
    assert!(alert_item.headline.contains("41 <= 42"));
    let _ = resolve_today_review_item_in_queue(
        &paths,
        &q_alert,
        &alert_item.item_key,
        "QHMS",
        ReviewResolution::Maintain,
        "noted early alert at 41",
    )?;

    // 2. Bug A: first drop to 39 opens willing_price episode 1; resolving Maintain preserves
    //    observed_price = 39 in audit history.
    let q_39 = queue_at_price(39, now + 1_000, Vec::new())?;
    assert!(q_39.plan_statuses["QHMS"].investment_eligible);
    assert_eq!(q_39.pending_items.len(), 1);
    let item_39 = q_39
        .pending_items
        .iter()
        .find(|i| i.source_id == "willing_price")
        .context("expected willing_price ep1 at 39")?;
    assert_eq!(item_39.source_revision, "ep1");
    assert_eq!(item_39.item_key, "plan_due:QHMS:willing_price:ep1:jv1:pv1");
    assert_eq!(
        item_39.price_vs_willing.as_ref().map(|p| p.current_price),
        Some(Decimal::from(39))
    );
    let rec_39 = resolve_today_review_item_in_queue(
        &paths,
        &q_39,
        &item_39.item_key,
        "QHMS",
        ReviewResolution::Maintain,
        "hold at 39",
    )?;
    assert_eq!(rec_39.observed_price, Some(Decimal::from(39)));

    // Repeated sync at 39 stays resolved (deduplicated).
    let q_39_repeat = queue_at_price(39, now + 2_000, Vec::new())?;
    assert!(
        q_39_repeat
            .pending_items
            .iter()
            .all(|i| i.category != ReviewCategory::PlanDueOrPriceReached)
    );
    assert!(
        q_39_repeat
            .resolved_items
            .iter()
            .any(|i| i.item_key == item_39.item_key)
    );

    // Price rises to 45 (above willing 40 and alert 42) -> closes active episodes.
    let q_45 = queue_at_price(45, now + 3_000, Vec::new())?;
    assert!(matches!(
        q_45.plan_statuses["QHMS"].trigger,
        WaitingTrigger::Waiting { .. }
    ));
    assert!(
        q_45.pending_items
            .iter()
            .all(|i| i.category != ReviewCategory::PlanDueOrPriceReached)
    );
    let mid_ledger = load_today_review_ledger(&paths)?;
    let ep_after_45 = mid_ledger
        .price_episodes
        .get("QHMS:pv1:willing_price")
        .context("expected durable willing_price episode state")?;
    assert_eq!(ep_after_45.episode_seq, 1);
    assert!(!ep_after_45.currently_triggered);
    assert_eq!(ep_after_45.last_observed_price, Decimal::from(45));

    // Price drops again to 38 -> opens NEW episode 2 (`ep2`) with observed price 38,
    // NEVER silently reusing the resolved 39 decision!
    let q_38 = queue_at_price(38, now + 4_000, Vec::new())?;
    assert!(q_38.plan_statuses["QHMS"].investment_eligible);
    let item_38 = q_38
        .pending_items
        .iter()
        .find(|i| i.source_id == "willing_price")
        .context("expected fresh willing_price ep2 at 38")?;
    assert_eq!(item_38.source_revision, "ep2");
    assert_eq!(item_38.item_key, "plan_due:QHMS:willing_price:ep2:jv1:pv1");
    assert_ne!(item_38.item_key, item_39.item_key);
    assert_eq!(
        item_38.price_vs_willing.as_ref().map(|p| p.current_price),
        Some(Decimal::from(38))
    );

    let rec_38 = resolve_today_review_item_in_queue(
        &paths,
        &q_38,
        &item_38.item_key,
        "QHMS",
        ReviewResolution::Maintain,
        "re-evaluated at 38",
    )?;
    assert_eq!(rec_38.observed_price, Some(Decimal::from(38)));
    // Prior 39 resolution audit remains untouched with observed_price = 39.
    let audit_ledger = load_today_review_ledger(&paths)?;
    assert_eq!(
        audit_ledger
            .resolutions
            .get(&item_39.item_key)
            .and_then(|r| r.observed_price),
        Some(Decimal::from(39))
    );

    // 3. Bug B: saving an unconfirmed understanding draft advances `record.current_version`
    //    but MUST NOT change `judgment_version` or re-trigger resolved price/operating items!
    let op_filing = vec![ReviewFilingSignal {
        ticker: "QHMS".to_owned(),
        source_id: "10-Q-2026Q1".to_owned(),
        source_revision: "rev1".to_owned(),
        headline: "CapEx guidance slightly higher".to_owned(),
        new_evidence: "Store remodels up 5%".to_owned(),
        prior_assumption: Some("Flat maintenance CapEx".to_owned()),
        undermines_assumption: true,
        missing_fields: Vec::new(),
        global_rank: Some(1),
        published_at_ms: now + 4_500,
    }];
    let q_op = queue_at_price(38, now + 5_000, op_filing.clone())?;
    assert!(!q_op.plan_statuses["QHMS"].investment_eligible);
    let op_item = q_op
        .pending_items
        .iter()
        .find(|i| i.category == ReviewCategory::OperatingChange)
        .context("expected operating change item")?;
    assert_eq!(op_item.judgment_version, 1);
    let _ = resolve_today_review_item_in_queue(
        &paths,
        &q_op,
        &op_item.item_key,
        "QHMS",
        ReviewResolution::Maintain,
        "within tolerance",
    )?;

    let draft = understanding::save_understanding_draft(
        &paths,
        &understanding::DraftUnderstandingRequest {
            ticker: "QHMS".to_owned(),
            expected_version: 1,
            origin: understanding::JudgmentOrigin::HumanDirect,
            understanding: understanding::UnderstandingLevel::Understood,
            willing_to_own: understanding::OwnershipWillingness::Yes,
            notes: understanding::SixQuestionNotes {
                how_it_makes_money: "Draft refinement while reading Q1".to_owned(),
                ..understanding::SixQuestionNotes::default()
            },
            change_summary: "Unconfirmed working draft".to_owned(),
        },
    )?;
    assert_eq!(draft.current_version, 2);

    let q_after_draft = queue_at_price(38, now + 6_000, op_filing)?;
    assert!(
        q_after_draft
            .pending_items
            .iter()
            .all(|i| i.category != ReviewCategory::PlanDueOrPriceReached),
        "unconfirmed draft edit must NOT re-trigger resolved price alert"
    );
    assert!(
        q_after_draft
            .pending_items
            .iter()
            .all(|i| i.category != ReviewCategory::OperatingChange),
        "unconfirmed draft edit must NOT re-trigger resolved operating change"
    );
    assert!(
        q_after_draft
            .resolved_items
            .iter()
            .any(|i| i.item_key == item_38.item_key)
    );

    // 4. Bug C re-entry: after 45 closed alert_price ep1, returning to 41 opens alert_price ep2.
    let q_alert_2 = queue_at_price(41, now + 7_000, Vec::new())?;
    let alert_item_2 = q_alert_2
        .pending_items
        .iter()
        .find(|i| i.source_id == "alert_price")
        .context("expected fresh alert_price ep2 at 41 after crossing 45")?;
    assert_eq!(alert_item_2.source_revision, "ep2");
    assert_eq!(
        alert_item_2.item_key,
        "plan_due:QHMS:alert_price:ep2:jv1:pv1"
    );

    let _ = fs::remove_dir_all(&paths.repo_root);
    Ok(())
}

#[test]
fn audit_04_revocation_advances_jv_and_legacy_ep1_resolution_migrates() -> Result<()> {
    let now = 2_000_000_000_000u64;

    // 1. Revoking understanding advances committed judgment version (must NOT fall back to jv0
    //    and silently match a pre-confirmation jv0:pv0 filing resolution).
    let rev_paths = temp_ws("audit-04-revoke-jv");
    let filing = vec![ReviewFilingSignal {
        ticker: "ACME".to_owned(),
        source_id: "10-K-2026".to_owned(),
        source_revision: "rev1".to_owned(),
        headline: "Margin pressure in core segment".to_owned(),
        new_evidence: "Gross margin fell 200bps".to_owned(),
        prior_assumption: Some("Stable margins".to_owned()),
        undermines_assumption: true,
        missing_fields: Vec::new(),
        global_rank: Some(1),
        published_at_ms: now,
    }];
    let q0 = build_today_review_queue(
        &rev_paths,
        &TodayReviewInput {
            now_ms: now,
            scoped_tickers: vec!["ACME".to_owned()],
            corpus_filings: filing.clone(),
            ..TodayReviewInput::default()
        },
    )?;
    let f0 = q0
        .pending_items
        .iter()
        .find(|i| i.category == ReviewCategory::OperatingChange)
        .context("expected pre-confirmation filing at jv0")?;
    assert_eq!(f0.judgment_version, 0);
    let _ = resolve_today_review_item_in_queue(
        &rev_paths,
        &q0,
        &f0.item_key,
        "ACME",
        ReviewResolution::Maintain,
        "acknowledged pre-confirmation",
    )?;
    let _ = understanding::confirm_understanding(
        &rev_paths,
        &understanding::ConfirmUnderstandingRequest {
            ticker: "ACME".to_owned(),
            expected_version: 0,
            origin: understanding::JudgmentOrigin::HumanDirect,
            understanding: understanding::UnderstandingLevel::Understood,
            willing_to_own: understanding::OwnershipWillingness::Yes,
            notes: understanding::SixQuestionNotes {
                how_it_makes_money: "Widgets".to_owned(),
                why_customers_stay: "Switching costs".to_owned(),
                why_competitors_cant_replace: "Scale".to_owned(),
                where_cash_goes: "Buybacks".to_owned(),
                management_trust: "Aligned".to_owned(),
                falsification_facts: vec!["Gross margin < 30%".to_owned()],
                ..understanding::SixQuestionNotes::default()
            },
            change_summary: "Initial confirm".to_owned(),
            evidence_snapshot_id: None,
        },
    )?;
    let revoked = understanding::revoke_understanding(
        &rev_paths,
        "ACME",
        1,
        understanding::JudgmentOrigin::HumanDirect,
        "No longer confident in margin durability",
    )?;
    assert_eq!(revoked.current_version, 2);

    let q_revoked = build_today_review_queue(
        &rev_paths,
        &TodayReviewInput {
            now_ms: now + 1_000,
            scoped_tickers: vec!["ACME".to_owned()],
            corpus_filings: filing,
            ..TodayReviewInput::default()
        },
    )?;
    let f_revoked = q_revoked
        .pending_items
        .iter()
        .find(|i| i.category == ReviewCategory::OperatingChange)
        .context("expected filing to stay pending after revocation instead of matching jv0")?;
    assert_eq!(f_revoked.judgment_version, 2);
    assert_ne!(f_revoked.item_key, f0.item_key);
    let _ = fs::remove_dir_all(&rev_paths.repo_root);

    // 2. Pre-upgrade legacy `valuation_plan:price_reached` resolution stays resolved for ep1
    //    while price remains below willing, but recovery (45) + re-entry (38) opens fresh ep2!
    let mig_paths = temp_ws("audit-04-legacy-ep1");
    seed_confirmed_qhms_and_plan(&mig_paths)?;
    let legacy_key = "plan_due:QHMS:valuation_plan:price_reached:jv1:pv1";
    let mut legacy_ledger = TodayReviewLedger::default();
    let legacy_rec = ReviewResolutionRecord {
        item_key: legacy_key.to_owned(),
        ticker: "QHMS".to_owned(),
        resolution: ReviewResolution::Maintain,
        note: "resolved before upgrade".to_owned(),
        resolved_at_ms: now,
        observed_price: None,
        revised_understanding_version: None,
        revised_valuation_plan_version: None,
        wait_condition: None,
    };
    legacy_ledger
        .resolutions
        .insert(legacy_key.to_owned(), legacy_rec.clone());
    legacy_ledger.resolution_history.push(legacy_rec);
    write_json_atomic(&today_reviews_path(&mig_paths), &legacy_ledger)?;

    let run_mig = |price: i64, ts: u64| -> Result<TodayReviewQueue> {
        let mut prices = BTreeMap::new();
        prices.insert("QHMS".to_owned(), Decimal::from(price));
        build_today_review_queue(
            &mig_paths,
            &TodayReviewInput {
                now_ms: ts,
                scoped_tickers: vec!["QHMS".to_owned()],
                current_prices: prices,
                ..TodayReviewInput::default()
            },
        )
    };
    let q_mig_39 = run_mig(39, now + 1_000)?;
    assert!(
        q_mig_39
            .pending_items
            .iter()
            .all(|i| i.category != ReviewCategory::PlanDueOrPriceReached),
        "legacy price_reached resolution must carry into ep1 without spurious re-trigger"
    );
    assert!(
        q_mig_39
            .resolved_items
            .iter()
            .any(|i| i.item_key == "plan_due:QHMS:willing_price:ep1:jv1:pv1")
    );

    let _ = run_mig(45, now + 2_000)?;
    let q_mig_38 = run_mig(38, now + 3_000)?;
    let fresh_ep2 = q_mig_38
        .pending_items
        .iter()
        .find(|i| i.source_id == "willing_price")
        .context("expected fresh pending ep2 after 45 -> 38 re-entry")?;
    assert_eq!(fresh_ep2.source_revision, "ep2");
    assert_eq!(
        fresh_ep2.item_key,
        "plan_due:QHMS:willing_price:ep2:jv1:pv1"
    );

    let _ = fs::remove_dir_all(&mig_paths.repo_root);

    // 3. Upgraded workspace with legacy `price_reached` resolution where the FIRST post-upgrade
    //    observation is recovery (45 > 40) MUST record closed ep1 so a subsequent drop (38)
    //    opens fresh pending ep2 rather than silently inheriting the legacy resolution!
    let rec_first_paths = temp_ws("audit-04-legacy-recovery-first");
    seed_confirmed_qhms_and_plan(&rec_first_paths)?;
    write_json_atomic(&today_reviews_path(&rec_first_paths), &legacy_ledger)?;
    let run_rec_first = |price: i64, ts: u64| -> Result<TodayReviewQueue> {
        let mut prices = BTreeMap::new();
        prices.insert("QHMS".to_owned(), Decimal::from(price));
        build_today_review_queue(
            &rec_first_paths,
            &TodayReviewInput {
                now_ms: ts,
                scoped_tickers: vec!["QHMS".to_owned()],
                current_prices: prices,
                ..TodayReviewInput::default()
            },
        )
    };
    let _ = run_rec_first(45, now + 1_000)?;
    let q_reentry = run_rec_first(38, now + 2_000)?;
    let reentry_item = q_reentry
        .pending_items
        .iter()
        .find(|i| i.source_id == "willing_price")
        .context(
            "expected fresh pending ep2 when recovery 45 was first post-upgrade observation",
        )?;
    assert_eq!(reentry_item.source_revision, "ep2");
    assert_eq!(
        reentry_item.item_key,
        "plan_due:QHMS:willing_price:ep2:jv1:pv1"
    );
    let _ = fs::remove_dir_all(&rec_first_paths.repo_root);

    Ok(())
}

fn seed_n_watchlist_companies(paths: &WorkspacePaths, count: usize) -> Result<Vec<String>> {
    let mut tickers = Vec::with_capacity(count);
    let mut companies = Vec::with_capacity(count);
    for idx in 1..=count {
        let ticker = format!("CMP{idx:02}");
        companies.push(crate::model::CompanyEntry {
            ticker: ticker.clone(),
            name: format!("Company {idx:02} Inc."),
            bucket: crate::model::Bucket::Core,
            source: crate::model::DataSource::SecEdgar,
            cik: Some(format!("{idx:010}")),
            currency: "USD".to_owned(),
            circle: "Test Circle".to_owned(),
            too_hard_reason: None,
            assumptions: crate::model::ValuationAssumptions {
                multiple_low: Decimal::from(15),
                multiple_high: Decimal::from(20),
                target_return_pct: Decimal::from(15),
                expected_growth_pct: Decimal::from(8),
                strike_price_override: None,
            },
        });
        tickers.push(ticker);
    }
    write_json_atomic(
        &paths.watchlist_path(),
        &crate::model::WatchlistFile {
            schema_version: 1,
            benchmark_symbol: "SPY".to_owned(),
            default_target_return_pct: Decimal::from(15),
            companies,
        },
    )?;
    Ok(tickers)
}

#[test]
fn a3_per_company_coverage_15_of_15_reaches_all_quiet_verified() -> Result<()> {
    let paths = temp_ws("a3-15-of-15");
    let now = 2_000_000_000_000u64;
    let tickers = seed_n_watchlist_companies(&paths, 15)?;

    // Give CMP01 an active waiting plan (willing=40, price not reached) so DailyPrice coverage is
    // also required for CMP01.
    let _ = valuation_plan::save_valuation_plan(
        &paths,
        &SaveValuationPlanRequest {
            ticker: "CMP01".to_owned(),
            expected_version: 0,
            scenarios: vec![ValuationScenarioInput {
                label: "conservative".to_owned(),
                per_share_owner_earnings: Some(Decimal::from(3)),
                multiple: Some(Decimal::from(15)),
                assumptions_source: "FY2025 10-K".to_owned(),
                maintenance_capex_note: None,
            }],
            waiting_plan: OwnerWaitingPlan {
                willing_price: Some(Decimal::from(40)),
                alert_price: None,
                waiting_reason: "Wait for 40".to_owned(),
                ..OwnerWaitingPlan::default()
            },
            formula_description: None,
        },
    )?;
    let price_path = paths.price_path("CMP01");
    if let Some(parent) = price_path.parent() {
        fs::create_dir_all(parent)?;
    }
    write_json_atomic(
        &price_path,
        &crate::model::PriceSnapshot {
            schema_version: 1,
            symbol: "CMP01".to_owned(),
            currency: "USD".to_owned(),
            price: Decimal::from(55),
            previous_close: None,
            exchange: "NASDAQ".to_owned(),
            market_time_ms: Some(now),
            fetched_at_ms: now,
            source_url: "https://example.test/quote/CMP01".to_owned(),
        },
    )?;

    // Record Complete SecFilingEvents coverage for all 15 companies + DailyPrice for CMP01.
    for ticker in &tickers {
        let _ = record_company_coverage(
            &paths,
            CompanySourceCoverage {
                ticker: ticker.clone(),
                source: CoverageSource::SecFilingEvents,
                checked_through_date: "2033-05-18".to_owned(),
                checked_at_ms: now - 60_000,
                status: CompanyCoverageStatus::Complete,
            },
        )?;
    }
    let _ = record_company_coverage(
        &paths,
        CompanySourceCoverage {
            ticker: "CMP01".to_owned(),
            source: CoverageSource::DailyPrice,
            checked_through_date: "2033-05-18".to_owned(),
            checked_at_ms: now - 30_000,
            status: CompanyCoverageStatus::Complete,
        },
    )?;

    let queue = build_today_review_from_workspace(&paths, now)?;
    assert!(
        matches!(queue.quiet_state, TodayQuietState::AllQuietVerified { .. }),
        "expected AllQuietVerified, got {:?}",
        queue.quiet_state
    );
    assert!(queue.pending_items.is_empty());
    let summary = queue
        .company_coverage
        .as_ref()
        .context("expected company_coverage summary")?;
    assert_eq!(summary.checked_tickers.len(), 15);
    assert!(summary.missing_or_failed_tickers.is_empty());

    let _ = fs::remove_dir_all(&paths.repo_root);
    Ok(())
}

#[test]
fn a3_per_company_coverage_14_of_15_and_1_partial_failure_names_only_failed_company() -> Result<()>
{
    let paths = temp_ws("a3-14-of-15-partial");
    let now = 2_000_000_000_000u64;
    let tickers = seed_n_watchlist_companies(&paths, 15)?;

    for ticker in &tickers {
        let status = if ticker == "CMP07" {
            CompanyCoverageStatus::PartialFailure {
                reason: "SEC 429 rate limited".to_owned(),
            }
        } else {
            CompanyCoverageStatus::Complete
        };
        let _ = record_company_coverage(
            &paths,
            CompanySourceCoverage {
                ticker: ticker.clone(),
                source: CoverageSource::SecFilingEvents,
                checked_through_date: "2033-05-18".to_owned(),
                checked_at_ms: now - 60_000,
                status,
            },
        )?;
    }

    let queue = build_today_review_from_workspace(&paths, now)?;
    assert!(
        matches!(
            queue.quiet_state,
            TodayQuietState::CoverageIncomplete { .. }
        ),
        "expected CoverageIncomplete, got {:?}",
        queue.quiet_state
    );
    let summary = queue
        .company_coverage
        .as_ref()
        .context("expected company_coverage summary")?;
    assert_eq!(summary.checked_tickers.len(), 14);
    assert!(!summary.checked_tickers.contains(&"CMP07".to_owned()));
    assert_eq!(summary.missing_or_failed_tickers.len(), 1);
    let gap = &summary.missing_or_failed_tickers[0];
    assert_eq!(gap.ticker, "CMP07");
    assert_eq!(gap.source, CoverageSource::SecFilingEvents);
    assert!(gap.reason.contains("SEC 429 rate limited"));

    // SourceCoverageStatus gap must also name CMP07 and NOT blame any of the 14 complete tickers.
    let sec_cov = queue
        .checked_sources
        .iter()
        .find(|s| s.source_name == "sec_filing_events")
        .context("expected sec_filing_events source coverage")?;
    let note = sec_cov
        .gap_reason
        .as_deref()
        .context("expected gap_reason on sec_filing_events")?;
    assert!(note.contains("CMP07"));
    assert!(note.contains("SEC 429 rate limited"));
    assert!(!note.contains("CMP01"));
    assert!(!note.contains("CMP15"));

    let _ = fs::remove_dir_all(&paths.repo_root);
    Ok(())
}

#[test]
fn a3_per_company_coverage_survives_cache_cleanup_and_backup_restore() -> Result<()> {
    let paths = temp_ws("a3-durable-survives");
    let now = 2_000_000_000_000u64;
    let tickers = seed_n_watchlist_companies(&paths, 3)?;
    for ticker in &tickers {
        let _ = record_company_coverage(
            &paths,
            CompanySourceCoverage {
                ticker: ticker.clone(),
                source: CoverageSource::SecFilingEvents,
                checked_through_date: "2033-05-18".to_owned(),
                checked_at_ms: now - 30_000,
                status: CompanyCoverageStatus::Complete,
            },
        )?;
    }

    // Create dummy rebuildable cache files under lake/parquet and data/munger/prices.
    fs::create_dir_all(paths.lake_dir().join("parquet"))?;
    fs::write(paths.lake_dir().join("parquet").join("dummy.parquet"), b"x")?;
    let price_path = paths.price_path("CMP01");
    if let Some(parent) = price_path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&price_path, b"{}")?;

    // Clean both rebuildable categories.
    let _ = crate::storage::clean_storage_category(
        &paths,
        None,
        crate::storage::StorageCategory::DuckDbLakehouse,
    )?;
    let _ = crate::storage::clean_storage_category(
        &paths,
        None,
        crate::storage::StorageCategory::QuotesAndCache,
    )?;

    // Coverage ledger in protected workbench/ survives cache cleanup and still verifies quiet state.
    assert!(today_coverage_path(&paths).exists());
    let after_clean = build_today_review_from_workspace(&paths, now)?;
    assert!(
        matches!(
            after_clean.quiet_state,
            TodayQuietState::AllQuietVerified { .. }
        ),
        "expected AllQuietVerified after cache cleanup, got {:?}",
        after_clean.quiet_state
    );

    // Backup -> restore into a fresh workspace also preserves workbench/today_coverage.json.
    let backup_dir = paths.repo_root.join("backup-out");
    let restored_root = paths.repo_root.join("restored-ws");
    let _ = crate::backup::create_workspace_backup(&paths, &backup_dir)?;
    let _ = crate::backup::restore_workspace_backup(
        &backup_dir,
        &restored_root,
        crate::backup::RestoreMode::IntoCopy,
    )?;
    let restored_paths = WorkspacePaths::from_root(restored_root);
    assert!(today_coverage_path(&restored_paths).exists());
    let after_restore = build_today_review_from_workspace(&restored_paths, now)?;
    assert!(
        matches!(
            after_restore.quiet_state,
            TodayQuietState::AllQuietVerified { .. }
        ),
        "expected AllQuietVerified after restore, got {:?}",
        after_restore.quiet_state
    );
    assert_eq!(
        after_restore
            .company_coverage
            .as_ref()
            .map(|c| c.checked_tickers.len()),
        Some(3)
    );

    let _ = fs::remove_dir_all(&paths.repo_root);
    Ok(())
}

#[test]
fn a3_stale_through_date_and_corrupt_duckdb_never_claim_all_quiet() -> Result<()> {
    let now = 2_000_000_000_000u64; // 2033-05-18 UTC

    // 1. Fresh checked_at_ms with an old checked_through_date (2020-01-01) must fail freshness!
    let stale_paths = temp_ws("a3-stale-through-date");
    let _ = seed_n_watchlist_companies(&stale_paths, 2)?;
    let _ = record_company_coverage(
        &stale_paths,
        CompanySourceCoverage {
            ticker: "CMP01".to_owned(),
            source: CoverageSource::SecFilingEvents,
            checked_through_date: "2033-05-18".to_owned(),
            checked_at_ms: now - 10_000,
            status: CompanyCoverageStatus::Complete,
        },
    )?;
    let _ = record_company_coverage(
        &stale_paths,
        CompanySourceCoverage {
            ticker: "CMP02".to_owned(),
            source: CoverageSource::SecFilingEvents,
            checked_through_date: "2020-01-01".to_owned(),
            checked_at_ms: now - 10_000,
            status: CompanyCoverageStatus::Complete,
        },
    )?;
    let q_stale = build_today_review_from_workspace(&stale_paths, now)?;
    assert!(
        matches!(
            q_stale.quiet_state,
            TodayQuietState::CoverageIncomplete { .. }
        ),
        "expected CoverageIncomplete for old checked_through_date, got {:?}",
        q_stale.quiet_state
    );
    let summary = q_stale
        .company_coverage
        .as_ref()
        .context("expected company_coverage summary")?;
    assert_eq!(summary.checked_tickers, vec!["CMP01".to_owned()]);
    assert_eq!(summary.missing_or_failed_tickers.len(), 1);
    assert_eq!(summary.missing_or_failed_tickers[0].ticker, "CMP02");
    assert!(
        summary.missing_or_failed_tickers[0]
            .reason
            .contains("2020-01-01")
    );
    let _ = fs::remove_dir_all(&stale_paths.repo_root);

    // 2. Corrupt/unopenable m3.duckdb must surface a gap instead of silently reporting AllQuietVerified.
    let corrupt_paths = temp_ws("a3-corrupt-duckdb");
    let tickers = seed_n_watchlist_companies(&corrupt_paths, 2)?;
    for ticker in &tickers {
        let _ = record_company_coverage(
            &corrupt_paths,
            CompanySourceCoverage {
                ticker: ticker.clone(),
                source: CoverageSource::SecFilingEvents,
                checked_through_date: "2033-05-18".to_owned(),
                checked_at_ms: now - 10_000,
                status: CompanyCoverageStatus::Complete,
            },
        )?;
    }
    let db_path = corrupt_paths.lake_db_path();
    if let Some(parent) = db_path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(&db_path, b"corrupt-non-duckdb-bytes")?;

    let q_corrupt = build_today_review_from_workspace(&corrupt_paths, now)?;
    assert!(
        matches!(
            q_corrupt.quiet_state,
            TodayQuietState::CoverageIncomplete { .. }
        ),
        "expected CoverageIncomplete when m3.duckdb cannot open, got {:?}",
        q_corrupt.quiet_state
    );
    let sec_cov = q_corrupt
        .checked_sources
        .iter()
        .find(|s| s.source_name == "sec_filing_events")
        .context("expected sec_filing_events source coverage")?;
    assert!(
        sec_cov
            .gap_reason
            .as_deref()
            .unwrap_or("")
            .contains("failed to open L1 SEC filing database")
    );
    let _ = fs::remove_dir_all(&corrupt_paths.repo_root);

    Ok(())
}
