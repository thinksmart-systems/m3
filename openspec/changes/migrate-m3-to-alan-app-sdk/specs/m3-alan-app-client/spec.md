# Specification: Thin `alan-app-sdk` Client Adapter (`m3-alan-app-client`)

## Purpose

Defines how Project M3 attaches to an out-of-process, lifecycle-bound `alan host serve` instance via `alan-app-sdk` (Alan ADR-0069) instead of linking in-process `EmbeddedAlan`.

## Requirements

### Requirement: Binary Discovery with System-First Priority
M3 MUST resolve the `alan` binary in the exact `alan-app-sdk` priority order:
1. Explicit override path (if provided and executable).
2. `ALAN_BIN` environment variable (if set and executable).
3. `~/.local/bin/alan` (user-installed system Alan).
4. `alan` on `PATH`.
5. Bundled fallback inside the macOS app bundle (`Contents/Resources/bin/alan`).

If no binary is found, M3 MUST return a structured, actionable error without panicking.

#### Scenario: Prefer system `alan` over bundled fallback
- **WHEN** both a system `alan` binary (`~/.local/bin/alan` or `PATH`) and a bundled `Contents/Resources/bin/alan` binary exist
- **THEN** M3 selects the system `alan` binary before falling back to bundled.

#### Scenario: Fall back to bundled `alan` when system binary is absent
- **WHEN** no explicit, `ALAN_BIN`, `~/.local/bin/alan`, or `PATH` binary exists, and `Contents/Resources/bin/alan` exists
- **THEN** M3 selects the bundled binary and records its source as `Bundled`.

### Requirement: Shared Identity with Isolated App State
When launching `alan host serve`, M3 MUST:
- Share the user's global Alan `Connection Service` and `Host Store` credentials (zero duplicate API-key / OAuth setup).
- Isolate M3's `memfs`, rollouts, and checkpoints via `--app-id m3` (defaulting to `<System Store>/apps/m3/`) or explicit `--state-dir <DIR>` so M3 research never pollutes global Alan memory by default.
- Bind the child process lifecycle to the owning M3 session/app process via child stdin pipe (zero ambient `aland` or `launchd` daemon).
- Mount M3's exported `aP` Unix socket (`0o600`, `peer_uid == current_uid`) at `/mnt/m3` via `--mount /mnt/m3=<m3.ap.sock>:rw` for sessions permitted to write dossier drafts, or `:ro` for strictly read-only runs (Feynman critique, L1.5 watchdog/briefings).
- Optionally pass `--definition <DIR>` to snapshot M3's Munger analyst Agent Definition into `/lib/agents/root`.

#### Scenario: Launch specification isolates M3 state and mounts `/mnt/m3`
- **WHEN** M3 constructs a host launch specification for interactive interrogation with socket `/tmp/m3.ap.sock` and explicit state dir `/var/app/m3/alan-state`
- **THEN** the launch arguments include `host`, `serve`, `--app-id`, `m3`, `--state-dir`, `/var/app/m3/alan-state`, and `--mount`, `/mnt/m3=/tmp/m3.ap.sock:rw`
- **AND** no credential secrets appear in CLI arguments or environment overrides.

### Requirement: Preservation of Turing Tape, Acme Evidence Cards, and Parallel Analyst Workstreams
Replacing in-process `EmbeddedAlan` with `alan-app-sdk` MUST preserve:
- Real-time Turing Tape rows (`TuringTapeEntry`: `in`, `tool`, `out`, `policy`, `err`) translated deterministically from `alan_app_sdk::AppEvent` (`TextDelta`, `ThinkingDelta`, `ToolStarted`, `ToolProgress`, `ToolFinished`, `PendingRequest`, `YieldResolved`, `Error`, `TurnFinished`, `AgentSettled`, `ControlResult`).
- Clickable Acme evidence token parsing and deterministic inline evidence cards (`[report:TICKER]`, `[xbrl:TICKER]`, `[dossier:TICKER]`).
- Parallel 4-lens Company Deep Research workstreams (`Moat`, `Accounting`, `LatentPeers`, `Premortem`) and 4-lens Industry Deep Research workstreams (`ValueChain`, `BusinessModelMoat`, `FailureModes`, `ValuationKpis`) behind M3's hard `workbench/budget.json` pre-flight gate.
- 3-round Socratic Feynman Coach and L1.5 Circle Filing Watchdog / Calm Briefings.

### Requirement: Zero Heavy Alan Dependencies in Client Adapter
`crates/m3-core/src/alan_client.rs` MUST NOT import `alan-os-host`, `alan-agent-engine`, `alan-kernel`, `alan-llm`, `alan-auth`, `alan-service-manager`, or `alan-shell`, and MUST contain zero `.unwrap()` or `.expect()` calls in production code.
