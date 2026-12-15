//! `m3 valuation` CLI subcommand handlers (`show`, `save`, `history`).

use anyhow::{Context, Result, bail};
use m3_core::{
    model::parse_decimal_token,
    store::{self, WorkspacePaths},
    valuation_plan::{
        self, OwnerWaitingPlan, PlanQuote, SaveValuationPlanRequest, ValuationScenarioInput,
    },
};
use rust_decimal::Decimal;
use serde_json::json;

const VALUATION_USAGE: &str = "usage: m3 valuation <show <TICKER> [--price <DECIMAL>] | save <TICKER> --expected-version <N> [OPTIONS] | history <TICKER>>";

pub(crate) fn cmd_valuation(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let sub = args.first().map(String::as_str).unwrap_or("");
    let rest = args.get(1..).unwrap_or(&[]);
    match sub {
        "show" => cmd_valuation_show(paths, rest),
        "save" => cmd_valuation_save(paths, rest),
        "history" => cmd_valuation_history(paths, rest),
        _ => bail!("{VALUATION_USAGE}"),
    }
}

fn cmd_valuation_show(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let mut ticker: Option<&str> = None;
    let mut price: Option<Decimal> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--price" => {
                i += 1;
                let raw = args.get(i).context("--price requires a decimal value")?;
                price = Some(
                    parse_decimal_token(raw)
                        .map_err(|e| anyhow::anyhow!("invalid --price decimal `{raw}`: {e}"))?,
                );
            }
            flag if flag.starts_with('-') => bail!("unknown valuation show flag: {flag}"),
            value if ticker.is_none() => ticker = Some(value),
            extra => bail!("unexpected extra argument for valuation show: {extra}"),
        }
        i += 1;
    }

    let ticker = ticker.context("usage: m3 valuation show <TICKER> [--price <DECIMAL>]")?;
    let history = valuation_plan::load_valuation_history(paths, ticker)?;
    let Some(history) = history else {
        return Ok(json!({
            "schema_version": 1,
            "ok": true,
            "data": {
                "ticker": ticker.trim().to_ascii_uppercase(),
                "exists": false,
                "current_version": 0,
                "current": null,
                "trigger": null,
                "investment_eligible": false,
            }
        }));
    };

    let current = history.versions.last().context("empty valuation history")?;
    let recomputed = valuation_plan::recompute_version_scenarios(current)?;
    let record = m3_core::understanding::load_understanding(paths, &history.ticker)?;
    let quote = price.map_or_else(
        || PlanQuote::load(paths, &history.ticker),
        PlanQuote::Current,
    );
    let status =
        valuation_plan::evaluate_plan_status(current, record.as_ref(), &quote, store::now_ms())?;
    let evaluated_price = status.evaluated_price();

    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": {
            "ticker": history.ticker,
            "exists": true,
            "current_version": history.current_version,
            "version_count": history.versions.len(),
            "current": current,
            "recomputed_scenarios": recomputed,
            "evaluated_price": evaluated_price.map(|p| p.normalize().to_string()),
            "trigger": status.trigger,
            "plan_version": status.plan_version,
            "linked_judgment_version": status.linked_judgment_version,
            "investment_eligible": status.investment_eligible,
            "quote_price": status.quote_price.map(|p| p.normalize().to_string()),
            "quote_timestamp_ms": status.quote_timestamp_ms,
            "quote_fresh": status.quote_fresh,
            "validity_reason": status.validity_reason,
            "explanation": status.validity_reason.message(m3_core::i18n::UiLang::Zh),
        }
    }))
}

