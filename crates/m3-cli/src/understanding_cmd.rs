//! `m3 understanding` CLI subcommand handlers (`show`, `draft`, `confirm`, `revoke`).

use std::str::FromStr;

use anyhow::{Context, Result, bail};
use m3_core::{
    store::WorkspacePaths,
    understanding::{
        self, ConfirmUnderstandingRequest, DraftUnderstandingRequest, JudgmentOrigin,
        OwnershipWillingness, SixQuestionNotes, UnderstandingLevel,
    },
};
use serde_json::json;

const UNDERSTANDING_USAGE: &str = "usage: m3 understanding <show <TICKER> | draft <TICKER> --expected-version <N> [OPTIONS] | confirm <TICKER> --expected-version <N> [OPTIONS] | revoke <TICKER> --expected-version <N> --reason <TEXT>>";

pub(crate) fn cmd_understanding(
    paths: &WorkspacePaths,
    args: &[String],
) -> Result<serde_json::Value> {
    let sub = args.first().map(String::as_str).unwrap_or("");
    let rest = args.get(1..).unwrap_or(&[]);
    match sub {
        "show" => cmd_show(paths, rest),
        "draft" => cmd_draft(paths, rest),
        "confirm" => cmd_confirm(paths, rest),
        "revoke" => cmd_revoke(paths, rest),
        _ => bail!("{UNDERSTANDING_USAGE}"),
    }
}

fn cmd_show(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let mut ticker: Option<&str> = None;
    for arg in args {
        match arg.as_str() {
            flag if flag.starts_with('-') => bail!("unknown understanding show flag: {flag}"),
            val if ticker.is_none() => ticker = Some(val),
            extra => bail!("unexpected extra argument for understanding show: {extra}"),
        }
    }
    let ticker = ticker.context("usage: m3 understanding show <TICKER>")?;
    let record = understanding::load_understanding(paths, ticker)?;
    let owner_eligible = record
        .as_ref()
        .is_some_and(understanding::is_owner_eligible);
    let resume_next_question = record
        .as_ref()
        .and_then(understanding::resume_next_question)
        .map(ToOwned::to_owned);
    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": {
            "ticker": ticker.trim().to_ascii_uppercase(),
            "owner_eligible": owner_eligible,
            "resume_next_question": resume_next_question,
            "record": record,
        }
    }))
}

struct ParsedWriteFlags {
    ticker: String,
    expected_version: u64,
    origin: JudgmentOrigin,
    understanding: UnderstandingLevel,
    willing_to_own: OwnershipWillingness,
    notes: SixQuestionNotes,
    change_summary: String,
    evidence_snapshot_id: Option<String>,
}

