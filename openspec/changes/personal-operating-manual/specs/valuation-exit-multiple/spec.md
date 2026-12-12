# Spec Delta: valuation-exit-multiple

## Purpose

Compute deterministic multi-year valuation projections in `crates/m3-core` that explicitly account for valuation multiple compression (or expansion) toward an owner-selected conservative exit multiple instead of assuming today's multiple persists forever.

## ADDED Requirements

### Requirement: Deterministic 10-year exit-multiple compression calculation
The deterministic valuation engine SHALL compute, using `rust_decimal::Decimal` with zero LLM involvement, both the required owner-earnings CAGR to achieve the target annualized return and the projected annualized return at the user's expected growth rate under a configured horizon (default 10 years) and exit multiple (defaulting to the company's `multiple_low`).

#### Scenario: High-multiple company reverting to a conservative exit multiple
- **WHEN** a company trades at 50x strict owner earnings per share (`price = 200`, `owner_earnings_per_share = 4`), `target_return_pct = 10`, `expected_growth_pct = 12`, `exit_multiple = 20`, and `horizon_years = 10`
- **THEN** the engine SHALL preserve existing steady-state metrics for backward compatibility AND compute `implied_cagr_with_exit_multiple_pct` of approximately `20.57%` (`±0.1%`) and `projected_cagr_with_exit_multiple_pct` of approximately `2.18%` (`±0.1%`)

#### Scenario: Non-positive owner earnings or invalid exit multiple
- **WHEN** `owner_earnings_per_share <= 0`, `price <= 0`, `exit_multiple <= 0`, or `horizon_years == 0`
- **THEN** the engine SHALL return `None` for exit-multiple CAGR fields without panicking or fabricating fallback numbers

### Requirement: Interactive sandbox synchronization
The Charlie Sandbox evaluation API SHALL accept an explicit exit multiple alongside target return and expected growth, recalculating exit-multiple compression metrics deterministically on every update.

#### Scenario: Owner adjusts exit multiple in Company Desk sandbox
- **WHEN** the owner changes the sandbox exit multiple from `25` to `18` while holding price and owner earnings constant
- **THEN** `evaluate_sandbox` SHALL return a higher `implied_cagr_with_exit_multiple_pct` and a lower `projected_cagr_with_exit_multiple_pct` using exact `rust_decimal` arithmetic
