use m3_core::update;

const VALUE_FLAGS: &[&str] = &[
    "--ticker",
    "--bucket",
    "--circle",
    "--name",
    "--reason",
    "--action",
    "--note",
    "--shares",
    "--cash",
    "--fee",
    "--quote-date",
    "--idempotency-key",
    "--falsification",
    "--min-roic",
    "--max-sbc-ocf",
    "--max-share-change-3y",
    "--max-net-debt-to-oe",
    "--min-years",
    "--query",
    "--sort",
    "--limit",
    "--prices-top",
    "--max-ciks",
    "--max-docs",
    "--max-news-tickers",
    "--type",
    "--status",
    "--kind",
    "--focus",
    "--trigger",
    "--channel",
    "--version",
    "--app-dir",
    "--bin-dir",
    "--manifest-url",
    "--workspace",
    "--write-policy",
    "--period",
    "--verdict",
    "--scope",
    "--scope-file",
    "--excerpt-file",
    "--response-file",
    "--lang",
    "--timeout",
    "--profile",
    "--tab",
    "--industry",
    "--mode",
    "--pin",
    "--anchor",
    "--prompt",
    "--target",
    "--exclude",
    "--offline",
    "--expected-version",
    "--scenario",
    "--source",
    "--maintenance-note",
    "--willing-price",
    "--alert-price",
    "--price",
    "--expires-at-ms",
    "--judgment-version",
    "--origin",
    "--understanding",
    "--willing",
    "--how-makes-money",
    "--why-customers-stay",
    "--why-competitors",
    "--where-cash-goes",
    "--management-trust",
    "--missing-knowledge",
    "--rejection-reason",
    "--next-question",
    "--review-at",
    "--summary",
    "--snapshot-id",
    "--id",
    "--description",
    "--metric",
    "--op",
    "--threshold",
    "--linked-judgment-version",
    "--question",
    "--hypothesis",
    "--baseline-rule",
    "--variant-rule",
    "--failure-criteria",
    "--good-roic",
    "--date-window",
    "--holdout-window",
    "--universe-evidence",
    "--delisted-evidence",
    "--scope-limitation",
    "--input-file",
    "--as-of",
    "--attempt",
    "--rule",
    "--through",
    "--wait-filing",
    "--wait-until",
    "--amount",
    "--start",
    "--end",
    "--plan-a",
    "--plan-a-version",
    "--alt-b",
    "--benchmark",
    "--inputs",
    "--years",
    "--role",
    "--within",
    "--text",
    "--section",
    "--ref",
    "--args",
    "--arg",
    "--confirm-token",
    "--round",
    "--answer",
];

/// Returns true when the CLI flag at `flag_idx` consumes the immediately following token as a value.
pub(crate) fn flag_takes_value(args: &[String], flag_idx: usize) -> bool {
    let flag = args[flag_idx].as_str();
    let is_universe_similar = args.first().map(String::as_str) == Some("universe")
        && args.get(1).map(String::as_str) == Some("similar");
    if flag == "--ticker" && is_universe_similar {
        return false;
    }
    VALUE_FLAGS.contains(&flag)
}

/// Returns top-level CLI help text formatted for terminal readability.
pub fn render_root_help() -> String {
    let ver = update::current_binary_version();
    format!(
        "m3 — Project M3 (Money · Making · Machine) v{ver}
Local-first, event-driven Munger value investing workbench CLI

USAGE:
  m3 [GLOBAL OPTIONS] <COMMAND> [ARGS]

GLOBAL OPTIONS:
  -h, --help          Show top-level or command help
  -V, --version       Show short version (use `--version` for build details)
  --pretty            Pretty-print JSON output (auto-enabled on interactive TTYs)
  --compact, --json   Emit compact single-line JSON (default when piped)

COMMANDS:
  Workbench:
    status            Workspace summary, Circle companies, and data freshness
    sync              Sync SEC EDGAR XBRL financials and Yahoo daily prices
    report            Deterministic Charlie Calculator report for a ticker
    dossier           Load human-agent interrogation dossier for a ticker
    valuation         Deterministic valuation scenarios, willing price, and waiting plans
    monitor           Check operating premises against disclosures and pause challenged plans
    today             Daily review queue: operating changes first, dedup, and honest quiet state
    companion         Read approved excerpts with Alan or verify and review offline (P5)
    add               Add or update a company in your Circle watchlist
    ledger            Record simulated USD buys and reconcile finite cash and shares (D5)
    journal           List or record paper decision journal entries
    industry          List or inspect Industry Research Studio profiles
    start             Launch the M3 desktop app (macOS)

  Lakehouse & Events:
    discovery         First-run zero-LLM discovery feed for empty or active workspaces
    universe          Full-US DuckDB/Parquet lakehouse sync, screen, peers, similar
    events            Catch up and inspect L1 SEC filing / news event stream
    inbox             List and triage L1 Inbox signals
    themes            Sync and list commercial archetype theme clusters

  Research & Guardrails:
    study             Pre-register and replay point-in-time screener comparisons (P6)
    compare           Compare four mutually exclusive uses of the same capital (P7)
    research          Run or inspect L2 Alan Deep Research sessions
    budget            Inspect monthly/per-run AI research budget & usage
    briefing          Show, run, or list calm daily/weekly Circle briefings
    triage            Inspect or run L1.5 Circle Filing Watchdog signal triage
    falsification     List, add, or remove human falsification metrics on a dossier
    understanding     Inspect, draft, confirm, or revoke versioned owner understanding (P2)

  Alan & Desktop Copilot:
    alan              Inspect/test Alan connection, ask scoped questions, manage sessions
    app               Inspect and control the running M3 desktop window via IPC

  Agent Integration:
    mcp               Run full-capability (or --read-only) JSON-RPC 2.0 MCP server over stdio
    fileserver        Run framed aP FileServer over stdio exporting /mnt/m3 for standalone Alan

  System & Maintenance:
    storage           Inspect and clean local SEC/DuckDB/cache storage footprint
    backup            Create, verify, and safely restore protected workspace backups
    evidence          List and verify immutable point-in-time evidence snapshots
    doctor            Check binary, workspace, lakehouse, storage, and host tools
    workspace         Show or set persistent workbench root path
    update            Check or apply signed/verified macOS app & CLI updates
    version           Show structured JSON version and build metadata
    help              Show help for a specific command

Run 'm3 help <command>' or 'm3 <command> --help' for command details.
"
    )
}

