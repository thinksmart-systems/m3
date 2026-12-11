# Contributing to M3

Thank you for your interest in contributing to **M3**.

## Project Layout

- `crates/m3-core`: Zero-UI deterministic financial engine, SEC/Yahoo sync, DuckDB/Parquet lakehouse, proactive watchdog, Feynman coach, Industry Studio, storage manager, i18n, and self-updater.
- `crates/m3-cli`: Structured schema-v1 JSON CLI (`m3`) and 40-tool MCP server (`m3 mcp`).
- `apps/m3-nsh`: Native macOS desktop workbench built with Longbridge NSH `0.8.0` and `nsh-ui-sdk`.
- `website`: Public Solid 2 + Vite 8 + Cloudflare Workers site and interactive workbench showcase (`m3.thinksmart.systems`).
- `scripts`: macOS packaging, install (`scripts/install.sh`), release, and manifest tools.
- `docs`: Architecture specs, Munger workflow, and Agent/MCP/CLI contracts.
- `skills`: First-party Agent Skills (`m3`, `m3-qa`).

## Prerequisites

- **macOS** on Apple Silicon (`aarch64-apple-darwin`) for desktop builds and release checks
- **Rust `1.98.1`** with `rustfmt` and `clippy` components
- **Node.js + `pnpm`** if modifying `website/`

## Architectural & Code Standards

1. **Deterministic Arithmetic Only**: Never use floating-point numbers (`f32`/`f64`) or LLM estimates for financial figures (ROIC, Owner Earnings, Strike Price, dilution, margins). Use `rust_decimal::Decimal` with explicit provenance in `crates/m3-core`.
2. **Zero Production `.unwrap()` / `.expect()`**: CI enforces that **no production file** under `crates/*/src` or `apps/*/src` contains `.unwrap(` or `.expect(` outside `#[cfg(test)]` modules or `tests.rs`. Always propagate structured `anyhow::Result` or handle `Option` cleanly.
3. **Human Sovereignty**: `human_judgment` fields in dossiers and `## Human Notes` sections in living memos/industry primers must never be overwritten programmatically by automated tools.
4. **Preserve CLI Schema Compatibility**: Existing `m3` JSON output contracts (`{"schema_version": 1, "ok": true, "data": ...}`) must remain backward-compatible for agent and script callers.
5. **Installer Parity**: If you edit `scripts/install.sh`, keep `website/public/install.sh` byte-for-byte identical.

## Local Verification (Run Before Opening a PR)

Use the canonical `just` targets matching `.github/workflows/ci.yml` (see [AGENTS.md](./AGENTS.md) and the org-wide `thinksmart-workflow` / `nsh-desktop` skills for the full verification ladder and `Operated runtime:` reporting rules):

```bash
# 1. Quality gate (fmt, clippy, source-size, crate-DAG arch, governance self-tests)
just quality

# 2. Type-check, governance self-tests, XBRL Decimal cross-check, and full Rust test suite
just check
just test

# 3. Dependency & formal checks (when touching Cargo.toml / formal/)
just deny
just formal-check

# 4. Release script syntax & plist validation (when touching scripts/ or Info.plist)
bash -n scripts/assemble-macos-release.sh scripts/install.sh scripts/release.sh apps/m3-nsh/build.sh apps/m3-nsh/m3
/usr/bin/plutil -lint apps/m3-nsh/Info.plist
python3 scripts/generate-release-manifest.py --help >/dev/null

# 5. If you touched website/
pnpm --dir website build
```

If you build or test local Alan changes via `[patch."https://github.com/thinksmart-systems/alan.git"]`, keep the patch strictly local (for example in an untracked `.cargo/config.toml`) and never commit host-specific absolute paths.

## Commit & Pull Request Conventions

- Use Conventional Commits: `feat(...)`, `fix(...)`, `docs(...)`, `chore(...)`, `refactor(...)`, `ci(...)`.
- Keep PRs focused on a single concern, include a clear explanation of why the change is needed, and confirm all CI checks above pass locally.
- Please read and follow our [Code of Conduct](./CODE_OF_CONDUCT.md).
