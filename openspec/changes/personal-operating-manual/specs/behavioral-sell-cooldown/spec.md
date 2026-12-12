# Spec Delta: behavioral-sell-cooldown

## Purpose

Guard against panic selling of un-falsified core (`IN`) holdings during severe market drawdowns by surfacing the owner's pre-committed Crash Letter, original thesis, and runway alongside a configurable cooldown gate while preserving immediate exits for genuine fundamental or life emergencies.

## ADDED Requirements

### Requirement: Pre-committed Crash Letter and un-falsified sell cooldown check
When the owner initiates a `PAPER_SELL` on a ticker in `Bucket::Core` (`IN`) and `crash_letter.cooldown_days > 0`, the system SHALL check whether an active fundamental falsification or explicit hard bypass exception applies before recording the sale.

#### Scenario: Selling an IN holding without a falsification trigger or exception
- **WHEN** the owner initiates `PAPER_SELL` for an `IN` holding that has no unresolved `FalsificationAlert` and no selected bypass exception
- **THEN** the system SHALL surface the owner's Crash Letter, `Dossier.human_judgment.my_stance`, `falsification_metrics`, and current `runway_months`, and offer either starting a persisted `cooldown_days` waiting timer or recording an explicit written override rationale

#### Scenario: Immediate bypass for documented hard exceptions
- **WHEN** the owner selects one of the documented bypass exceptions (`FraudEvidence`, `FalsificationTriggered`, or `UrgentLiquidityNeed`) or an unresolved `FalsificationAlert` exists for the ticker
- **THEN** the cooldown gate SHALL allow immediate execution and record the exception reason in the journal entry rationale

### Requirement: Forward contract for deterministic RiskEngine enforcement
The cooldown and `No Card / No Buy` policy structures in `workbench/manual.json` SHALL serialize as stable deterministic fields so `v0.8` `RiskEngine` can enforce them as non-bypassable execution gates without breaking existing `v0.6.6` workspaces.

#### Scenario: Upgrading from v0.6.6 paper research to v0.8 RiskEngine
- **WHEN** a `v0.8` `RiskEngine` loads a `workbench/manual.json` authored in `v0.6.6`
- **THEN** `conviction_max_total_pct`, `conviction_max_single_pct`, `crash_letter.cooldown_days`, and `bypass_exceptions` SHALL parse directly without schema migration loss
