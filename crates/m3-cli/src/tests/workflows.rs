use super::*;
use m3_core::{alan_interrogator::AlanScope, app_control::AppControlRequest, lake_l2};

#[test]
fn cli_l2_budget_themes_research_status_and_budget_blocked_run() {
    use m3_core::{
        budget::BudgetConfig,
        lake_l1::DocChunkRow,
        lake_l2::{ResearchRunRow, ResearchRunStatus},
        latent::{
            LOCAL_EMBEDDING_DIM, LOCAL_EMBEDDING_MODEL, encode_embedding_json, local_embed,
            sha256_hex,
        },
    };

    let dir = std::env::temp_dir().join(format!(
        "m3-cli-l2-suite-{}-{}",
        std::process::id(),
        store::now_ms()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("workbench/dossiers")).unwrap();
    let paths = WorkspacePaths::from_root(dir.clone());

    store::save_watchlist(
        &paths,
        &WatchlistFile {
            schema_version: 1,
            benchmark_symbol: "^GSPC".into(),
            default_target_return_pct: Decimal::from(10),
            companies: Vec::new(),
        },
    )
    .unwrap();

    // 1. Unsynced defaults for budget status, research status, themes list, and error for themes sync.
    let b_init = run(&paths, &["budget".into(), "status".into()]).unwrap();
    assert_eq!(b_init["ok"], true);
    assert_eq!(b_init["data"]["config"]["monthly_budget_usd"], "10");
    assert_eq!(b_init["data"]["remaining_monthly_usd"], "10");
    assert_eq!(b_init["data"]["usage"]["total_runs"], 0);

    let r_init = run(&paths, &["research".into(), "status".into()]).unwrap();
    assert_eq!(r_init["ok"], true);
    assert_eq!(r_init["data"]["count"], 0);

    let t_init = run(&paths, &["themes".into(), "list".into()]).unwrap();
    assert_eq!(t_init["ok"], true);
    assert_eq!(t_init["data"]["clusters"].as_array().unwrap().len(), 0);

    let t_sync_err = run(&paths, &["themes".into(), "sync".into()]).unwrap_err();
    assert!(t_sync_err.to_string().contains("m3 universe sync"));

    // Flag validation for research run & research status.
    assert!(run(&paths, &["research".into(), "run".into()]).is_err());
    assert!(
        run(
            &paths,
            &[
                "research".into(),
                "run".into(),
                "ADSK".into(),
                "--trigger".into(),
                "bogus".into()
            ]
        )
        .is_err()
    );
    assert!(
        run(
            &paths,
            &[
                "research".into(),
                "status".into(),
                "--limit".into(),
                "0".into()
            ]
        )
        .is_err()
    );

    // 2. Seed synthetic L0/L1 lakehouse + one historical L2 research run.
    let snapshot = vec![
        synthetic_universe_row(SyntheticRowSpec {
            ticker: "ADSK",
            cik: "0000769397",
            sic: Some(7372),
            sic_desc: Some("Prepackaged Software"),
            is_financial: false,
            roic_5y: Some(28),
            gm_5y: Some(91),
            sbc_ocf: Some(42),
            share_3y: Some(-2),
            dist: Some(12),
            fcf_yield: Some(4),
            quality: 82,
        }),
        synthetic_universe_row(SyntheticRowSpec {
            ticker: "PTC",
            cik: "0000857005",
            sic: Some(7372),
            sic_desc: Some("Prepackaged Software"),
            is_financial: false,
            roic_5y: Some(22),
            gm_5y: Some(80),
            sbc_ocf: Some(18),
            share_3y: Some(1),
            dist: Some(-5),
            fcf_yield: Some(5),
            quality: 86,
        }),
    ];

    {
        let mut db = LakeDb::open(&paths).unwrap();
        db.replace_sec_lake_data(&[], &[], &[], &snapshot).unwrap();
        db.ensure_l1_schema(&paths).unwrap();
        let adsk_text =
            "Autodesk CAD subscription design software for architecture and engineering.";
        let ptc_text = "PTC industrial CAD PLM subscription software for manufacturing.";
        db.upsert_doc_chunks(&[
            DocChunkRow {
                chunk_id: "chunk-adsk-theme".into(),
                cik: "0000769397".into(),
                ticker: "ADSK".into(),
                doc_type: "10-K".into(),
                source_id: "acc-adsk".into(),
                period_end: Some("2026-01-31".into()),
                filing_date: Some("2026-03-10".into()),
                section: "item_1".into(),
                title: "Business".into(),
                content: adsk_text.into(),
                content_sha256: sha256_hex(adsk_text.as_bytes()),
                source_url: "https://www.sec.gov/adsk".into(),
                embedding_model: LOCAL_EMBEDDING_MODEL.into(),
                embedding_dim: LOCAL_EMBEDDING_DIM,
                embedding_json: encode_embedding_json(&local_embed(adsk_text)),
            },
            DocChunkRow {
                chunk_id: "chunk-ptc-theme".into(),
                cik: "0000857005".into(),
                ticker: "PTC".into(),
                doc_type: "10-K".into(),
                source_id: "acc-ptc".into(),
                period_end: Some("2025-09-30".into()),
                filing_date: Some("2025-11-15".into()),
                section: "item_1".into(),
                title: "Business".into(),
                content: ptc_text.into(),
                content_sha256: sha256_hex(ptc_text.as_bytes()),
                source_url: "https://www.sec.gov/ptc".into(),
                embedding_model: LOCAL_EMBEDDING_MODEL.into(),
                embedding_dim: LOCAL_EMBEDDING_DIM,
                embedding_json: encode_embedding_json(&local_embed(ptc_text)),
            },
        ])
        .unwrap();

        db.insert_research_run(&ResearchRunRow {
            run_id: "run-hist-1".into(),
            ticker: "ADSK".into(),
            trigger: "manual".into(),
            focus: Some("moat".into()),
            model: "test-model".into(),
            input_tokens: 1_000,
            output_tokens: 500,
            cost_usd: Decimal::new(15, 2),
            started_at_ms: store::now_ms().saturating_sub(1_000),
            finished_at_ms: Some(store::now_ms()),
            status: ResearchRunStatus::Completed,
            error: None,
            memo_path: Some("workbench/memos/ADSK.md".into()),
            perspectives_json: "[]".into(),
            citations_json: "[]".into(),
        })
        .unwrap();
    }

    // 3. `m3 themes sync` + `m3 themes list`
    let t_sync = run(&paths, &["themes".into(), "sync".into()]).unwrap();
    assert_eq!(t_sync["ok"], true);
    assert!(t_sync["data"]["total_indexed_companies"].as_u64().unwrap() >= 2);
    assert!(!t_sync["data"]["clusters"].as_array().unwrap().is_empty());

    let t_list = run(&paths, &["themes".into(), "list".into()]).unwrap();
    assert_eq!(t_list["ok"], true);
    assert_eq!(
        t_list["data"]["clusters"].as_array().unwrap().len(),
        t_sync["data"]["clusters"].as_array().unwrap().len()
    );

    // 4. `m3 research status` + `m3 budget status`
    let r_status = run(
        &paths,
        &[
            "research".into(),
            "status".into(),
            "--ticker".into(),
            "adsk".into(),
            "--limit".into(),
            "5".into(),
        ],
    )
    .unwrap();
    assert_eq!(r_status["ok"], true);
    assert_eq!(r_status["data"]["count"], 1);
    assert_eq!(r_status["data"]["runs"][0]["run_id"], "run-hist-1");

    // 5. `m3 research run` with budget exhausted -> hard-blocked cleanly without LLM boot.
    budget::save_budget_config(
        &paths,
        &BudgetConfig {
            monthly_budget_usd: Decimal::ZERO,
            ..BudgetConfig::default()
        },
    )
    .unwrap();

    let blocked = run(
        &paths,
        &[
            "research".into(),
            "run".into(),
            "PTC".into(),
            "--focus".into(),
            "check moat".into(),
            "--trigger".into(),
            "cli".into(),
        ],
    )
    .unwrap();
    assert_eq!(blocked["ok"], false);
    assert_eq!(blocked["data"]["status"], "blocked_budget");
    assert_eq!(blocked["data"]["input_tokens"], 0);
    assert_eq!(blocked["data"]["cost_usd"], "0");

    let b_after = run(&paths, &["budget".into(), "status".into()]).unwrap();
    assert_eq!(b_after["ok"], true);
    assert_eq!(b_after["data"]["usage"]["completed_runs"], 1);
    assert_eq!(b_after["data"]["usage"]["blocked_runs"], 1);
    assert_eq!(b_after["data"]["usage"]["total_cost_usd"], "0.15");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cli_help_covers_all_commands_and_extracts_global_flags() {
    let root = help::render_root_help();
    let commands = [
        "status",
        "sync",
        "report",
        "dossier",
        "add",
        "journal",
        "ledger",
        "industry",
        "start",
        "universe",
        "events",
        "inbox",
        "themes",
        "research",
        "budget",
        "briefing",
        "triage",
        "falsification",
        "alan",
        "app",
        "mcp",
        "storage",
        "doctor",
        "workspace",
        "update",
        "version",
        "help",
    ];
    for cmd in commands {
        assert!(root.contains(cmd), "root help missing `{cmd}`");
        assert!(
            help::render_command_help(cmd).is_some(),
            "command help missing for `{cmd}`"
        );
    }
    assert!(help::render_command_help("nonexistent-command").is_none());
    assert!(
        help::render_command_help("mcp")
            .unwrap()
            .contains("--read-only")
    );

    let (fmt_pretty, stripped_pretty) =
        extract_global_format(&["status".into(), "--pretty".into()]);
    assert_eq!(fmt_pretty, OutputFormat::Pretty);
    assert_eq!(stripped_pretty, vec!["status".to_string()]);

    let (fmt_compact, stripped_compact) =
        extract_global_format(&["--json".into(), "doctor".into()]);
    assert_eq!(fmt_compact, OutputFormat::Compact);
    assert_eq!(stripped_compact, vec!["doctor".to_string()]);

    let (fmt_note_literal, preserved_note) = extract_global_format(&[
        "journal".into(),
        "record".into(),
        "--note".into(),
        "--pretty".into(),
    ]);
    assert_eq!(fmt_note_literal, OutputFormat::Auto);
    assert_eq!(
        preserved_note,
        vec![
            "journal".to_string(),
            "record".to_string(),
            "--note".to_string(),
            "--pretty".to_string(),
        ]
    );

    let (fmt_similar, stripped_similar) = extract_global_format(&[
        "universe".into(),
        "similar".into(),
        "AAPL".into(),
        "--ticker".into(),
        "--pretty".into(),
    ]);
    assert_eq!(fmt_similar, OutputFormat::Pretty);
    assert_eq!(
        stripped_similar,
        vec![
            "universe".to_string(),
            "similar".to_string(),
            "AAPL".to_string(),
            "--ticker".to_string(),
        ]
    );

    let (fmt_period, stripped_period) = extract_global_format(&[
        "briefing".into(),
        "show".into(),
        "--period".into(),
        "weekly".into(),
        "--json".into(),
    ]);
    assert_eq!(fmt_period, OutputFormat::Compact);
    assert_eq!(
        stripped_period,
        vec![
            "briefing".to_string(),
            "show".to_string(),
            "--period".to_string(),
            "weekly".to_string(),
        ]
    );

    let (fmt_verdict, stripped_verdict) = extract_global_format(&[
        "triage".into(),
        "status".into(),
        "--verdict".into(),
        "material".into(),
        "--pretty".into(),
    ]);
    assert_eq!(fmt_verdict, OutputFormat::Pretty);
    assert_eq!(
        stripped_verdict,
        vec![
            "triage".to_string(),
            "status".to_string(),
            "--verdict".to_string(),
            "material".to_string(),
        ]
    );
}

#[test]
fn cli_industry_list_and_show_emit_valid_schema() {
    let dir = std::env::temp_dir().join(format!(
        "m3-cli-industry-{}-{}",
        std::process::id(),
        store::now_ms()
    ));
    let _ = fs::remove_dir_all(&dir);
    let paths = WorkspacePaths::from_root(dir.clone());
    fs::create_dir_all(paths.industries_dir()).unwrap();

    let profile = industry::IndustryProfile {
        slug: "credit-ratings".into(),
        title: "Credit Ratings Oligopoly".into(),
        status: industry::IndustryStatus::InsideCircle,
        sic_codes: vec![7320],
        keywords: vec!["ratings".into(), "royalty".into()],
        bound_tickers: vec!["MCO".into()],
        multiple_low: Some(Decimal::from(20)),
        multiple_high: Some(Decimal::from(25)),
        key_kpis: vec!["Issuance volume".into()],
        feynman_questions: vec!["Why do issuers pay for two ratings?".into()],
        feynman_checked: vec![true],
        human_notes: "Regulatory moat.".into(),
        created_at_ms: 1000,
        updated_at_ms: 2000,
        last_research_run_id: None,
    };
    industry::save_industry(&paths, &profile).unwrap();
    industry::write_industry_primer_preserving_human_notes(
        &paths,
        "credit-ratings",
        "# Credit Ratings\nToll-bridge economics.",
        Some("Human memo"),
    )
    .unwrap();

    let listed = run(&paths, &["industry".into(), "list".into()]).unwrap();
    assert_eq!(listed["schema_version"], 1);
    assert_eq!(listed["ok"], true);
    assert_eq!(listed["data"]["count"], 1);
    assert_eq!(listed["data"]["industries"][0]["slug"], "credit-ratings");
    assert_eq!(listed["data"]["industries"][0]["has_primer"], true);
    assert_eq!(listed["data"]["industries"][0]["feynman_done"], 1);

    let shown = run(
        &paths,
        &["industry".into(), "show".into(), "credit-ratings".into()],
    )
    .unwrap();
    assert_eq!(shown["ok"], true);
    assert_eq!(
        shown["data"]["profile"]["title"],
        "Credit Ratings Oligopoly"
    );
    assert!(
        shown["data"]["primer_markdown"]
            .as_str()
            .unwrap()
            .contains("Toll-bridge economics")
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cli_doctor_emits_valid_schema() {
    let dir = std::env::temp_dir().join(format!(
        "m3-cli-doctor-{}-{}",
        std::process::id(),
        store::now_ms()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("workbench")).unwrap();
    let paths = WorkspacePaths::from_root(dir.clone());

    let report = cmd_doctor_for_workspace(Some(&paths), None).unwrap();
    assert_eq!(report["schema_version"], 1);
    assert_eq!(report["ok"], true);
    assert_eq!(report["data"]["healthy"], true);
    assert!(report["data"]["checks"].as_array().unwrap().len() >= 4);
    assert_eq!(report["data"]["workspace"]["exists"], true);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cli_falsification_crud_preserves_human_sovereignty() {
    let dir = std::env::temp_dir().join(format!(
        "m3-cli-falsification-{}-{}",
        std::process::id(),
        store::now_ms()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("workbench/dossiers")).unwrap();
    let paths = WorkspacePaths::from_root(dir.clone());

    let initial_dossier = m3_core::model::Dossier {
        schema_version: 1,
        ticker: "MCO".into(),
        name: "Moody's Corporation".into(),
        updated_at: "2026-11-25".into(),
        draft_source: "human_verified".into(),
        three_sentence_business: "Credit ratings toll bridge.".into(),
        latticework: m3_core::model::Latticework {
            microeconomics: "Duopoly pricing power".into(),
            ecology: "Debt capital markets".into(),
            psychology_incentives: "Institutional credential".into(),
            capital_allocation: "Buybacks".into(),
        },
        premortem: vec!["Private credit bypasses public ratings".into()],
        open_questions: vec![],
        human_judgment: m3_core::model::HumanJudgment {
            pending_human_review: false,
            my_stance: Some("Long-term compounder".into()),
            weight_rationale: Some("Toll bridge".into()),
            falsification_metrics: vec!["Operating margin < 35%".into()],
            feynman_checked_at: Some("2026-11-20".into()),
            evidence_snapshot_id: None,
        },
    };
    store::save_dossier(&paths, &initial_dossier).unwrap();
    let listed = run(&paths, &["falsification".into(), "mco".into()]).unwrap();
    assert_eq!(listed["ok"], true);
    assert_eq!(listed["data"]["ticker"], "MCO");
    assert_eq!(listed["data"]["count"], 1);
    assert_eq!(
        listed["data"]["falsification_metrics"][0],
        "Operating margin < 35%"
    );
    let added = run(
        &paths,
        &[
            "falsification".into(),
            "MCO".into(),
            "add".into(),
            "MIS revenue share < 45%".into(),
        ],
    )
    .unwrap();
    assert_eq!(added["data"]["count"], 2);
    assert_eq!(
        added["data"]["falsification_metrics"],
        json!(["Operating margin < 35%", "MIS revenue share < 45%"])
    );
    let removed = run(
        &paths,
        &[
            "falsification".into(),
            "MCO".into(),
            "remove".into(),
            "0".into(),
        ],
    )
    .unwrap();
    assert_eq!(removed["data"]["count"], 1);
    assert_eq!(
        removed["data"]["falsification_metrics"],
        json!(["MIS revenue share < 45%"])
    );

    let out_of_range = run(
        &paths,
        &[
            "falsification".into(),
            "MCO".into(),
            "remove".into(),
            "9".into(),
        ],
    );
    assert!(out_of_range.is_err());

    let reloaded = store::load_dossier(&paths, "MCO").unwrap().unwrap();
    assert_eq!(
        reloaded.human_judgment.my_stance.as_deref(),
        Some("Long-term compounder")
    );
    assert_eq!(
        reloaded.human_judgment.feynman_checked_at.as_deref(),
        Some("2026-11-20")
    );
    assert_eq!(
        reloaded.human_judgment.falsification_metrics,
        vec!["MIS revenue share < 45%".to_string()]
    );

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cli_briefing_and_triage_commands_execute_cleanly() {
    let dir = std::env::temp_dir().join(format!(
        "m3-cli-proactive-{}-{}",
        std::process::id(),
        store::now_ms()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("workbench")).unwrap();
    let paths = WorkspacePaths::from_root(dir.clone());

    store::save_watchlist(
        &paths,
        &WatchlistFile {
            schema_version: 1,
            benchmark_symbol: "^GSPC".into(),
            default_target_return_pct: Decimal::from(10),
            companies: vec![CompanyEntry {
                ticker: "MCO".into(),
                name: "Moody's Corporation".into(),
                bucket: Bucket::Core,
                source: DataSource::Manual,
                cik: Some("0001059556".into()),
                currency: "USD".into(),
                circle: "Ratings".into(),
                too_hard_reason: None,
                assumptions: ValuationAssumptions {
                    multiple_low: Decimal::from(20),
                    multiple_high: Decimal::from(24),
                    target_return_pct: Decimal::from(10),
                    expected_growth_pct: Decimal::from(8),
                    strike_price_override: None,
                },
            }],
        },
    )
    .unwrap();

    let preview = run(
        &paths,
        &[
            "briefing".into(),
            "show".into(),
            "--period".into(),
            "daily".into(),
        ],
    )
    .unwrap();
    assert_eq!(preview["ok"], true);
    assert_eq!(preview["data"]["source"], "preview");
    assert_eq!(preview["data"]["briefing"]["period"], "daily");
    assert_eq!(preview["data"]["briefing"]["is_quiet"], true);

    let generated = run(
        &paths,
        &[
            "briefing".into(),
            "run".into(),
            "--period".into(),
            "weekly".into(),
            "--no-llm".into(),
        ],
    )
    .unwrap();
    assert_eq!(generated["ok"], true);
    assert_eq!(generated["data"]["source"], "generated");
    assert_eq!(generated["data"]["briefing"]["period"], "weekly");
    assert_eq!(generated["data"]["briefing"]["summary_tokens_used"], 0);

    let shown_weekly = run(
        &paths,
        &["briefing".into(), "--period".into(), "weekly".into()],
    )
    .unwrap();
    assert_eq!(shown_weekly["ok"], true);
    assert_eq!(shown_weekly["data"]["source"], "persisted");
    assert_eq!(shown_weekly["data"]["briefing"]["period"], "weekly");

    let listed = run(
        &paths,
        &[
            "briefing".into(),
            "list".into(),
            "--period".into(),
            "weekly".into(),
            "--limit".into(),
            "5".into(),
        ],
    )
    .unwrap();
    assert_eq!(listed["ok"], true);
    assert_eq!(listed["data"]["count"], 1);

    let triage_status = run(
        &paths,
        &[
            "triage".into(),
            "--ticker".into(),
            "MCO".into(),
            "--verdict".into(),
            "material".into(),
            "--limit".into(),
            "10".into(),
        ],
    )
    .unwrap();
    assert_eq!(triage_status["ok"], true);
    assert_eq!(triage_status["data"]["count"], 0);
    assert_eq!(triage_status["data"]["daily_quota"], 10);

    let triage_dry = run(
        &paths,
        &[
            "triage".into(),
            "run".into(),
            "--dry-run".into(),
            "--limit".into(),
            "5".into(),
        ],
    )
    .unwrap();
    assert_eq!(triage_dry["ok"], true);
    assert_eq!(triage_dry["data"]["dry_run"], true);
    assert_eq!(triage_dry["data"]["evaluated"], 0);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn cli_alan_scope_session_and_validation() {
    use m3_core::alan_session::{
        AlanMessageRole, PersistedAlanMessage, PersistedAlanSession, save_alan_session,
    };

    let dir = std::env::temp_dir().join(format!(
        "m3-cli-alan-{}-{}",
        std::process::id(),
        store::now_ms()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("workbench")).unwrap();
    let paths = WorkspacePaths::from_root(dir.clone());

    assert_eq!(
        parse_alan_scope("company:cost").unwrap(),
        AlanScope::Company("COST".into())
    );
    assert_eq!(
        parse_alan_scope("industry:retail").unwrap(),
        AlanScope::Industry("retail".into())
    );
    assert_eq!(
        parse_alan_scope("briefing:latest").unwrap(),
        AlanScope::Briefing("latest".into())
    );
    assert_eq!(parse_alan_scope("portfolio").unwrap(), AlanScope::Portfolio);
    assert!(parse_alan_scope("company:").is_err());
    assert!(parse_alan_scope("unknown:x").is_err());

    // `extract_global_format` preserves `--pretty` inside `--prompt` / `--scope`.
    let (fmt, cleaned) = extract_global_format(&[
        "app".into(),
        "alan".into(),
        "--prompt".into(),
        "--pretty".into(),
        "--json".into(),
    ]);
    assert_eq!(fmt, OutputFormat::Compact);
    assert_eq!(
        cleaned,
        vec![
            "app".to_string(),
            "alan".to_string(),
            "--prompt".to_string(),
            "--pretty".to_string(),
        ]
    );

    // `m3 alan status` succeeds cleanly (even when no default profile exists) without secrets.
    let status = run(&paths, &["alan".into(), "status".into()]).unwrap();
    assert_eq!(status["ok"], true);
    assert!(status["data"].get("profiles").is_some());

    // `m3 alan test` & `m3 alan ask` flag validation.
    assert!(run(&paths, &["alan".into(), "test".into(), "--bogus".into()]).is_err());
    assert!(run(&paths, &["alan".into(), "ask".into(), "hello".into()]).is_err());
    assert!(
        run(
            &paths,
            &[
                "alan".into(),
                "ask".into(),
                "--scope".into(),
                "company:COST".into()
            ]
        )
        .is_err()
    );
    assert!(
        run(
            &paths,
            &[
                "alan".into(),
                "ask".into(),
                "--scope".into(),
                "company:COST".into(),
                "--lang".into(),
                "fr".into(),
                "hello".into()
            ]
        )
        .is_err()
    );
    assert!(
        run(
            &paths,
            &[
                "alan".into(),
                "ask".into(),
                "--scope".into(),
                "company:COST".into(),
                "--timeout".into(),
                "0".into(),
                "hello".into()
            ]
        )
        .is_err()
    );

    // `m3 alan session show` & `clear` roundtrip.
    let scope = AlanScope::Company("COST".into());
    let mut session = PersistedAlanSession::empty(&scope);
    session.messages.push(PersistedAlanMessage {
        id: "u-1".into(),
        role: AlanMessageRole::User,
        text: "Membership moat?".into(),
        raw_text: "Membership moat?".into(),
        created_at_ms: 1_700_000_000_000,
    });
    save_alan_session(&paths, &session).unwrap();

    let shown = run(
        &paths,
        &[
            "alan".into(),
            "session".into(),
            "show".into(),
            "--scope".into(),
            "company:cost".into(),
        ],
    )
    .unwrap();
    assert_eq!(shown["ok"], true);
    assert_eq!(shown["data"]["exists"], true);
    assert_eq!(shown["data"]["message_count"], 1);
    assert_eq!(
        shown["data"]["session"]["messages"][0]["text"],
        "Membership moat?"
    );

    let cleared = run(
        &paths,
        &[
            "alan".into(),
            "session".into(),
            "clear".into(),
            "--scope".into(),
            "company:COST".into(),
        ],
    )
    .unwrap();
    assert_eq!(cleared["ok"], true);
    assert_eq!(cleared["data"]["cleared"], true);

    let shown_after = run(
        &paths,
        &[
            "alan".into(),
            "session".into(),
            "show".into(),
            "--scope".into(),
            "company:COST".into(),
        ],
    )
    .unwrap();
    assert_eq!(shown_after["data"]["exists"], false);
    assert_eq!(shown_after["data"]["message_count"], 0);

    let _ = fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn cli_app_ipc_roundtrip_and_flag_validation() {
    use m3_core::app_control::{AppControlResponse, AppControlState};
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;

    let sock_path = PathBuf::from(format!(
        "/tmp/m3-cli-app-{}-{}.sock",
        std::process::id(),
        store::now_ms()
    ));
    let _ = fs::remove_file(&sock_path);

    // Validation errors on `m3 app` commands before touching any socket.
    assert!(cmd_app(&["navigate".into()]).is_err());
    assert!(cmd_app(&["navigate".into(), "--tab".into(), "bogus".into()]).is_err());
    assert!(cmd_app(&["alan".into()]).is_err());
    assert!(cmd_app(&["alan".into(), "--mode".into(), "wide".into()]).is_err());
    assert!(cmd_app(&["alan".into(), "--pin".into(), "maybe".into()]).is_err());
    assert!(cmd_app(&["action".into()]).is_err());
    assert!(cmd_app(&["screenshot".into()]).is_err());

    let listener = UnixListener::bind(&sock_path).unwrap();
    let server = std::thread::spawn(move || {
        for stream_res in listener.incoming().take(3) {
            let mut stream = stream_res.unwrap();
            let mut line = String::new();
            {
                let mut reader = BufReader::new(&stream);
                reader.read_line(&mut line).unwrap();
            }
            let req: AppControlRequest = serde_json::from_str(line.trim()).unwrap();
            let resp = match req {
                AppControlRequest::Ping => AppControlResponse {
                    ok: true,
                    state: Some(AppControlState {
                        active_tab: "inbox".into(),
                        ..Default::default()
                    }),
                    message: Some("pong".into()),
                    ..Default::default()
                },
                AppControlRequest::SetAlan {
                    mode,
                    scope,
                    pin,
                    submit,
                    ..
                } => AppControlResponse {
                    ok: true,
                    state: Some(AppControlState {
                        alan_stage_mode: mode.unwrap_or_default(),
                        alan_scope: scope.unwrap_or_default(),
                        alan_context_pinned: pin.unwrap_or(false),
                        alan_streaming: submit,
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                AppControlRequest::Screenshot { output_path } => AppControlResponse {
                    ok: false,
                    error: Some(format!("no window for {output_path}")),
                    ..Default::default()
                },
                _ => AppControlResponse::default(),
            };
            let mut out = serde_json::to_string(&resp).unwrap();
            out.push('\n');
            stream.write_all(out.as_bytes()).unwrap();
        }
    });

    let ping = execute_app_control_at(Some(&sock_path), &AppControlRequest::Ping, 2).unwrap();
    assert_eq!(ping["ok"], true);
    assert_eq!(ping["data"]["message"], "pong");
    assert_eq!(ping["data"]["state"]["active_tab"], "inbox");

    let set_alan = execute_app_control_at(
        Some(&sock_path),
        &AppControlRequest::SetAlan {
            mode: Some("split".into()),
            tab: Some("interrogate".into()),
            scope: Some("company:COST".into()),
            pin: Some(true),
            anchor_label: None,
            prompt: Some("Moat?".into()),
            submit: true,
        },
        2,
    )
    .unwrap();
    assert_eq!(set_alan["ok"], true);
    assert_eq!(set_alan["data"]["state"]["alan_stage_mode"], "split");
    assert_eq!(set_alan["data"]["state"]["alan_scope"], "company:COST");
    assert_eq!(set_alan["data"]["state"]["alan_context_pinned"], true);

    let shot_err = execute_app_control_at(
        Some(&sock_path),
        &AppControlRequest::Screenshot {
            output_path: "/tmp/m3.png".into(),
        },
        2,
    )
    .unwrap();
    assert_eq!(shot_err["ok"], false);
    assert!(
        shot_err["error"]
            .as_str()
            .unwrap()
            .contains("no window for /tmp/m3.png")
    );

    server.join().unwrap();
    let _ = fs::remove_file(&sock_path);
}

#[test]
fn cli_doctor_checks_alan_connection_and_stale_research_runs() {
    use m3_core::alan_connection::{AlanConnectionProfileSummary, AlanConnectionStatus};
    use m3_core::lake_l2::ResearchRunRow;

    let dir = std::env::temp_dir().join(format!(
        "m3-cli-doctor-enhanced-{}-{}",
        std::process::id(),
        store::now_ms()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("workbench")).unwrap();
    let paths = WorkspacePaths::from_root(dir.clone());

    let now = store::now_ms();
    {
        let db = LakeDb::open(&paths).unwrap();
        db.insert_research_run(&ResearchRunRow {
            run_id: "run-stale-1".into(),
            ticker: "COST".into(),
            trigger: "manual".into(),
            focus: None,
            model: "test".into(),
            input_tokens: 0,
            output_tokens: 0,
            cost_usd: Decimal::ZERO,
            started_at_ms: now.saturating_sub(DEFAULT_STALE_RESEARCH_RUN_MS + 60_000),
            finished_at_ms: None,
            status: lake_l2::ResearchRunStatus::Running,
            error: None,
            memo_path: None,
            perspectives_json: "[]".into(),
            citations_json: "[]".into(),
        })
        .unwrap();
    }

    // 1. Missing default Alan profile -> remediation shown, stale run count = 1.
    let doc_missing =
        cmd_doctor_for_workspace_with_alan(Some(&paths), None, Ok(AlanConnectionStatus::default()))
            .unwrap();
    assert_eq!(doc_missing["data"]["alan_connection"]["configured"], false);
    assert!(
        doc_missing["data"]["alan_connection"]["remediation"]
            .as_str()
            .unwrap()
            .contains("alan connection add")
    );
    let alan_check_missing = doc_missing["data"]["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "alan_connection")
        .unwrap();
    assert_eq!(alan_check_missing["ok"], false);
    let stale_check = doc_missing["data"]["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "stale_research_runs")
        .unwrap();
    assert_eq!(stale_check["ok"], false);
    assert_eq!(
        doc_missing["data"]["workspace"]["stale_running_research_runs"],
        1
    );

    // 2. Configured Alan profile -> non-secret hint shown, check ok: true.
    let configured_status = AlanConnectionStatus {
        default_profile: Some("openrouter-main".into()),
        profiles: vec![AlanConnectionProfileSummary {
            id: "openrouter-main".into(),
            provider: "openrouter".into(),
            model: Some("moonshotai/kimi-k2.6".into()),
            base_url: Some("https://openrouter.ai/api/v1".into()),
            project_id: None,
            location: None,
            has_secret: true,
            masked_hint: Some("sk-o••••1234".into()),
            is_default: true,
        }],
    };
    let doc_ok =
        cmd_doctor_for_workspace_with_alan(Some(&paths), None, Ok(configured_status)).unwrap();
    assert_eq!(doc_ok["data"]["alan_connection"]["configured"], true);
    let alan_check_ok = doc_ok["data"]["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["id"] == "alan_connection")
        .unwrap();
    assert_eq!(alan_check_ok["ok"], true);
    assert!(
        alan_check_ok["detail"]
            .as_str()
            .unwrap()
            .contains("sk-o••••1234")
    );

    // 3. `m3 research status` opportunistically reclaims the stale running run and preserves fresh runs.
    let fresh_now = store::now_ms();
    {
        let db = LakeDb::open(&paths).unwrap();
        db.insert_research_run(&ResearchRunRow {
            run_id: "run-fresh-1".into(),
            ticker: "COST".into(),
            trigger: "manual".into(),
            focus: None,
            model: "test".into(),
            input_tokens: 0,
            output_tokens: 0,
            cost_usd: Decimal::ZERO,
            started_at_ms: fresh_now.saturating_sub(30_000),
            finished_at_ms: None,
            status: lake_l2::ResearchRunStatus::Running,
            error: None,
            memo_path: None,
            perspectives_json: "[]".into(),
            citations_json: "[]".into(),
        })
        .unwrap();
    }
    let args = ["research", "status", "--ticker", "COST"].map(String::from);
    let r_status = run(&paths, &args).unwrap();
    assert_eq!(r_status["ok"], true);
    assert_eq!(r_status["data"]["reclaimed_stale_runs"], 1);
    let runs = r_status["data"]["runs"].as_array().unwrap();
    let fresh_row = runs.iter().find(|r| r["run_id"] == "run-fresh-1").unwrap();
    let stale_row = runs.iter().find(|r| r["run_id"] == "run-stale-1").unwrap();
    assert_eq!(fresh_row["status"], "running");
    assert_eq!(stale_row["status"], "failed");

    let _ = fs::remove_dir_all(&dir);
}