fn parse_write_flags(args: &[String], sub: &str) -> Result<ParsedWriteFlags> {
    let mut ticker: Option<String> = None;
    let mut expected_version: Option<u64> = None;
    let mut origin = JudgmentOrigin::HumanDirect;
    let mut level = UnderstandingLevel::Unknown;
    let mut willing = OwnershipWillingness::Undecided;
    let mut notes = SixQuestionNotes::default();
    let mut change_summary = String::new();
    let mut evidence_snapshot_id: Option<String> = None;

    let mut idx = 0usize;
    while idx < args.len() {
        match args[idx].as_str() {
            "--expected-version" => {
                idx += 1;
                let raw = args
                    .get(idx)
                    .context("missing value for --expected-version")?;
                expected_version = Some(
                    raw.parse::<u64>()
                        .with_context(|| format!("invalid --expected-version `{raw}`"))?,
                );
            }
            "--origin" => {
                idx += 1;
                let raw = args.get(idx).context("missing value for --origin")?;
                origin = JudgmentOrigin::from_str(raw)?;
            }
            "--understanding" => {
                idx += 1;
                let raw = args.get(idx).context("missing value for --understanding")?;
                level = UnderstandingLevel::from_str(raw)?;
            }
            "--willing" => {
                idx += 1;
                let raw = args.get(idx).context("missing value for --willing")?;
                willing = OwnershipWillingness::from_str(raw)?;
            }
            "--how-makes-money" => {
                idx += 1;
                notes.how_it_makes_money = args
                    .get(idx)
                    .context("missing value for --how-makes-money")?
                    .clone();
            }
            "--why-customers-stay" => {
                idx += 1;
                notes.why_customers_stay = args
                    .get(idx)
                    .context("missing value for --why-customers-stay")?
                    .clone();
            }
            "--why-competitors" => {
                idx += 1;
                notes.why_competitors_cant_replace = args
                    .get(idx)
                    .context("missing value for --why-competitors")?
                    .clone();
            }
            "--where-cash-goes" => {
                idx += 1;
                notes.where_cash_goes = args
                    .get(idx)
                    .context("missing value for --where-cash-goes")?
                    .clone();
            }
            "--management-trust" => {
                idx += 1;
                notes.management_trust = args
                    .get(idx)
                    .context("missing value for --management-trust")?
                    .clone();
            }
            "--falsification" => {
                idx += 1;
                notes.falsification_facts.push(
                    args.get(idx)
                        .context("missing value for --falsification")?
                        .clone(),
                );
            }
            "--missing-knowledge" => {
                idx += 1;
                notes.missing_knowledge = Some(
                    args.get(idx)
                        .context("missing value for --missing-knowledge")?
                        .clone(),
                );
            }
            "--rejection-reason" => {
                idx += 1;
                notes.rejection_reason = Some(
                    args.get(idx)
                        .context("missing value for --rejection-reason")?
                        .clone(),
                );
            }
            "--next-question" => {
                idx += 1;
                notes.next_question = Some(
                    args.get(idx)
                        .context("missing value for --next-question")?
                        .clone(),
                );
            }
            "--review-at" => {
                idx += 1;
                notes.review_at_hint = Some(
                    args.get(idx)
                        .context("missing value for --review-at")?
                        .clone(),
                );
            }
            "--summary" => {
                idx += 1;
                change_summary = args
                    .get(idx)
                    .context("missing value for --summary")?
                    .clone();
            }
            "--snapshot-id" => {
                if sub == "draft" {
                    bail!(
                        "--snapshot-id is only allowed on `m3 understanding confirm`, not `draft`"
                    );
                }
                idx += 1;
                evidence_snapshot_id = Some(
                    args.get(idx)
                        .context("missing value for --snapshot-id")?
                        .clone(),
                );
            }
            flag if flag.starts_with('-') => {
                bail!("unknown understanding {sub} flag: {flag}");
            }
            val if ticker.is_none() => ticker = Some(val.to_owned()),
            extra => bail!("unexpected extra argument for understanding {sub}: {extra}"),
        }
        idx += 1;
    }

    let ticker = ticker.with_context(|| {
        format!("usage: m3 understanding {sub} <TICKER> --expected-version <N> [OPTIONS]")
    })?;
    let expected_version = expected_version.with_context(|| {
        format!("missing required --expected-version <N> for understanding {sub}")
    })?;

    Ok(ParsedWriteFlags {
        ticker,
        expected_version,
        origin,
        understanding: level,
        willing_to_own: willing,
        notes,
        change_summary,
        evidence_snapshot_id,
    })
}

fn cmd_draft(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let parsed = parse_write_flags(args, "draft")?;
    let record = understanding::save_understanding_draft(
        paths,
        &DraftUnderstandingRequest {
            ticker: parsed.ticker,
            expected_version: parsed.expected_version,
            origin: parsed.origin,
            understanding: parsed.understanding,
            willing_to_own: parsed.willing_to_own,
            notes: parsed.notes,
            change_summary: parsed.change_summary,
        },
    )?;
    let owner_eligible = understanding::is_owner_eligible(&record);
    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": {
            "owner_eligible": owner_eligible,
            "record": record,
        }
    }))
}

fn cmd_confirm(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let parsed = parse_write_flags(args, "confirm")?;
    let record = understanding::confirm_understanding(
        paths,
        &ConfirmUnderstandingRequest {
            ticker: parsed.ticker,
            expected_version: parsed.expected_version,
            origin: parsed.origin,
            understanding: parsed.understanding,
            willing_to_own: parsed.willing_to_own,
            notes: parsed.notes,
            change_summary: parsed.change_summary,
            evidence_snapshot_id: parsed.evidence_snapshot_id,
        },
    )?;
    let owner_eligible = understanding::is_owner_eligible(&record);
    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": {
            "owner_eligible": owner_eligible,
            "record": record,
        }
    }))
}

