# Design: Migrating M3 to `/mnt/m3` Pure `aP` FileServer + `alan-app-sdk`

## Alignment with Alan ADR-0069 (`replace-embedded-alan-with-app-sdk`)

M3 adopts the bidirectional Plan 9 / `alan9` decoupling contract defined in Alan ADR-0069:

```text
┌───────────────────────────────────────────────────────────────────────────┐
│  Project M3 (`m3-core` / `m3-cli` / `apps/m3-nsh`)                        │
│                                                                           │
│  Export Side (`m3_fs.rs`):                                                │
│    M3WorkbenchFs (impl alan_ap::FileServer)                               │
│      ├─ RO facts: watchlist.json, journal.json, computed/<T>.json,        │
│      │   dossiers/<T>.json, dossiers/<T>/human_judgment.json,             │
│      │   industries/*, memos/*, briefings/latest.json, events/recent.json │
│      ├─ RO DuckDB query file: lake/query (structured JSON -> rust_decimal)│
│      └─ Controlled RW: dossiers/<T>/draft/{patch.json,*.txt,*.json}       │
│         (deny_unknown_fields + atomic write + verbatim human_judgment)    │
│    Served over 0o600 Unix socket `m3.ap.sock` (peer_uid == current_uid)   │
│    via `alan_app_sdk::serve_fileserver_unix`.                             │
│                                                                           │
│  Attach Side (`alan_client.rs`):                                          │
│    `AlanRuntime::spawn_with_server(config, "/mnt/m3", fs, access)`        │
│      ├─ Discovers `alan`: explicit -> ALAN_BIN -> ~/.local/bin/alan       │
│      │   -> PATH -> bundled Contents/Resources/bin/alan                   │
│      ├─ Spawns lifecycle-bound `alan host serve` (stdin pipe bound,       │
│      │   zero ambient `aland` daemon)                                     │
│      │   with `--app-id m3`, optional `--state-dir`,                      │
│      │   `--mount /mnt/m3=<sock>[:ro|:rw]`, optional `--definition <dir>` │
│      └─ Attaches via `AlanAppClient` (`AppEventStream` -> Turing Tape     │
│          + Acme evidence cards `[report:T]` `[xbrl:T]` `[dossier:T]`)     │
└───────────────────────────────────────┬───────────────────────────────────┘
                                        │ aP over 0o600 Unix socket
                                        ▼
┌───────────────────────────────────────────────────────────────────────────┐
│  Out-of-process `alan host serve` (foreground child, stdin-bound)         │
│    ├─ Shares global `Connection Service` + `Host Store` credentials       │
│    ├─ Isolates M3 `memfs` / rollouts under `<System Store>/apps/m3/`      │
│    └─ Mounts M3 at `/mnt/m3`                                              │
└───────────────────────────────────────────────────────────────────────────┘
```

## 1. Structural Enforcement Replacing `M3ToolPolicyHook`

Previously, M3 mounted `/mnt/m3` read-only and registered 12 bespoke in-process `Tool` structs guarded by `M3ToolPolicyHook` string/key blacklists. In the new architecture, every invariant is enforced structurally by `M3WorkbenchFs`:

| Surface | Path in `/mnt/m3` | `Stat.writable` | Enforcement |
| :--- | :--- | :--- | :--- |
| Watchlist | `watchlist.json` | `false` | `open(Write/ReadWrite)`, `write`, `create`, `remove` -> `ErrorCode::NoAccess` |
| Decision Journal | `journal.json` | `false` | `ErrorCode::NoAccess` on any mutation |
| Deterministic Financials | `computed/<TICKER>.json` | `false` | Computed in Rust (`rust_decimal` + SHA-256 provenance); RO |
| Full Dossier Snapshot | `dossiers/<TICKER>.json` | `false` | RO backward-compatible projection |
| Human Sovereignty | `dossiers/<TICKER>/human_judgment.json` | `false` | Physically RO; unreachable from `draft/*` |
| Controlled AI Draft | `dossiers/<TICKER>/draft/patch.json` & per-field files | `true` | `#[serde(deny_unknown_fields)]`; forbidden human-sovereignty keys -> `ErrorCode::NoAccess`; unknown/malformed -> `ErrorCode::BadRequest`; atomic temp-file + rename via `store::write_json_atomic`; preserves `human_judgment` verbatim |
| Industry Studies | `industries/index.json`, `industries/<slug>.json` | `false` | RO |
| Living & Feynman Memos | `memos/<TICKER>.md`, `memos/<TICKER>-feynman.md` | `false` | RO |
| Briefings & Events | `briefings/latest.json`, `events/recent.json` | `false` | RO DuckDB projection (capped at 40 events) with graceful fallback |
| Deterministic Lakehouse Query | `lake/query` | `true` (query write) | `open(Read)` returns JSON capability schema; `open(ReadWrite)` + `write(offset=0, LakeQueryRequest)` executes strictly via `LakeDb::open_read_only_if_exists` with `rust_decimal` parsing; arbitrary SQL / unknown kinds -> `ErrorCode::BadRequest` |

