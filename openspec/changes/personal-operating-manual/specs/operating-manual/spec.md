# Spec Delta: operating-manual

## Purpose

Provide a compact, human-sovereign local Operating Manual (`workbench/manual.json`) that captures personal financial runway, freedom months, "Enough" target, ruin checks, Core-vs-Conviction allocation caps, 50% crash stress testing, and annual Wealth Day snapshots without turning M3 into an expense tracker.

## ADDED Requirements

### Requirement: Human-sovereign Operating Manual persistence and derived metrics
`crates/m3-core` SHALL store the owner's Operating Manual atomically via temp-file + rename at `workbench/manual.json` using user-defined currency and thresholds, and deterministically compute runway months, freedom months, "Enough" progress, 50% drawdown lost freedom months, and ruin/position-cap warnings with `rust_decimal`.

#### Scenario: Computing runway, freedom months, and 50% crash impact
- **WHEN** the owner configures `monthly_real_expense = 3000`, `liquid_runway_cash = 12000`, `taxable_investable_assets = 48000`, and `target_freedom_years = 10`
- **THEN** `evaluate_manual_metrics` SHALL compute `runway_months = 4.0`, `freedom_months = 20.0`, `enough_target_amount = 360000`, `crash_50_loss_amount = 24000`, and `crash_50_lost_freedom_months = 8.0`

#### Scenario: Detecting ruin and single-position cap breaches
- **WHEN** `high_interest_debt > 0`, `runway_months < target_runway_months`, `has_leverage_or_margin == true`, or a single `IN` position exceeds `conviction_max_single_pct`
- **THEN** `evaluate_manual_metrics` SHALL emit structured deterministic `WarningFlag` entries identifying each breach

### Requirement: Append-only annual Wealth Day snapshots
`OperatingManualFile` SHALL retain an append-only history of annual Wealth Day snapshots recording the review date, runway months, freedom months, cash-flow benchmark gap, and owner reflection.

#### Scenario: Archiving an annual Wealth Day review
- **WHEN** the owner completes a Wealth Day snapshot
- **THEN** the new `WealthDaySnapshot` SHALL be appended to `annual_snapshots` atomically without overwriting or deleting prior years' snapshots

### Requirement: Read-only Alan visibility and policy-hook write protection
`M3WorkbenchFs` SHALL expose `/mnt/m3/manual.json` strictly read-only when present, and `M3ToolPolicyHook` SHALL unconditionally deny any Alan tool call attempting to write or modify `workbench/manual.json` or Operating Manual fields.

#### Scenario: Alan reads the Operating Manual during a Portfolio review
- **WHEN** Alan calls `m3_fs_read` on `/mnt/m3/manual.json`
- **THEN** the read SHALL succeed (bounded by the standard 64 KiB cap) so Alan can coach within the owner's stated rules

#### Scenario: Alan attempts to mutate the Operating Manual
- **WHEN** any Alan tool call references `manual.json` or `operating_manual` under a write capability
- **THEN** `M3ToolPolicyHook` SHALL return `HookDecision::Deny` and leave `workbench/manual.json` untouched
