use super::*;
use crate::alan_client::M3MockReply;
use crate::budget;
use crate::budget::BudgetConfig;
use crate::lake_l1::{LakeEventRow, SignalEvidence, SignalStatus};
use crate::lake_l1::{SignalInboxRow, SignalKind};
use crate::model::Dossier;
use crate::model::{
    AnnualFinancials, CompanyEntry, DataSource, DecisionJournal, FieldProvenance, HumanJudgment,
    Latticework, PriceSnapshot, RawCompanyFactsSummary, ValuationAssumptions, WatchlistFile,
};
use duckdb::Connection;
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;

struct TempWorkspace {
    root: PathBuf,
    paths: WorkspacePaths,
}

impl TempWorkspace {
    fn new(tag: &str) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let root = std::env::temp_dir().join(format!(
            "m3_proactive_test_{tag}_{}_{}",
            std::process::id(),
            nanos
        ));
        let _ = fs::remove_dir_all(&root);
        let paths = WorkspacePaths::from_root(root.clone());
        fs::create_dir_all(&paths.workbench_dir).unwrap();
        fs::create_dir_all(paths.workbench_dir.join("dossiers")).unwrap();
        fs::create_dir_all(paths.data_dir.join("raw/sec")).unwrap();
        fs::create_dir_all(paths.data_dir.join("raw/prices")).unwrap();
        fs::create_dir_all(paths.data_dir.join("computed")).unwrap();
        Self { root, paths }
    }
}

impl Drop for TempWorkspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn sample_company(ticker: &str, bucket: Bucket, cik: &str) -> CompanyEntry {
    CompanyEntry {
        ticker: ticker.to_owned(),
        name: format!("{ticker} Corp."),
        bucket,
        source: DataSource::SecEdgar,
        cik: Some(cik.to_owned()),
        currency: "USD".to_owned(),
        circle: "Software".to_owned(),
        too_hard_reason: (bucket == Bucket::TooHard).then(|| "Unclear".to_owned()),
        assumptions: ValuationAssumptions {
            multiple_low: Decimal::from(15),
            multiple_high: Decimal::from(20),
            target_return_pct: Decimal::from(10),
            expected_growth_pct: Decimal::from(8),
            strike_price_override: None,
        },
    }
}

fn seed_financials_and_price(paths: &WorkspacePaths, ticker: &str, cik: &str, price_val: i64) {
    let facts = RawCompanyFactsSummary {
        schema_version: crate::edgar::SEC_FACTS_SCHEMA_VERSION,
        extractor_version: crate::edgar::SEC_EXTRACTOR_VERSION,
        ticker: ticker.to_owned(),
        entity_name: format!("{ticker} Corp."),
        cik: cik.to_owned(),
        source_url: format!("https://data.sec.gov/api/xbrl/companyfacts/CIK{cik}.json"),
        raw_sha256: format!("sha-{ticker}"),
        fetched_at_ms: 1_700_000_000_000,
        annuals: vec![AnnualFinancials {
            fiscal_year: 2025,
            period_end: "2025-12-31".to_owned(),
            filed: Some("2026-02-15".to_owned()),
            revenue: Decimal::from(1_000_000_000i64),
            gross_profit: Decimal::from(750_000_000i64),
            ebit: Decimal::from(300_000_000i64),
            tax_expense: Decimal::from(60_000_000i64),
            pretax_income: Decimal::from(300_000_000i64),
            ocf: Decimal::from(320_000_000i64),
            capex: Decimal::from(20_000_000i64),
            sbc: Decimal::from(20_000_000i64),
            buybacks: Decimal::from(50_000_000i64),
            cash_and_st: Some(Decimal::from(200_000_000i64)),
            total_debt: Decimal::from(50_000_000i64),
            equity: Decimal::from(800_000_000i64),
            diluted_shares: Decimal::from(100_000_000i64),
            ending_shares: Decimal::from(100_000_000i64),
            provenance: vec![FieldProvenance {
                field: "ocf".to_owned(),
                source_tag: "us-gaap:NetCashProvidedByUsedInOperatingActivities".to_owned(),
                filed: Some("2026-02-15".to_owned()),
                period_end: "2025-12-31".to_owned(),
                note: None,
            }],
        }],
        ttm: None,
        manual_note: None,
    };
    store::write_json_atomic(&paths.sec_facts_summary_path(ticker), &facts).unwrap();
    let price = PriceSnapshot {
        schema_version: 1,
        symbol: ticker.to_owned(),
        price: Decimal::from(price_val),
        previous_close: Some(Decimal::from(price_val)),
        currency: "USD".to_owned(),
        exchange: "NASDAQ".to_owned(),
        market_time_ms: Some(store::now_ms()),
        fetched_at_ms: store::now_ms(),
        source_url: "https://example.com/quote".to_owned(),
    };
    store::write_json_atomic(&paths.price_path(ticker), &price).unwrap();
}