/// Returns detailed help text for a single CLI command, or `None` if unknown.
pub fn render_command_help(command: &str) -> Option<String> {
    let text = match command {
        "status" => {
            "m3 status — Workspace summary, Circle companies, and sync freshness

USAGE:
  m3 status [GLOBAL OPTIONS]

EXAMPLES:
  m3 status
  m3 status --pretty
"
        }
        "sync" => {
            "m3 sync — Sync SEC EDGAR XBRL financials and Yahoo daily prices

USAGE:
  m3 sync [--ticker <SYM>] [--prices-only]

OPTIONS:
  --ticker <SYM>      Sync only a single ticker in the watchlist
  --prices-only       Refresh daily price snapshots without fetching SEC XBRL

EXAMPLES:
  m3 sync
  m3 sync --ticker MCO
  m3 sync --prices-only
"
        }
        "report" => {
            "m3 report — Deterministic Charlie Calculator report for a ticker

USAGE:
  m3 report <TICKER> [--summary] [--years <N>] [--no-provenance]

OPTIONS:
  --summary         Return compact summary (valuation, 5Y averages, status, warning codes)
  --years <N>       Keep only the most recent N annual rows
  --no-provenance   Omit XBRL provenance_summary to reduce token footprint

EXAMPLES:
  m3 report AAPL
  m3 report COST --summary --json
  m3 report COST --years 3 --no-provenance
"
        }
        "dossier" => {
            "m3 dossier — Load human-agent interrogation dossier for a ticker

USAGE:
  m3 dossier <TICKER>

EXAMPLES:
  m3 dossier AAPL
"
        }
        "add" => {
            "m3 add — Add or update a company in your Circle watchlist

USAGE:
  m3 add <TICKER> [--bucket core|in|watch|out|too_hard] [--name <TEXT>]
                  [--circle <TEXT>] [--reason <TEXT>] [--allow-unverified-feynman]

OPTIONS:
  --bucket <BUCKET>             Circle bucket: core (alias: in), watch, out, too_hard (default: watch)
  --name <TEXT>                 Override company display name
  --circle <TEXT>               Circle / thesis label
  --reason <TEXT>               Note or Too Hard rationale
  --allow-unverified-feynman    Explicit human CLI override to enter `core` before Feynman sign-off

EXAMPLES:
  m3 add MCO --bucket core --circle \"Credit Ratings & Analytics\"
  m3 add INTC --bucket too_hard --reason \"Capital-intensive foundry execution risk\"
"
        }
        "ledger" => {
            "m3 ledger — Buy-only USD paper ledger (D5, first P8 slice)

Usage:
  m3 ledger init --cash <USD>
  m3 ledger buy <TICKER> --shares <N> --price <USD> --fee <USD> --quote-date <YYYY-MM-DD> --idempotency-key <KEY>
  m3 ledger reconcile

Initialize once with positive cash. Buy requires positive shares, a nonnegative fee,
and a fresh cached USD quote matching the supplied price and market date.
The quote must follow an active plan linked to owner confirmation and meet its willing price.
Retry the same event with the same key. Reconciliation never sells or rewrites holdings.
Dividends, splits, sells, delistings and cross-period attribution remain future P8 work.
"
        }
        "journal" => {
            "m3 journal — List or record paper decision journal entries

USAGE:
  m3 journal [list]
  m3 journal record --ticker <SYM> --action <ACTION> --note <TEXT>
                    [--shares <DECIMAL>] [--falsification <TEXT>]
                    [--allow-unverified-feynman]

SUBCOMMANDS:
  list                          Show recorded decision journal entries and positions (default)
  record                        Append a pre-committed paper research journal entry

OPTIONS (record):
  --ticker <SYM>                Ticker symbol
  --action <ACTION>             wait | out | too_hard | paper_buy | paper_sell
  --note <TEXT>                 Pre-commitment thesis or wait rationale
  --shares <DECIMAL>            Share count for paper_buy / paper_sell
  --falsification               Observable metric or condition that falsifies the thesis
  --allow-unverified-feynman    Explicit human CLI override to record `paper_buy` before Feynman sign-off

EXAMPLES:
  m3 journal list
  m3 journal record --ticker COST --action wait --note \"Waiting for wider margin of safety\"
"
        }
        "industry" => {
            "m3 industry — List or inspect Industry Research Studio profiles

USAGE:
  m3 industry [list]
  m3 industry show <SLUG>

SUBCOMMANDS:
  list                List all saved industry study profiles (default)
  show <SLUG>         Show full industry profile JSON and Markdown primer

EXAMPLES:
  m3 industry list
  m3 industry show enterprise-cad-software
"
        }
        "universe" => {
            "m3 universe — Full-US DuckDB/Parquet lakehouse operations

USAGE:
  m3 universe [status]
  m3 universe sync [--full] [--prices-top <N>] [--skip-prices]
  m3 universe screen [SCREEN OPTIONS]
  m3 universe peers <TICKER> [--limit <N>]
  m3 universe similar <TICKER_OR_QUERY> [--ticker] [SIMILAR OPTIONS]

SUBCOMMANDS:
  status              Show lakehouse company/fact/price counts (default)
  sync                Build or update L0 SEC EDGAR + DuckDB/Parquet lakehouse
  screen              Filter and rank companies by deterministic metrics
  peers <TICKER>      Compare a company against its SIC peers
  similar <TEXT>      Hybrid financial + 256d cosine/BM25 similarity search

SCREEN OPTIONS:
  --min-roic <N>              Minimum 5Y average ROIC (%)
  --max-sbc-ocf <N>           Maximum SBC / OCF (%)
  --max-share-change-3y <N>   Maximum 3Y share count change (%)
  --max-net-debt-to-oe <N>    Maximum net debt / Owner Earnings ratio
  --min-years <N>             Minimum years of SEC data (1..=20)
  --exclude-financials        Exclude SIC 6000-6799 financials (default)
  --include-financials        Include financial sector companies
  --positive-oe-only          Require positive strict Owner Earnings
  --price-pool-only           Require latest price snapshot
  --strike-only               Filter to companies inside Strike Zone
  --query <TEXT>              Case-insensitive ticker/name/SIC filter
  --sort <COL>                quality|roic|fcf_yield|distance|share_change|sbc_ocf|price|strike|warnings|ticker|name|sic|oe
  --asc | --desc              Sort direction
  --limit <N>                 Max rows returned (1..=5000, default: 200)

EXAMPLES:
  m3 universe sync --full --prices-top 400
  m3 universe screen --min-roic 15 --max-sbc-ocf 25 --limit 25
  m3 universe peers MCO --limit 15
  m3 universe similar \"specialty chemical moat\" --min-roic 15 --limit 10
"
        }
        "events" => {
            "m3 events — Catch up and inspect L1 SEC filing / news event stream

USAGE:
  m3 events [list] [--ticker <SYM>] [--type <TYPE>] [--unprocessed-only] [--limit <N>]
  m3 events catchup [--bootstrap] [--skip-sec] [--skip-news] [--skip-docs]
                    [--max-ciks <N>] [--max-docs <N>] [--max-news-tickers <N>]

SUBCOMMANDS:
  list                List ingested L1 events from DuckDB (default)
  catchup             Incrementally ingest SEC filings, 10-K/Q chunks, and RSS news

EXAMPLES:
  m3 events catchup --bootstrap --max-ciks 25 --max-docs 12
  m3 events list --ticker AAPL --limit 20
"
        }
        "inbox" => {
            "m3 inbox — List and triage L1 Inbox signals

USAGE:
  m3 inbox [list] [--status <STATUS>] [--kind <KIND>] [--limit <N>]
  m3 inbox triage <SIGNAL_ID> --status <TARGET_STATUS> [--promote-watch]

OPTIONS:
  --status <STATUS>   list: unread|all|watch|too_hard|researching|archived (default: all)
                      triage: unread|researching|watch|too_hard|archived
  --kind <KIND>       discovery | ripple | strike | red_flag
  --limit <N>         Max signals returned (1..=5000, default: 50)
  --promote-watch     Add primary_ticker to watchlist WATCH bucket when triaging

EXAMPLES:
  m3 inbox list --status unread --limit 20
  m3 inbox triage sig-123 --status watch --promote-watch
"
        }
        "research" => {
            "m3 research — Run or inspect L2 Alan Deep Research sessions

USAGE:
  m3 research [status] [--ticker <SYM>] [--limit <N>]
  m3 research run <TICKER> [--focus <TEXT>] [--trigger manual|inbox|cli]

SUBCOMMANDS:
  status              Reclaim stale `running` runs (>= 15m) if RW DuckDB is free, list runs & budget (default)
  run <TICKER>        Execute budget-gated 4-perspective Deep Research and write memo

EXAMPLES:
  m3 research status --ticker MCO --limit 10
  m3 research run MCO --focus \"Pricing power and structured finance cycle\"
"
        }
        "budget" => {
            "m3 budget — Inspect monthly/per-run AI research budget & usage

USAGE:
  m3 budget [status]

EXAMPLES:
  m3 budget status
"
        }
        "briefing" => {
            "m3 briefing — Show, run, or list calm daily/weekly Circle briefings

USAGE:
  m3 briefing [show] [--period daily|weekly]
  m3 briefing run [--period daily|weekly] [--no-llm]
  m3 briefing list [--period daily|weekly] [--limit <N>]

SUBCOMMANDS:
  show                Show latest saved briefing for period, or 0-token preview (default)
  run                 Build, optionally summarize with Alan, and persist a briefing
  list                List persisted calm briefings (newest first)

OPTIONS:
  --period <PERIOD>   Briefing cadence: daily | weekly (default: daily for show/run)
  --no-llm            Skip Alan executive summary (0 LLM tokens)
  --limit <N>         Maximum briefings returned by `list` (1..=50, default: 10)

EXAMPLES:
  m3 briefing
  m3 briefing show --period weekly
  m3 briefing run --period daily --no-llm
  m3 briefing list --limit 5
"
        }
        "triage" => {
            "m3 triage — Inspect or run L1.5 Circle Filing Watchdog signal triage

USAGE:
  m3 triage [status] [--ticker <SYM>] [--verdict noise|material|falsification_alert|needs_verification] [--limit <N>]
  m3 triage run [--limit <N>] [--dry-run]

SUBCOMMANDS:
  status              List recent signal triage records and daily quota usage (default)
  run                 Evaluate pending WATCH/CORE Circle signals against falsification metrics

OPTIONS:
  --ticker <SYM>      Filter `status` records by ticker symbol
  --verdict <VERDICT> Filter `status`: noise | material | falsification_alert | needs_verification
  --limit <N>         Max records returned (`status`, default: 50) or evaluated (`run`, default: 10)
  --dry-run           Preview triage prompts/records without calling Alan or writing DuckDB

EXAMPLES:
  m3 triage status --ticker MCO
  m3 triage run --dry-run --limit 5
"
        }
        "falsification" => {
            "m3 falsification — List, add, or remove human falsification metrics on a dossier

USAGE:
  m3 falsification <TICKER> [list]
  m3 falsification <TICKER> add <TEXT>
  m3 falsification <TICKER> remove <INDEX>

SUBCOMMANDS:
  list                Show `human_judgment.falsification_metrics` for <TICKER> (default)
  add <TEXT>          Append a falsification metric (deduplicated, preserves human sovereignty)
  remove <INDEX>      Remove the 0-based falsification metric at <INDEX>

EXAMPLES:
  m3 falsification MCO list
  m3 falsification MCO add \"Operating margin < 35%\"
  m3 falsification MCO remove 0
"
        }
        "fileserver" => {
            "m3 fileserver — Run framed aP FileServer over stdio exporting /mnt/m3 for standalone Alan

USAGE:
  m3 fileserver [--workspace <PATH>] [--write-policy lake-query-only|drafts-and-lake-query]

OPTIONS:
  --workspace <PATH>            Override M3 workspace root (fallback order: --workspace ->
                                ALAN_FILESERVER_DATA_DIR -> M3_APP_SUPPORT_DIR -> OS default)
  --write-policy <POLICY>       Control write authority on /mnt/m3 (default: lake-query-only):
                                  lake-query-only       Read-only facts + /mnt/m3/lake/query only
                                  drafts-and-lake-query Also allows schema-validated dossier drafts

NOTES:
  - Speaks LF-delimited JSON aP frames on stdin/stdout (`alan_ap::export_file_server`).
  - Works headlessly whether or not M3.app is running and auto-refreshes on disk changes.
  - Structurally rejects writes to human_judgment.json, journal.json, computed/*.json,
    understanding/*, paper_ledger.json, memos/* (`## Human Notes`), and arbitrary SQL.

EXAMPLES:
  m3 fileserver
  m3 fileserver --workspace ~/Documents/m3-workbench --write-policy drafts-and-lake-query
"
        }
        "mcp" => {
            "m3 mcp — Run full-capability (or --read-only) JSON-RPC 2.0 MCP server over stdio

USAGE:
  m3 mcp [--workspace <PATH>] [--read-only]

OPTIONS:
  --workspace <PATH>  Override M3 workspace root (defaults to M3_REPO_ROOT / cwd / configured root)
  --read-only         Filter tools/list to readOnlyHint=true tools and reject write/action calls

NOTES:
  - Reads line-delimited JSON-RPC 2.0 requests from stdin and writes responses to stdout.
  - All diagnostics go to stderr only; stdout carries JSON-RPC frames exclusively.
  - Default mode exposes 50 tools (32 read-only + 18 controlled action/Alan/desktop tools)
    with accurate MCP annotations (`readOnlyHint`, `destructiveHint: false`).
  - Never mutates `human_judgment` (except explicit `m3_falsification_update`), never auto-signs
    `feynman_checked_at`, never overwrites `## Human Notes`, and never deletes `personal_workbench`.

EXAMPLES:
  m3 mcp
  m3 mcp --read-only
  m3 mcp --workspace ~/Documents/m3-workbench
"
        }
        "alan" => {
            "m3 alan — Inspect/test Alan connection, ask scoped questions, and manage sessions

USAGE:
  m3 alan [status]
  m3 alan test [--profile <ID>]
  m3 alan ask --scope <SCOPE> \"<QUESTION>\" [--lang zh|en] [--timeout <SECS>]
  m3 alan session show --scope <SCOPE>
  m3 alan session clear --scope <SCOPE>

SCOPES:
  company:<TICKER>    Company dossier & computed report scope (e.g. company:COST)
  industry:<SLUG>     Industry Research Studio scope (e.g. industry:retail)
  briefing:latest     Latest Circle briefing scope (or briefing:<ID>)
  portfolio           Global Circle of Competence portfolio scope

OPTIONS:
  --profile <ID>      Target Alan connection profile ID for `test`
  --scope <SCOPE>     Target AlanScope (`company:TICKER|industry:SLUG|briefing:latest|portfolio`)
  --lang zh|en        Override response language (defaults to configured UI language)
  --timeout <SECS>    Max seconds to wait for scoped reply (1..=600, default: 120)

EXAMPLES:
  m3 alan status
  m3 alan test
  m3 alan ask --scope company:COST \"Verify Costco membership moat [report:COST]\" --lang en
  m3 alan session show --scope company:COST
  m3 alan session clear --scope company:COST
"
        }
        "app" => {
            "m3 app — Inspect and control the running M3 desktop window via IPC

USAGE:
  m3 app ping [--timeout <SECS>]
  m3 app state [--timeout <SECS>]
  m3 app navigate [--tab <TAB>] [--ticker <T>] [--industry <SLUG>] [--timeout <SECS>]
  m3 app alan [--mode closed|split|immersive] [--tab interrogate|feynman] [--scope <SCOPE>]
              [--pin true|false] [--anchor <LABEL>] [--prompt <TEXT>] [--submit] [--timeout <SECS>]
  m3 app action <ACTION> [--ticker <T>] [--timeout <SECS>]
  m3 app screenshot <PATH> [--timeout <SECS>]
  m3 app snapshot [--timeout <SECS>]
  m3 app query [--within <TARGET>] [--text <TEXT>] [--component <TYPE>] [--section <SEC>] [--timeout <SECS>]
  m3 app act --ref <ID_OR_LABEL> --action <ACTION> [--args '<JSON_ARRAY>' | --arg <VAL>...] [--confirm-token <TOK>] [--timeout <SECS>]

OPTIONS:
  --tab <TAB>         Workspace tab (`inbox|universe|industry|baskets|journal|settings`)
                      or Alan canvas tab (`interrogate|feynman`) under `m3 app alan`
  --ticker <T>        Company ticker (pass `\"\"` to close company overlay in `navigate`)
  --industry <SLUG>   Industry profile slug
  --mode <MODE>       Alan stage mode: closed | split | immersive
  --scope <SCOPE>     AlanScope (`company:TICKER|industry:SLUG|briefing:latest|portfolio`)
  --pin true|false    Lock or unlock Alan auto-follow scope pin
  --anchor <LABEL>    Optional UI anchor label for Alan context
  --prompt <TEXT>     Pre-fill Alan input prompt
  --submit            Submit the prompt immediately to Alan
  --timeout <SECS>    IPC socket timeout in seconds (1..=120, default: 5)

ACTIONS:
  toggle_sidebar | open_palette | close_palette | close_company |
  sync | refresh_briefing | reset_alan | deep_research

EXAMPLES:
  m3 app ping
  m3 app state
  m3 app navigate --tab universe --ticker COST
  m3 app alan --mode split --scope company:COST --pin true
  m3 app screenshot /tmp/m3-window.png
"
        }
        "themes" => {
            "m3 themes — Sync and list commercial archetype theme clusters

USAGE:
  m3 themes [list | sync]

SUBCOMMANDS:
  list                Read saved theme clusters from workbench/themes.json (default)
  sync                Deterministically recompute theme clusters from DuckDB lakehouse

EXAMPLES:
  m3 themes sync
  m3 themes list
"
        }
        "storage" => {
            "m3 storage — Inspect, audit, and safely clean local SEC, DuckDB, and cache storage

USAGE:
  m3 storage [status]
  m3 storage audit
  m3 storage clean <CATEGORY|all> [--dry-run]

SUBCOMMANDS:
  status                    Report disk usage and cleanup policy across all storage buckets (default)
  audit                     Pre-cleanup risk audit (policies, preserved SEC snapshots, mixed m3.duckdb tables)
  clean <CATEGORY|all>      Reclaim safe rebuildable caches (supports --dry-run preview)

CATEGORIES:
  sec_bulk_archives   (alias: sec-bulk)           SEC bulk ZIP archives (keeps preserved/ snapshots & .sync.lock)
  sec_filings_cache   (alias: sec-filings)        Cached raw 10-K / 8-K / 10-Q text files
  duck_db_lakehouse   (aliases: duckdb_lakehouse, duckdb)  m3.duckdb & Parquet cache (migrates legacy durable rows first)
  quotes_and_cache    (alias: quotes)             Raw quotes, computed reports, updater cache
  all                                             Clean all 4 safe rebuildable categories above
  personal_workbench                              PROTECTED: refused by cleanup (watchlist, dossiers, memos, journal, research_store)

EXAMPLES:
  m3 storage status
  m3 storage audit
  m3 storage clean all --dry-run
  m3 storage clean sec_bulk_archives
"
        }
        "backup" => {
            "m3 backup — Create, verify, and safely restore protected workspace backups

USAGE:
  m3 backup create <DEST_DIR>
  m3 backup verify <BACKUP_DIR>
  m3 backup restore <BACKUP_DIR> --target <TARGET_DIR> [--replace]

SUBCOMMANDS:
  create              Snapshot protected workbench/ and preserved SEC snapshots with SHA-256 manifest
  verify              Verify manifest schema, file sizes, SHA-256 digests, and reject tampering
  restore             Restore a verified backup into a fresh copy (default) or replace in place

OPTIONS (restore):
  --target <DIR>      Destination workspace root directory (required)
  --replace           Replace protected subtrees in an existing workspace (saves pre-restore snapshot)

EXAMPLES:
  m3 backup create ~/Desktop/m3-backup-2026-12-14
  m3 backup verify ~/Desktop/m3-backup-2026-12-14
  m3 backup restore ~/Desktop/m3-backup-2026-12-14 --target /tmp/m3-restored-copy
  m3 backup restore ~/Desktop/m3-backup-2026-12-14 --target ~/Documents/m3-workbench --replace
"
        }
        "study" => {
            "m3 study — Compare screens using disclosed filings and subsequent operating ROIC

USAGE:
  m3 study list
  m3 study show <STUDY_ID>
  m3 study inspect <STUDY_ID> [--attempt <N>] [--bucket selected|mis_selected|missed|unknown]
    [--rule baseline|variant]
  m3 study register --id <ID> --question <TEXT> --hypothesis <TEXT>
    --baseline-rule <JSON> --variant-rule <JSON> --good-roic <PCT>
    --failure-criteria <no_fewer_errors|no_fewer_misses|no_fewer_false_positives>
    --date-window <START..END> --holdout-window <START..END>
    [--complete-universe --universe-evidence <JSON>]
    [--complete-delisted --delisted-evidence <JSON>] [--scope-limitation <TEXT>]
  m3 study run <STUDY_ID> --input-file <JSON_PATH> --as-of <YYYY-MM-DD>
    [--open-holdout | --inspect-holdout] [--variant-rule <JSON>]

Inspect defaults to the latest attempt (numbered from 1), all buckets and the
variant rule. Both screens are explained. Exploratory holdout events stay sealed.
Inspection never opens a holdout or adds companies to a personal list.

Rules combine min_avg_5y_roic, min_incremental_roic, min_owner_earnings_per_share
and max_net_debt_to_ebit. Input is a JSON array (see docs/agent-interface.md).
Provide evidence_snapshot_id on each filing and subsequent operating outcome.
Missing evidence limits conclusions. Invalid filing snapshots reject the run.
Full coverage requires both flags and evidence for the historical roster and
delistings. Each JSON object needs a workspace-relative source_ref (regular file,
1 byte to 16 MiB, no symlinks) and its nonzero 64-hex sha256. Unverified files
limit conclusions at registration and on replay.
By default holdout outcomes and delistings are masked and holdout as-of dates
are rejected. --open-holdout (alias --inspect-holdout) permanently records access.
Only the first opening is independent_holdout. All other runs are exploratory,
including reuse in the same window of either the holdout events or the question
and hypothesis (ignoring punctuation, whitespace and case), even under a new ID.
"
        }
        "compare" => {
            "m3 compare — Compare four mutually exclusive uses of the same capital (P7)

USAGE:
  m3 compare capital --amount <USD> --start <YYYY-MM-DD> --end <YYYY-MM-DD>
    --plan-a <TICKER> [--plan-a-version <N>] --alt-b <TICKER> [--benchmark SPY] --inputs <PATH>

Compares Hold Cash, Original Plan A (confirmed understanding + bound valuation plan),
Confirmed Company B (confirmed understanding), and a fixed broad-index ETF benchmark
over the exact same capital, start/end dates, and cashflow schedule using Decimal math.
Plan A defaults to the latest version available on --start (UTC). Pin an existing
version with --plan-a-version. Paused plans stay in cash. Above the willing price,
supply assets.<TICKER>.price_path (intermediate YYYY-MM-DD to price) in --inputs.
Missing paths give incomplete results. Only the first eligible price triggers entry.
Strictly read-only (never mutates cash, positions, journal, or watchlist); the benchmark
is a reference yardstick only (allocation_eligible = false).
"
        }
        "evidence" => {
            "m3 evidence — List and verify immutable point-in-time evidence snapshots

USAGE:
  m3 evidence list [TICKER]
  m3 evidence show <SNAPSHOT_ID>

SUBCOMMANDS:
  list                List captured evidence snapshots (optionally filtered by ticker)
  show                Verify SHA-256 integrity and print full evidence snapshot JSON

EXAMPLES:
  m3 evidence list
  m3 evidence list COST
  m3 evidence show ev-0123456789abcdef01234567
"
        }
        "doctor" => {
            "m3 doctor — Diagnose binary, workspace, lakehouse, Alan connection, stale runs, storage, and host tools

USAGE:
  m3 doctor [GLOBAL OPTIONS]

EXAMPLES:
  m3 doctor
  m3 doctor --pretty
"
        }
        "workspace" => {
            "m3 workspace — Show or set persistent workbench root path

USAGE:
  m3 workspace [show]
  m3 workspace set <PATH>

EXAMPLES:
  m3 workspace show
  m3 workspace set ~/Documents/m3-workbench
"
        }
        "update" => {
            "m3 update — Check or apply signed/verified macOS app & CLI updates

USAGE:
  m3 update [--check] [--channel stable|beta] [--version <VER>] [--force]
            [--app-dir <DIR>] [--bin-dir <DIR>] [--no-cli-link] [--manifest-url <URL>]
  m3 update channel [stable|beta]

OPTIONS:
  --check                 Check latest available release without installing
  --channel <CH>          Override release channel (`stable` or `beta`)
  --version <VER>         Install a specific version tag
  --force                 Reinstall even if already on target version
  --app-dir <DIR>         Override target .app installation directory
  --bin-dir <DIR>         Override ~/.local/bin symlink directory
  --no-cli-link           Skip updating the `m3` CLI symlink
  --manifest-url <URL>    Override release manifest URL

EXAMPLES:
  m3 update --check
  m3 update
  m3 update channel beta
"
        }
        "version" => {
            "m3 version — Show structured JSON version and build metadata

USAGE:
  m3 version

EXAMPLES:
  m3 version
  m3 -V
  m3 --version
"
        }
        "start" => {
            "m3 start — Launch the M3 macOS desktop app

USAGE:
  m3 start [--background]

OPTIONS:
  --background        Launch M3.app in background without stealing focus
                      (sets NSH_AGENT_BACKGROUND=1 and M3_NSH_BACKGROUND=1)

EXAMPLES:
  m3 start
  m3 start --background
"
        }
        "companion" => {
            "m3 companion — Single-company Alan companion (offline unless run --live)

USAGE:
  m3 companion run <TICKER> --live --scope-file <PATH>
  m3 companion show <TICKER>
  m3 companion clear-chat <TICKER>
  m3 companion verify <TICKER> --scope-file <PATH> --response-file <PATH>
  m3 companion eval --mock

  run         Submit dated excerpts on the selected account and model (may incur costs)
              Compare only with explicit compare_with_human_judgment and judgment_version.
  eval        Replay three first-read cases with per-dimension gates
              MockPipelineOnly tests grading mechanics. Real model quality remains unverified.
  verify      Check structured JSON and save only completed findings and chat
  show        Read saved findings and chat
  clear-chat  Remove chat only, preserving findings and owner judgment
"
        }
        "today" => {
            "m3 today — Daily review queue: operating changes first, dedup, and honest quiet state (P4)

USAGE:
  m3 today [status]
  m3 today resolve <ITEM_KEY> --action maintain|revise|reject|wait [--ticker <TICKER>] [--note <TEXT>] [--wait-filing <FORM> | --wait-until <YYYY-MM-DD>]
  m3 today record-coverage <TICKER> --source sec_filing_events|daily_price --through <YYYY-MM-DD> [--status complete|failed] [--reason <TEXT>]

OPTIONS (resolve):
  --action <ACTION>       Owner decision: maintain, revise, reject, or wait
  --ticker <TICKER>       Explicit ticker (optional if inferable from <ITEM_KEY>)
  --note <TEXT>           Resolution note (required when --action wait or revise)
  --wait-filing <FORM>    Explicit filing trigger for --action wait (10-Q, 10-K, 8-K, 20-F, 6-K, DEF 14A, AnyFiling)
  --wait-until <DATE>     Explicit UTC date trigger YYYY-MM-DD for --action wait

OPTIONS (record-coverage):
  --source <SOURCE>     Coverage source: sec_filing_events or daily_price
  --through <DATE>      Inclusive YYYY-MM-DD date checked through
  --status <STATUS>     complete (default) or failed
  --reason <TEXT>       Failure reason (required when --status failed)

EXAMPLES:
  m3 today
  m3 today status
  m3 today resolve operating_change:QHMS:10-K-2026:rev1:jv1:pv1 --action wait --note \"Wait for Q2 footnote\"
  m3 today record-coverage AAPL --source sec_filing_events --through 2026-12-15
"
        }
        "monitor" => {
            "m3 monitor — Check operating premises against local disclosures

USAGE:
  m3 monitor define <TICKER> --id <ID> --description <TEXT> --metric <METRIC>
      --op <OP> [--threshold <DEC>] [--linked-judgment-version <VER>]
  m3 monitor list <TICKER>
  m3 monitor check <TICKER> --input-file <JSON_PATH> [--no-pause-plan]
  m3 monitor auto-check <TICKER> [--no-pause-plan]

METRIC: owner_earnings_per_share, roic, gross_margin, capex_to_ocf, net_debt_to_ebit,
        share_count_dilution_pct, custom:<NAME>
OP: lt, lte, gt, gte (require --threshold), or drops:<N> (N+1 consecutive periods).
Matching the comparison challenges the premise and pauses the waiting plan by default.
Use --no-pause-plan for a read-only check. Missing evidence requires manual verification.
Input is a JSON array of observations. `auto-check` extracts verified OwnerEarningsPerShare
directly from workspace EvidenceSnapshots without substituting undisclosed metrics.
See docs/agent-interface.md for the schema.

EXAMPLES:
  m3 monitor define QHMS --id renewal --description 'Stable renewal' --metric custom:member_renewal_rate --op drops:2
  m3 monitor check QHMS --input-file disclosures.json
  m3 monitor auto-check QHMS --no-pause-plan
"
        }
        "valuation" => {
            "m3 valuation — Deterministic valuation scenarios, willing price, and waiting plans (P3)

USAGE:
  m3 valuation show <TICKER> [--price <DECIMAL>]
  m3 valuation history <TICKER>
  m3 valuation save <TICKER> --expected-version <N> [OPTIONS]

OPTIONS (save):
  --expected-version <N>              Required optimistic lock version (0 for v1)
  --scenario <LABEL>:<OE>:<MULT>      Repeatable Decimal scenario (empty OE/MULT => missing_input)
  --source <TEXT>                     Assumptions source label (default: owner_input)
  --maintenance-note <TEXT>           Optional maintenance CapEx note
  --willing-price <DECIMAL>           Owner-supplied willing price (never auto-filled)
  --alert-price <DECIMAL>             Optional price reminder (never creates an order)
  --reason <TEXT>                     Waiting reason or note for deferring valuation
  --expires-at-ms <U64>               Optional waiting plan expiration (epoch ms)
  --judgment-version <U64>            Optional linked understanding judgment version
  --needs-review                      Pause trigger until owner re-reviews changed premises

EXAMPLES:
  m3 valuation save QHMS --expected-version 0 --scenario conservative:3:15 --scenario base:4:18
  m3 valuation show QHMS --price 39
  m3 valuation history QHMS
"
        }
        "discovery" => {
            "m3 discovery — Zero-LLM, read-only first-run business discovery (P1)

USAGE:
  m3 discovery [--limit <N>] [--query <TEXT>] [--demo] [--exclude <TICKER>]
               [--scanning] [--offline <REASON>]

OPTIONS:
  --limit <N>           Maximum curated candidates to return (default: 5, max: 50)
  --query <TEXT>        Filter full scanned library by ticker, name, or SIC industry
  --demo                Render isolated read-only demo fixture without touching watchlist
  --exclude <TICKER>    Hide a ticker in-memory without mutating personal watchlist
  --scanning            Surface explicit `scanning` state while sync is in progress
  --offline <REASON>    Surface explicit `offline` state when network is unavailable

EXAMPLES:
  m3 discovery
  m3 discovery --limit 5 --query retail
  m3 discovery --demo
"
        }
        "understanding" => {
            "m3 understanding — Versioned owner understanding & human sign-off (P2)

USAGE:
  m3 understanding show <TICKER>
  m3 understanding draft <TICKER> --expected-version <N> [OPTIONS]
  m3 understanding confirm <TICKER> --expected-version <N> [OPTIONS]
  m3 understanding revoke <TICKER> --expected-version <N> --reason <TEXT>

OPTIONS:
  --expected-version <N>     Optimistic concurrency guard (required on all writes)
  --origin <ORIGIN>          Draft author only: external_tool (default) | ai_draft | human_direct
  --understanding <LEVEL>    unknown | not_yet | understood
  --willing <WILLINGNESS>    undecided | no | yes
  --how-makes-money <TEXT>   Q1: How the business makes money
  --why-customers-stay <T>   Q2: Why customers keep returning
  --why-competitors <TEXT>   Q3: Why competitors cannot easily replace it
  --where-cash-goes <TEXT>   Q4: Capital allocation / where cash goes
  --management-trust <TEXT>  Q5: Management alignment and trust
  --falsification <TEXT>     Q6: Falsification fact (repeatable)
  --missing-knowledge <T>    Open knowledge gap
  --rejection-reason <TEXT>  Reason for not owning or revoking
  --next-question <TEXT>     Next question to resume from on reopen
  --review-at <TEXT>         Next review point hint
  --summary <TEXT>           Short change summary for this version
  --snapshot-id <ID>         Optional explicit evidence snapshot ID on confirm

EXAMPLES:
  m3 understanding show COST
  m3 understanding draft COST --expected-version 0 --understanding not_yet --next-question \"Check renewal rate\"
  m3 understanding confirm COST --expected-version 0 --understanding understood --willing yes --summary \"Initial confirmation\"
  m3 understanding revoke COST --expected-version 1 --reason \"Moat thesis changed\"
"
        }
        "help" => {
            "m3 help — Show help for a specific command

USAGE:
  m3 help [COMMAND]

EXAMPLES:
  m3 help
  m3 help storage
"
        }
        _ => return None,
    };
    Some(text.to_owned())
}