## 2. Workstream Mount-Access Matrix

| M3 Workstream | Source Module | `/mnt/m3` Mount Access | Parallelism / Budget Gate |
| :--- | :--- | :--- | :--- |
| Interactive Interrogation (`Company`, `Industry`, `Briefing`, `Portfolio`) | `alan_interrogator.rs` | `ReadWrite` (drafts + `lake/query` only; all facts RO) | Single scoped session + atomic `workbench/alan_sessions/<scope_key>.json` |
| 4-Lens Company Deep Research (`Moat`, `Accounting`, `LatentPeers`, `Premortem`) | `research.rs` | `ReadOnly` (reads facts + `lake/query`; M3 synthesizes Living Memo atomically) | Hard pre-flight `workbench/budget.json` gate before spawning 4 parallel analyst sessions |
| 4-Lens Industry Deep Research (`ValueChain`, `BusinessModelMoat`, `FailureModes`, `ValuationKpis`) | `industry_research.rs` | `ReadOnly` | Hard pre-flight budget gate + 4 parallel analyst sessions |
| L1.5 Watchdog & Calm Briefings | `proactive.rs` | `ReadOnly` | Daily + monthly budget gate; 0 tokens on `OUT`/`TOO HARD`/quiet days |
| 3-Round Socratic Feynman Coach | `feynman.rs` | `ReadOnly` | Single-pass critique; human sign-off writes `human_judgment` directly in `m3-core` |

## 3. Staged Migration Plan

### Stage 1 (Landed in this Change)
- Extract `M3WorkbenchFs` from `crates/m3-core/src/alan_interrogator.rs` into standalone `crates/m3-core/src/m3_fs/{mod.rs,lake_query.rs,tests.rs}` (zero heavy Alan deps, only `alan-ap`).
- Add `dossiers/<TICKER>/human_judgment.json` (RO), `dossiers/<TICKER>/draft/*` (schema-validated atomic RW), and `lake/query` (deterministic RO DuckDB query file).
- Add `crates/m3-core/src/alan_client.rs` (zero heavy Alan deps) implementing `alan-app-sdk`-aligned binary discovery, `alan host serve` launch spec builder, `AppEvent` -> `TuringTapeEntry` / `InterrogatorEvent` bridge, and workstream descriptors.
- Re-export `M3WorkbenchFs` and related types from `alan_interrogator.rs` so all existing `v0.6.5` callers (`m3-cli`, `apps/m3-nsh`, and all workspace tests) remain 100% green while `--locked` CI continues to pass.

### Stage 2 (Cutover once `alan-app-sdk` is published/tagged)
- Replace `alan-os-host`, `alan-service-manager`, `alan-agent-engine`, `alan-auth`, `alan-shell`, and dev-dep `alan-llm` in `crates/m3-core/Cargo.toml` with `alan-ap` and `alan-app-sdk`.
- Wire `alan_client.rs` directly to `alan_app_sdk::{AlanRuntime, AlanRuntimeConfig, AlanAppClient, AppEvent, MountAccess, serve_fileserver_unix, discover_alan_binary}`.
- Migrate `alan_interrogator.rs`, `research.rs`, `industry_research.rs`, `proactive.rs`, `feynman.rs`, and `alan_connection.rs` to `alan_client.rs`; retire `M3ToolPolicyHook` and in-process `EmbeddedAlan::boot`.

### Stage 3 (External Interop & macOS Bundling)
- Serve `m3.ap.sock` (`<M3Paths::config_dir>/m3.ap.sock`) alongside `control.sock` so external `alan` CLI / `Alan.app` sessions can mount `/mnt/m3` directly (`alan host serve --mount /mnt/m3=<sock>:rw`).
- Bundle `Contents/Resources/bin/alan` in `scripts/assemble-macos-release.sh` as the fallback binary when no system `alan` is installed.
