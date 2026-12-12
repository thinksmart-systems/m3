# Tasks

## 1. Deterministic Exit-Multiple Valuation (`crates/m3-core`)

- [ ] 1.1 Add deterministic `Decimal` Nth-root helper (Newton-Raphson with explicit convergence/bounds and zero `.unwrap()`) in `crates/m3-core/src/calculator.rs`
- [ ] 1.2 Extend `ValuationSnapshot` and `SandboxResult` in `crates/m3-core/src/model.rs` with serde-defaulted 10Y exit-multiple fields (`exit_multiple_basis`, `exit_horizon_years`, `implied_cagr_with_exit_multiple_pct`, `projected_cagr_with_exit_multiple_pct`)
- [ ] 1.3 Wire exit-multiple calculation into `build_valuation_snapshot` and `evaluate_sandbox`, and add unit tests verified against independent Python `Decimal` math (including the 50x → 20x multiple-compression case and non-positive owner-earnings edge cases)

## 2. Cash-Flow-Matched Benchmark in Decision Journal (`crates/m3-core`)

- [ ] 2.1 Extend `JournalAction` with `Deposit` / `Withdraw` and add backward-compatible optional `cash_flow_amount` on `JournalEntry` in `crates/m3-core/src/model.rs`
- [ ] 2.2 Implement deterministic cash-flow-matched benchmark mirror and money-weighted return / gap computation (`compute_journal_benchmark_gap`) in `crates/m3-core/src/store.rs` (or a dedicated helper module), handling missing historical prices gracefully and suppressing misleading annualization below 30 days
- [ ] 2.3 Add unit tests covering lump-sum legacy journals, recurring salary deposits, partial withdrawals, and missing benchmark dates

## 3. Human-Sovereign Operating Manual & Behavioral Cooldown (`crates/m3-core`)

- [ ] 3.1 Create `crates/m3-core/src/manual.rs` defining `OperatingManualFile`, `ManualMetrics`, `RuinChecklist`, `AllocationBlueprint`, `CrashLetter`, `WealthDaySnapshot`, `SellCooldownCheck`, and atomic temp-file + rename persistence at `workbench/manual.json`
- [ ] 3.2 Implement deterministic `evaluate_manual_metrics` (runway months, freedom months, "Enough" progress, 50% crash lost freedom months, ruin & position-cap warnings) and `evaluate_sell_cooldown_gate` (checking `IN` bucket, active `FalsificationAlert`, bypass exceptions, and cooldown timer)
- [ ] 3.3 Mount `/mnt/m3/manual.json` read-only in `M3WorkbenchFs` and add `manual.json` / `operating_manual` write-denial redlines to `M3ToolPolicyHook` in `crates/m3-core/src/alan_interrogator.rs`, with policy-hook unit tests

## 4. CLI & Read-Only MCP Exposure (`crates/m3-cli`)

- [ ] 4.1 Add `m3 manual show|init|update|snapshot` subcommands emitting schema-v1 JSON and `m3 journal deposit|withdraw` cash-flow commands in `crates/m3-cli/src/lib.rs`
- [ ] 4.2 Expose read-only `m3_manual` MCP tool (and include cash-flow gap summary in `m3_journal`) in `crates/m3-cli/src/mcp.rs`, respecting `--read-only` metadata and updating `docs/mcp-server.md` & `docs/agent-interface.md`

## 5. Desktop Workbench Integration (`apps/m3-nsh`)

- [ ] 5.1 Display 10Y exit-multiple compression CAGR and projected return inside the Charlie Sandbox in `apps/m3-nsh/src/views/company.rs`
- [ ] 5.2 Add `Operating Manual` segmented sub-tab (`账本 | 操作手册 | 原型`) and cash-flow-matched benchmark Gap summary in `apps/m3-nsh/src/views/journal.rs`
- [ ] 5.3 Add Crash Letter & cooldown soft-gate modal when recording `PAPER_SELL` on an un-falsified `IN` holding, showing original `my_stance`, `falsification_metrics`, and runway months

## 6. Verification & Quality Gates

- [ ] 6.1 Run `cargo fmt --all -- --check`, `cargo clippy --workspace --locked --all-targets -- -D warnings`, and `cargo test --workspace --locked -j 4`
- [ ] 6.2 Verify backward compatibility against existing `workbench/journal.json` and `workbench/watchlist.json`, and confirm Alan cannot mutate `workbench/manual.json`
