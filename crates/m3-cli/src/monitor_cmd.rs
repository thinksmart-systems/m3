#![deny(clippy::float_arithmetic)]
//! Local operating-condition definitions and disclosure checks.
use anyhow::{Context, Result, bail, ensure};
use m3_core::{Ticker, WorkspacePaths, model::parse_decimal_token, operating_monitor::*, store};
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn metric(raw: &str) -> Result<OperatingMetricKind> {
    if let Some(name) = raw.strip_prefix("custom:") {
        return Ok(OperatingMetricKind::CustomDisclosedMetric { name: name.into() });
    }
    serde_json::from_value(json!(raw.replace('-', "_"))).context("invalid --metric")
}

fn comparison(raw: &str) -> Result<ComparisonOp> {
    use ComparisonOp::*;
    match raw {
        "lt" => Ok(LessThan),
        "lte" | "le" => Ok(LessThanOrEqual),
        "gt" => Ok(GreaterThan),
        "gte" | "ge" => Ok(GreaterThanOrEqual),
        _ => match raw.split_once(':') {
            Some(("drops" | "drops_consecutive_periods", n)) => Ok(DropsConsecutivePeriods {
                periods: n.parse().context("expected drops:<N>")?,
            }),
            _ => serde_json::from_value(json!(raw)).context("invalid --op"),
        },
    }
}