fn seed_watchlist_and_journal(paths: &WorkspacePaths, companies: Vec<CompanyEntry>) {
    let wl = WatchlistFile {
        schema_version: 1,
        benchmark_symbol: "^GSPC".to_owned(),
        default_target_return_pct: Decimal::from(10),
        companies,
    };
    store::save_watchlist(paths, &wl).unwrap();
    let journal = DecisionJournal {
        schema_version: 1,
        account_note: "test".to_owned(),
        currency: "USD".to_owned(),
        starting_cash: Decimal::from(100_000),
        cash_balance: Decimal::from(100_000),
        benchmark_symbol: "^GSPC".to_owned(),
        benchmark_start_price: None,
        positions: Vec::new(),
        entries: Vec::new(),
    };
    store::save_journal(paths, &journal).unwrap();
}

fn mock_sequence_backend(responses: Vec<&'static str>) -> M3AlanBackend {
    let queue = Mutex::new(std::collections::VecDeque::from(responses));
    M3AlanBackend::mock_fn(move |_| {
        let text = queue
            .lock()
            .ok()
            .and_then(|mut q| q.pop_front())
            .unwrap_or_default();
        Ok(M3MockReply {
            text: text.to_owned(),
            input_tokens: 100,
            output_tokens: 40,
            ..Default::default()
        })
    })
}

fn sample_signal(signal_id: &str, ticker: &str, kind: SignalKind) -> SignalInboxRow {
    let now = store::now_ms();
    SignalInboxRow {
        signal_id: signal_id.to_owned(),
        kind,
        score: 85.0,
        primary_ticker: ticker.to_owned(),
        tickers: vec![ticker.to_owned()],
        title: format!("{ticker} filed 8-K Item 5.02"),
        summary: "Executive transition and margin guidance update.".to_owned(),
        evidence: vec![SignalEvidence {
            chunk_id: Some("chk-1".to_owned()),
            ticker: ticker.to_owned(),
            doc_type: "8-K".to_owned(),
            section: "item_5_02".to_owned(),
            filing_date: Some("2026-11-25".to_owned()),
            title: "Item 5.02".to_owned(),
            quote: "CFO resigned effective immediately; gross margin declined 450 bps.".to_owned(),
            source_url: "https://www.sec.gov/Archives/edgar/data/1/8k.htm".to_owned(),
            similarity: 0.92,
        }],
        status: SignalStatus::Unread,
        event_id: None,
        created_at_ms: now,
        updated_at_ms: now,
    }
}

