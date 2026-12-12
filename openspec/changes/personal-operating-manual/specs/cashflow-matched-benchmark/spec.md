# Spec Delta: cashflow-matched-benchmark

## Purpose

Track recurring deposits and withdrawals in `DecisionJournal` and mirror every cash flow on the exact same date into the configured broad-market index benchmark so the owner can measure their true money-weighted behavior and stock-selection gap.

## ADDED Requirements

### Requirement: Append-only cash-flow entries with backward compatibility
`DecisionJournal` SHALL support `Deposit` and `Withdraw` actions recording date, exact `rust_decimal` amount, and benchmark reference price while deserializing existing `workbench/journal.json` files that lack cash-flow entries without migration errors.

#### Scenario: Loading a legacy journal without cash-flow entries
- **WHEN** `m3-core` loads an existing `workbench/journal.json` containing only `WAIT`, `OUT`, `TOO_HARD`, `PAPER_BUY`, and `PAPER_SELL` entries
- **THEN** loading SHALL succeed unchanged and treat `starting_cash` at the initial benchmark lock price as the sole initial cash flow

#### Scenario: Recording a recurring salary deposit
- **WHEN** the owner records a `Deposit` of `1200` on a given date with benchmark price `500`
- **THEN** `cash_balance` SHALL increase by `1200`, the entry SHALL be appended atomically without mutating prior entries, and the virtual benchmark mirror SHALL acquire `2.4` benchmark shares on that date

### Requirement: Cash-flow-matched benchmark mirror and annualized gap
The journal benchmark evaluator SHALL replay all cash flows chronologically against the configured benchmark index to compute the mirrored benchmark NAV, net currency difference, and money-weighted annualized Gap (`portfolio_cagr - mirror_cagr`).

#### Scenario: Comparing recurring contributions against the index mirror
- **WHEN** a journal spans at least 30 days with multiple deposits and positions marked to current local prices
- **THEN** the evaluator SHALL report both portfolio NAV vs. cash-flow-matched benchmark NAV and the money-weighted annualized Gap in percentage points using deterministic `rust_decimal` calculations

#### Scenario: Short holding window or missing historical benchmark price
- **WHEN** the cash-flow history spans fewer than 30 days or a cash-flow entry lacks an available local benchmark price
- **THEN** the evaluator SHALL suppress misleading annualized CAGR extrapolation or emit an explicit incomplete-history diagnostic without crashing or fabricating prices
