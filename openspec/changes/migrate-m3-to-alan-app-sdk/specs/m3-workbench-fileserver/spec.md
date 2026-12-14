# Specification: `/mnt/m3` Pure `aP` FileServer (`m3-workbench-fileserver`)

## Purpose

Defines the normative `/mnt/m3` Plan 9 / `alan9` `aP` `FileServer` contract exported by Project M3 (`crates/m3-core/src/m3_fs/{mod.rs,lake_query.rs,tests.rs}`). Security boundaries—zero-LLM financial arithmetic and human sovereignty—are enforced structurally by the `FileServer` itself rather than by fragile tool-argument blacklists.

## Requirements

### Requirement: Structurally Read-Only Fact Tree
`M3WorkbenchFs` MUST expose M3's authoritative facts as physically read-only files (`stat.writable == false`). Any `open` with write intent (`OpenMode::Write` or `OpenMode::ReadWrite`), `write`, `create`, or `remove` on these paths MUST return `ErrorCode::NoAccess`.

The read-only fact tree MUST include:
- `/mnt/m3/watchlist.json`
- `/mnt/m3/journal.json`
- `/mnt/m3/computed/<TICKER>.json`
- `/mnt/m3/dossiers/<TICKER>.json`
- `/mnt/m3/dossiers/<TICKER>/human_judgment.json`
- `/mnt/m3/industries/index.json`
- `/mnt/m3/industries/<slug>.json`
- `/mnt/m3/memos/<TICKER>.md`
- `/mnt/m3/memos/<TICKER>-feynman.md`
- `/mnt/m3/briefings/latest.json`
- `/mnt/m3/events/recent.json`

#### Scenario: Reject write to `human_judgment.json`
- **WHEN** a client walks to `dossiers/<TICKER>/human_judgment.json` and calls `open(fid, OpenMode::Write)` or `open(fid, OpenMode::ReadWrite)` or `write(fid, 0, payload)`
- **THEN** `M3WorkbenchFs` returns `Err(ErrorCode::NoAccess)`
- **AND** the underlying `workbench/dossiers/<TICKER>.json` file on disk is unchanged.

#### Scenario: Reject write to computed financials, watchlist, and journal
- **WHEN** a client attempts to open for writing, write, create, or remove any path under `computed/`, `watchlist.json`, `journal.json`, `industries/`, `memos/`, `briefings/`, or `events/`
- **THEN** `M3WorkbenchFs` returns `Err(ErrorCode::NoAccess)`.

#### Scenario: Graceful fallback when DuckDB lakehouse is absent
- **WHEN** `data/munger/lake/m3.duckdb` does not exist
- **THEN** reading `briefings/latest.json` returns valid JSON with `"available": false` and `"briefing": null`
- **AND** reading `events/recent.json` returns valid JSON with `"available": false` and `"count": 0`.

### Requirement: Controlled Atomic Draft Write Surface
`M3WorkbenchFs` MUST expose a controlled write surface exclusively under `/mnt/m3/dossiers/<TICKER>/draft/` for tickers present in `workbench/watchlist.json`:
- `dossiers/<TICKER>/draft/patch.json` (structured JSON patch for draft fields)
- `dossiers/<TICKER>/draft/three_sentence_business.txt`
- `dossiers/<TICKER>/draft/latticework.json`
- `dossiers/<TICKER>/draft/premortem.json`
- `dossiers/<TICKER>/draft/open_questions.json`
- `dossiers/<TICKER>/draft/draft_source.txt`

All writes MUST:
1. Validate the payload strictly (`deny_unknown_fields` on JSON schemas).
2. Reject any payload containing human-sovereignty or protected keys (`human_judgment`, `my_stance`, `weight_rationale`, `falsification_metrics`, `feynman_checked_at`, `pending_human_review`) with `ErrorCode::NoAccess`.
3. Reject malformed payloads or unknown non-protected fields with `ErrorCode::BadRequest`.
4. Preserve the existing `Dossier.human_judgment` verbatim without modifying `pending_human_review`, `my_stance`, `weight_rationale`, `falsification_metrics`, or `feynman_checked_at`.
5. Persist `workbench/dossiers/<TICKER>.json` atomically via temporary file + atomic rename (`store::write_json_atomic`).
6. Refresh the in-memory `TreeSnapshot` and bump Qid versions so subsequent reads reflect the committed draft immediately.

#### Scenario: Valid atomic draft patch preserves `human_judgment`
- **WHEN** a client opens `dossiers/AAPL/draft/patch.json` with `OpenMode::Write` (or `OpenMode::ReadWrite`), writes valid JSON containing `three_sentence_business` and `open_questions`, and reads back `dossiers/AAPL/draft/patch.json` and `dossiers/AAPL/human_judgment.json`
- **THEN** `three_sentence_business` and `open_questions` are updated atomically on disk and in the VFS snapshot
- **AND** `human_judgment` is byte-for-byte semantically identical to before the write.

#### Scenario: Draft patch attempting to smuggle `human_judgment` is rejected
- **WHEN** a client writes `{"three_sentence_business":"x","human_judgment":{"my_stance":"buy"}}` to `dossiers/AAPL/draft/patch.json`
- **THEN** `M3WorkbenchFs` returns `Err(ErrorCode::NoAccess)`
- **AND** no disk write occurs.

### Requirement: Deterministic Read-Only DuckDB Lakehouse Query Surface
`M3WorkbenchFs` MUST expose `/mnt/m3/lake/query` as a Plan 9 query file backed strictly by `LakeDb::open_read_only_if_exists`.

- Opening `lake/query` with `OpenMode::Read` MUST return a JSON capability document describing supported deterministic query kinds.
- Opening `lake/query` with `OpenMode::ReadWrite` or `OpenMode::Write` and writing a strict JSON `LakeQueryRequest` (`kind` in `universe_screen`, `peer_percentiles`, `semantic_neighbors`, `events_for_ticker`, `industry_matrix`) MUST execute the deterministic query using `rust_decimal` parameter parsing and populate that fid's response buffer so subsequent `read(fid, offset, count)` returns the JSON result.
- Arbitrary SQL, unknown query kinds, or invalid decimal parameters MUST return `Err(ErrorCode::BadRequest)`.
- `M3WorkbenchFs` MUST NEVER open DuckDB in read-write mode.

#### Scenario: Execute deterministic `universe_screen` query via `/mnt/m3/lake/query`
- **WHEN** a client opens `lake/query` with `OpenMode::ReadWrite`, writes `{"kind":"universe_screen","min_roic_5y":"15","limit":10}`, and reads from the same fid
- **THEN** `M3WorkbenchFs` executes `LakeDb::screen_universe` in read-only mode using `rust_decimal` and returns a valid JSON response with `"ok": true`, `"kind": "universe_screen"`, and matching deterministic rows.

#### Scenario: Reject arbitrary SQL or unknown query kind on `/mnt/m3/lake/query`
- **WHEN** a client writes `{"kind":"raw_sql","sql":"DROP TABLE universe_snapshot"}` to `lake/query`
- **THEN** `M3WorkbenchFs` returns `Err(ErrorCode::BadRequest)`.

### Requirement: Zero Heavy Alan Dependencies and Zero Production Panics
`crates/m3-core/src/m3_fs/{mod.rs,lake_query.rs,tests.rs}` MUST depend only on `alan-ap` among Alan crates (zero imports from `alan-os-host`, `alan-agent-engine`, `alan-kernel`, `alan-llm`, `alan-auth`, `alan-service-manager`, or `alan-shell`) and MUST contain zero `.unwrap()` or `.expect()` calls in production code.
