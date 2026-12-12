# Design: Personal Operating Manual, Exit-Multiple Valuation & Cash-Flow-Matched Benchmark

## Context

Project M3 (`v0.6.5`) already implements a deterministic SEC EDGAR XBRL kernel (`crates/m3-core`), four-lens Alan research, 3-round Socratic Feynman verification, L1.5 filing watchdog (`falsification_metrics`), and an append-only `DecisionJournal`. All workbench files are local-first JSON/Markdown under `workbench/`, persisted via temp-file + atomic rename, and shielded from LLM writes by `M3ToolPolicyHook`.

This design adds the missing personal-finance base layer and fixes two arithmetic blind spots (`calculator.rs` steady-state multiple assumption and `journal.rs` lump-sum-only benchmark comparison) while keeping M3 strictly within `PAPER RESEARCH` scope and preparing clean contracts for `v0.7` (Paper Broker), `v0.8` (`RiskEngine`), and `v0.9` (Wealth Day / Capital Sleeves).

## Goals / Non-Goals

**Goals:**
- Make multiple-compression risk explicit in deterministic `rust_decimal` valuation outputs.
- Measure true behavior/selection gap via same-date cash-flow-matched index mirroring in `DecisionJournal`.
- Give the owner a calm, one-page local Operating Manual (`workbench/manual.json`) that quantifies runway months, freedom months, "Enough" target progress, ruin checks, Core vs. Conviction allocation caps, and 50% crash impact in freedom months.
- Protect against panic selling of un-falsified `IN` holdings using a pre-committed Crash Letter and cooldown confirmation flow, while allowing immediate exit on fraud, falsification, or urgent cash need.
- Ensure every rule authored in `workbench/manual.json` maps cleanly into `v0.8` deterministic `RiskEngine` checks without schema churn.

**Non-Goals:**
- **Not a personal bookkeeping / budgeting app**: No bank account syncing, transaction categorization, credit-card feeds, or daily expense tracking. The owner enters a small handful of summary numbers (e.g., quarterly or annually on Wealth Day).
- **No US-centric hardcoded numbers**: Do not hardcode 401(k) rules, USD-only assumptions, S&P 500-only benchmarks, or fixed 5%/10%/7-day limits. Provide transparent editable defaults and allow user-selected currency (`CNY`, `USD`, `HKD`, etc.), benchmark symbol, and thresholds.
- **No live brokerage execution**: `v0.6.6` remains strictly `PAPER RESEARCH`; hard execution blocking happens in `v0.8 RiskEngine`.
- **No LLM arithmetic or silent mutation**: Alan can read `/mnt/m3/manual.json` (read-only) to coach during Wealth Day reviews, but cannot compute financial numbers or mutate `workbench/manual.json`.

## Decisions

### D1: Exit-Multiple Compression Math in `calculator.rs`
- **Formula**: Keep the existing steady-state metrics (`implied_growth_for_target_pct`, `expected_total_return_pct`) untouched for backward compatibility, and add explicit horizon-based fields (default horizon `N = 10` years, default exit multiple `M_exit = assumptions.multiple_low`):
  - Let current multiple `M_now = price / owner_earnings_per_share` (valid only when `price > 0` and `oe_per_share > 0`).
  - Required 10Y owner-earnings CAGR to hit target annualized return `r` when multiple moves from `M_now` to `M_exit`:
    - `required_cagr = (1 + r) * (M_now / M_exit)^(1 / N) - 1`
  - Projected 10Y annualized return given user's `expected_growth_pct` (`g`) and exit multiple `M_exit`:
    - `projected_return = (1 + g) * (M_exit / M_now)^(1 / N) - 1`
- **Precision boundary**: `rust_decimal` does not expose arbitrary fractional powers natively with zero rounding; compute the `(1/N)` root using deterministic `Decimal` Newton-Raphson (or explicitly documented `f64` root conversion bounded to valid positive finite inputs and converted back via `Decimal::from_f64_retain` + explicit `.round_dp(4)`), verified with unit tests against independent Python `Decimal` / high-precision math (including the 50x → 20x X-Company case: 10% target ⇒ ~20.6% required CAGR; 12% growth ⇒ ~2.2% annualized return).
- **Rationale**: Using Newton-Raphson directly on `Decimal` avoids IEEE-754 drift and preserves `rust_decimal`-only guarantees.

### D2: Cash-Flow-Matched Benchmark Mirror in `DecisionJournal`
- **Schema compatibility**: Extend `JournalAction` with `Deposit` and `Withdraw` (optional `amount: Option<Decimal>` on `JournalEntry`, defaulted via `#[serde(default)]`). Existing journals with no `Deposit`/`Withdraw` entries treat `starting_cash` at the first recorded entry timestamp (or `benchmark_start_price`) as the single initial cash flow—producing identical results to today.
- **Mirror algorithm**:
  - Maintain a virtual benchmark share ledger (`mirror_shares: Decimal`).
  - On initial `starting_cash` (at journal start) and every `Deposit(amount, date)`: buy `amount / benchmark_price_on_date` virtual benchmark shares.
  - On every `Withdraw(amount, date)`: sell `min(mirror_shares, amount / benchmark_price_on_date)` virtual shares (marking partial/clamped withdrawal explicitly if benchmark value < withdrawal).
  - Current mirror value = `mirror_shares * latest_benchmark_price`.
  - Compute both **net dollar difference** (`portfolio_nav - mirror_nav`) and **money-weighted annualized return (XIRR / modified Dietz fallback documented explicitly)** for both portfolio and benchmark mirror, plus `behavior_gap_pct = portfolio_cagr - mirror_cagr`.