fn cmd_valuation_history(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let mut ticker: Option<&str> = None;
    for arg in args {
        match arg.as_str() {
            flag if flag.starts_with('-') => bail!("unknown valuation history flag: {flag}"),
            value if ticker.is_none() => ticker = Some(value),
            extra => bail!("unexpected extra argument for valuation history: {extra}"),
        }
    }
    let ticker = ticker.context("usage: m3 valuation history <TICKER>")?;
    let history = valuation_plan::load_valuation_history(paths, ticker)?;
    match history {
        None => Ok(json!({
            "schema_version": 1,
            "ok": true,
            "data": {
                "ticker": ticker.trim().to_ascii_uppercase(),
                "exists": false,
                "current_version": 0,
                "version_count": 0,
                "versions": [],
            }
        })),
        Some(history) => Ok(json!({
            "schema_version": 1,
            "ok": true,
            "data": {
                "ticker": history.ticker,
                "exists": true,
                "current_version": history.current_version,
                "version_count": history.versions.len(),
                "versions": history.versions,
            }
        })),
    }
}

fn parse_scenario_spec(
    raw: &str,
    default_source: &str,
    maintenance_note: Option<&str>,
) -> Result<ValuationScenarioInput> {
    let parts: Vec<&str> = raw.splitn(3, ':').collect();
    if parts.len() != 3 {
        bail!(
            "invalid --scenario `{raw}`; expected <LABEL>:<OWNER_EARNINGS_OR_EMPTY>:<MULTIPLE_OR_EMPTY>"
        );
    }
    let label = parts[0].trim();
    if label.is_empty() {
        bail!("--scenario label must not be empty in `{raw}`");
    }
    let oe_raw = parts[1].trim();
    let mult_raw = parts[2].trim();
    let per_share_owner_earnings =
        if oe_raw.is_empty() {
            None
        } else {
            Some(parse_decimal_token(oe_raw).map_err(|e| {
                anyhow::anyhow!("invalid owner earnings in --scenario `{raw}`: {e}")
            })?)
        };
    let multiple = if mult_raw.is_empty() {
        None
    } else {
        Some(
            parse_decimal_token(mult_raw)
                .map_err(|e| anyhow::anyhow!("invalid multiple in --scenario `{raw}`: {e}"))?,
        )
    };
    Ok(ValuationScenarioInput {
        label: label.to_owned(),
        per_share_owner_earnings,
        multiple,
        assumptions_source: default_source.to_owned(),
        maintenance_capex_note: maintenance_note.map(ToOwned::to_owned),
    })
}

