<p align="right">
  <strong>English</strong> · <a href="./README.zh-CN.md">简体中文</a> · <a href="https://m3.thinksmart.systems">Website</a>
</p>

# M3

**The research instrument for patient investors.**  
*Read every filing. Swing only at the fat pitches.*

[![CI](https://github.com/thinksmart-systems/m3/actions/workflows/ci.yml/badge.svg)](https://github.com/thinksmart-systems/m3/actions/workflows/ci.yml)
[![Latest Release](https://img.shields.io/github/v/release/thinksmart-systems/m3?label=release)](https://github.com/thinksmart-systems/m3/releases/latest)
[![License: Apache-2.0](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](./LICENSE)
[![Platform: macOS Apple Silicon](https://img.shields.io/badge/platform-macOS%20Apple%20Silicon-black.svg)](https://github.com/thinksmart-systems/m3/releases)
[![Website](https://img.shields.io/badge/website-m3.thinksmart.systems-8b1e2d.svg)](https://m3.thinksmart.systems)

M3 indexes every US SEC filer on your own Mac (`6,000+` issuers in embedded DuckDB + ZSTD Parquet), computes owner earnings, ROIC, and share dilution in deterministic Rust (`rust_decimal`) with SHA-256 filing provenance, runs four-lens adversarial research and Socratic Feynman coaching powered by built-in **[Alan](https://alanworks.app)**, and leaves every judgment to you.

<p align="center">
  <a href="https://m3.thinksmart.systems">
    <img src="./website/public/shots/wb-inbox-1600.webp" alt="M3 native macOS workbench showing the Circle-gated Briefing Inbox" width="100%" />
  </a>
</p>

> **Paper research only.** M3 checks filings and records decisions locally. It stores no brokerage credentials and places no orders. The [roadmap](./ROADMAP.md) starts with preserving research, understanding businesses and revisiting a price assumption when the evidence changes.

---

## Four Iron Rules

Inspired by Charlie Munger's habit of inverting every thesis before trusting an answer:

1. **Arithmetic is sacred** — Language models never touch an accounting number. Multi-year ROIC, Strict Owner Earnings (`OCF − CapEx − SBC`), 3-year share count change, reverse-implied growth, Strike Price, and accounting red flags are computed in fixed-point `rust_decimal` directly from primary SEC EDGAR XBRL facts.
2. **Invert, always invert** — Deep research interrogates where a thesis breaks before asking what it pays (*Moat*, *Accounting Reality*, *Latent Peers*, *5-Year Pre-Mortem*). `TOO HARD` is a first-class outcome.
3. **Judgment belongs to the owner.** Embedded Alan preserves personal judgments when drafting a dossier. Full MCP access currently allows changes to falsification criteria. Use `m3 mcp --read-only` for inspection. The three-round coach prompts reflection. Only the owner can confirm understanding.
4. **Wait patiently.** The filing inbox runs without a model. Optional remote models receive research context. See the [roadmap](ROADMAP.md) for planned improvements to coverage reporting and usage accounting.

---

## Quick Install (macOS Apple Silicon)

Installs `/Applications/M3.app`, links `~/.local/bin/m3`, and verifies SHA-256 checksums before swapping:

```bash
# Latest stable release
curl -fsSL https://m3.thinksmart.systems/install.sh | bash

# Rolling beta channel (built from main)
curl -fsSL https://m3.thinksmart.systems/install.sh | bash -s -- --channel beta
```

Signed release archives and SHA-256 manifests are also available directly on [GitHub Releases](https://github.com/thinksmart-systems/m3/releases). Before installing, you can click through an interactive UI preview at **[m3.thinksmart.systems](https://m3.thinksmart.systems)**.

---

## What's Inside

- **Deterministic Financial Kernel (`crates/m3-core`)** — Exact `rust_decimal` Charlie Calculator, SHA-256 SEC EDGAR XBRL provenance, automated red-flag rules, and point-in-time metric snapshots.
- **Three-Layer Local Lakehouse**
  - **L0 Market Lakehouse**: Bulk SEC EDGAR `submissions.zip` & `companyfacts.zip` materialized into immutable ZSTD Parquet generations and embedded `m3.duckdb` with sub-second screening and SIC peer percentiles.
  - **L1 Event Inbox & Hybrid Retrieval**: Zero-token `8-K` / `10-K` / `10-Q` / RSS watcher with local 256-dimensional cosine + BM25 hybrid search (`search_similar`) and verbatim filing evidence cards.
  - **L1.5 & L2 Unified Alan**: Circle-scoped Filing Watchdog (`WATCH + IN` only), calm 3-part daily/weekly briefings, 4-perspective adversarial research, 3-round Socratic Feynman coach, and a Dual-Canvas workspace (`Closed | Split | Immersive`) with pinned context and inline deterministic evidence cards.
- **Native macOS Workbench (`apps/m3-nsh`)** — Built in Rust on Longbridge NSH `0.11.0` (`nsh-ui-sdk v0.19.0`): smoked-glass shell, bilingual English/Chinese UI, `WATCH → IN → OUT → TOO HARD` Circle, Industry Research Studio, Canvas K-line & ROIC scatter charts, `⌘K` Command Palette, Menu Bar keep-alive tray, Storage Manager, `m3 start --background`, and local `control.sock` IPC (`nsh-agent/0.3`, 24 semantic controls).
- **Agent-Native CLI (`m3`) & 50-Tool MCP Server (`m3 mcp`)** — Structured schema-v1 JSON across every workflow (auto-pretty on TTY, single-line when piped) plus a zero-dependency stdio MCP server (`50` tools default, or `32` strictly read-only tools with `--read-only`).

---

## CLI & MCP Quickstart

```bash
# Health check: binary, Alan connection, workspace, DuckDB lakehouse, and disk usage
m3 doctor

# Sync and screen the local US equity lakehouse
m3 universe sync --full --prices-top 400
m3 universe screen --min-roic 15 --max-sbc-ocf 25 --limit 25

# Inspect Circle status, unread filing signals, and calm briefings
m3 status
m3 inbox list --status unread --limit 20
m3 briefing latest

# Drive scoped Alan sessions or the live M3.app desktop canvas
m3 alan --help
m3 app --help

# Inspect disk usage and check for updates
m3 storage status
m3 update --check
```

### Connect External Coding / Research Agents (`m3 mcp`)

```bash
# Claude Code — full 50-tool surface (32 read-only + 18 controlled workbench/Alan/UI tools)
claude mcp add m3 -- m3 mcp

# Strictly read-only mode (32 tools; write/action calls are rejected)
claude mcp add m3-readonly -- m3 mcp --read-only
```

For Codex (`~/.codex/config.toml`), Cursor, or Antigravity MCP configuration, see [`skills/m3/SKILL.md`](./skills/m3/SKILL.md) and [`docs/mcp-server.md`](./docs/mcp-server.md).

---

## Repository Structure

| Path | Role |
| :--- | :--- |
| [`crates/m3-core`](./crates/m3-core) | Zero-UI deterministic engine: SEC EDGAR sync, `rust_decimal` accounting, `L0`/`L1`/`L1.5`/`L2` lakehouse, proactive watchdog, Feynman coach, Industry Studio, storage manager, i18n, self-updater |
| [`crates/m3-cli`](./crates/m3-cli) | Schema-v1 JSON CLI (`m3`), 50-tool stdio MCP server (`m3 mcp`), and stdio `aP` FileServer (`m3 fileserver`) |
| [`apps/m3-nsh`](./apps/m3-nsh) | Native macOS desktop workbench (`M3.app`) on Longbridge NSH `0.11.0` (`nsh-ui-sdk v0.19.0`) with `control.sock` (`nsh-agent/0.3`) IPC |
| [`website`](./website) | Bilingual financial-newspaper site & interactive UI preview (`m3.thinksmart.systems`, Solid 2 + Vite 8 + Cloudflare Workers) |
| [`skills`](./skills) | First-party Agent Skills (`m3`, `m3-qa`) |
| [`docs`](./docs) | Architecture specs, MCP/CLI contracts, Munger human-agent workflow, and pre-registered research reviews |
| [`scripts`](./scripts) | macOS bundle assembly, `install.sh`, release automation, and SHA-256 manifest generator |

Current storage locations

- `workbench/` — human-owned & curated state (`watchlist.json`, `dossiers/`, `industries/`, `memos/`, `themes.json`, `budget.json`, `journal.json`), never touched by cache cleanup.
- `data/munger/` — SEC archives, Parquet generations and `m3.duckdb`. **Back up the lakehouse before cleanup.** Rebuilding the market index cannot restore research runs or usage history.
- `~/Library/Application Support/M3/` — host preferences (`config.json`), updater receipts, and the default standalone workbench.

---

## Development

Requires macOS on Apple Silicon (`aarch64-apple-darwin`), Rust `1.101.0` (`rustfmt`, `clippy`), and Node.js + `pnpm` (for `website/` only):

```bash
# Formatting & strict lint gate (zero warnings; zero production .unwrap()/.expect())
cargo fmt --all -- --check
cargo clippy --workspace --locked --all-targets -- -D warnings

# Workspace test suite
cargo test --workspace --locked -j 4

# Build local macOS bundle -> apps/m3-nsh/artifacts/M3.app
./apps/m3-nsh/build.sh

# Build & prerender website (en + zh)
pnpm --dir website install && pnpm --dir website build
```

See [CONTRIBUTING.md](./CONTRIBUTING.md) for full CI checks and contribution standards.

---

## Roadmap

| Version | Milestone | Highlights | Status |
| :--- | :--- | :--- | :--- |
| `v0.4` | Native macOS Workbench | Longbridge NSH `0.7` desktop rewrite, `m3-core` / `m3-cli` split, K-line & ROIC scatter charts, Storage Manager | **Shipped** |
| `v0.5` | Onboarding & MCP | In-app 5-provider Alan setup, starter workspace, progressive L0 bootstrap, `m3 mcp` & Agent Skill | **Shipped** |
| `v0.6.0` | Proactive Alan | L1.5 Circle Filing Watchdog, calm daily/weekly briefings, Menu Bar keep-alive, 3-round Feynman coach | **Shipped** |
| `v0.6.5` | Unified Alan & 50-Tool MCP | Dual-canvas Alan shell, pinned context, inline evidence cards, `m3 alan` / `m3 app` / `m3 fileserver` CLI, `control.sock` IPC, 50-tool `m3 mcp` | **Shipped** |

The [roadmap and acceptance criteria](./ROADMAP.md) follow one company from discovery to the next filing review. Later stages add guided reading with Alan, tests of selection criteria and comparisons of how to allocate cash. All stages stop at simulation. Every future real trade would require the owner's separate approval.

---

## Documentation

- [Design principles (中文)](./docs/design-principles.md) · [Roadmap](./ROADMAP.md) · [Changelog](./CHANGELOG.md)
- [MCP Server Reference (`50` Tools)](./docs/mcp-server.md) · [Agent & CLI Contract](./docs/agent-interface.md)
- [System Architecture](./docs/architecture.md) · [Munger Human-Agent Workflow](./docs/munger-workflow.md)
- [Pre-Registered Strategy Reviews (Abandoned Short-Horizon Experiments)](./docs/research)
- [Desktop Bundle Guide](./apps/m3-nsh/README.md) · [Contributing](./CONTRIBUTING.md) · [Security Policy](./SECURITY.md)

---

## Disclaimer & License

M3 operates as a local research, accounting verification, and paper-journaling instrument (`PAPER RESEARCH`) with **no brokerage integration, no trading credentials, and no order execution**. Nothing produced by M3 constitutes investment, legal, or tax advice.

Licensed under the [Apache License, Version 2.0](./LICENSE).  
<sub><code>M³</code> — <em>Money · Making · Machine</em> · Powered by <a href="https://alanworks.app">Alan</a> · Built by <a href="https://github.com/thinksmart-systems">ThinkSmart Systems</a></sub>
