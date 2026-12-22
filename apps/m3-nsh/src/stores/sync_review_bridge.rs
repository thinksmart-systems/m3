//! Desktop bridge wiring `AppStore::start_sync` into `m3_core::sync_review_hook` and `M2Store`
//! Today review refreshes.

use crate::stores::AppStore;
use m3_core::{
    UiLang, WorkspacePaths,
    model::SyncStatusFile,
    store,
    sync_review_hook::{self, SyncReviewHookReport},
};
use std::path::Path;

/// Runs workspace sync (`store::sync_all`) followed immediately by the production post-sync
/// review hook (per-company coverage ledger, verified snapshot capture, and idempotent
/// `OwnerEarningsPerShare` auto-check). On total sync failure, records `PartialFailure` coverage
/// for tracked tickers while preserving each company's prior `last_success_ms`.
pub(crate) fn run_sync_with_review_hook(
    paths: &WorkspacePaths,
) -> Result<(SyncStatusFile, SyncReviewHookReport), String> {
    match store::sync_all(paths, None, false) {
        Ok(status) => {
            let hook =
                sync_review_hook::run_post_sync_review_hook(paths, &status).unwrap_or_else(|err| {
                    SyncReviewHookReport {
                        sync_ms: status.synced_at_ms,
                        non_fatal_warnings: vec![format!("post-sync review hook failed: {err:#}")],
                        ..SyncReviewHookReport::default()
                    }
                });
            Ok((status, hook))
        }
        Err(err) => {
            let msg = format!("{err:#}");
            let _ =
                sync_review_hook::record_total_sync_failure_coverage(paths, &msg, store::now_ms());
            Err(msg)
        }
    }
}

/// Refreshes Today review state on the UI thread after L1 SEC submissions catch-up finishes.
pub(crate) fn refresh_today_after_l1_catchup(store: AppStore) {
    store.reload_inbox_from_lake();
    store.m2.refresh_today_review_guarded(
        store.paths.get_untracked(),
        store.universe_syncing.get_untracked(),
        false,
    );
}