fn cmd_revoke(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let mut ticker: Option<&str> = None;
    let mut expected_version: Option<u64> = None;
    let mut origin = JudgmentOrigin::HumanDirect;
    let mut reason: Option<&str> = None;

    let mut idx = 0usize;
    while idx < args.len() {
        match args[idx].as_str() {
            "--expected-version" => {
                idx += 1;
                let raw = args
                    .get(idx)
                    .context("missing value for --expected-version")?;
                expected_version = Some(
                    raw.parse::<u64>()
                        .with_context(|| format!("invalid --expected-version `{raw}`"))?,
                );
            }
            "--origin" => {
                idx += 1;
                let raw = args.get(idx).context("missing value for --origin")?;
                origin = JudgmentOrigin::from_str(raw)?;
            }
            "--reason" => {
                idx += 1;
                reason = Some(
                    args.get(idx)
                        .context("missing value for --reason")?
                        .as_str(),
                );
            }
            flag if flag.starts_with('-') => bail!("unknown understanding revoke flag: {flag}"),
            val if ticker.is_none() => ticker = Some(val),
            extra => bail!("unexpected extra argument for understanding revoke: {extra}"),
        }
        idx += 1;
    }

    let ticker = ticker.context(
        "usage: m3 understanding revoke <TICKER> --expected-version <N> --reason <TEXT>",
    )?;
    let expected_version = expected_version
        .context("missing required --expected-version <N> for understanding revoke")?;
    let reason = reason.context("missing required --reason <TEXT> for understanding revoke")?;

    let record =
        understanding::revoke_understanding(paths, ticker, expected_version, origin, reason)?;
    let owner_eligible = understanding::is_owner_eligible(&record);
    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": {
            "owner_eligible": owner_eligible,
            "record": record,
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_workspace(label: &str) -> WorkspacePaths {
        let seq = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "m3_cli_understanding_{label}_{}_{seq}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        WorkspacePaths::from_root(root)
    }

    fn s(items: &[&str]) -> Vec<String> {
        items.iter().map(|v| (*v).to_owned()).collect()
    }

    #[test]
    fn cli_understanding_draft_confirm_reject_ai_and_revoke_flow() {
        let paths = temp_workspace("flow");

        // 1. Draft does not confer eligibility, and rejects --snapshot-id.
        assert!(
            cmd_understanding(
                &paths,
                &s(&[
                    "draft",
                    "COST",
                    "--expected-version",
                    "0",
                    "--snapshot-id",
                    "snap-00000001",
                ]),
            )
            .is_err()
        );
        let draft = cmd_understanding(
            &paths,
            &s(&[
                "draft",
                "COST",
                "--expected-version",
                "0",
                "--understanding",
                "not_yet",
                "--willing",
                "undecided",
                "--next-question",
                "Check same-club renewal rate",
            ]),
        )
        .unwrap();
        assert_eq!(draft["data"]["owner_eligible"], false);

        // 2. AI origin cannot confirm.
        assert!(
            cmd_understanding(
                &paths,
                &s(&[
                    "confirm",
                    "COST",
                    "--expected-version",
                    "0",
                    "--origin",
                    "ai_draft",
                    "--understanding",
                    "understood",
                    "--willing",
                    "yes",
                ]),
            )
            .is_err()
        );

        // 3. Human direct confirm yields owner_eligible = true.
        let confirmed = cmd_understanding(
            &paths,
            &s(&[
                "confirm",
                "COST",
                "--expected-version",
                "0",
                "--understanding",
                "understood",
                "--willing",
                "yes",
                "--how-makes-money",
                "Membership fees",
                "--summary",
                "Confirmed v1",
            ]),
        )
        .unwrap();
        assert_eq!(confirmed["data"]["owner_eligible"], true);
        assert_eq!(confirmed["data"]["record"]["current_version"], 1);

        // 4. Revoke drops eligibility to false while keeping history.
        let revoked = cmd_understanding(
            &paths,
            &s(&[
                "revoke",
                "COST",
                "--expected-version",
                "1",
                "--reason",
                "Renewal cohort trend needs re-check",
            ]),
        )
        .unwrap();
        assert_eq!(revoked["data"]["owner_eligible"], false);
        assert_eq!(revoked["data"]["record"]["current_version"], 2);

        // 5. Show reflects current state.
        let shown = cmd_understanding(&paths, &s(&["show", "COST"])).unwrap();
        assert_eq!(shown["data"]["owner_eligible"], false);
        assert_eq!(
            shown["data"]["record"]["history"].as_array().unwrap().len(),
            2
        );

        let _ = fs::remove_dir_all(&paths.repo_root);
    }
}
