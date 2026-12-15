//! Exercise first-launch workspace resolution, which precedes the CLI dispatcher.
use anyhow::Result;
use std::{fs, process::Command};

#[test]
fn study_cmd_inspect_on_first_launch_does_not_seed_owner_records() -> Result<()> {
    let root = std::env::temp_dir().join(format!(
        "m3-study-first-launch-{}-{}",
        std::process::id(),
        m3_core::store::now_ms()
    ));
    fs::create_dir(&root)?;
    let output = Command::new(env!("CARGO_BIN_EXE_m3"))
        .current_dir(&root)
        .env_remove("M3_REPO_ROOT")
        .env("M3_APP_SUPPORT_DIR", &root)
        .args(["--json", "study", "inspect", "unregistered"])
        .output()?;
    assert!(!output.status.success());
    let json: serde_json::Value = serde_json::from_slice(&output.stdout)?;
    assert_eq!(json["error"], "unknown study unregistered");
    let workbench = root.join("workspace/workbench");
    for name in [
        "watchlist.json",
        "journal.json",
        "understanding",
        "understandings",
    ] {
        assert!(!workbench.join(name).exists(), "unexpected {name}");
    }
    fs::remove_dir_all(root)?;
    Ok(())
}