/// Applies sync completion on the UI thread, guarding against workspace switches mid-sync,
/// reloading reports, and refreshing the P4 Today queue so updated coverage and any newly
/// challenged operating condition appear immediately without CLI commands.
pub(crate) fn apply_sync_completion(
    store: AppStore,
    started_root: &Path,
    res: Result<(SyncStatusFile, SyncReviewHookReport), String>,
) {
    store.sync_running.set(false);
    store.sync_stage.set(None);
    store.sync_progress.set(None);

    let current_paths = store.paths.get_untracked();
    if current_paths.repo_root != started_root {
        return;
    }

    let l = store.lang.get_untracked();
    match res {
        Ok((status, hook)) => {
            let failed: Vec<&str> = status
                .tickers
                .iter()
                .filter(|t| t.error.is_some())
                .map(|t| t.ticker.as_str())
                .collect();
            store.reload_from_disk();
            store.m2.refresh_today_review_guarded(
                current_paths,
                store.universe_syncing.get_untracked(),
                store.inbox_catching_up.get_untracked(),
            );
            if failed.is_empty() && hook.non_fatal_warnings.is_empty() {
                let mut notice = match l {
                    UiLang::Zh => format!("同步完成 · 已更新 {} 家标的", status.tickers.len()),
                    UiLang::En => {
                        format!("Sync complete · updated {} holdings", status.tickers.len())
                    }
                };
                if !hook.newly_challenged_tickers.is_empty() {
                    let challenged = hook.newly_challenged_tickers.join(", ");
                    notice.push_str(&match l {
                        UiLang::Zh => format!(" · 经营前提待复核: {challenged}"),
                        UiLang::En => format!(" · Operating review triggered: {challenged}"),
                    });
                }
                store.set_info_notice(notice);
            } else {
                let mut parts = Vec::new();
                if !failed.is_empty() {
                    parts.push(format!(
                        "{}: {}",
                        l.t(
                            "部分标的同步异常（已保留旧缓存）",
                            "Partial sync errors (cached data preserved)"
                        ),
                        failed.join(", ")
                    ));
                }
                if !hook.non_fatal_warnings.is_empty() {
                    parts.push(format!(
                        "{}: {}",
                        l.t(
                            "同步后自动复核警告（部分证据未核验）",
                            "Post-sync review warnings (some evidence unchecked)"
                        ),
                        hook.non_fatal_warnings.join(" | ")
                    ));
                }
                store.set_error_notice(parts.join(" · "));
            }
            if store.pending_progressive_l0_after_sync.get_untracked() {
                store.pending_progressive_l0_after_sync.set(false);
                let l0_empty = store
                    .universe_summary
                    .with_untracked(|s| s.as_ref().is_none_or(|u| u.total_companies == 0));
                if l0_empty {
                    store.start_universe_sync(false);
                }
            }
        }
        Err(err) => {
            store.pending_progressive_l0_after_sync.set(false);
            store.m2.refresh_today_review_guarded(
                current_paths,
                store.universe_syncing.get_untracked(),
                store.inbox_catching_up.get_untracked(),
            );
            store.set_error_notice(format!(
                "{}: {}",
                l.t("同步失败", "Sync failed"),
                crate::format::format_data_source_error(&err, l)
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use m3_core::model::{
        Bucket, CompanyEntry, DataSource, MungerReport, PriceSnapshot, SyncTickerStatus,
        WatchlistFile,
    };
    use m3_core::operating_monitor::{
        ComparisonOp, ConditionCheckMode, OperatingCondition, OperatingMetricKind,
        define_operating_condition,
    };
    use m3_core::today_review::{
        CompanyCoverageStatus, ReviewCategory, TodayQuietState, load_company_coverage,
    };
    use m3_core::understanding::{
        ConfirmUnderstandingRequest, JudgmentOrigin, OwnershipWillingness, SixQuestionNotes,
        UnderstandingLevel, confirm_understanding,
    };
    use m3_core::valuation_plan::{
        OwnerWaitingPlan, SaveValuationPlanRequest, ValuationScenarioInput, load_valuation_history,
        save_valuation_plan,
    };
    use nsh_core::element::{RustCall, RustOp, ToJs, create_root};
    use nsh_core::prelude::{px, size};
    use nsh_core::{ApproxTextEngine, Core, Op};
    use rust_decimal::Decimal;
    use std::cell::{Cell, RefCell};
    use std::fs;
    use std::rc::Rc;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, Instant};

    static BRIDGE_SEQ: AtomicU64 = AtomicU64::new(0);

    fn temp_ws(label: &str) -> WorkspacePaths {
        let seq = BRIDGE_SEQ.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "m3-sync-bridge-{label}-{}-{}-{seq}",
            std::process::id(),
            store::now_ms()
        ));
        let _ = fs::remove_dir_all(&root);
        let paths = WorkspacePaths::from_root(root);
        let _ = fs::create_dir_all(&paths.workbench_dir);
        paths
    }

    fn run_in_core<T: 'static>(
        core: &mut Core<ApproxTextEngine>,
        call: u32,
        f: impl FnOnce() -> T + 'static,
    ) -> T {
        let result = Rc::new(Cell::new(None));
        let out = result.clone();
        let slot = RefCell::new(Some(f));
        let _ = core.apply(Op::Rust(RustOp {
            call,
            run: RustCall::Op(Box::new(move |_| {
                if let Some(cb) = slot.borrow_mut().take() {
                    out.set(Some(cb()));
                }
                Ok(Box::new(()) as Box<dyn ToJs>)
            })),
        }));
        result
            .take()
            .unwrap_or_else(|| panic!("NSH callback did not complete"))
    }

    fn pump_until(
        core: &mut Core<ApproxTextEngine>,
        mut pred: impl FnMut(&mut Core<ApproxTextEngine>) -> bool,
    ) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            core.run_component_tasks();
            if pred(core) {
                return;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        core.run_component_tasks();
    }

    #[allow(clippy::too_many_arguments)]
    fn seed_report(
        paths: &WorkspacePaths,
        ticker: &str,
        period_label: &str,
        period_end: &str,
        strict_oe: i64,
        diluted_shares: i64,
        price_val: i64,
        ts: u64,
    ) {
        let price = PriceSnapshot {
            schema_version: 1,
            symbol: ticker.to_owned(),
            price: Decimal::from(price_val),
            previous_close: None,
            currency: "USD".to_owned(),
            exchange: "NASDAQ".to_owned(),
            market_time_ms: Some(ts.saturating_sub(60_000)),
            fetched_at_ms: ts,
            source_url: format!("https://example.test/quote/{ticker}"),
        };
        let price_path = paths.price_path(ticker);
        if let Some(parent) = price_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = store::write_json_atomic(&price_path, &price);
        let report: MungerReport = serde_json::from_value(serde_json::json!({
            "schema_version": m3_core::calculator::REPORT_SCHEMA_VERSION,
            "computed_at_ms": ts,
            "ticker": ticker,
            "name": format!("{ticker} Corp"),
            "bucket": "core",
            "source": "sec_edgar",
            "cik": "0000909832",
            "currency": "USD",
            "circle": "Quality",
            "assumptions": {
                "multiple_low": "12",
                "multiple_high": "18",
                "target_return_pct": "15",
                "expected_growth_pct": "8"
            },
            "price": price,
            "raw_sha256": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
            "latest_filing_end": period_end,
            "annual_rows": [{
                "label": period_label,
                "period_end": period_end,
                "revenue": "1000000000",
                "gross_profit": "400000000",
                "gross_margin_pct": "40",
                "ebit": "200000000",
                "roic_pct": "22",
                "ocf": "210000000",
                "capex": "30000000",
                "fcf": "180000000",
                "sbc": "5000000",
                "strict_owner_earnings": strict_oe.to_string(),
                "equity": "800000000",
                "diluted_shares": diluted_shares.to_string()
            }],
            "warnings": [],
            "status": "wait",
            "provenance_summary": [],
        }))
        .ok()
        .unwrap_or_else(|| panic!("valid report fixture"));
        let report_path = paths.computed_report_path(ticker);
        if let Some(parent) = report_path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = store::write_json_atomic(&report_path, &report);
    }

    #[test]
    fn desktop_sync_bridge_updates_today_coverage_retry_and_auto_operating_review_without_cli() {
        let paths = temp_ws("headless-e2e");
        let _ = store::save_watchlist(
            &paths,
            &WatchlistFile {
                schema_version: 1,
                benchmark_symbol: "SPY".to_owned(),
                default_target_return_pct: Decimal::from(15),
                companies: vec![
                    CompanyEntry {
                        ticker: "COST".to_owned(),
                        name: "Costco".to_owned(),
                        bucket: Bucket::Core,
                        source: DataSource::SecEdgar,
                        cik: Some("0000909832".to_owned()),
                        currency: "USD".to_owned(),
                        circle: "Warehouse".to_owned(),
                        too_hard_reason: None,
                        assumptions: m3_core::model::ValuationAssumptions {
                            multiple_low: Decimal::from(12),
                            multiple_high: Decimal::from(18),
                            target_return_pct: Decimal::from(15),
                            expected_growth_pct: Decimal::from(8),
                            strike_price_override: None,
                        },
                    },
                    CompanyEntry {
                        ticker: "QHMS".to_owned(),
                        name: "Qinghe".to_owned(),
                        bucket: Bucket::Core,
                        source: DataSource::SecEdgar,
                        cik: Some("0000909832".to_owned()),
                        currency: "USD".to_owned(),
                        circle: "Services".to_owned(),
                        too_hard_reason: None,
                        assumptions: m3_core::model::ValuationAssumptions {
                            multiple_low: Decimal::from(12),
                            multiple_high: Decimal::from(18),
                            target_return_pct: Decimal::from(15),
                            expected_growth_pct: Decimal::from(8),
                            strike_price_override: None,
                        },
                    },
                ],
            },
        );
        let u = confirm_understanding(
            &paths,
            &ConfirmUnderstandingRequest {
                ticker: "QHMS".to_owned(),
                expected_version: 0,
                understanding: UnderstandingLevel::Understood,
                willing_to_own: OwnershipWillingness::Yes,
                notes: SixQuestionNotes {
                    how_it_makes_money: "Subscriptions".to_owned(),
                    why_customers_stay: "High retention".to_owned(),
                    why_competitors_cant_replace: "Scale".to_owned(),
                    where_cash_goes: "Reinvestment".to_owned(),
                    management_trust: "Aligned".to_owned(),
                    missing_knowledge: Some("Renewal disclosure".to_owned()),
                    ..SixQuestionNotes::default()
                },
                origin: JudgmentOrigin::HumanDirect,
                evidence_snapshot_id: None,
                change_summary: "v1".to_owned(),
            },
        )
        .ok()
        .unwrap_or_else(|| panic!("confirm understanding"));
        let _ = save_valuation_plan(
            &paths,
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
                    waiting_reason: "Wait for 40".to_owned(),
                    linked_judgment_version: Some(u.current_version),
                    ..OwnerWaitingPlan::default()
                },
                formula_description: None,
            },
        );
        let now = store::now_ms();
        let _ = define_operating_condition(
            &paths,
            OperatingCondition {
                ticker: "QHMS".to_owned(),
                condition_id: "oe_floor".to_owned(),
                description: "Owner earnings per share >= 3".to_owned(),
                metric: OperatingMetricKind::OwnerEarningsPerShare,
                op: ComparisonOp::LessThan,
                threshold: Some(Decimal::from(3)),
                linked_judgment_version: Some(u.current_version),
                check_mode: ConditionCheckMode::AutoCheckable,
                source_wording: Some("OE/sh >= 3".to_owned()),
                disclosed_required: true,
                created_at_ms: now,
            },
        );
        let _ = define_operating_condition(
            &paths,
            OperatingCondition {
                ticker: "QHMS".to_owned(),
                condition_id: "renewal_manual".to_owned(),
                description: "Member renewal rate".to_owned(),
                metric: OperatingMetricKind::CustomDisclosedMetric {
                    name: "member_renewal_rate".to_owned(),
                },
                op: ComparisonOp::NoComparison,
                threshold: None,
                linked_judgment_version: Some(u.current_version),
                check_mode: ConditionCheckMode::ManualFilingRead,
                source_wording: Some("老会员续费率是否连续两期下降".to_owned()),
                disclosed_required: true,
                created_at_ms: now,
            },
        );

        seed_report(&paths, "COST", "FY2025", "2025-12-31", 1000, 100, 750, now);
        seed_report(&paths, "QHMS", "FY2025", "2025-12-31", 350, 100, 45, now);

        let mut core = Core::new(ApproxTextEngine, size(px(1200.0), px(800.0)));
        let paths_for_app = paths.clone();
        let st = run_in_core(&mut core, 1, move || {
            let (_owner, st) = create_root(|| AppStore::new(paths_for_app));
            st
        });

        // 1. Initial sync succeeds for both COST and QHMS -> Today reaches AllQuietVerified.
        let status1 = SyncStatusFile {
            schema_version: 1,
            synced_at_ms: now,
            tickers: vec![
                SyncTickerStatus {
                    ticker: "COST".to_owned(),
                    financials_ok: true,
                    price_ok: true,
                    error: None,
                },
                SyncTickerStatus {
                    ticker: "QHMS".to_owned(),
                    financials_ok: true,
                    price_ok: true,
                    error: None,
                },
            ],
            benchmark_ok: true,
            benchmark_error: None,
        };
        let hook1 = sync_review_hook::run_post_sync_review_hook(&paths, &status1)
            .ok()
            .unwrap_or_else(|| panic!("hook1"));
        let _ = sync_review_hook::record_sec_submissions_coverage(
            &paths,
            &[("COST".to_owned(), Ok(())), ("QHMS".to_owned(), Ok(()))],
            now,
        );
        let root_1 = paths.repo_root.clone();
        let st_1 = st;
        let s1 = status1.clone();
        run_in_core(&mut core, 2, move || {
            apply_sync_completion(st_1, &root_1, Ok((s1, hook1)));
        });
        let mut call_id = 10u32;
        pump_until(&mut core, |c| {
            call_id += 1;
            run_in_core(c, call_id, move || {
                !st.m2.today_review_loading.get_untracked()
                    && st.m2.today_review.get_untracked().is_some()
            })
        });
        call_id += 1;
        let q1 = run_in_core(&mut core, call_id, move || {
            st.m2.today_review.get_untracked()
        })
        .unwrap_or_else(|| panic!("q1 loaded"));
        assert!(matches!(
            q1.quiet_state,
            TodayQuietState::AllQuietVerified { .. }
        ));

        // 2. Partial failure for QHMS -> preserves prior `last_success_ms` and Today names ONLY QHMS.
        let status_fail = SyncStatusFile {
            schema_version: 1,
            synced_at_ms: now + 1_000,
            tickers: vec![
                SyncTickerStatus {
                    ticker: "COST".to_owned(),
                    financials_ok: true,
                    price_ok: true,
                    error: None,
                },
                SyncTickerStatus {
                    ticker: "QHMS".to_owned(),
                    financials_ok: false,
                    price_ok: false,
                    error: Some("offline timeout".to_owned()),
                },
            ],
            benchmark_ok: true,
            benchmark_error: None,
        };
        let hook_fail = sync_review_hook::run_post_sync_review_hook(&paths, &status_fail)
            .ok()
            .unwrap_or_else(|| panic!("hook_fail"));
        let _ = sync_review_hook::record_sec_submissions_coverage(
            &paths,
            &[
                ("COST".to_owned(), Ok(())),
                ("QHMS".to_owned(), Err("offline timeout".to_owned())),
            ],
            now + 1_000,
        );
        let root_2 = paths.repo_root.clone();
        let st_2 = st;
        run_in_core(&mut core, 3, move || {
            apply_sync_completion(st_2, &root_2, Ok((status_fail, hook_fail)));
        });
        pump_until(&mut core, |c| {
            call_id += 1;
            run_in_core(c, call_id, move || {
                !st.m2.today_review_loading.get_untracked()
                    && st.m2.today_review.get_untracked().is_some_and(|q| {
                        matches!(q.quiet_state, TodayQuietState::CoverageIncomplete { .. })
                    })
            })
        });
        let ledger = load_company_coverage(&paths)
            .ok()
            .unwrap_or_else(|| panic!("coverage ledger"));
        let qhms_sec = ledger
            .entries
            .get("QHMS:sec_filing_events")
            .unwrap_or_else(|| panic!("qhms coverage"));
        assert!(matches!(
            qhms_sec.status,
            CompanyCoverageStatus::PartialFailure { .. }
        ));
        assert_eq!(qhms_sec.last_success_ms, Some(now));

        // 3. Next-quarter snapshot update (OE/sh drops 3.5 -> 2.5, price 39) + retry sync ->
        //    automatically triggers OperatingChange once and pauses plan without any CLI!
        let t_next = now + 2_000;
        seed_report(&paths, "QHMS", "FY2026", "2026-06-01", 250, 100, 39, t_next);
        let status_next = SyncStatusFile {
            synced_at_ms: t_next,
            ..status1
        };
        let hook_next = sync_review_hook::run_post_sync_review_hook(&paths, &status_next)
            .ok()
            .unwrap_or_else(|| panic!("hook_next"));
        let _ = sync_review_hook::record_sec_submissions_coverage(
            &paths,
            &[("COST".to_owned(), Ok(())), ("QHMS".to_owned(), Ok(()))],
            t_next,
        );
        assert_eq!(hook_next.newly_challenged_tickers, vec!["QHMS".to_owned()]);
        assert_eq!(
            hook_next.manual_verification_tickers,
            vec!["QHMS".to_owned()]
        );
        let root_3 = paths.repo_root.clone();
        let st_3 = st;
        run_in_core(&mut core, 4, move || {
            apply_sync_completion(st_3, &root_3, Ok((status_next, hook_next)));
        });
        pump_until(&mut core, |c| {
            call_id += 1;
            run_in_core(c, call_id, move || {
                !st.m2.today_review_loading.get_untracked()
                    && st.m2.today_review.get_untracked().is_some_and(|q| {
                        q.pending_items
                            .first()
                            .is_some_and(|i| i.category == ReviewCategory::OperatingChange)
                    })
            })
        });
        call_id += 1;
        let q_next = run_in_core(&mut core, call_id, move || {
            st.m2.today_review.get_untracked()
        })
        .unwrap_or_else(|| panic!("q_next loaded"));
        assert_eq!(
            q_next.pending_items[0].category,
            ReviewCategory::OperatingChange
        );
        assert!(q_next.pending_items[0].plan_paused_for_review);
        assert_eq!(
            load_valuation_history(&paths, "QHMS")
                .ok()
                .flatten()
                .map(|h| h.current_version),
            Some(2)
        );

        // 4. Non-fatal post-sync warnings must surface as an error notice (never silent success).
        let warn_hook = SyncReviewHookReport {
            sync_ms: t_next,
            non_fatal_warnings: vec!["QHMS snapshot capture skipped: checksum mismatch".to_owned()],
            ..SyncReviewHookReport::default()
        };
        let root_4 = paths.repo_root.clone();
        let st_4 = st;
        let s_warn = SyncStatusFile {
            schema_version: 1,
            synced_at_ms: t_next,
            tickers: vec![SyncTickerStatus {
                ticker: "QHMS".to_owned(),
                financials_ok: true,
                price_ok: true,
                error: None,
            }],
            benchmark_ok: true,
            benchmark_error: None,
        };
        call_id += 1;
        run_in_core(&mut core, call_id, move || {
            apply_sync_completion(st_4, &root_4, Ok((s_warn, warn_hook)));
        });
        call_id += 1;
        let notice = run_in_core(&mut core, call_id, move || st.notice.get_untracked());
        let notice_msg = notice.as_ref().map(|n| n.0.as_str()).unwrap_or_default();
        assert!(
            notice_msg.contains("checksum mismatch") && notice.as_ref().is_some_and(|n| n.1),
            "expected post-sync warning as error notice, got: {notice:?}"
        );

        let _ = fs::remove_dir_all(&paths.repo_root);
    }
}