fn cmd_valuation_save(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let mut ticker: Option<String> = None;
    let mut expected_version: Option<u64> = None;
    let mut raw_scenarios: Vec<String> = Vec::new();
    let mut assumptions_source = "owner_input".to_owned();
    let mut maintenance_note: Option<String> = None;
    let mut willing_price: Option<Decimal> = None;
    let mut alert_price: Option<Decimal> = None;
    let mut waiting_reason = String::new();
    let mut expires_at_ms: Option<u64> = None;
    let mut linked_judgment_version: Option<u64> = None;
    let mut needs_review = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--expected-version" => {
                i += 1;
                let raw = args
                    .get(i)
                    .context("--expected-version requires a non-negative integer")?;
                expected_version = Some(
                    raw.parse::<u64>()
                        .with_context(|| format!("invalid --expected-version `{raw}`"))?,
                );
            }
            "--scenario" => {
                i += 1;
                let raw = args
                    .get(i)
                    .context("--scenario requires <LABEL>:<OE_OR_EMPTY>:<MULT_OR_EMPTY>")?;
                raw_scenarios.push(raw.clone());
            }
            "--source" => {
                i += 1;
                assumptions_source = args.get(i).context("--source requires text")?.clone();
            }
            "--maintenance-note" => {
                i += 1;
                maintenance_note = Some(
                    args.get(i)
                        .context("--maintenance-note requires text")?
                        .clone(),
                );
            }
            "--willing-price" => {
                i += 1;
                let raw = args
                    .get(i)
                    .context("--willing-price requires a decimal value")?;
                willing_price = Some(parse_decimal_token(raw).map_err(|e| {
                    anyhow::anyhow!("invalid --willing-price decimal `{raw}`: {e}")
                })?);
            }
            "--alert-price" => {
                i += 1;
                let raw = args
                    .get(i)
                    .context("--alert-price requires a decimal value")?;
                alert_price =
                    Some(parse_decimal_token(raw).map_err(|e| {
                        anyhow::anyhow!("invalid --alert-price decimal `{raw}`: {e}")
                    })?);
            }
            "--reason" => {
                i += 1;
                waiting_reason = args.get(i).context("--reason requires text")?.clone();
            }
            "--expires-at-ms" => {
                i += 1;
                let raw = args
                    .get(i)
                    .context("--expires-at-ms requires epoch milliseconds")?;
                expires_at_ms = Some(
                    raw.parse::<u64>()
                        .with_context(|| format!("invalid --expires-at-ms `{raw}`"))?,
                );
            }
            "--judgment-version" => {
                i += 1;
                let raw = args
                    .get(i)
                    .context("--judgment-version requires a positive integer")?;
                linked_judgment_version = Some(
                    raw.parse::<u64>()
                        .with_context(|| format!("invalid --judgment-version `{raw}`"))?,
                );
            }
            "--needs-review" => {
                needs_review = true;
            }
            flag if flag.starts_with('-') => bail!("unknown valuation save flag: {flag}"),
            value if ticker.is_none() => ticker = Some(value.to_owned()),
            extra => bail!("unexpected extra argument for valuation save: {extra}"),
        }
        i += 1;
    }

    let ticker = ticker.context(
        "usage: m3 valuation save <TICKER> --expected-version <N> [--scenario <LABEL>:<OE>:<MULT>]...",
    )?;
    let expected_version = expected_version
        .context("--expected-version <N> is required (use 0 for the first valuation version)")?;

    let mut scenarios = Vec::with_capacity(raw_scenarios.len());
    for raw in &raw_scenarios {
        scenarios.push(parse_scenario_spec(
            raw,
            &assumptions_source,
            maintenance_note.as_deref(),
        )?);
    }

    let req = SaveValuationPlanRequest {
        ticker,
        expected_version,
        scenarios,
        waiting_plan: OwnerWaitingPlan {
            willing_price,
            alert_price,
            waiting_reason,
            expires_at_ms,
            linked_judgment_version,
            evidence_snapshot_id: None,
            needs_review,
        },
        formula_description: None,
    };

    let saved = valuation_plan::save_valuation_plan(paths, &req)?;
    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": {
            "current_version": saved.version,
            "version": saved,
        }
    }))
}

#[cfg(test)]
mod tests {
    use crate::run;
    use anyhow::Result;
    use m3_core::store::{self, WorkspacePaths};
    use std::fs;

