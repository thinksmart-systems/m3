//! Trace-conformance tests bridging Quint specifications under `formal/`
//! (`human_sovereignty.qnt` and `annual_filing_selection.qnt`) directly to production
//! `m3-core` stores and SEC XBRL extractors.

#![allow(clippy::unwrap_used)]

use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Barrier};
use std::thread;

use chrono::NaiveDate;
use m3_core::{
    DossierDraftUpdate, HumanJudgmentConfirmation, Ticker, edgar,
    model::{
        Bucket, CompanyEntry, DataSource, DecisionJournal, JournalAction, JournalEntry,
        Latticework, ValuationAssumptions, WatchlistFile,
    },
    save_ai_draft, save_human_judgment,
    store::{self, WorkspacePaths},
};
use rust_decimal::Decimal;
use serde_json::json;

fn temp_workspace(label: &str) -> (PathBuf, WorkspacePaths) {
    let dir = std::env::temp_dir().join(format!(
        "m3_formal_conf_{label}_{}_{}",
        std::process::id(),
        store::now_ms()
    ));
    let _ = fs::remove_dir_all(&dir);
    let paths = WorkspacePaths::from_root(dir.clone());
    fs::create_dir_all(paths.dossiers_dir()).unwrap();

    store::save_watchlist(
        &paths,
        &WatchlistFile {
            schema_version: 1,
            benchmark_symbol: "^GSPC".to_owned(),
            default_target_return_pct: Decimal::from(10),
            companies: vec![CompanyEntry {
                ticker: "COST".to_owned(),
                name: "Costco Wholesale Corp".to_owned(),
                bucket: Bucket::Watch,
                source: DataSource::SecEdgar,
                cik: Some("0000909832".to_owned()),
                currency: "USD".to_owned(),
                circle: "Warehouse Retail".to_owned(),
                too_hard_reason: None,
                assumptions: ValuationAssumptions {
                    multiple_low: Decimal::from(20),
                    multiple_high: Decimal::from(25),
                    target_return_pct: Decimal::from(10),
                    expected_growth_pct: Decimal::from(8),
                    strike_price_override: None,
                },
            }],
        },
    )
    .unwrap();
    store::save_journal(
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

fn make_draft(ticker: &Ticker, rev: u32) -> DossierDraftUpdate {
    DossierDraftUpdate {
        ticker: ticker.clone(),
        name: Some("Costco Wholesale Corp".to_owned()),
        updated_at: Some("2026-12-25".to_owned()),
        draft_source: format!("quint_rev_{rev}"),
        three_sentence_business: format!("Draft revision {rev}"),
        latticework: Latticework {
            microeconomics: format!("Scale economies shared rev {rev}"),
            ecology: "Membership moat".to_owned(),
            psychology_incentives: "Treasure hunt + low markup".to_owned(),
            capital_allocation: "Special dividends".to_owned(),
        },
        premortem: vec![format!("Premortem {rev}")],
        open_questions: vec![format!("Question {rev}")],
    }
}

fn make_journal_entry(id: i32) -> JournalEntry {
    JournalEntry {
        id: format!("e-{id}"),
        recorded_at: "2026-12-25".to_owned(),
        ticker: "COST".to_owned(),
        action: JournalAction::Wait,
        price: Some(Decimal::from(900)),
        shares: None,
        strict_fcf_yield_pct: None,
        benchmark_price: None,
        rationale: format!("Quint trace entry {id}"),
        falsification_trigger: "Renewal < 90%".to_owned(),
        evidence_snapshot_id: None,
    }
}

/// Conformance test replaying every `run` trace in `formal/human_sovereignty.qnt`
/// against production `save_ai_draft`, `save_human_judgment`, and `store::save_journal`.
#[test]
fn human_sovereignty_quint_traces_conform_to_production_stores() {
    let (dir, paths) = temp_workspace("human_sov");
    let ticker = Ticker::parse("COST").unwrap();

    // Trace 1: `aiEditsPreserveTheLatestHumanStanceTest`
    // init -> updateDraft -> expect(Pending) -> signOff("Core") -> updateDraft -> signOff("Watch") -> updateDraft
    let d1 = save_ai_draft(&paths, &make_draft(&ticker, 1)).unwrap();
    assert!(d1.human_judgment().pending_human_review);
    assert_eq!(d1.human_judgment().my_stance, None);

    let core_conf = HumanJudgmentConfirmation::feynman_sign_off(
        Some("Core".to_owned()),
        Some("10%".to_owned()),
        vec!["Renewal < 90%".to_owned()],
        "2026-12-25".to_owned(),
    )
    .unwrap();
    let d2 = save_human_judgment(&paths, &ticker, &core_conf).unwrap();
    assert_eq!(d2.human_judgment().my_stance.as_deref(), Some("Core"));

    let d3 = save_ai_draft(&paths, &make_draft(&ticker, 2)).unwrap();
    assert_eq!(d3.human_judgment().my_stance.as_deref(), Some("Core"));

    let watch_conf = HumanJudgmentConfirmation::feynman_sign_off(
        Some("Watch".to_owned()),
        Some("5%".to_owned()),
        vec!["Renewal < 90%".to_owned()],
        "2026-12-25".to_owned(),
    )
    .unwrap();
    let d4 = save_human_judgment(&paths, &ticker, &watch_conf).unwrap();
    assert_eq!(d4.human_judgment().my_stance.as_deref(), Some("Watch"));

    let d5 = save_ai_draft(&paths, &make_draft(&ticker, 3)).unwrap();
    assert_eq!(d5.human_judgment().my_stance.as_deref(), Some("Watch"));
    assert_eq!(d5.draft_source, "quint_rev_3");

    // Trace 2: `journalRejectsTruncationAndReplacementTest`
    // saveJournal([1]) -> saveJournal([]) rejected -> saveJournal([-1, 2]) rejected -> saveJournal([1, 2]) ok
    let mut j = store::load_journal(&paths).unwrap();
    j.entries = vec![make_journal_entry(1)];
    store::save_journal(&paths, &j).unwrap();

    let mut truncated = j.clone();
    truncated.entries.clear();
    assert!(store::save_journal(&paths, &truncated).is_err());
    assert_eq!(store::load_journal(&paths).unwrap().entries.len(), 1);

    let mut replaced = j.clone();
    replaced.entries = vec![make_journal_entry(-1), make_journal_entry(2)];
    assert!(store::save_journal(&paths, &replaced).is_err());
    assert_eq!(store::load_journal(&paths).unwrap().entries.len(), 1);

    let mut appended = j;
    appended.entries.push(make_journal_entry(2));
    store::save_journal(&paths, &appended).unwrap();
    let final_j = store::load_journal(&paths).unwrap();
    assert_eq!(final_j.entries.len(), 2);
    assert_eq!(final_j.entries[0].id, "e-1");
    assert_eq!(final_j.entries[1].id, "e-2");

    // Trace 3: `concurrentAiDraftLockPreventsStaleJudgmentOverwriteTest`
    let barrier = Arc::new(Barrier::new(3));
    let p_ai = paths.clone();
    let t_ai = ticker.clone();
    let b_ai = Arc::clone(&barrier);
    let ai_worker = thread::spawn(move || {
        b_ai.wait();
        for rev in 10..25 {
            save_ai_draft(&p_ai, &make_draft(&t_ai, rev)).unwrap();
        }
    });

    let p_h1 = paths.clone();
    let t_h1 = ticker.clone();
    let b_h1 = Arc::clone(&barrier);
    let human_worker = thread::spawn(move || {
        b_h1.wait();
        let conf = HumanJudgmentConfirmation::feynman_sign_off(
            Some("Core".to_owned()),
            Some("12%".to_owned()),
            vec!["Renewal < 88%".to_owned()],
            "2026-12-25".to_owned(),
        )
        .unwrap();
        save_human_judgment(&p_h1, &t_h1, &conf).unwrap();
    });

    barrier.wait();
    human_worker.join().unwrap();
    ai_worker.join().unwrap();

    let final_dossier = store::load_dossier(&paths, "COST").unwrap().unwrap();
    assert!(!final_dossier.human_judgment().pending_human_review);
    assert_eq!(
        final_dossier.human_judgment().my_stance.as_deref(),
        Some("Core")
    );

    let _ = fs::remove_dir_all(&dir);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct QuintFact {
    end_offset: i64,
    duration: i64,
    filed_day: i64,
    val: i64,
}

fn quint_eligible(f: QuintFact) -> bool {
    (-15..=15).contains(&f.end_offset) && (330..=395).contains(&f.duration)
}

fn quint_oracle_select(facts: &[QuintFact]) -> Option<QuintFact> {
    let eligible: Vec<QuintFact> = facts
        .iter()
        .copied()
        .filter(|f| quint_eligible(*f))
        .collect();
    let min_dist = eligible.iter().map(|f| f.end_offset.abs()).min()?;
    let nearby: Vec<QuintFact> = eligible
        .into_iter()
        .filter(|f| f.end_offset.abs() == min_dist)
        .collect();
    let max_filed = nearby.iter().map(|f| f.filed_day).max()?;
    nearby.into_iter().find(|f| f.filed_day == max_filed)
}

fn build_companyfacts_for_ebit_candidates(candidates: &[QuintFact]) -> Vec<u8> {
    let anchor = NaiveDate::from_ymd_opt(2024, 12, 31).unwrap();
    let filed_base = NaiveDate::from_ymd_opt(2025, 1, 1).unwrap();
    let ebit_entries: Vec<serde_json::Value> = candidates
        .iter()
        .map(|f| {
            let end = anchor + chrono::Duration::days(f.end_offset);
            let start = end - chrono::Duration::days(f.duration);
            let filed = filed_base + chrono::Duration::days(f.filed_day);
            json!({
                "start": start.format("%Y-%m-%d").to_string(),
                "end": end.format("%Y-%m-%d").to_string(),
                "val": f.val,
                "form": if f.filed_day >= 20 { "10-K/A" } else { "10-K" },
                "filed": filed.format("%Y-%m-%d").to_string(),
                "fp": "FY"
            })
        })
        .collect();

    let base_flow = |val: i64| {
        json!([{
            "start": "2024-01-01",
            "end": "2024-12-31",
            "val": val,
            "form": "10-K",
            "filed": "2025-02-01",
            "fp": "FY"
        }])
    };
    let base_inst = |val: i64| {
        json!([{
            "end": "2024-12-31",
            "val": val,
            "form": "10-K",
            "filed": "2025-02-01",
            "fp": "FY"
        }])
    };

    serde_json::to_vec(&json!({
        "entityName": "Quint Conformance Corp",
        "facts": {
            "us-gaap": {
                "Revenues": { "units": { "USD": base_flow(1_000_000) } },
                "GrossProfit": { "units": { "USD": base_flow(600_000) } },
                "OperatingIncomeLoss": { "units": { "USD": ebit_entries } },
                "IncomeTaxExpenseBenefit": { "units": { "USD": base_flow(50_000) } },
                "IncomeLossFromContinuingOperationsBeforeIncomeTaxesExtraordinaryItemsNoncontrollingInterest": {
                    "units": { "USD": base_flow(250_000) }
                },
                "NetCashProvidedByUsedInOperatingActivities": { "units": { "USD": base_flow(300_000) } },
                "PaymentsToAcquirePropertyPlantAndEquipment": { "units": { "USD": base_flow(40_000) } },
                "CashAndCashEquivalentsAtCarryingValue": { "units": { "USD": base_inst(150_000) } },
                "StockholdersEquity": { "units": { "USD": base_inst(800_000) } },
                "WeightedAverageNumberOfDilutedSharesOutstanding": { "units": { "shares": base_flow(10_000) } }
            }
        }
    }))
    .unwrap()
}

/// Conformance test replaying `formal/annual_filing_selection.qnt` scenarios and grid cases
/// directly against production `edgar::parse_companyfacts_bytes`.
#[test]
fn annual_filing_selection_quint_traces_conform_to_production_extractor() {
    let original = QuintFact {
        end_offset: 0,
        duration: 365,
        filed_day: 10,
        val: 200_000,
    };
    let amendment = QuintFact {
        end_offset: 0,
        duration: 365,
        filed_day: 20,
        val: 225_000,
    };
    let nearby_newer = QuintFact {
        end_offset: -2,
        duration: 365,
        filed_day: 30,
        val: 250_000,
    };
    let shorter = QuintFact {
        end_offset: 0,
        duration: 329,
        filed_day: 40,
        val: 275_000,
    };
    let outside_window = QuintFact {
        end_offset: 16,
        duration: 365,
        filed_day: 50,
        val: 299_000,
    };

    // Scenario 1a: `ORIGINAL` vs `NEARBY_NEWER` -> exact end date wins over newer nearby filing.
    let scenarios: Vec<Vec<QuintFact>> = vec![
        vec![original, nearby_newer],
        vec![original, amendment, nearby_newer, shorter, outside_window],
        vec![shorter, outside_window],
        // Boundary eligibility checks from the Quint action space:
        vec![
            QuintFact {
                end_offset: -15,
                duration: 330,
                filed_day: 10,
                val: 111_000,
            },
            QuintFact {
                end_offset: -16,
                duration: 365,
                filed_day: 30,
                val: 999_000,
            },
        ],
        vec![
            QuintFact {
                end_offset: 15,
                duration: 395,
                filed_day: 10,
                val: 122_000,
            },
            QuintFact {
                end_offset: 0,
                duration: 396,
                filed_day: 30,
                val: 888_000,
            },
        ],
    ];

    for (idx, facts) in scenarios.iter().enumerate() {
        let expected = quint_oracle_select(facts);
        let bytes = build_companyfacts_for_ebit_candidates(facts);
        let parsed = edgar::parse_companyfacts_bytes(
            &bytes,
            "QNT",
            "0000123456",
            "https://data.sec.gov/quint",
            1,
        );
        match expected {
            Some(winner) => {
                let summary = parsed.unwrap_or_else(|err| {
                    panic!(
                        "Quint conformance mismatch on scenario #{idx}: expected {winner:?}, got Err({err:#})"
                    )
                });
                let actual_ebit = summary.annuals.first().map(|row| row.ebit);
                assert_eq!(
                    actual_ebit,
                    Some(Decimal::from(winner.val)),
                    "Quint conformance mismatch on scenario #{idx}: facts={facts:?}"
                );
            }
            None => {
                assert!(
                    parsed.is_err(),
                    "Quint conformance mismatch on scenario #{idx}: expected no eligible filing (Err), got Ok({parsed:?})"
                );
            }
        }
    }
}
