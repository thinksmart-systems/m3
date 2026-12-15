//! Offline companion import and review. No Alan connection is opened here.
use anyhow::{Context, Result, bail, ensure};
use m3_core::{Ticker, WorkspacePaths, alan_companion::*};
use serde_json::{Value, json};
use std::fs;

pub(crate) fn cmd_companion(paths: &WorkspacePaths, args: &[String]) -> Result<Value> {
    let [command, symbol, flags @ ..] = args else {
        bail!("usage: m3 companion show|clear-chat|verify <TICKER> [OPTIONS]");
    };
    let ticker = Ticker::parse(symbol)?;
    let data = match command.as_str() {
        "show" if flags.is_empty() => json!(load_companion(paths, ticker.as_str())?),
        "clear-chat" if flags.is_empty() => {
            json!(clear_companion_chat_history(paths, ticker.as_str())?)
        }
        "verify" => {
            let [first, a, second, b] = flags else {
                bail!("expected --scope-file <PATH> --response-file <PATH>");
            };
            let (scope_path, response_path) = match (first.as_str(), second.as_str()) {
                ("--scope-file", "--response-file") => (a, b),
                ("--response-file", "--scope-file") => (b, a),
                _ => bail!("expected one --scope-file and one --response-file"),
            };
            let scope: ApprovedCompanionScope =
                serde_json::from_slice(&fs::read(scope_path).context("read scope file")?)
                    .context("invalid companion scope")?;
            ensure!(scope.ticker == ticker, "scope ticker mismatch");
            let raw = fs::read(response_path).context("read response file")?;
            json!(verify_and_save_companion(paths, &scope, &raw)?)
        }
        _ => bail!("invalid companion arguments, see m3 companion --help"),
    };
    Ok(json!({"schema_version": 1, "ok": true, "data": data}))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::run;
    use m3_core::{latent::sha256_hex, store};

    #[test]
    fn offline_import_show_and_clear_across_reloads() -> Result<()> {
        let root = store::atomic_temp_path(&std::env::temp_dir().join("m3-p5-cli"));
        fs::create_dir(&root)?;
        let scope = root.join("scope");
        let response = root.join("response");
        let approved = json!({
            "ticker":"ABC","question":"Renewals?","connection_policy":{"selected_profile":"offline"},
            "approved_excerpts":[{"ticker":"ABC","excerpt_id":"x","period":"FY2025","source_ref":"Report",
                "text":"New stores","sha256":sha256_hex(b"New stores")}]
        });
        store::write_json_atomic(&scope, &approved)?;
        let call = |args: &[&str]| {
            let mut cmd = vec!["companion".into()];
            cmd.extend(args.iter().map(|s| s.to_string()));
            run(&WorkspacePaths::from_root(root.clone()), &cmd)
        };
        let s = scope.to_string_lossy();
        let r = response.to_string_lossy();
        let verify = |symbol| call(&["verify", symbol, "--scope-file", &s, "--response-file", &r]);
        fs::write(&response, [0xff])?;
        assert!(verify("XYZ").is_err());
        assert_eq!(verify("ABC")?["data"]["status"], "needs_verification");
        assert!(!root.join("workbench").exists());
        let reply = json!({
            "supporting_points":[],"counterevidence":["Expansion"],"unknowns":["Cohorts"],
            "next_question":"Retention?","citations":[{"ticker":"ABC","excerpt_id":"x","period":"FY2025","quote":"New stores"}]
        });
        store::write_json_atomic(&response, &reply)?;
        assert_eq!(verify("abc")?["data"]["status"], "completed");
        let before = call(&["show", "ABC"])?;
        let data = &before["data"];
        assert_eq!(
            data["persisted_findings"][0]["output"]["citations"][0]["status"],
            "verbatim_verified"
        );
        assert_eq!(data["chat_history"][0]["question"], "Renewals?");
        call(&["clear-chat", "ABC"])?;
        let after = call(&["show", "ABC"])?;
        assert_eq!(after["data"]["chat_history"], json!([]));
        assert_eq!(
            after["data"]["persisted_findings"],
            data["persisted_findings"]
        );
        fs::remove_dir_all(root)?;
        Ok(())
    }
}