#[test]
fn schema_and_crud_roundtrip_on_in_memory_duckdb() {
    let conn = Connection::open_in_memory().unwrap();
    assert!(!has_proactive_tables(&conn).unwrap());
    ensure_proactive_schema(&conn).unwrap();
    ensure_proactive_schema(&conn).unwrap();
    assert!(has_proactive_tables(&conn).unwrap());

    let now = 1_795_000_000_000u64;
    let rec = SignalTriageRecord {
        signal_id: "sig-1".to_owned(),
        ticker: "aapl".to_owned(),
        verdict: TriageVerdict::FalsificationAlert,
        inference: Default::default(),
        headline: "Services margin hit".to_owned(),
        rationale: "Matched metric".to_owned(),
        matched_metrics: vec!["Services gross margin < 68%".to_owned()],
        suggested_metrics: vec![],
        quotes: vec![TriageQuote {
            section: "item_7".to_owned(),
            filing_date: Some("2026-11-01".to_owned()),
            quote: "Services gross margin fell to 66.5%.".to_owned(),
            source_url: "https://sec.gov/aapl".to_owned(),
            ..Default::default()
        }],
        fallback_no_metrics_warning: false,
        model_used: "gpt-5.4".to_owned(),
        tokens_used: 1_200,
        cost_usd: Decimal::new(12, 3),
        created_at_ms: now,
    };
    upsert_signal_triage(&conn, &rec).unwrap();

    let fetched = get_signal_triage(&conn, "sig-1").unwrap().unwrap();
    assert_eq!(fetched.ticker, "AAPL");
    assert_eq!(fetched.verdict, TriageVerdict::FalsificationAlert);
    assert_eq!(fetched.cost_usd, Decimal::new(12, 3));
    assert_eq!(
        list_signal_triages(
            &conn,
            Some("AAPL"),
            Some(TriageVerdict::FalsificationAlert),
            10
        )
        .unwrap()
        .len(),
        1
    );
    assert_eq!(count_triages_since(&conn, now - 1000).unwrap(), 1);

    let briefing = CircleBriefing {
        briefing_id: "briefing-daily-2026-11-26".to_owned(),
        period: BriefingPeriod::Daily,
        period_key: "2026-11-26".to_owned(),
        generated_at_ms: now,
        lang: UiLang::En,
        is_quiet: false,
        pending_verification_count: 0,
        headline: "Circle Daily Briefing".to_owned(),
        executive_summary: Some("Watch AAPL margin trend.".to_owned()),
        summary_tokens_used: 300,
        summary_cost_usd: Decimal::new(3, 3),
        strike_radar: vec![],
        filing_deltas: vec![],
        watchdog_hits: vec![],
    };
    upsert_circle_briefing(&conn, &briefing).unwrap();
    let latest = latest_circle_briefing(&conn, Some(BriefingPeriod::Daily))
        .unwrap()
        .unwrap();
    assert_eq!(latest.briefing_id, briefing.briefing_id);
    assert_eq!(
        count_briefing_summaries_since(&conn, now - 1000).unwrap(),
        1
    );

    let (tok, usd) = monthly_proactive_usage(&conn, now - 10_000).unwrap();
    assert_eq!(tok, 1_500);
    assert_eq!(usd, Decimal::new(15, 3));
}

#[test]
fn eligibility_and_prompt_fallback_respect_q2_and_q3() {
    assert!(is_proactive_triage_eligible(Some(Bucket::Watch)));
    assert!(is_proactive_triage_eligible(Some(Bucket::Core)));
    assert!(!is_proactive_triage_eligible(Some(Bucket::Out)));
    assert!(!is_proactive_triage_eligible(Some(Bucket::TooHard)));
    assert!(!is_proactive_triage_eligible(None));

    let sig = sample_signal("sig-q3", "VRSN", SignalKind::RedFlag);
    let mut dossier = Dossier::from_draft_and_preserved_judgment(
        1,
        "VRSN".to_owned(),
        "VeriSign".to_owned(),
        "2026-11-20".to_owned(),
        "manual".to_owned(),
        "Registry".to_owned(),
        Latticework {
            microeconomics: "Monopoly".to_owned(),
            ecology: "ICANN".to_owned(),
            psychology_incentives: "Buybacks".to_owned(),
            capital_allocation: "Clean".to_owned(),
        },
        vec!["ICANN removes .com price cap renewal".to_owned()],
        vec![],
        HumanJudgment::pending(),
    );
    let (prompt_fb, warn_fb) = compose_l15_triage_prompt(&sig, Some(&dossier), None);
    assert!(warn_fb && prompt_fb.contains("ICANN removes .com price cap renewal"));
    let c = crate::domain_types::HumanJudgmentConfirmation::with_falsification_metrics(
        dossier.human_judgment(),
        vec![".com domain base shrinks > 2% YoY".to_owned()],
        "2026-11-20",
    );
    dossier.apply_human_judgment(&c.unwrap());
    let (prompt_ok, warn_ok) = compose_l15_triage_prompt(&sig, Some(&dossier), None);
    assert!(!warn_ok && prompt_ok.contains(".com domain base shrinks > 2% YoY"));
}

#[test]
fn parse_l15_triage_response_handles_fenced_json_and_malformed_text() {
    let sig = sample_signal("sig-parse", "MCO", SignalKind::Strike);
    let fenced = "```json\n{\n  \"verdict\": \"noise\",\n  \"headline\": \"Routine 8-K\",\n  \"rationale\": \"Director re-election only.\",\n  \"matched_metrics\": [],\n  \"suggested_metrics\": [\"Issuance volume < -15%\"],\n  \"quotes\": []\n}\n```";
    let rec = parse_l15_triage_response(
        fenced,
        &sig,
        true,
        "gpt-5.4",
        140,
        Decimal::new(2, 3),
        1_795_000_000_000,
    );
    assert_eq!(rec.verdict, TriageVerdict::Noise);
    assert_eq!(rec.headline, "Routine 8-K");
    assert!(rec.fallback_no_metrics_warning);
    assert!(rec.quotes.is_empty());

    for broken in [
        "Potential falsification_alert: gross margin fell sharply.",
        r#"{"headline":"material"}"#,
        r#"{"verdict":"noise","quotes":[["MCO","item_5_02","2026-11-25","CFO"]]}"#,
        r#"{"verdict":"noise","quotes":[{"status":"verbatim_verified","quote":"fake"}]}"#,
    ] {
        let rec = parse_l15_triage_response(broken, &sig, false, "mock", 100, Decimal::ZERO, 1);
        assert_eq!(rec.verdict, TriageVerdict::NeedsVerification);
        assert!(rec.quotes.is_empty());
    }
}

