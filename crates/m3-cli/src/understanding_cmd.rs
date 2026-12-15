//! `m3 understanding` CLI subcommand handlers (`show`, `draft`, `confirm`, `revoke`).
//!
//! Security boundary (`AGENTS.md`): `confirm` and `revoke` never trust a caller-supplied
//! `--origin` flag; they require an interactive human TTY where the owner explicitly types
//! `CONFIRM <TICKER>` / `REVOKE <TICKER>`. Non-interactive / automated callers may only
//! save unconfirmed drafts via `m3 understanding draft`.

use std::io::{self, IsTerminal, Write as _};
use std::str::FromStr;

use anyhow::{Context, Result, bail, ensure};
use m3_core::{
    store::WorkspacePaths,
    understanding::{
        self, BoundPrimaryExcerpt, ConfirmUnderstandingRequest, DraftUnderstandingRequest,
        JudgmentOrigin, OwnershipWillingness, SixQuestionNotes, UnderstandingLevel,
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
    let mut requested_version: Option<u64> = None;
    let mut idx = 0usize;
    while idx < args.len() {
        match args[idx].as_str() {
            "--version" => {
                idx += 1;
                let raw = args.get(idx).context("missing value for --version")?;
                requested_version = Some(
                    raw.parse::<u64>()
                        .with_context(|| format!("invalid --version `{raw}`"))?,
                );
            }
            flag if flag.starts_with('-') => bail!("unknown understanding show flag: {flag}"),
            val if ticker.is_none() => ticker = Some(val),
            extra => bail!("unexpected extra argument for understanding show: {extra}"),
        }
        idx += 1;
    }
    let ticker = ticker.context("usage: m3 understanding show <TICKER> [--version <N>]")?;
    let record = understanding::load_understanding(paths, ticker)?;
    let owner_eligible = record
        .as_ref()
        .is_some_and(understanding::is_owner_eligible);
    let resume_next_question = record
        .as_ref()
        .and_then(understanding::resume_next_question)
        .map(ToOwned::to_owned);
    let latest_evidence_summary = record
        .as_ref()
        .and_then(|r| r.history.last())
        .map(understanding::summarize_version_evidence);
    let historical_evidence = match requested_version {
        Some(v) => understanding::load_understanding_version_evidence(paths, ticker, v)?,
        None => None,
    };
    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": {
            "ticker": ticker.trim().to_ascii_uppercase(),
            "owner_eligible": owner_eligible,
            "resume_next_question": resume_next_question,
            "evidence_summary": latest_evidence_summary,
            "historical_evidence": historical_evidence,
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
    excerpt_file: Option<String>,
}

fn parse_write_flags(args: &[String], sub: &str) -> Result<ParsedWriteFlags> {
    let mut ticker: Option<String> = None;
    let mut expected_version: Option<u64> = None;
    // Drafts default to ExternalTool (non-authoritative); confirm never accepts --origin.
    let mut origin = JudgmentOrigin::ExternalTool;
    let mut level = UnderstandingLevel::Unknown;
    let mut willing = OwnershipWillingness::Undecided;
    let mut notes = SixQuestionNotes::default();
    let mut change_summary = String::new();
    let mut evidence_snapshot_id: Option<String> = None;
    let mut excerpt_file: Option<String> = None;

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
                if sub == "confirm" {
                    bail!(
                        "--origin is not allowed on `m3 understanding confirm`; owner confirmation requires an interactive human TTY"
                    );
                }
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
            "--excerpt-file" => {
                if sub == "draft" {
                    bail!(
                        "--excerpt-file is only allowed on `m3 understanding confirm`, not `draft`"
                    );
                }
                idx += 1;
                excerpt_file = Some(
                    args.get(idx)
                        .context("missing value for --excerpt-file")?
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
        excerpt_file,
    })
}

fn require_interactive_owner_phrase(
    action_verb: &str,
    ticker: &str,
    is_interactive_tty: bool,
    provided_input: Option<&str>,
) -> Result<()> {
    ensure!(
        is_interactive_tty,
        "owner {action_verb} requires an interactive human terminal; automated callers and agents may only save unconfirmed drafts via `m3 understanding draft`"
    );
    let expected = format!("{action_verb} {}", ticker.trim().to_ascii_uppercase());
    let typed = match provided_input {
        Some(text) => text.trim().to_owned(),
        None => {
            let mut stderr = io::stderr();
            write!(stderr, "Type `{expected}` to authorize owner sign-off: ")?;
            stderr.flush()?;
            let mut line = String::new();
            io::stdin()
                .read_line(&mut line)
                .context("failed to read interactive owner confirmation")?;
            line.trim().to_owned()
        }
    };
    ensure!(
        typed == expected,
        "owner {action_verb} cancelled: expected exact confirmation `{expected}`"
    );
    Ok(())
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
    let interactive = io::stdin().is_terminal() && io::stderr().is_terminal();
    cmd_confirm_with_owner_gate(paths, args, interactive, None)
}

fn load_excerpts_from_file(path: &str) -> Result<Vec<BoundPrimaryExcerpt>> {
    let raw = std::fs::read_to_string(path)
        .with_context(|| format!("failed to read --excerpt-file `{path}`"))?;
    if let Ok(list) = serde_json::from_str::<Vec<BoundPrimaryExcerpt>>(&raw) {
        return Ok(list);
    }
    let single: BoundPrimaryExcerpt = serde_json::from_str(&raw)
        .with_context(|| format!("failed to parse BoundPrimaryExcerpt JSON in `{path}`"))?;
    Ok(vec![single])
}

fn cmd_confirm_with_owner_gate(
    paths: &WorkspacePaths,
    args: &[String],
    is_interactive_tty: bool,
    provided_input: Option<&str>,
) -> Result<serde_json::Value> {
    let parsed = parse_write_flags(args, "confirm")?;
    require_interactive_owner_phrase(
        "CONFIRM",
        &parsed.ticker,
        is_interactive_tty,
        provided_input,
    )?;
    let excerpts = match parsed.excerpt_file.as_deref() {
        Some(path) => load_excerpts_from_file(path)?,
        None => Vec::new(),
    };
    let record = understanding::confirm_understanding_with_excerpts(
        paths,
        &ConfirmUnderstandingRequest {
            ticker: parsed.ticker,
            expected_version: parsed.expected_version,
            origin: JudgmentOrigin::HumanDirect,
            understanding: parsed.understanding,
            willing_to_own: parsed.willing_to_own,
            notes: parsed.notes,
            change_summary: parsed.change_summary,
            evidence_snapshot_id: parsed.evidence_snapshot_id,
        },
        &excerpts,
    )?;
    let owner_eligible = understanding::is_owner_eligible(&record);
    let evidence_summary = record
        .history
        .last()
        .map(understanding::summarize_version_evidence);
    Ok(json!({
        "schema_version": 1,
        "ok": true,
        "data": {
            "owner_eligible": owner_eligible,
            "evidence_summary": evidence_summary,
            "record": record,
        }
    }))
}

fn cmd_revoke(paths: &WorkspacePaths, args: &[String]) -> Result<serde_json::Value> {
    let interactive = io::stdin().is_terminal() && io::stderr().is_terminal();
    cmd_revoke_with_owner_gate(paths, args, interactive, None)
}

fn cmd_revoke_with_owner_gate(
    paths: &WorkspacePaths,
    args: &[String],
    is_interactive_tty: bool,
    provided_input: Option<&str>,
) -> Result<serde_json::Value> {
    let mut ticker: Option<&str> = None;
    let mut expected_version: Option<u64> = None;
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
                bail!(
                    "--origin is not allowed on `m3 understanding revoke`; owner revocation requires an interactive human TTY"
                );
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

    require_interactive_owner_phrase("REVOKE", ticker, is_interactive_tty, provided_input)?;

    let record = understanding::revoke_understanding(
        paths,
        ticker,
        expected_version,
        JudgmentOrigin::HumanDirect,
        reason,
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
    fn cli_understanding_draft_confirm_reject_noninteractive_and_revoke_flow() {
        let paths = temp_workspace("flow");

        // 1. Draft does not confer eligibility, advances version to 1, and rejects --snapshot-id.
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
                "--how-makes-money",
                "Membership fees + low markup",
                "--next-question",
                "Check same-club renewal rate",
            ]),
        )
        .unwrap();
        assert_eq!(draft["data"]["owner_eligible"], false);
        assert_eq!(draft["data"]["record"]["current_version"], 1);

        // 2. Non-interactive / agent CLI confirm and spoofed --origin are structurally rejected.
        assert!(
            cmd_confirm_with_owner_gate(
                &paths,
                &s(&[
                    "COST",
                    "--expected-version",
                    "1",
                    "--understanding",
                    "understood",
                    "--willing",
                    "yes",
                ]),
                false,
                Some("CONFIRM COST"),
            )
            .is_err()
        );
        assert!(
            cmd_confirm_with_owner_gate(
                &paths,
                &s(&[
                    "COST",
                    "--expected-version",
                    "1",
                    "--origin",
                    "human_direct",
                    "--understanding",
                    "understood",
                    "--willing",
                    "yes",
                ]),
                true,
                Some("CONFIRM COST"),
            )
            .is_err()
        );
        // Wrong typed phrase on interactive TTY is rejected.
        assert!(
            cmd_confirm_with_owner_gate(
                &paths,
                &s(&[
                    "COST",
                    "--expected-version",
                    "1",
                    "--understanding",
                    "understood",
                    "--willing",
                    "yes",
                ]),
                true,
                Some("yes"),
            )
            .is_err()
        );

        // 3. Interactive owner confirm succeeds AND preserves saved draft notes!
        let confirmed = cmd_confirm_with_owner_gate(
            &paths,
            &s(&[
                "COST",
                "--expected-version",
                "1",
                "--understanding",
                "understood",
                "--willing",
                "yes",
                "--summary",
                "Confirmed v2",
            ]),
            true,
            Some("CONFIRM COST"),
        )
        .unwrap();
        assert_eq!(confirmed["data"]["owner_eligible"], true);
        assert_eq!(confirmed["data"]["record"]["current_version"], 2);
        assert_eq!(
            confirmed["data"]["record"]["history"][0]["notes"]["how_it_makes_money"],
            "Membership fees + low markup"
        );
        assert_eq!(
            confirmed["data"]["record"]["history"][0]["notes"]["next_question"],
            "Check same-club renewal rate"
        );

        // 4. Non-interactive revoke is rejected; interactive owner revoke succeeds.
        assert!(
            cmd_revoke_with_owner_gate(
                &paths,
                &s(&[
                    "COST",
                    "--expected-version",
                    "2",
                    "--reason",
                    "Unauthorized automated revoke",
                ]),
                false,
                Some("REVOKE COST"),
            )
            .is_err()
        );
        let revoked = cmd_revoke_with_owner_gate(
            &paths,
            &s(&[
                "COST",
                "--expected-version",
                "2",
                "--reason",
                "Renewal cohort trend needs re-check",
            ]),
            true,
            Some("REVOKE COST"),
        )
        .unwrap();
        assert_eq!(revoked["data"]["owner_eligible"], false);
        assert_eq!(revoked["data"]["record"]["current_version"], 3);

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
