# Tasks: Migrate M3 to `/mnt/m3` Pure `aP` FileServer + `alan-app-sdk`

## Stage 1 — Standalone `M3WorkbenchFs` & Thin Client Adapter (This PR)

- [x] 1.1 Author OpenSpec change `openspec/changes/migrate-m3-to-alan-app-sdk/` (`proposal.md`, `design.md`, `tasks.md`, `specs/m3-workbench-fileserver/spec.md`, `specs/m3-alan-app-client/spec.md`) aligned with Alan ADR-0069 (`alan-app-sdk` + `alan host serve` CLI flags).
- [x] 1.2 Extract `M3WorkbenchFs` from `crates/m3-core/src/alan_interrogator.rs` into standalone `crates/m3-core/src/m3_fs/{mod.rs,lake_query.rs,tests.rs}` depending ONLY on `alan-ap` among Alan crates.
- [x] 1.3 Upgrade `M3WorkbenchFs` with structurally RO `dossiers/<TICKER>/human_judgment.json`, schema-validated atomic `dossiers/<TICKER>/draft/*` writes (`deny_unknown_fields`, verbatim `human_judgment` preservation, `store::write_json_atomic`), and deterministic RO DuckDB query surface `/mnt/m3/lake/query`.
- [x] 1.4 Implement thin client adapter `crates/m3-core/src/alan_client.rs` (zero heavy Alan deps) covering `explicit -> ALAN_BIN -> ~/.local/bin/alan -> PATH -> bundled Contents/Resources/bin/alan` discovery, `alan host serve` launch spec (`--app-id m3`, `--state-dir`, `--mount /mnt/m3=<sock>[:ro|:rw]`, `--definition`), `AppEvent` -> `TuringTapeEntry` / `InterrogatorEvent` bridge, and parallel workstream descriptors.
- [x] 1.5 Re-export `M3WorkbenchFs` from `alan_interrogator.rs` to preserve backward compatibility across `m3-core`, `m3-cli`, and `apps/m3-nsh`.
- [x] 1.6 Verify `cargo fmt --all -- --check`, `cargo clippy -p m3-core --locked --all-targets -- -D warnings`, zero production `.unwrap()`/`.expect()` check, and `cargo test -p m3-core --locked --lib`.

## Stage 2 — `Cargo.toml` Cutover to `alan-app-sdk` (Completed in Wave 2)

- [x] 2.1 Replace 6 runtime + 1 dev `alan-*` `v0.1.4` crates in `crates/m3-core/Cargo.toml` with `alan-ap` + `alan-app-sdk` pinned to `49327adec9757009b652f38cc822b03fed44ba18`.
- [x] 2.2 Connect `alan_client.rs` to live `alan_app_sdk::AlanRuntime::spawn_with_server` and `AlanAppClient`.
- [x] 2.3 Migrate `alan_interrogator.rs`, `research.rs`, `industry_research.rs`, `proactive.rs`, `feynman.rs`, and `alan_connection.rs` off `EmbeddedAlan`; retire `M3ToolPolicyHook`.

## Stage 3 — External `m3.ap.sock` & Bundled Fallback Binary

- [ ] 3.1 Export `m3.ap.sock` (`0o600`, `peer_uid == current_uid`) from `M3.app` and `m3 serve-fs` for external Alan sessions.
- [ ] 3.2 Bundle `Contents/Resources/bin/alan` in `scripts/assemble-macos-release.sh` as fallback binary.