#[test]
fn filing_match_verifies_only_the_text_and_never_the_inference() -> Result<()> {
    use TextStatus::*;
    use serde_json::json;
    let mut sig = sample_signal("sig-citations", "MCO", SignalKind::RedFlag);
    let mut prior = sig.evidence[0].clone();
    prior.filing_date = Some("2025-11-25".into());
    prior.quote = "CFO was appointed".into();
    sig.evidence.push(prior);
    let cite = |ticker, date, quote, paraphrase| {
        json!({
            "ticker":ticker, "section":"item_5_02", "filing_date":date,
            "source_url":sig.evidence[0].source_url, "quote":quote, "paraphrase":paraphrase
        })
    };
    let date = "2026-11-25";
    let exact = "CFO resigned effective immediately";
    let raw = json!({"verdict":"material","rationale":"The CFO kept the job.","quotes":[
        cite("MCO", date, exact, false),
        cite("OTHER", date, exact, false),
        cite("MCO", "2025-11-25", exact, false),
        cite("MCO", date, "CFO was appointed", false),
        cite("MCO", date, "CFO resigned immediately", false),
        cite("MCO", date, "CFO resigned effective tomorrow", false),
        cite("MCO", date, "The CFO left", true),
    ]});
    let parse = |sig: &SignalInboxRow| {
        parse_l15_triage_response(&raw.to_string(), sig, false, "mock", 1, Decimal::ZERO, 1)
    };
    let rec = parse(&sig);
    assert_eq!(rec.inference, InferenceStatus::UnverifiedInference);
    assert_eq!(rec.quotes[0].status, VerbatimVerified);
    assert!(
        rec.quotes[1..6]
            .iter()
            .all(|q| q.status == NeedsVerification)
    );
    assert_eq!(rec.quotes[6].status, Paraphrase);
    let conn = Connection::open_in_memory()?;
    upsert_signal_triage(&conn, &rec)?;
    assert_eq!(get_signal_triage(&conn, &sig.signal_id)?, Some(rec));
    let mut summary = sig.clone();
    summary.evidence[0].chunk_id = None;
    assert_eq!(parse(&summary).quotes[0].status, NeedsVerification);
    sig.evidence[0].ticker = "OTHER".into();
    assert_eq!(parse(&sig).quotes[0].status, NeedsVerification);
    let (prompt, _) = compose_l15_triage_prompt(&sig, None, None);
    assert!(!prompt.contains(exact));
    Ok(())
}