- **Missing price handling**: If a historical entry lacks `benchmark_price`, look up the nearest prior trading day close in local `prices_daily.parquet` / price cache without blocking on network; if unavailable, surface a clear `incomplete_benchmark_history` diagnostic instead of fabricating zero/fake numbers.

### D3: One-Page Operating Manual Storage (`workbench/manual.json`)
- **Single human-owned artifact**: Store under `workbench/manual.json` (git-tracked alongside `watchlist.json` and `journal.json`, never deleted by cache cleanup).
- **Core schema (`OperatingManualFile`)**:
  - `schema_version: u32`, `updated_at: String`, `next_wealth_day: Option<String>`
  - `currency: String` (user-defined, e.g. `"CNY"`, `"USD"`, `"HKD"`)
  - `financial_base`: `monthly_real_expense`, `liquid_runway_cash`, `taxable_investable_assets`, `locked_retirement_assets`, `high_interest_debt`, `net_worth_optional`, `monthly_take_home_optional`
  - `enough_goal`: `target_freedom_years`, `statement` (human prose: what changes once "Enough" is reached)
  - `ruin_checklist`: structured boolean/note items (`has_leverage_or_margin`, `has_high_interest_debt`, `has_5y_needed_cash_in_equities`, `has_employer_or_sector_overexposure`, `forced_seller_scenario_note`)
  - `investor_profile`: `IndexBuilder | CorePlusConviction | BusinessAnalyst` + optional self-reflection notes
  - `allocation_blueprint`: `target_runway_months`, `core_index_target_pct`, `conviction_max_total_pct`, `conviction_max_single_pct`, `crash_reserve_target_pct`, `core_benchmark_symbol`
  - `crash_letter`: `drawdown_trigger_pct` (e.g. `30`), `cooldown_days` (e.g. `7`), `accountability_contact`, `letter_body`, `bypass_exceptions` (defaults: accounting fraud, fundamental falsification triggered, urgent real-life liquidity need)
  - `annual_snapshots`: append-only `Vec<WealthDaySnapshot>` recording date, runway months, freedom months, gap %, and annual reflection so owners can audit how their judgment evolves over years.
- **Deterministic derived metrics (`ManualMetrics`)**:
  - `runway_months = liquid_runway_cash / monthly_real_expense` (when `monthly_real_expense > 0`)
  - `freedom_months = (liquid_runway_cash + taxable_investable_assets) / monthly_real_expense`
  - `enough_target_amount = monthly_real_expense * 12 * target_freedom_years`
  - `enough_progress_pct = (liquid_runway_cash + taxable_investable_assets) / enough_target_amount * 100`
  - `crash_50_loss_amount = taxable_investable_assets * 0.5`
  - `crash_50_lost_freedom_months = crash_50_loss_amount / monthly_real_expense`
  - `ruin_warnings: Vec<WarningFlag>` (e.g., runway below target, high-interest debt > 0, leverage enabled, single `IN` position exceeding `conviction_max_single_pct`).
- **UI Placement**: Keep the 5-tab navigation rail uncluttered. Place Operating Manual as a third segmented tab inside `⌘5` (`账本 | 操作手册 | 原型` / `Ledger | Operating Manual | Themes`), with a compact runway / freedom-months / 50%-crash strip visible when configured.

### D4: Behavioral Sell Cooldown & `v0.8 RiskEngine` Forward Contract
- When recording `JournalAction::PaperSell` on a ticker currently in `Bucket::Core` (`IN`):
  - Check whether the user has flagged an active falsification/exception (`SellBypassReason::FalsificationTriggered | FraudEvidence | UrgentLiquidityNeed`) or whether an unresolved `FalsificationAlert` exists for that ticker.
  - If **none** applies and `crash_letter.cooldown_days > 0`:
    - Surface the pre-committed Crash Letter, original `Dossier.human_judgment.my_stance`, `falsification_metrics`, and current `runway_months`.
    - Offer "Start Cooldown Timer (N days)" (persisted as a pending cooldown record in `workbench/manual.json` or `journal.json`) or explicit "Proceed with Written Override Reason" (soft gate in `v0.6.6` `PAPER RESEARCH`, upgraded to a non-bypassable deterministic gate in `v0.8 RiskEngine`).
- **Alan Security Boundary**:
  - Expose `/mnt/m3/manual.json` read-only in `M3WorkbenchFs`.
  - Add `"manual.json"` and `"operating_manual"` to `M3ToolPolicyHook` write-denial redlines so Alan can critique and coach on Wealth Day (`AlanScope::Portfolio`) without ever mutating owner rules or financial figures.

## Risks / Trade-offs

- **Scope creep into personal finance tracking** → Mitigated by strict Non-Goals: only ~6 summary inputs in `financial_base`, zero transaction ledger or bank integrations.
- **XIRR non-convergence on pathological cash flows** → Mitigated by bounded deterministic Newton-Raphson with bisection fallback and explicit `None` + diagnostic reason when cash flows lack sign changes or span < 30 days (avoiding misleading annualized extrapolation on short windows).
- **Cross-currency portfolio mixing** → In `v0.6.6`, `manual.json` uses a single owner-chosen reporting currency for summary personal numbers, while `DecisionJournal` keeps its existing currency; full multi-currency FX conversion remains scoped to `v0.7.5` (`HKEX` & multi-currency accounting).
- **Friction fatigue on sell cooldown** → Mitigated by making the gate soft-overridable with an explicit reason in `PAPER RESEARCH` and providing immediate one-click bypass for the three documented exceptions (fraud, falsification, urgent cash need).