pub(crate) fn cmd_monitor(paths: &WorkspacePaths, args: &[String]) -> Result<Value> {
    let mut args = args.iter().map(String::as_str);
    let action = args
        .next()
        .context("usage: m3 monitor define|list|check|auto-check <TICKER>")?;
    let ticker = Ticker::parse(
        args.next()
            .filter(|s| !s.starts_with('-'))
            .context("missing ticker")?,
    )?
    .into_inner();
    let mut opts = BTreeMap::new();
    while let Some(key) = args.next() {
        let value = if key == "--no-pause-plan" {
            ""
        } else {
            args.next()
                .with_context(|| format!("missing value for {key}"))?
        };
        ensure!(opts.insert(key, value).is_none(), "duplicate {key}");
    }
    let no_options = opts.is_empty();
    let mut required = |key: &str| opts.remove(key).with_context(|| format!("missing {key}"));
    let data = match action {
        "define" => {
            let condition = OperatingCondition {
                source_wording: None,
                check_mode: Default::default(),
                condition_id: required("--id")?.into(),
                description: required("--description")?.into(),
                metric: metric(required("--metric")?)?,
                op: comparison(required("--op")?)?,
                threshold: opts
                    .remove("--threshold")
                    .map(parse_decimal_token)
                    .transpose()
                    .map_err(anyhow::Error::msg)?,
                linked_judgment_version: opts
                    .remove("--linked-judgment-version")
                    .map(str::parse)
                    .transpose()
                    .context("invalid --linked-judgment-version")?,
                disclosed_required: true,
                created_at_ms: 0,
                ticker,
            };
            ensure!(opts.is_empty(), "unexpected flags: {:?}", opts.keys());
            serde_json::to_value(define_operating_condition(paths, condition)?)?
        }
        "list" if no_options => {
            json!({"ticker":ticker, "conditions":list_operating_conditions(paths, &ticker)?})
        }
        "check" => {
            let path = required("--input-file")?;
            let pause = opts.remove("--no-pause-plan").is_none();
            ensure!(opts.is_empty(), "unexpected flags: {:?}", opts.keys());
            let rows: Vec<MetricObservation> = store::read_json(path.as_ref())?;
            serde_json::to_value(evaluate_operating_conditions_with_options(
                paths,
                &ticker,
                &rows,
                store::now_ms(),
                pause,
            )?)?
        }
        "auto-check" => {
            let pause = opts.remove("--no-pause-plan").is_none();
            ensure!(opts.is_empty(), "unexpected flags: {:?}", opts.keys());
            serde_json::to_value(
                m3_core::operating_monitor_auto::auto_check_operating_conditions_with_options(
                    paths,
                    &ticker,
                    store::now_ms(),
                    pause,
                )?,
            )?
        }
        _ => bail!("invalid monitor command, see m3 help monitor"),
    };
    Ok(json!({"schema_version": 1, "ok": true, "data": data}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn workspace() -> Result<WorkspacePaths> {
        let root = store::atomic_temp_path(&std::env::temp_dir().join("m3-cli-monitor"));
        fs::create_dir(&root)?;
        Ok(WorkspacePaths::from_root(root))
    }

    fn seed_verified_snapshot(p: &WorkspacePaths, ticker: &str, raw_sha256: &str) -> Result<()> {
        let report = m3_core::model::MungerReport {
            schema_version: m3_core::calculator::REPORT_SCHEMA_VERSION,
            computed_at_ms: store::now_ms(),
            ticker: ticker.to_ascii_uppercase(),
            name: format!("{ticker} Corp."),
            bucket: m3_core::model::Bucket::Core,
            source: m3_core::model::DataSource::SecEdgar,
            cik: None,
            currency: "USD".into(),
            circle: "Test".into(),
            too_hard_reason: None,
            assumptions: m3_core::model::ValuationAssumptions {
                multiple_low: rust_decimal::Decimal::from(15),
                multiple_high: rust_decimal::Decimal::from(18),
                target_return_pct: rust_decimal::Decimal::from(10),
                expected_growth_pct: rust_decimal::Decimal::from(6),
                strike_price_override: None,
            },
            price: None,
            raw_sha256: Some(raw_sha256.to_owned()),
            latest_filing_end: Some("2024-12-31".into()),
            annual_rows: Vec::new(),
            ttm_row: None,
            latest_ytd: None,
            roic_5y_avg_pct: None,
            roic_5y_stddev_pct: None,
            gross_margin_5y_avg_pct: None,
            gross_margin_5y_stddev_pct: None,
            share_change_3y_pct: None,
            share_change_5y_pct: None,
            net_debt: None,
            net_debt_to_owner_earnings: None,
            fy_valuation: None,
            ttm_valuation: None,
            warnings: Vec::new(),
            status: m3_core::model::StrikeZoneStatus::Wait,
            provenance_summary: Vec::new(),
        };
        let _ = m3_core::evidence_snapshot::capture_evidence_snapshot(p, &report)?;
        Ok(())
    }

    fn run(p: &WorkspacePaths, command: &str) -> Result<Value> {
        let args: Vec<_> = command.split_whitespace().map(String::from).collect();
        Ok(crate::run(p, &args)?["data"].take())
    }

    #[test]
    fn cli_lists_disclosures_and_can_preview_a_challenge_before_pausing() -> Result<()> {
        let p = workspace()?;
        run(
            &p,
            "valuation save QHMS --expected-version 0 --scenario conservative:3:15 --willing-price 39",
        )?;
        // Audit A1: non-existent linked judgment version MUST be rejected.
        assert!(
            run(
                &p,
                "monitor define qhms --id bogus --metric custom:member_renewal_rate --description Stable --op drops:2 --linked-judgment-version 999",
            )
            .is_err()
        );
        // Confirm real owner-eligible understanding v1 before binding `--linked-judgment-version 1`.
        let confirmed = m3_core::understanding::confirm_understanding(
            &p,
            &m3_core::understanding::ConfirmUnderstandingRequest {
                ticker: "QHMS".into(),
                expected_version: 0,
                origin: m3_core::understanding::JudgmentOrigin::HumanDirect,
                understanding: m3_core::understanding::UnderstandingLevel::Understood,
                willing_to_own: m3_core::understanding::OwnershipWillingness::Yes,
                notes: m3_core::understanding::SixQuestionNotes {
                    how_it_makes_money: "Membership fees".into(),
                    why_customers_stay: "Low unit cost".into(),
                    why_competitors_cant_replace: "Scale".into(),
                    where_cash_goes: "Disciplined clubs".into(),
                    management_trust: "Aligned".into(),
                    falsification_facts: vec!["Renewal drops 2 periods".into()],
                    ..Default::default()
                },
                change_summary: "Confirm v1".into(),
                evidence_snapshot_id: None,
            },
        )?;
        assert_eq!(confirmed.current_version, 1);

        let define = "monitor define qhms --id renewal --metric custom:member_renewal_rate --description Stable --op drops:2 --linked-judgment-version 1";
        let condition = run(&p, define)?;
        assert_eq!(condition["linked_judgment_version"], 1);
        assert!(run(&p, define).is_err());
        assert_eq!(
            run(&p, "monitor list QHMS")?["conditions"],
            json!([condition])
        );
        let file = p.repo_root.join("observations.json");
        let check = format!("monitor check QHMS --input-file {}", file.display());
        fs::write(&file, "[]")?;
        assert_eq!(
            run(&p, &check)?["results"][0]["verdict"]["status"],
            "needs_manual_verification"
        );
        let rows = ["0.92", "0.91", "0.90"]
            .iter()
            .enumerate()
            .map(|(i, value)| {
                json!({
                    "ticker":"QHMS", "metric":condition["metric"], "value":value,
                    "fiscal_period":format!("FY{}", 2020 + i), "disclosed_at_date":"2023-03-01",
                    "source_sha256":"00".repeat(32), "source_ref":"nonexistent"
                })
            })
            .collect::<Vec<_>>();
        store::write_json_atomic(&file, &rows)?;
        // Audit A2: fabricated all-zero SHA-256 + nonexistent source_ref MUST return
        // needs_manual_verification and MUST NOT pause the valuation plan!
        let unverified = run(&p, &check)?;
        assert_eq!(
            unverified["results"][0]["verdict"]["status"],
            "needs_manual_verification"
        );
        assert!(unverified["paused_plan_version"].is_null());
        assert_eq!(
            run(&p, "valuation show QHMS")?["current"]["waiting_plan"]["needs_review"],
            false
        );

        // Seed verified workspace evidence snapshot for QHMS -> preview & real pause work.
        seed_verified_snapshot(&p, "QHMS", &"ab".repeat(32))?;
        let rows = ["0.92", "0.91", "0.90"]
            .iter()
            .enumerate()
            .map(|(i, value)| {
                json!({
                    "ticker":"QHMS", "metric":condition["metric"], "value":value,
                    "fiscal_period":format!("FY{}", 2020 + i), "disclosed_at_date":"2023-03-01",
                    "source_sha256":"ab".repeat(32), "source_ref":"Annual report"
                })
            })
            .collect::<Vec<_>>();
        store::write_json_atomic(&file, &rows)?;
        let preview = run(&p, &format!("{check} --no-pause-plan"))?;
        assert_eq!(
            preview["results"][0]["verdict"]["status"],
            "premise_challenged"
        );
        assert_eq!(
            run(&p, "valuation show QHMS")?["current"]["waiting_plan"]["needs_review"],
            false
        );
        assert_eq!(run(&p, &check)?["paused_plan_version"], 2);
        assert_eq!(
            run(&p, "valuation show QHMS")?["current"]["waiting_plan"]["needs_review"],
            true
        );
        fs::remove_dir_all(p.repo_root)?;
        Ok(())
    }

    #[test]
    fn exact_json_decimal_and_inclusive_thresholds_without_a_plan() -> Result<()> {
        let p = workspace()?;
        let define = "monitor define ABC --description stable --metric capex_to_ocf";
        for invalid in [
            "--op gt",
            "--op drops:0",
            "--op drops:2 --threshold 1",
            "--op gte --threshold 1 --unknown x",
        ] {
            assert!(run(&p, &format!("{define} --id bad {invalid}")).is_err());
        }
        for op in ["lt", "lte", "gt", "gte"] {
            run(
                &p,
                &format!("{define} --id {op} --op {op} --threshold 0.50000000000000000001"),
            )?;
        }
        seed_verified_snapshot(
            &p,
            "ABC",
            "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
        )?;
        let file = p.repo_root.join("rows.json");
        fs::write(
            &file,
            r#"[{"ticker":"ABC","metric":"capex_to_ocf","fiscal_period":"FY2023",
            "disclosed_at_date":"2024-02-29","source_ref":"report","value":0.50000000000000000001,
            "source_sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"}]"#,
        )?;
        let report = run(
            &p,
            &format!("monitor check ABC --input-file {}", file.display()),
        )?;
        let results = report["results"].as_array().context("missing results")?;
        let statuses: Vec<_> = results.iter().map(|r| &r["verdict"]["status"]).collect();
        let challenged = "premise_challenged";
        assert_eq!(statuses, ["intact", challenged, "intact", challenged]);
        let verdict = &results[0]["verdict"];
        assert_eq!(verdict["observed_value"], "0.50000000000000000001");
        assert!(report["paused_plan_version"].is_null());
        fs::remove_dir_all(p.repo_root)?;
        Ok(())
    }

    #[test]
    fn monitor_help_and_literal_global_flag_values() {
        assert!(crate::help::render_root_help().contains("monitor"));
        assert!(
            crate::help::render_command_help("monitor")
                .is_some_and(|s| s.contains("--no-pause-plan") && s.contains("auto-check"))
        );
        for flag in [
            "--id",
            "--description",
            "--metric",
            "--op",
            "--threshold",
            "--linked-judgment-version",
            "--input-file",
        ] {
            let args = ["monitor", "define", "ABC", flag, "--json"].map(String::from);
            assert_eq!(
                crate::extract_global_format(&args),
                (crate::OutputFormat::Auto, args.to_vec())
            );
        }
    }

    #[test]
    fn cli_auto_check_verifies_owner_earnings_from_snapshot_idempotently() -> Result<()> {
        let p = workspace()?;
        run(
            &p,
            "valuation save QHMS --expected-version 0 --scenario conservative:3:15 --willing-price 39",
        )?;
        run(
            &p,
            "monitor define QHMS --id oe_floor --metric owner_earnings_per_share --description Floor --op lt --threshold 3",
        )?;
        run(
            &p,
            "monitor define QHMS --id renewal --metric custom:member_renewal_rate --description Renewal --op drops:2",
        )?;

        let report = m3_core::model::MungerReport {
            schema_version: m3_core::calculator::REPORT_SCHEMA_VERSION,
            computed_at_ms: store::now_ms(),
            ticker: "QHMS".into(),
            name: "QHMS Corp.".into(),
            bucket: m3_core::model::Bucket::Core,
            source: m3_core::model::DataSource::SecEdgar,
            cik: None,
            currency: "USD".into(),
            circle: "Test".into(),
            too_hard_reason: None,
            assumptions: m3_core::model::ValuationAssumptions {
                multiple_low: rust_decimal::Decimal::from(15),
                multiple_high: rust_decimal::Decimal::from(18),
                target_return_pct: rust_decimal::Decimal::from(10),
                expected_growth_pct: rust_decimal::Decimal::from(6),
                strike_price_override: None,
            },
            price: None,
            raw_sha256: Some("d1".repeat(32)),
            latest_filing_end: Some("2024-12-31".into()),
            annual_rows: vec![m3_core::model::AnnualMetricRow {
                label: "FY2024".into(),
                period_end: "2024-12-31".into(),
                revenue: rust_decimal::Decimal::from(500_000_000),
                gross_profit: rust_decimal::Decimal::ZERO,
                gross_margin_pct: None,
                ebit: rust_decimal::Decimal::ZERO,
                nopat: None,
                invested_capital: None,
                roic_pct: None,
                roic_note: None,
                roic_total_capital_pct: None,
                ocf: rust_decimal::Decimal::ZERO,
                capex: rust_decimal::Decimal::ZERO,
                fcf: rust_decimal::Decimal::ZERO,
                sbc: None,
                strict_owner_earnings: Some(rust_decimal::Decimal::from(240)),
                sbc_to_ocf_pct: None,
                buybacks: None,
                cash_and_st: None,
                total_debt: None,
                net_debt: None,
                equity: rust_decimal::Decimal::ZERO,
                diluted_shares: rust_decimal::Decimal::from(100),
            }],
            ttm_row: None,
            latest_ytd: None,
            roic_5y_avg_pct: None,
            roic_5y_stddev_pct: None,
            gross_margin_5y_avg_pct: None,
            gross_margin_5y_stddev_pct: None,
            share_change_3y_pct: None,
            share_change_5y_pct: None,
            net_debt: None,
            net_debt_to_owner_earnings: None,
            fy_valuation: None,
            ttm_valuation: None,
            warnings: Vec::new(),
            status: m3_core::model::StrikeZoneStatus::Wait,
            provenance_summary: Vec::new(),
        };
        let _ = m3_core::evidence_snapshot::capture_evidence_snapshot(&p, &report)?;

        let preview = run(&p, "monitor auto-check QHMS --no-pause-plan")?;
        assert_eq!(preview["idempotent_noop"], false);
        assert!(preview["monitor_report"]["paused_plan_version"].is_null());
        assert_eq!(
            preview["monitor_report"]["results"][0]["verdict"]["status"],
            "premise_challenged"
        );
        assert_eq!(
            preview["monitor_report"]["results"][1]["verdict"]["status"],
            "needs_manual_verification"
        );

        let first = run(&p, "monitor auto-check QHMS")?;
        assert_eq!(first["idempotent_noop"], false);
        assert_eq!(first["monitor_report"]["paused_plan_version"], 2);

        let second = run(&p, "monitor auto-check QHMS")?;
        assert_eq!(second["idempotent_noop"], true);
        assert_eq!(second["monitor_report"]["paused_plan_version"], 2);

        fs::remove_dir_all(p.repo_root)?;
        Ok(())
    }
}
