# Change: Migrate M3 from 7-Crate In-Process `EmbeddedAlan` to `/mnt/m3` `aP` FileServer + `alan-app-sdk`

## Why

Project M3 currently links **7 Alan crates pinned at stale `v0.1.4`** (`alan-os-host`, `alan-service-manager`, `alan-agent-engine`, `alan-auth`, `alan-ap`, `alan-shell`, and dev-dependency `alan-llm`) and embeds a 6,260-line `crates/m3-core/src/alan_interrogator.rs` that mixes:

1. `M3WorkbenchFs` (an `alan-ap` `FileServer`),
2. 12 bespoke in-process `Tool` structs (`m3_status`, `m3_report`, `m3_dossier`, `m3_update_draft`, `m3_fs_list`, `m3_fs_read`, `m3_universe_query`, `m3_peer_percentiles`, `m3_semantic_neighbors`, `m3_events_for_ticker`, `m3_industry_matrix`, `m3_web_search`),
3. `M3ToolPolicyHook` (a string/field blacklist trying to protect `human_judgment`, `computed/`, `watchlist.json`, `journal.json`, and DuckDB from tool writes), and
4. In-process `EmbeddedAlan::boot` across interactive interrogation (`alan_interrogator.rs`), 4-lens company Deep Research (`research.rs`), 4-lens industry Deep Research (`industry_research.rs`), L1.5 proactive watchdog/briefings (`proactive.rs`), and 3-round Socratic Feynman coaching (`feynman.rs`).

This in-process coupling creates four structural problems:
- **Heavy dependency & upgrade drag**: M3 compiles the entire Alan kernel, agent engine, LLM providers, shell, and auth stack in-process, freezing M3 on `alan v0.1.4`.
- **Policy-hook fragility**: Relying on `M3ToolPolicyHook` string/key blacklists instead of structural filesystem permissions mixes security enforcement with ad-hoc tool argument parsing.
- **No external Alan interoperability**: External `alan` CLI or `Alan.app` sessions cannot mount `/mnt/m3` directly over `aP` because `M3WorkbenchFs` only lives inside M3's in-process `EmbeddedAlan`.
- **State-ownership blur**: Per-app `memfs`/rollouts and global `Connection Service` / `Host Store` credentials are managed through direct `alan-os-host` / `alan-auth` / `alan-service-manager` crate internals rather than `alan9`'s clean host boundary.

## What Changes

Adopt the Plan 9 / `alan9` bidirectional decoupling architecture (ADR-0069 in `alan`):

1. **Export Side — Pure `/mnt/m3` `aP` `FileServer` (`crates/m3-core/src/m3_fs/{mod.rs,lake_query.rs,tests.rs}`)**:
   - Extract `M3WorkbenchFs` into a standalone, zero-heavy-Alan-dependency `aP` `FileServer` (depending only on `alan-ap` and M3 core modules).
   - **Physically Read-Only Facts** (structurally enforced with `stat.writable == false` and `ErrorCode::NoAccess` on write/create/remove — enforcing zero-LLM financial arithmetic and human sovereignty without needing `M3ToolPolicyHook` blacklists):
     - `/mnt/m3/watchlist.json`
     - `/mnt/m3/journal.json`
     - `/mnt/m3/computed/<TICKER>.json` (`rust_decimal` `MungerReport` + XBRL SHA-256 provenance)
     - `/mnt/m3/dossiers/<TICKER>.json` (full dossier snapshot, RO)
     - `/mnt/m3/dossiers/<TICKER>/human_judgment.json` (physically RO projection of `HumanJudgment`)
     - `/mnt/m3/industries/index.json` & `/mnt/m3/industries/<slug>.json`
     - `/mnt/m3/memos/<TICKER>.md` & `/mnt/m3/memos/<TICKER>-feynman.md`
     - `/mnt/m3/briefings/latest.json`
     - `/mnt/m3/events/recent.json`
   - **Deterministic Read-Only DuckDB Lakehouse Query Surface**:
     - `/mnt/m3/lake/query` — Plan 9 query file accepting schema-validated JSON queries (`universe_screen`, `peer_percentiles`, `semantic_neighbors`, `events_for_ticker`, `industry_matrix`) executed strictly via `LakeDb::open_read_only_if_exists` with `rust_decimal` parsing; returns deterministic JSON on `read`.
   - **Controlled Atomic Write Surface**:
     - `/mnt/m3/dossiers/<TICKER>/draft/patch.json` and per-field draft files (`three_sentence_business.txt`, `latticework.json`, `premortem.json`, `open_questions.json`, `draft_source.txt`).
     - Enforces strict schema validation (`deny_unknown_fields`), verifies `<TICKER>` exists in `watchlist.json`, rejects any attempt to touch `human_judgment` or computed/raw files with `ErrorCode::NoAccess`, preserves `human_judgment` verbatim, and persists atomically via temp-file + rename (`store::write_json_atomic`).

