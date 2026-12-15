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
        .context("usage: m3 study list|show|register|run")?;
    let id = if matches!(action, "show" | "run") {
        args.next().context("missing study ID")?
    } else {
        ""
    };
    let mut opts = BTreeMap::new();
    while let Some(key) = args.next() {
        let value = match key {
            "--inspect-holdout" | "--complete-universe" | "--complete-delisted" => "",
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
            let inspect = opts.remove("--inspect-holdout").is_some();
            let variant = opts
                .remove("--variant-rule")
                .map(serde_json::from_str)
                .transpose()?;
            ensure!(opts.is_empty(), "unexpected flags: {:?}", opts.keys());
            let input = std::fs::read(path).with_context(|| format!("read {path}"))?;
            serde_json::to_value(run_study(paths, id, &input, as_of, inspect, variant)?)?
        }
        _ => bail!("invalid study command, see m3 help study"),
    };
    Ok(json!({"schema_version": 1, "ok": true, "data": data}))
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let register = r#"study register --id abc --question improve? --hypothesis fewer-errors
            --baseline-rule {"min_avg_5y_roic":10} --variant-rule {"min_incremental_roic":10}
            --date-window 2024-01-01..2024-12-31 --holdout-window 2024-10-01..2024-12-31
            --failure-criteria no_fewer_errors --good-roic 10 --complete-universe --complete-delisted"#;
        cli(register)?;
        assert_eq!(cli("study list")?["data"]["studies"], json!(["abc"]));
        let input = p.repo_root.join("input.json");
        std::fs::write(
            &input,
            r#"[{"ticker":"X","fiscal_period":"FY23","revision":1,
            "disclosed_at_date":"2024-02-01","avg_5y_roic":12,"incremental_roic":0,
            "subsequent_operating_outcome":{"observed_at_date":"2024-10-05","roic":2}}]"#,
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
        assert_eq!(
            result["data"]["false_positives"]["baseline"],
            json!(["X/FY23"])
        );
        assert_eq!(result["data"]["holdout_inspected"], true);
        cli(&format!(
            r#"{run} --inspect-holdout --variant-rule {{"min_incremental_roic":0}}"#
        ))?;
        assert!(cli(register).is_err());
        assert!(cli(&format!("{run} --reset")).is_err());
        let study = cli("study show abc")?;
        assert_eq!(
            study["data"]["runs"][1]["experiment_outcome"],
            "inconclusive_data_limited"
        );
        assert_eq!(study["data"]["runs"][1]["found_by_both"], json!(["X/FY23"]));
        assert_eq!(
            study["data"]["runs"][1]["eligible_for_personal_portfolio"],
            false
        );
        std::fs::remove_dir_all(p.repo_root)?;
        Ok(())
    }
}