#[tokio::test]
async fn run_l15_circle_triage_enforces_q2_q3_and_q9_quotas() {
    let ws = TempWorkspace::new("triage_e2e");
    seed_watchlist_and_journal(
        &ws.paths,
        vec![
            sample_company("COST", Bucket::Core, "0000909832"),
            sample_company("VRSN", Bucket::Watch, "0001014473"),
            sample_company("INTC", Bucket::TooHard, "0000050863"),
        ],
    );

    let lake = LakeDb::open(&ws.paths).unwrap();
    lake.ensure_l1_schema(&ws.paths).unwrap();
    lake.ensure_l2_schema().unwrap();
    ensure_proactive_schema(&lake.conn).unwrap();

    let signals = vec![
        sample_signal("sig-cost", "COST", SignalKind::RedFlag),
        sample_signal("sig-vrsn", "VRSN", SignalKind::Strike),
        sample_signal("sig-intc", "INTC", SignalKind::RedFlag),
        sample_signal("sig-nvda", "NVDA", SignalKind::Discovery),
    ];
    lake.upsert_signals(&signals).unwrap();

    let backend = mock_sequence_backend(vec![
        r#"{"verdict":"noise","headline":"Routine filing","rationale":"No thesis impact","matched_metrics":[],"suggested_metrics":["Renewal rate < 90%"],"quotes":[]}"#,
        r#"{"verdict":"falsification_alert","headline":"Margin thesis alert","rationale":"Gross margin dropped 450 bps","matched_metrics":["Premortem"],"suggested_metrics":[],"quotes":[]}"#,
    ]);

    let summary = run_l15_circle_triage_with_backend(
        &ws.paths,
        &lake,
        10,
        false,
        Some((backend, "mock-model".to_owned())),
    )
    .await
    .unwrap();

    // Only COST (Core/IN) and VRSN (Watch) are evaluated; INTC (TooHard) and NVDA (non-Circle) stay at 0 LLM tokens.
    assert_eq!(summary.evaluated, 2);
    assert_eq!(summary.skipped_outside_circle, 2);
    assert_eq!(summary.noise_count, 1);
    assert_eq!(summary.falsification_alert_count, 1);
    assert!(summary.tokens_used > 0);

    // Q3: Noise verdict NEVER deletes/archives signals, and FalsificationAlert NEVER triggers Deep Research.
    let inbox_after = lake.list_inbox_signals(None, None, 20).unwrap();
    assert_eq!(inbox_after.len(), 4);
    assert!(
        inbox_after
            .iter()
            .all(|row| row.status == SignalStatus::Unread)
    );
    assert!(lake.list_research_runs(None, 10).unwrap().is_empty());

    // Re-running skips already-triaged signals.
    let rerun = run_l15_circle_triage_with_backend(
        &ws.paths,
        &lake,
        10,
        false,
        Some((mock_sequence_backend(vec![]), "mock-model".to_owned())),
    )
    .await
    .unwrap();
    assert_eq!(rerun.evaluated, 0);
    assert_eq!(rerun.skipped_already_triaged, 2);
    assert_eq!(rerun.tokens_used, 0);

    // Daily quota blocking enforces 0 additional LLM tokens.
    lake.upsert_signals(&[sample_signal("sig-cost-2", "COST", SignalKind::RedFlag)])
        .unwrap();
    let tight_cfg = BudgetConfig {
        daily_triage_quota: 2,
        ..BudgetConfig::default()
    };
    budget::save_budget_config(&ws.paths, &tight_cfg).unwrap();
    let blocked = run_l15_circle_triage_with_backend(
        &ws.paths,
        &lake,
        10,
        false,
        Some((mock_sequence_backend(vec![]), "mock-model".to_owned())),
    )
    .await
    .unwrap();
    assert_eq!(blocked.evaluated, 0);
    assert_eq!(blocked.skipped_budget_or_quota, 1);
    assert!(blocked.budget_reason.is_some());
}

fn quiet_circle(tag: &str) -> Result<(TempWorkspace, LakeDb)> {
    let ws = TempWorkspace::new(tag);
    seed_watchlist_and_journal(
        &ws.paths,
        vec![sample_company("COST", Bucket::Core, "0000909832")],
    );
    seed_financials_and_price(&ws.paths, "COST", "0000909832", 500);
    let lake = LakeDb::open(&ws.paths)?;
    lake.ensure_l1_schema(&ws.paths)?;
    ensure_proactive_schema(&lake.conn)?;
    Ok((ws, lake))
}

fn discovery_triage(sig: &SignalInboxRow, raw: &str) -> SignalTriageRecord {
    parse_l15_triage_response(raw, sig, false, "mock", 1, Decimal::ZERO, store::now_ms())
}