    #[test]
    fn valuation_plan_cmd_and_today_share_cached_session_replacements_and_revocation() -> Result<()>
    {
        use m3_core::{today_review::*, understanding::*, valuation_plan::EvaluatedPlanStatus};
        let now = store::now_ms();
        let root =
            std::env::temp_dir().join(format!("m3-plan-status-{}-{now}", std::process::id()));
        let paths = WorkspacePaths::from_root(root.clone());
        fs::create_dir_all(&paths.workbench_dir)?;
        let cmd = |args: &str| {
            run(
                &paths,
                &args
                    .split_whitespace()
                    .map(String::from)
                    .collect::<Vec<_>>(),
            )
        };
        let quote = |price: &str, ts: u64| {
            store::write_json_atomic(
                &paths.price_path("QHMS"),
                &serde_json::json!({
                    "schema_version":1, "symbol":"QHMS", "price":price, "currency":"USD",
                    "exchange":"NASDAQ", "market_time_ms":ts, "fetched_at_ms":now, "source_url":"test"
                }),
            )
        };
        let check = |state: &str, version: u64, eligible: bool| -> Result<TodayReviewQueue> {
            let data = &cmd("valuation show QHMS")?["data"];
            assert_eq!(data["trigger"]["state"], state);
            assert_eq!(data["plan_version"], version);
            assert_eq!(data["investment_eligible"], eligible);
            let queue = build_today_review_queue(
                &paths,
                &TodayReviewInput {
                    now_ms: now,
                    ..Default::default()
                },
            )?;
            assert_eq!(
                serde_json::from_value::<EvaluatedPlanStatus>(data.clone())?,
                queue.plan_statuses["QHMS"]
            );
            Ok(queue)
        };

        confirm_understanding(
            &paths,
            &ConfirmUnderstandingRequest {
                ticker: "QHMS".into(),
                expected_version: 0,
                origin: JudgmentOrigin::HumanDirect,
                understanding: UnderstandingLevel::Understood,
                willing_to_own: OwnershipWillingness::Yes,
                notes: SixQuestionNotes::default(),
                change_summary: "confirmed".into(),
                evidence_snapshot_id: None,
            },
        )?;
        cmd("valuation save QHMS --expected-version 0 --alert-price 42 --judgment-version 1")?;
        let missing = check("missing_quote", 1, false)?;
        assert!(missing.plan_statuses["QHMS"].quote_fresh.is_none());
        let stale = now - 11 * 86_400_000;
        quote("39", stale)?;
        let gap = check("missing_quote", 1, false)?;
        assert_eq!(gap.plan_statuses["QHMS"].quote_fresh, Some(false));
        assert_eq!(gap.plan_statuses["QHMS"].quote_timestamp_ms, Some(stale));
        assert!(
            gap.pending_items
                .iter()
                .any(|i| i.category == ReviewCategory::DataGapOrStale)
        );
        for price in ["41", "39"] {
            quote(price, now)?;
            let alerts = check("alert_reached", 1, false)?;
            assert_eq!(alerts.plan_statuses["QHMS"].quote_fresh, Some(true));
            assert_eq!(alerts.pending_items.len(), 1);
            let item = &alerts.pending_items[0];
            assert_eq!(item.source_id, "alert_price");
            assert_eq!(item.source_revision, "ep1");
            assert!(item.price_vs_willing.is_none());
            assert!(item.headline.contains("No willing price"));
            if price == "39" {
                let ack = resolve_today_review_item_in_queue(
                    &paths,
                    &alerts,
                    &item.item_key,
                    "QHMS",
                    ReviewResolution::Maintain,
                    "noted",
                )?;
                assert_eq!(ack.observed_price, Some(rust_decimal::Decimal::from(39)));
            }
        }
        assert_eq!(
            cmd("valuation show QHMS")?["data"]["explanation"],
            "提醒已到，尚未设定愿付价，不具备模拟投入资格"
        );
        cmd(
            "valuation save QHMS --expected-version 1 --willing-price 40 --alert-price 42 --judgment-version 1",
        )?;
        let hit = check("triggered", 2, true)?;
        assert_eq!(hit.pending_items[0].source_id, "willing_price");
        revoke_understanding(&paths, "QHMS", 1, JudgmentOrigin::HumanDirect, "review")?;
        let paused = check("paused_needs_review", 3, false)?;
        assert!(paused.pending_items[0].plan_paused_for_review);
        fs::remove_file(paths.price_path("QHMS"))?;
        check("paused_needs_review", 3, false)?;
        cmd("valuation save QHMS --expected-version 3 --alert-price 42 --expires-at-ms 1")?;
        check("expired", 4, false)?;
        fs::remove_dir_all(root)?;
        Ok(())
    }

