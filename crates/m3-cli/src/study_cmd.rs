#![deny(clippy::float_arithmetic)]
//! Local method studies. All persistence and evaluation live in m3-core.
use anyhow::{Context, Result, bail, ensure};
use m3_core::{WorkspacePaths, method_study::*, model::parse_decimal_token};
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn window(raw: &str) -> Result<DateWindow> {
    let (start, end) = raw.split_once("..").context("expected START..END")?;
    Ok(DateWindow {
        start_date: start.into(),
        end_date: end.into(),
    })
}

pub(crate) fn cmd_study(paths: &WorkspacePaths, args: &[String]) -> Result<Value> {
    let mut args = args.iter().map(String::as_str);
    let action = args
        .next()
        .context("usage: m3 study list|show|register|run|inspect")?;
    let id = if matches!(action, "show" | "run" | "inspect") {
        args.next().context("missing study ID")?
    } else {
        ""
    };
    let mut opts = BTreeMap::new();
    while let Some(key) = args.next() {
        let value = match key {
            "--open-holdout"
            | "--inspect-holdout"
            | "--complete-universe"
            | "--complete-delisted" => "",
            _ => args
                .next()
                .with_context(|| format!("missing value for {key}"))?,
        };
        ensure!(opts.insert(key, value).is_none(), "duplicate {key}");
    }
    let no_options = opts.is_empty();
    let mut required = |key: &str| opts.remove(key).with_context(|| format!("missing {key}"));
    let data = match action {
        "list" if no_options => json!({"studies": list_studies(paths)?}),
        "show" if no_options => serde_json::to_value(load_study(paths, id)?)?,
        "inspect" => {
            let attempt = opts
                .remove("--attempt")
                .map(str::parse)
                .transpose()
                .context("--attempt requires a positive integer")?;
            let rule = serde_json::from_value(json!(opts.remove("--rule").unwrap_or("variant")))?;
            let bucket = serde_json::from_value(json!(opts.remove("--bucket")))?;
            ensure!(opts.is_empty(), "unexpected flags: {:?}", opts.keys());
            let study = load_study(paths, id)?;
            serde_json::to_value(study.inspect_cases(attempt, rule, bucket)?)?
        }
        "register" => {
            let reg = MethodStudyRegistration {
                study_id: required("--id")?.into(),
                question: required("--question")?.into(),
                hypothesis_to_falsify: required("--hypothesis")?.into(),
                baseline_rule: serde_json::from_str(required("--baseline-rule")?)?,
                variant_rule: serde_json::from_str(required("--variant-rule")?)?,
                failure_criteria: serde_json::from_value(json!(required("--failure-criteria")?))?,
                good_roic: parse_decimal_token(required("--good-roic")?)
                    .map_err(anyhow::Error::msg)?,
                date_window: window(required("--date-window")?)?,
                holdout_window: window(required("--holdout-window")?)?,
                universe_evidence: opts
                    .remove("--universe-evidence")
                    .map(serde_json::from_str)
                    .transpose()?,
                delisted_evidence: opts
                    .remove("--delisted-evidence")
                    .map(serde_json::from_str)
                    .transpose()?,
                scope_limitations: opts
                    .remove("--scope-limitation")
                    .into_iter()
                    .map(String::from)
                    .collect(),
                created_at_ms: 0,
            };
            let universe = opts.remove("--complete-universe").is_some();
            let delisted = opts.remove("--complete-delisted").is_some();
            ensure!(opts.is_empty(), "unexpected flags: {:?}", opts.keys());
            serde_json::to_value(register_study(paths, reg, universe, delisted)?)?
        }
        "run" => {
            let path = required("--input-file")?;
            let as_of = required("--as-of")?;
            let open_holdout = opts.remove("--open-holdout").is_some()
                || opts.remove("--inspect-holdout").is_some();
            let variant = opts
                .remove("--variant-rule")
                .map(serde_json::from_str)
                .transpose()?;
            ensure!(opts.is_empty(), "unexpected flags: {:?}", opts.keys());
            let input = std::fs::read(path).with_context(|| format!("read {path}"))?;
            serde_json::to_value(run_study(paths, id, &input, as_of, open_holdout, variant)?)?
        }
        _ => bail!("invalid study command, see m3 help study"),
    };
    Ok(json!({"schema_version": 1, "ok": true, "data": data}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inspect_options_consume_values_before_global_format_flags() {
        for flag in ["--attempt", "--bucket", "--rule"] {
            let args = ["study", "inspect", "abc", flag, "--json", "--pretty"].map(String::from);
            assert_eq!(
                crate::extract_global_format(&args),
                (crate::OutputFormat::Pretty, args[..5].to_vec())
            );
        }
    }

    #[test]
    fn cli_register_replay_tune_and_show_all_attempts() -> Result<()> {
        let root = std::env::temp_dir().join(format!("m3-cli-study-{}", m3_core::store::now_ms()));
        let p = WorkspacePaths::from_root(root);
        let cli = |s: &str| {
            crate::run(
                &p,
                &s.split_whitespace().map(String::from).collect::<Vec<_>>(),
            )
        };
        let register = r#"study register --id abc --question improve --hypothesis fewer-errors
            --baseline-rule {"min_avg_5y_roic":10} --variant-rule {"min_incremental_roic":10}
            --date-window 2024-01-01..2024-12-31 --holdout-window 2024-10-01..2024-12-31
            --failure-criteria no_fewer_errors --good-roic 10 --complete-universe --complete-delisted"#;
        let registered = cli(register)?;
        assert!(cli("study inspect abc").is_err());
        let owner = p.workbench_dir.join("understanding");
        std::fs::create_dir(&owner)?;
        std::fs::write(owner.join("X.json"), "owner judgment")?;
        std::fs::write(p.watchlist_path(), "owner list")?;
        assert_eq!(
            registered["data"]["registration"]["scope_limitations"]
                .as_array()
                .map(Vec::len),
            Some(2)
        );
        assert_eq!(cli("study list")?["data"]["studies"], json!(["abc"]));
        let input = p.repo_root.join("input.json");
        std::fs::write(
            &input,
            r#"[{"ticker":"X","fiscal_period":"FY23","revision":1,
            "disclosed_at_date":"2024-02-01","avg_5y_roic":12,"incremental_roic":0,
            "delisted_at_date":"2024-12-31",
            "subsequent_operating_outcome":{"observed_at_date":"2024-11-05","roic":2}}]"#,
        )?;
        let run = format!(
            "study run abc --as-of 2024-03-01 --input-file {}",
            input.display()
        );
        let result = cli(&run)?;
        assert_eq!(
            result["data"]["experiment_outcome"],
            "inconclusive_data_limited"
        );
        assert_eq!(result["data"]["scope_limited"], true);
        assert!(
            result["data"]["scope_limitations"]
                .to_string()
                .contains("missing filing evidence_snapshot_id")
        );
        assert_eq!(result["data"]["false_positives"]["baseline"], json!([]));
        assert_eq!(result["data"]["delisted_included"], json!([]));
        assert_eq!(result["data"]["holdout_inspected"], false);
        assert_eq!(result["data"]["discipline"], "exploratory");
        let sealed = cli("study inspect abc --bucket unknown")?;
        let case = &sealed["data"]["cases"][0];
        assert_eq!(case["bucket"], "unknown");
        assert_eq!(case["baseline"]["passed"], true);
        assert_eq!(case["variant"]["passed"], false);
        assert_eq!(case["variant"]["checks"][0]["threshold"], "10");
        assert!(case["evidence_gaps"].to_string().contains("holdout_sealed"));
        assert!(case["subsequent_operating_outcome"].is_null());
        assert!(case["delisted_at_date"].is_null());
        assert_eq!(sealed["data"]["eligible_for_personal_portfolio"], false);
        assert_eq!(sealed["data"]["never_writes_investable_list"], true);
        assert_eq!(cli("study show abc")?["data"]["holdout_inspected"], false);
        let opened = cli(&format!("{run} --open-holdout"))?;
        assert_eq!(opened["data"]["discipline"], "independent_holdout");
        assert_eq!(
            opened["data"]["false_positives"]["baseline"],
            json!(["X/FY23"])
        );
        assert_eq!(opened["data"]["delisted_included"], json!(["X/FY23"]));
        cli(&format!(
            r#"{run} --inspect-holdout --variant-rule {{"min_incremental_roic":0}}"#
        ))?;
        let latest = cli("study inspect abc")?;
        assert_eq!(latest["data"]["attempt"], 3);
        assert_eq!(latest["data"]["rule"], "variant");
        assert_eq!(latest["data"]["cases"][0]["variant"]["passed"], true);
        assert_eq!(cli("study inspect abc --attempt 1")?, sealed);
        for result in [&sealed, &latest] {
            assert!(!result.to_string().contains("2024-11-05"));
            assert!(!result.to_string().contains("2024-12-31"));
        }
        let opened = cli("study inspect abc --attempt 2 --rule baseline")?;
        let case = &opened["data"]["cases"][0];
        assert_eq!(case["bucket"], "unknown");
        assert!(
            case["evidence_gaps"]
                .to_string()
                .contains("missing_filing_provenance")
        );
        assert_eq!(case["subsequent_operating_outcome"]["roic"], "2");
        assert_eq!(case["delisted_at_date"], "2024-12-31");
        assert_eq!(
            cli("study inspect abc --bucket mis_selected")?["data"]["cases"],
            json!([])
        );
        for flag in [
            "--attempt 0",
            "--attempt 4",
            "--attempt x",
            "--rule both",
            "--bucket bad",
            "--open-holdout",
        ] {
            assert!(cli(&format!("study inspect abc {flag}")).is_err());
        }
        assert_eq!(std::fs::read_to_string(p.watchlist_path())?, "owner list");
        assert_eq!(
            std::fs::read_to_string(owner.join("X.json"))?,
            "owner judgment"
        );
        assert_eq!(std::fs::read_dir(owner)?.count(), 1);
        assert!(!p.workbench_dir.join("understandings").exists());
        assert!(cli(register).is_err());
        assert!(cli(&format!("{run} --reset")).is_err());
        let study = cli("study show abc")?;
        assert_eq!(
            study["data"]["runs"][1]["experiment_outcome"],
            "inconclusive_data_limited"
        );
        assert_eq!(study["data"]["runs"][2]["discipline"], "exploratory");
        assert_eq!(study["data"]["runs"][2]["found_by_both"], json!(["X/FY23"]));
        assert_eq!(
            study["data"]["runs"][2]["eligible_for_personal_portfolio"],
            false
        );
        let opened_at = study["data"]["holdout_inspected_at_ms"].clone();
        for (id, question) in [("punctuation", "improve?"), ("renamed", "different")] {
            let registration = register.replace("abc", id).replace("improve", question);
            let new = cli(&registration)?;
            assert_eq!(new["data"]["holdout_inspected"], id == "punctuation");
            let replay = cli(&format!(
                "{} --open-holdout",
                run.replace("run abc", &format!("run {id}"))
            ))?;
            assert_eq!(replay["data"]["discipline"], "exploratory");
            let shown = cli(&format!("study show {id}"))?;
            assert_eq!(shown["data"]["holdout_inspected"], true);
            if id == "punctuation" {
                assert_eq!(shown["data"]["holdout_inspected_at_ms"], opened_at);
            }
        }
        std::fs::create_dir(p.repo_root.join("archive"))?;
        std::fs::write(p.repo_root.join("archive/roster"), b"X\r\n")?;
        let evidence = format!(
            r#"{{"source_ref":"archive/roster","sha256":"{}"}}"#,
            m3_core::latent::sha256_hex(b"X\r\n")
        );
        let other = cli(&format!(
            "{} --universe-evidence {evidence} --delisted-evidence {evidence}",
            register.replace("abc", "other")
        ))?;
        assert_eq!(other["data"]["holdout_inspected"], true);
        assert_eq!(
            other["data"]["registration"]["scope_limitations"],
            json!([])
        );
        assert_eq!(
            cli("study list")?["data"]["studies"],
            json!(["abc", "other", "punctuation", "renamed"])
        );
        std::fs::remove_dir_all(p.repo_root)?;
        Ok(())
    }
}
