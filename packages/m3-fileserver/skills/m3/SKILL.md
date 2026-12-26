---
name: m3
description: Work with Project M3 mounted at `/mnt/m3` via Alan's `m3-fileserver` Quartermaster package. Use when reading deterministic SEC EDGAR XBRL reports, querying the read-only DuckDB lakehouse, or inspecting human-sovereign research dossiers, decision journals, paper ledgers, and P0-P8 artifacts.
---

# Project M3 `/mnt/m3` FileServer Guide

When `m3-fileserver` is enabled in Alan, Project M3's local workbench is mounted at `/mnt/m3`.

## Namespace Layout (`/mnt/m3`)

- **Read-only deterministic facts & durable stores** (writes always return `NoAccess`):
  - `/mnt/m3/watchlist.json` — Circle of Competence watchlist (`WATCH` / `IN` / `OUT` / `TOO HARD`)
  - `/mnt/m3/journal.json` — Append-only paper decision journal
  - `/mnt/m3/paper_ledger.json` — Independent buy-only USD paper ledger
  - `/mnt/m3/computed/<TICKER>.json` — Deterministic `rust_decimal` Charlie Calculator `MungerReport` + XBRL provenance
  - `/mnt/m3/dossiers/<TICKER>.json` & `/mnt/m3/dossiers/<TICKER>/human_judgment.json` — Owner-confirmed judgment (physically read-only)
  - `/mnt/m3/industries/*`, `/mnt/m3/memos/*` (preserving `## Human Notes`), `/mnt/m3/briefings/latest.json`, `/mnt/m3/events/recent.json`
  - `/mnt/m3/understanding/*`, `/mnt/m3/valuation_plans/*`, `/mnt/m3/evidence_snapshots/*`, `/mnt/m3/monitor/{conditions,reports}/*`, `/mnt/m3/today/{reviews,coverage}.json`
  - `/mnt/m3/method_studies/*`, `/mnt/m3/companion/*`, `/mnt/m3/themes.json`, `/mnt/m3/budget.json`
- **Read-only DuckDB lakehouse query protocol**:
  - `/mnt/m3/lake/query` — Read for capabilities JSON; `open(ReadWrite) -> write(offset=0, JSON LakeQueryRequest) -> read(result)` supporting `universe_screen`, `peer_percentiles`, `semantic_neighbors`, `events_for_ticker`, and `industry_matrix`. Arbitrary SQL is structurally rejected.
- **Controlled AI draft surface** (only writable when started with `--write-policy drafts-and-lake-query`; read-only under default `lake-query-only`):
  - `/mnt/m3/dossiers/<TICKER>/draft/{patch.json,three_sentence_business.txt,latticework.json,premortem.json,open_questions.json,draft_source.txt}`

## Non-Negotiable M3 Invariants

1. **Zero-LLM Financial Arithmetic**: Never calculate, estimate, or alter financial ratios, owner earnings, or strike prices yourself. Read `/mnt/m3/computed/<TICKER>.json` and `/mnt/m3/lake/query`.
2. **Human Sovereignty**: `human_judgment.json`, `understanding/*`, `journal.json`, and `## Human Notes` are human-owned and physically read-only on `/mnt/m3`. Never emit buy/sell orders or position directives.
3. **Live Reflection**: `/mnt/m3` automatically detects on-disk edits from `M3.app` or `m3` CLI and refreshes its tree snapshot without restarting the fileserver.