    #[test]
    fn cli_valuation_save_show_and_history_preserve_versions_and_triggers() -> Result<()> {
        let root = std::env::temp_dir().join(format!(
            "m3-cli-valuation-{}-{}",
            std::process::id(),
            store::now_ms()
        ));
        let _ = fs::remove_dir_all(&root);
        let paths = WorkspacePaths::from_root(root.clone());
        fs::create_dir_all(&paths.workbench_dir)?;

        // Before saving any valuation plan, show returns exists: false (valid research-only state).
        let empty = run(&paths, &["valuation".into(), "show".into(), "QHMS".into()])?;
        assert_eq!(empty["ok"], true);
        assert_eq!(empty["data"]["exists"], false);

        // Save v1: Qinghe scenarios without willing_price -> never triggers.
        let v1 = run(
            &paths,
            &[
                "valuation".into(),
                "save".into(),
                "QHMS".into(),
                "--expected-version".into(),
                "0".into(),
                "--scenario".into(),
                "conservative:3:15".into(),
                "--scenario".into(),
                "base:4:18".into(),
                "--source".into(),
                "2025 10-K".into(),
                "--reason".into(),
                "still researching".into(),
            ],
        )?;
        assert_eq!(v1["ok"], true);
        assert_eq!(v1["data"]["current_version"], 1);
        assert_eq!(
            v1["data"]["version"]["scenarios"][0]["calculation"]["reference_price"],
            "45"
        );
        assert_eq!(
            v1["data"]["version"]["scenarios"][1]["calculation"]["reference_price"],
            "72"
        );
        assert!(v1["data"]["version"]["waiting_plan"]["willing_price"].is_null());

        let show_v1 = run(
            &paths,
            &[
                "valuation".into(),
                "show".into(),
                "QHMS".into(),
                "--price".into(),
                "30".into(),
            ],
        )?;
        assert_eq!(show_v1["data"]["trigger"]["state"], "no_willing_price");

        // Save v2: owner sets explicit willing_price = 40 -> price 39 triggers.
        let v2 = run(
            &paths,
            &[
                "valuation".into(),
                "save".into(),
                "QHMS".into(),
                "--expected-version".into(),
                "1".into(),
                "--scenario".into(),
                "conservative:3:15".into(),
                "--scenario".into(),
                "base:4:18".into(),
                "--willing-price".into(),
                "40".into(),
                "--reason".into(),
                "wait for 40".into(),
            ],
        )?;
        assert_eq!(v2["data"]["current_version"], 2);

        let show_v2 = run(
            &paths,
            &[
                "valuation".into(),
                "show".into(),
                "QHMS".into(),
                "--price".into(),
                "39".into(),
            ],
        )?;
        assert_eq!(show_v2["data"]["trigger"]["state"], "triggered");
        assert_eq!(show_v2["data"]["investment_eligible"], false); // No linked confirmation.
        assert!(show_v2["data"]["quote_timestamp_ms"].is_null());

        // Save v3: revise conservative to 2*15=30 and mark --needs-review; include missing-input scenario.
        let v3 = run(
            &paths,
            &[
                "valuation".into(),
                "save".into(),
                "QHMS".into(),
                "--expected-version".into(),
                "2".into(),
                "--scenario".into(),
                "conservative:2:15".into(),
                "--scenario".into(),
                "stretch::20".into(),
                "--willing-price".into(),
                "40".into(),
                "--needs-review".into(),
            ],
        )?;
        assert_eq!(v3["data"]["current_version"], 3);
        assert_eq!(
            v3["data"]["version"]["scenarios"][0]["calculation"]["reference_price"],
            "30"
        );
        assert_eq!(
            v3["data"]["version"]["scenarios"][1]["calculation"]["status"],
            "missing_input"
        );

        let show_v3 = run(
            &paths,
            &[
                "valuation".into(),
                "show".into(),
                "QHMS".into(),
                "--price".into(),
                "35".into(),
            ],
        )?;
        assert_eq!(show_v3["data"]["trigger"]["state"], "paused_needs_review");

        // History preserves v1 (45) intact alongside v3 (30).
        let hist = run(
            &paths,
            &["valuation".into(), "history".into(), "QHMS".into()],
        )?;
        assert_eq!(hist["data"]["version_count"], 3);
        assert_eq!(
            hist["data"]["versions"][0]["scenarios"][0]["calculation"]["reference_price"],
            "45"
        );
        assert_eq!(
            hist["data"]["versions"][2]["scenarios"][0]["calculation"]["reference_price"],
            "30"
        );

        // Stale expected_version must fail with conflict.
        let conflict = run(
            &paths,
            &[
                "valuation".into(),
                "save".into(),
                "QHMS".into(),
                "--expected-version".into(),
                "1".into(),
                "--willing-price".into(),
                "38".into(),
            ],
        );
        assert!(conflict.is_err());

        let _ = fs::remove_dir_all(&root);
        Ok(())
    }
}
