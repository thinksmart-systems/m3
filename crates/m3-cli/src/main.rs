#![deny(unsafe_code)]
#![deny(clippy::float_arithmetic)]

use anyhow::Result;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let command = args
        .iter()
        .find(|arg| !matches!(arg.as_str(), "--json" | "--compact" | "--pretty"));
    let run = || m3_cli::run_cli_args(&args);
    let code = if command.is_some_and(|arg| arg == "study") {
        m3_core::app_config::without_owner_initialization(run)?
    } else {
        run()?
    };
    if code != 0 {
        std::process::exit(code);
    }
    Ok(())
}