#[tokio::test]
async fn pending_discovery_blocks_quiet_briefing_until_resolved() -> Result<()> {
    let (ws, lake) = quiet_circle("pending")?;
    let sig = sample_signal("pending", "COST", SignalKind::Discovery);
    lake.upsert_signals(std::slice::from_ref(&sig))?;
    let mut rec = discovery_triage(&sig, "broken");
    assert_eq!(rec.verdict, TriageVerdict::NeedsVerification);
    lake.upsert_signal_triage(&rec)?;
    let (period, lang) = (BriefingPeriod::Daily, UiLang::En);
    let build = || {
        let backend = Some(mock_sequence_backend(vec!["No Fat Pitches · Stay Patient"]));
        generate_and_save_briefing_with_backend(&ws.paths, &lake, period, lang, true, backend)
    };
    let b = build().await?;
    assert!(b.strike_radar.is_empty() && b.filing_deltas.is_empty() && b.watchdog_hits.is_empty());
    assert!(!b.is_quiet);
    assert_eq!(b.pending_verification_count, 1);
    assert!(b.headline.contains("Pending verification (1)"));
    assert!(b.executive_summary.is_none());
    assert!(!b.headline.contains("No Fat Pitches"));
    rec.created_at_ms = 1;
    lake.upsert_signal_triage(&rec)?;
    assert!(!build().await?.is_quiet);
    lake.upsert_signal_triage(&discovery_triage(&sig, r#"{"verdict":"noise"}"#))?;
    let resolved = build().await?;
    assert_eq!(resolved.pending_verification_count, 0);
    assert!(resolved.is_quiet);
    Ok(())
}

#[tokio::test]
async fn calm_briefing_quiet_uses_zero_tokens_and_active_summarizes_once() {
    let (ws, lake) = quiet_circle("briefing_e2e").unwrap();
    let generate = |period, lang, reply| {
        let backend = Some(mock_sequence_backend(vec![reply]));
        generate_and_save_briefing_with_backend(&ws.paths, &lake, period, lang, true, backend)
    };
    let quiet_briefing = generate(BriefingPeriod::Daily, UiLang::En, "unexpected")
        .await
        .unwrap();
    assert!(quiet_briefing.is_quiet);
    assert_eq!(quiet_briefing.headline, "No Fat Pitches · Stay Patient");
    assert!(quiet_briefing.executive_summary.is_none());
    assert_eq!(quiet_briefing.summary_tokens_used, 0);

    // Now move COST into Strike Zone ($15/share) + add recent filing event + Watchdog Material hit.
    seed_financials_and_price(&ws.paths, "COST", "0000909832", 15);
    let now = store::now_ms();
    lake.upsert_events(&[LakeEventRow {
        event_id: "ev-cost-8k".to_owned(),
        source: "sec".to_owned(),
        cik: Some("0000909832".to_owned()),
        ticker: Some("COST".to_owned()),
        event_type: "8-K".to_owned(),
        occurred_at_ms: now,
        filing_date: Some("2026-11-26".to_owned()),
        title: "COST 8-K".to_owned(),
        summary: "Membership fee adjustment disclosed.".to_owned(),
        url: "https://sec.gov/cost-8k".to_owned(),
        metadata_json: "{}".to_owned(),
        processed_mask: 0,
    }])
    .unwrap();
    let sig = sample_signal("sig-cost-mat", "COST", SignalKind::Discovery);
    let rec = discovery_triage(&sig, r#"{"verdict":"material"}"#);
    upsert_signal_triage(&lake.conn, &rec).unwrap();

    let reply = "COST entered the strike zone with an 8-K fee disclosure.";
    let active_briefing = generate(BriefingPeriod::Daily, UiLang::En, reply)
        .await
        .unwrap();
    assert!(!active_briefing.is_quiet);
    assert_eq!(active_briefing.strike_radar.len(), 1);
    assert!(active_briefing.strike_radar[0].in_strike_zone);
    assert_eq!(active_briefing.filing_deltas.len(), 1);
    assert_eq!(active_briefing.watchdog_hits.len(), 1);
    assert!(active_briefing.executive_summary.is_some());
    assert!(active_briefing.summary_tokens_used > 0);
    assert_eq!(lake.count_briefing_summaries_today(now).unwrap(), 1);

    // Second run same day hits daily_briefing_summary_quota = 1 and uses 0 extra LLM tokens.
    let quota_limited = generate(BriefingPeriod::Weekly, UiLang::Zh, "unexpected")
        .await
        .unwrap();
    assert!(!quota_limited.is_quiet);
    assert!(quota_limited.executive_summary.is_none());
    assert_eq!(quota_limited.summary_tokens_used, 0);

    // Moving COST to WATCH at the same discount keeps it in strike_radar as a Watchlist
    // Discount, while `in_strike_zone` MUST become false (only IN / Bucket::Core qualifies).
    seed_watchlist_and_journal(
        &ws.paths,
        vec![sample_company("COST", Bucket::Watch, "0000909832")],
    );
    let watch_briefing =
        generate_and_save_briefing(&ws.paths, &lake, BriefingPeriod::Daily, UiLang::En, false)
            .await
            .unwrap();
    assert_eq!(watch_briefing.strike_radar.len(), 1);
    assert_eq!(watch_briefing.strike_radar[0].bucket, Bucket::Watch);
    assert!(!watch_briefing.strike_radar[0].in_strike_zone);
}