2. **Attach Side — Thin `alan-app-sdk` Client Adapter (`crates/m3-core/src/alan_client.rs`)**:
   - Introduce a thin client adapter layer targeting `alan-app-sdk` -> lifecycle-bound `alan host serve` child process (`system alan -> bundled Contents/Resources/bin/alan` discovery, zero ambient daemon).
   - Share global `Connection Service` + `Host Store` credentials while isolating M3's `memfs` and rollouts in M3's dedicated state directory (`System Store/apps/m3/` or `M3Paths` state dir).
   - Preserve M3's Turing Tape (`TuringTapeEntry`), clickable Acme evidence tokens/cards (`[report:TICKER]`, `[xbrl:TICKER]`, `[dossier:TICKER]`), and parallel 4-lens analyst workstreams (`research.rs`, `industry_research.rs`, `proactive.rs`, `feynman.rs`).

3. **Staged Dependency Cutover**:
   - **Stage 1 (This Change)**: Extract standalone `M3WorkbenchFs` (`m3_fs.rs`) with structural RO facts, `/mnt/m3/dossiers/<TICKER>/human_judgment.json`, `/mnt/m3/dossiers/<TICKER>/draft/*`, and `/mnt/m3/lake/query`; add the thin `alan_client.rs` adapter layer aligned to `alan-app-sdk` + `alan host serve`; keep existing `v0.1.4` `alan_interrogator.rs` callers and tests green while delegating `M3WorkbenchFs` to `m3_fs.rs`.
   - **Stage 2 (SDK Cutover)**: Replace the 6 runtime + 1 dev `alan-*` `v0.1.4` crates in `crates/m3-core/Cargo.toml` with `alan-ap` + `alan-app-sdk`, migrate `alan_interrogator.rs`, `research.rs`, `industry_research.rs`, `proactive.rs`, `feynman.rs`, and `alan_connection.rs` to `alan_client.rs`, and retire `M3ToolPolicyHook` + in-process `EmbeddedAlan::boot`.
   - **Stage 3 (External Socket & Packaging)**: Export `m3.ap.sock` from `M3.app` / `m3` for external Alan mounting and bundle `Contents/Resources/bin/alan` fallback in macOS release assembly.

## Non-Negotiable Invariants Preserved

1. **Zero-LLM Financial Arithmetic**: All accounting metrics, ROIC, Strict Owner Earnings (`OCF - CapEx - SBC`), Strike Price, and DuckDB lakehouse queries execute deterministically in Rust with `rust_decimal`.
2. **Human Sovereignty**: `human_judgment` (`my_stance`, `weight_rationale`, `falsification_metrics`, `feynman_checked_at`, `pending_human_review`) is physically read-only at `/mnt/m3/dossiers/<TICKER>/human_judgment.json` and structurally unreachable through `/mnt/m3/dossiers/<TICKER>/draft/*`.
3. **Atomic Persistence & Zero Panic**: All draft writes use temp-file + atomic rename; zero `.unwrap()` or `.expect()` in production code paths.
4. **No Ambient Daemon**: `alan host serve` is lifecycle-bound to the owning M3 session/app process via stdin pipe, never a background `launchd` daemon.
