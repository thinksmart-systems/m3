# Proposal: Personal Operating Manual, Exit-Multiple Valuation & Cash-Flow-Matched Benchmark

## Why

M3 (`v0.6.5`) already enforces rigorous deterministic accounting, adversarial research, Feynman checks, and filing falsification alerts at the **single-company** level, but it leaves three high-impact personal-finance gaps exposed:

1. **Steady-state valuation blind spot**: `crates/m3-core/src/calculator.rs` computes `implied_growth_for_target_pct = target_return_pct - strict_fcf_yield_pct`, implicitly assuming exit multiples equal today's multiple. For high-multiple compounders (e.g. 40x–50x FCF), ignoring multiple compression severely understates the earnings growth actually required.
2. **Static lump-sum benchmark distortion**: `DecisionJournal` (`apps/m3-nsh/src/views/journal.rs`) only compares total NAV against a single locked `benchmark_start_price`. Real personal investing involves recurring salary deposits and occasional withdrawals; without a cash-flow-matched index mirror, owners cannot measure their true behavior/selection gap.
3. **Missing personal financial base & behavioral circuit breaker**: M3 assumes the owner is already a full-time concentrated stock picker deploying excess capital. It has no human-owned Operating Manual for runway, freedom months, ruin checks, Core-index vs. Conviction-stock caps, or a pre-committed Crash Letter / cooldown gate when a portfolio drops 30%–50% without any fundamental falsification trigger.

Closing these gaps now—before `v0.7` Paper Broker and `v0.8` deterministic `RiskEngine`—establishes the personal-capital foundation and pre-commitment rules that downstream strategy backtesting and execution guardrails will compile directly into code.

## What Changes

- **Exit-multiple compression arithmetic (`crates/m3-core/src/calculator.rs`)**: Extend the deterministic Charlie Sandbox and `ValuationSnapshot` with a 10-year exit-multiple projection (defaulting to the company's conservative `multiple_low`) that computes exact `rust_decimal` required 10Y owner-earnings CAGR and projected 10Y annualized return under multiple compression.
- **Cash-flow-matched benchmark in Decision Journal (`crates/m3-core/src/model.rs`, `store.rs`, `apps/m3-nsh/src/views/journal.rs`)**: Add append-only `Deposit` / `Withdraw` cash-flow entries to `DecisionJournal` and compute a deterministic cash-flow-matched benchmark mirror (investing identical amounts on identical dates into the configured index benchmark) alongside the true annualized Gap, while remaining 100% backward-compatible with existing `workbench/journal.json` files.
- **Human-sovereign Operating Manual (`workbench/manual.json`)**: Add an atomic, human-owned one-page Operating Manual storing user-defined currency, monthly real expenses, liquid runway cash, liquid investable assets, "Enough" freedom-years target, ruin-check items, investor profile (`index_builder | core_plus_conviction | business_analyst`), four-layer capital caps (`Core` index vs. `Conviction` stocks + single-position cap), deterministic 50% drawdown stress test expressed in lost freedom months, and append-only annual Wealth Day snapshots. Mount `/mnt/m3/manual.json` read-only for Alan and block writes in `M3ToolPolicyHook`.
- **Crash Letter & behavioral sell cooldown gate**: Store the owner's pre-committed Crash Letter, drawdown trigger threshold, cooldown days, and hard bypass exceptions (accounting fraud, triggered `falsification_metrics`, urgent real-life liquidity need). When recording a `PAPER_SELL` on an `IN` holding with no active falsification trigger, surface the Crash Letter, original `my_stance`, runway months, and cooldown confirmation gate.
- **CLI, MCP & Roadmap alignment**: Expose read/update commands (`m3 manual`), read-only MCP inspection (`m3_manual`), and align `ROADMAP.md` (`v0.6.6` → `v0.7` Core+Conviction Paper Broker → `v0.8` RiskEngine compiling Operating Manual rules → `v0.9` annual Wealth Day ritual).

## Capabilities

### New Capabilities

- `valuation-exit-multiple`: Deterministic 10-year exit-multiple compression math in `m3-core` and the Company Desk sandbox, showing required earnings CAGR and projected annualized return when valuation multiples revert toward conservative levels.
- `cashflow-matched-benchmark`: Append-only cash-flow tracking (`Deposit`/`Withdraw`) in `DecisionJournal` with deterministic same-date index mirroring to measure true money-weighted return and behavior/selection gap.
- `operating-manual`: Human-sovereign local Operating Manual (`workbench/manual.json`) computing runway months, freedom months, "Enough" progress, ruin-check warnings, four-layer Core/Conviction caps, and 50% drawdown freedom-month impact, with read-only Alan visibility and strict policy-hook write protection.
- `behavioral-sell-cooldown`: Pre-committed Crash Letter and behavioral cooldown gate for un-falsified sells of `IN` holdings, with explicit bypass exceptions for fraud, fundamental falsification, or urgent cash needs.

### Modified Capabilities

<!-- No existing openspec/specs/* capabilities exist in this repository yet. -->

## Impact

- **Core (`crates/m3-core`)**: `model.rs`, `calculator.rs`, `store.rs`, `alan_interrogator.rs` (`M3WorkbenchFs` + `M3ToolPolicyHook`), plus new `manual.rs` module. Zero new external crate dependencies required (reuses `rust_decimal`, `serde`, `serde_json`).
- **CLI & MCP (`crates/m3-cli`)**: New `m3 manual` subcommands, extended `m3 journal deposit|withdraw` and benchmark gap output, plus read-only MCP tool `m3_manual`.
- **Desktop (`apps/m3-nsh`)**: Sandbox exit-multiple fields in `views/company.rs`, cash-flow gap summary and Crash Letter cooldown prompt in `views/journal.rs`, and compact Operating Manual drawer/sub-tab inside `⌘5` (`Journal`) without adding a new top-level sidebar item or turning M3 into an expense tracker.
- **Workbench & Docs**: Backward-compatible additions to `workbench/journal.json`, optional new human-owned `workbench/manual.json`, plus `ROADMAP.md`, `CONTEXT.md`, `docs/munger-workflow.md`, and `docs/v0.6.6-personal-operating-manual.md`.
