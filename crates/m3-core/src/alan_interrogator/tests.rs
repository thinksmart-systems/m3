use super::*;
use crate::alan_client::M3MockReply;
use crate::alan_session;
use crate::model::{
    CompanyEntry, DataSource, DecisionJournal, Latticework, ValuationAssumptions, WatchlistFile,
};
use crate::model::{Dossier, MungerReport};
use crate::store;
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Duration;

fn make_test_workspace(label: &str) -> (PathBuf, WorkspacePaths) {
    let dir = std::env::temp_dir().join(format!(
        "m3_interrogator_test_{label}_{}_{}",
        std::process::id(),
        store::now_ms()
    ));
    let paths = WorkspacePaths::from_root(dir.clone());
    std::fs::create_dir_all(paths.dossiers_dir()).unwrap();
    std::fs::create_dir_all(paths.industries_dir()).unwrap();
    std::fs::create_dir_all(paths.data_dir.join("computed")).unwrap();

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
            circle: "Consumer Tech".into(),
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
    store::save_journal(
        &paths,
        &DecisionJournal {
            schema_version: 1,
            account_note: "TEST".into(),
            currency: "USD".into(),
            starting_cash: Decimal::from(100_000),
            cash_balance: Decimal::from(100_000),
            benchmark_symbol: "^GSPC".into(),
            benchmark_start_price: None,
            positions: Vec::new(),
            entries: Vec::new(),
        },
    )
    .unwrap();
    let d = crate::domain_types::DossierDraftUpdate {
        ticker: crate::domain_types::Ticker::parse("AAPL").unwrap(),
        name: Some("Apple Inc.".into()),
        updated_at: Some("2026-12-01".into()),
        draft_source: "test".into(),
        three_sentence_business: "Ecosystem lock-in.".into(),
        latticework: Latticework {
            microeconomics: String::new(),
            ecology: String::new(),
            psychology_incentives: String::new(),
            capital_allocation: String::new(),
        },
        premortem: vec!["Antitrust".into()],
        open_questions: vec!["Services durability".into()],
    };
    crate::domain_types::save_ai_draft(&paths, &d).unwrap();
    store::apply_feynman_sign_off(
        &paths,
        "AAPL",
        "Core compounder".into(),
        vec!["Services GM < 65%".into()],
        "2026-12-01".into(),
    )
    .unwrap();

    (dir, paths)
}

#[test]
fn parse_acme_evidence_tokens_supports_report_xbrl_and_dossier() {
    let (dir, paths) = make_test_workspace("acme_tokens");
    let prose = "Check [report:AAPL], [xbrl:AAPL], and [dossier:AAPL] for facts.";
    let reports: Vec<MungerReport> = Vec::new();
    let mut dossiers: HashMap<String, Option<Dossier>> = HashMap::new();
    dossiers.insert(
        "AAPL".to_owned(),
        store::load_dossier(&paths, "AAPL").unwrap(),
    );
    let (_clean, tokens) = parse_acme_evidence_tokens(prose, "AAPL", &reports, &dossiers);
    assert_eq!(tokens.len(), 3);
    assert_eq!(tokens[0].kind, AcmeEvidenceKind::Report);
    assert_eq!(tokens[1].kind, AcmeEvidenceKind::Xbrl);
    assert_eq!(tokens[2].kind, AcmeEvidenceKind::Dossier);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn ask_scoped_blocking_persists_session_and_resolves_evidence_cards() {
    let (dir, paths) = make_test_workspace("ask_scoped");
    let backend = M3AlanBackend::mock_fn(|_prompt| {
        Ok(M3MockReply {
            text: "See [report:AAPL] and [dossier:AAPL] for verified numbers.".to_owned(),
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
            input_tokens: 100,
            output_tokens: 50,
            error: None,
        })
    });

    let scope = AlanScope::Company("AAPL".into());
    let reply = ask_scoped_blocking_with_backend(
        &paths,
        &scope,
        UiLang::En,
        "What is AAPL's moat?",
        Duration::from_secs(10),
        backend,
    )
    .unwrap();

    assert!(reply.prose.contains("[report:AAPL]"));
    assert!(!reply.evidence_tokens.is_empty());
    assert!(!reply.turing_tape.is_empty());
    assert!(reply.session_path.is_file());

    let persisted = alan_session::load_alan_session(&paths, &scope);
    assert_eq!(persisted.messages.len(), 2);
    let _ = std::fs::remove_dir_all(dir);
}
