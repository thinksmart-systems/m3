# Agent 接口：Munger Workbench 数据与 CLI 契约

人类使用 Longbridge NSH `0.10.0`（`nsh-ui-sdk v0.17.0`）原生桌面窗口（`m3 start [--background]`、`open apps/m3-nsh/artifacts/M3.app` 或 `/Applications/M3.app`）浏览、调参和记录判断；Alan / 外部 Agent 可通过 `m3` CLI（`~/.local/bin/m3`、`apps/m3-nsh/m3` 或 `cargo run -p m3-cli --`）、全能力或只读 MCP 服务器（`m3 mcp`，见 [docs/mcp-server.md](mcp-server.md) 与第一方 Agent Skill [skills/m3/SKILL.md](../skills/m3/SKILL.md)），以及可选的桌面控制 IPC（`m3 app snapshot|query|act` / `control.sock`，覆盖全部 24 个 `nsh-agent/0.3` 语义控件）与本地工作台协作，**日常研究不依赖屏幕截图或脆弱的坐标点击**（`m3 app screenshot` 仅在需要视觉核查 UI 时使用）。

## 1. CLI 命令一览

在仓库根目录执行（已安装用户可直接使用 `m3 ...`），所有业务命令均输出 JSON 至 `stdout`：
- 交互终端（TTY）下自动使用多行缩进美化格式；在管道/重定向给脚本或 Agent 时自动输出单行紧凑 JSON（也可用 `--pretty` 或 `--compact`/`--json` 显式覆盖）。
- `m3 --help`、`m3 help <command>`、`m3 <command> --help` 直接在 `stdout` 输出结构化帮助文本并退出码为 `0`；`m3 update` 在交互式 `stderr` 下自动渲染单行实时进度条（不影响 `stdout` 纯净 JSON）。

```json
{"schema_version": 1, "ok": true, "data": ...}
```

失败时输出 `{"schema_version": 1, "ok": false, "error": "..."}` 并返回非零退出码。

### 可用子命令

```sh
# 0. 帮助与本地环境体检（无需已初始化工作区即可执行）
m3 --help
m3 help alan
m3 help app
m3 doctor

# 1. 查看工作台整体状态、数据新鲜度、各公司击球状态摘要与同步记录
m3 status

# 2. 同步一手 SEC EDGAR 财报与 Yahoo 日级股价（支持单标的和仅同步价格）
m3 sync
m3 sync --ticker GOOGL
m3 sync --prices-only

# 3. 读取单家公司的确定性查理计算器报告（含多年财务、TTM、估值、预警与溯源）
m3 report AAPL

# 4. 读取单家公司的完整人机审讯档案（AI 草稿 + 人类判断与证伪栏位）
m3 dossier AAPL

# 5. 向观察池添加公司或更新分桶（自动从 SEC tickers 查找 CIK；支持 core/in、watch、out、too_hard）
m3 add CDNS --bucket watch --circle "EDA / 半导体设计工具" --name "Cadence Design Systems"
m3 add INTC --bucket too_hard --reason "重资产晶圆代工死磕期，现金流不可预测"

# 6. 决策账本操作（事前记录 WAIT / OUT / TOO_HARD / PAPER_BUY / PAPER_SELL）
m3 journal list
m3 journal record --ticker GOOGL --action wait --note "Q3 2026 CapEx 超 OCF，等击球安全边际或 CapEx 见顶"

# 7. 启动 M3 NSH 桌面工作台
m3 start

# 8. L0 全美股湖仓（DuckDB + Parquet）筛选、同行对照与混合语义相似搜索
m3 universe status
m3 universe sync --full --prices-top 400
m3 universe screen --min-roic 15 --max-sbc-ocf 25 --exclude-financials --limit 50
m3 universe screen --strike-only --sort fcf_yield --limit 20
m3 universe peers ADSK --limit 15
m3 universe similar ADSK --ticker --limit 10
m3 universe similar "enterprise engineering software subscription" --min-roic 15 --limit 10

# 9. L1 事件流追平、收件箱与 L1.5 看门狗简报/证伪管理
m3 events catchup --bootstrap --max-ciks 25 --max-docs 12 --max-news-tickers 20
m3 events list --ticker PTC --type sec_8k --limit 20
m3 inbox list --status unread --limit 20
m3 inbox triage <SIGNAL_ID> --status watch --promote-watch
m3 briefing show --period daily
m3 briefing run --period daily --no-llm
m3 triage status --ticker COST
m3 triage run --dry-run --limit 5
m3 falsification COST list

# 10. L2 Alan Deep Research（4 视角并行）、预算门控与商业原型主题图谱
m3 research run ADSK --focus "云转型净留存与 SBC 控制" --trigger cli
m3 research status --ticker ADSK --limit 10
m3 budget status
m3 themes sync
m3 themes list

# 11. 统一 Alan 连接体检、Scoped 审讯对话与会话管理
m3 alan status
m3 alan test
m3 alan ask --scope company:COST "请核实 Costco 的会员护城河并附上 [report:COST]" --lang zh --timeout 120
m3 alan session show --scope company:COST
m3 alan session clear --scope company:COST

# 12. 实时检查与驱动运行中的 M3 桌面窗口（control.sock IPC）
m3 app ping
m3 app state
m3 app navigate --tab universe --ticker COST
m3 app alan --mode split --scope company:COST --pin true
m3 app screenshot /tmp/m3-window.png

# 13. 启动 MCP stdio 服务器（默认 50 工具全能力；加 --read-only 限制为 32 个只读工具）
m3 mcp
m3 mcp --read-only --workspace /path/to/m3-workbench

# 14. P3 确定性估价情形、愿付价与等候计划（纯 Decimal，版本不可变，零 LLM）
m3 valuation show AAPL --price 180
m3 valuation save AAPL --expected-version 0 --scenario conservative:6:15 --scenario base:7:18 --source "2025 10-K" --willing-price 90 --reason "等待安全边际"
m3 valuation history AAPL

# 15. P4 “今天”日常复查队列（经营变化先于价格提醒、去重、逐公司检查覆盖、显式等待条件与诚实平静态）
m3 today status
m3 today resolve <ITEM_KEY> --action wait --wait-filing 10-Q --note "等待 Q2 10-Q 续费率附注"
m3 today resolve <ITEM_KEY> --action wait --wait-until 2027-03-31 --note "等待年报披露后复查"
m3 today record-coverage AAPL --source sec_filing_events --through 2026-12-15
m3 today record-coverage MSFT --source sec_filing_events --through 2026-12-15 --status failed --reason "SEC 429 rate limited"

# 16. P5 单公司陪读，以下四条均离线
m3 companion verify ABC --scope-file scope.json --response-file response.json
m3 companion show ABC
m3 companion clear-chat ABC
m3 companion eval --mock

# 17. 经营前提复查（离线，命中条件时默认暂停该公司的等待计划）
m3 monitor define QHMS --id renewal --description "同口径老会员续费率稳定" --metric custom:member_renewal_rate --op drops:2
m3 monitor define QHMS --id earnings --description "保守情形每股股东盈余至少为 3" --metric owner_earnings_per_share --op lt --threshold 3 --linked-judgment-version 1
m3 monitor list QHMS
m3 monitor check QHMS --input-file disclosures.json --no-pause-plan
m3 monitor check QHMS --input-file disclosures.json
m3 monitor auto-check QHMS --no-pause-plan
m3 monitor auto-check QHMS
```

#### `m3 ledger` 有限资金模拟买入与对账（D5）

```text
m3 ledger init --cash <USD>
m3 ledger buy <TICKER> --shares <N> --price <USD> --fee <USD> --quote-date <YYYY-MM-DD> --idempotency-key <KEY>
m3 ledger reconcile
```

- `init` 只允许一次，期初美元现金须为正。模拟账户独立保存在受保护的 `workbench/paper_ledger.json`，不从 `journal.json` 回填成交。仅提供本地 CLI，不新增 MCP 工具。
- `buy` 要求当前估值计划关联本人仍有效的「看懂且愿意拥有」确认，计划未暂停、未过期，成交价不高于本人愿付价。仅有提醒价不能买入。份数与价格须为正，手续费须显式传入且非负。金额和份数按精确 Decimal 字符串返回，精度不足时拒绝入账。
- `--price` 和 `--quote-date` 必须匹配同一标的最新本地美元行情及其市场交易日。先用 `m3 valuation show <TICKER>` 检查缓存。行情时间须在计划创建与实际执行之间，距执行最多 10 天，沿用内核行情时效规则。缺行情、未来行情、错过的触发或计划前的行情均不能补单。执行时间由内核记录。
- 每个事件使用一个账户内唯一的 `--idempotency-key`。重试返回原 `data.fill`、`data.duplicate=true` 和当前余额，不重复扣款或加仓。并发买入串行核对余额，含费超过可用现金报 `InsufficientCash`，补造历史成交报 `NoRetroactiveFill`。撤销本人确认只阻止新增，不自动卖出。
- `reconcile` 从期初现金减去逐笔成交额和费用，并按标的重算份数，返回 `data.current_cash`、`data.positions` 和 `data.fills`。账实不符即报错并停止新增，保留原文件供复查。可由成交记录中的计划版本和判断版本回查原始依据。
- `data.scope_note` 标明 D5 仅交付 P8 首笔模拟买入和对账。分红、拆股、卖出、退市和跨期归因仍待后续交付。

#### `m3 monitor` 经营前提与披露证据

`define` 向 `workbench/operating_conditions/<TICKER>.json` 追加条件，同一公司不可重用 ID。`--linked-judgment-version` 可选，仅记录本人提供的版本号，不核验或修改本人判断。`list` 返回 `data.conditions`。

- `--metric` 支持 `owner_earnings_per_share`、`roic`、`gross_margin`、`capex_to_ocf`、`net_debt_to_ebit`、`share_count_dilution_pct` 和 `custom:<名称>`。阈值与观测值须使用相同单位和口径，程序不换算百分比。
- `--op lt|lte|gt|gte` 分别在最新值小于、小于等于、大于、大于等于 `--threshold` 时触发复查。`drops:N` 不填阈值，要求最近 N+1 个相邻财期的值逐期严格下降，N 为 1 至 255。
- `--input-file` 接收本次检查所需的完整 JSON 数组。内置指标用字符串，自定义指标用下例对象。示例为虚构数据，实际使用须提供原件引用与 64 位十六进制 SHA-256。命令检查格式，不下载或鉴定原件。

```json
[
  {"ticker":"QHMS","metric":"owner_earnings_per_share","fiscal_period":"FY2024","disclosed_at_date":"2025-03-01","value":"2.9","source_sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","source_ref":"FY2024 annual report p.42"},
  {"ticker":"QHMS","metric":{"custom_disclosed_metric":{"name":"member_renewal_rate"}},"fiscal_period":"FY2024","disclosed_at_date":"2025-03-01","value":null,"source_sha256":"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef","source_ref":"FY2024 annual report p.18"}
]
```

每项指标使用同一财期频率，如 `FY2024` 或 `2024-Q1`。按财期排序，忽略检查当天（UTC）之后的披露。同一指标同一期只提供一条。公司不符、日期或摘要无效、重复财期或混合频率会使整次检查失败。金额和比率支持十进制字符串或 JSON 数字。未披露时请显式提供该期的 `null`，避免历史值被当作最新披露。

`data.results[]` 按条件 ID 返回 `verdict.status`。上例每股股东盈余为 `premise_challenged`，可对照旧假设、阈值、最新值和出处复核。续费率为 `needs_manual_verification`，缺指标、缺值或连续期证据不足均须人工核对。证据充分且未触发时为 `intact`。仅挑战会调用暂停操作，`data.paused_plan_version` 标识暂停后的版本。重复检查不会重复暂停，也不会自动恢复旧计划。`--no-pause-plan` 只读预览。`auto-check` 直接从已验真的工作区 `EvidenceSnapshot` 提取 `owner_earnings_per_share`（`strict_owner_earnings / diluted_shares`），保留同财期重述版本，绝不用总营收等代理指标替代未披露指标，且对相同快照集幂等。

#### `m3 companion` 离线契约

`verify`、`show`、`clear-chat` 和 `eval --mock` 均不联网、不启动 Alan、不读取连接凭据。原有 `m3 alan` 会话不受影响。`verify` 由调用方先选定同一公司的原文，再提供以下两份 UTF-8 JSON 文件。

`scope.json` 中的 `sha256` 是对片段 `text` 原始 UTF-8 字节计算的小写十六进制摘要。片段 ID 在本次授权内唯一，`source_ref` 仅作出处标记。可选的 `evidence_snapshot_id` 必须指向工作区内可验证的同公司快照。可选的 `prior_understanding` 仅含 `ticker`、`version`、`change_summary`。

```json
{"ticker":"ABC","question":"What could explain growth?","connection_policy":{"selected_profile":"offline"},"approved_excerpts":[{"ticker":"ABC","excerpt_id":"x","period":"FY2025","source_ref":"Report","text":"New stores","sha256":"ff280aaccc8b678eaef5f1084e974e5cb38e6439fc83497e93f43e4ae14a9fdf"}]}
```

`response.json` 必须提供全部五个字段。引用须包含同公司代码、片段 ID、与获准片段完全相同的非空 `period` 和非空连续原文。转述请显式指定 `"paraphrase":true`。

```json
{"supporting_points":[],"counterevidence":["Expansion"],"unknowns":["Cohorts"],"next_question":"Retention?","citations":[{"ticker":"ABC","excerpt_id":"x","period":"FY2025","quote":"New stores"}]}
```

- `ok` 表示命令是否执行成功。核验结果见 `data.status`。仅 `completed` 追加写入 `workbench/companion/<TICKER>.json`。格式错误、缺少引用、引文不符或越权均返回 `needs_verification`，保留此前记录。
- `data.output.citations[].status` 逐条标记 `verbatim_verified`（逐字一致）、`paraphrase`（转述）或 `needs_verification`（待核查，包括缺少期间的历史记录）。仅逐字核验通过才附上核验来源并允许新结果存档。授权材料越界见 `data.rejected_read`。原件真实性由提供者确认，`data.output.inference` 始终为 `unverified_inference`。
- `show` 读取记录，`clear-chat` 仅清空 `chat_history`。核验通过的来源、反例、未知、下一问和快照链接保留在 `persisted_findings`。本人判断始终独立存放。
- 只有调用内核模型后端才检查额度。`quota_state` 默认 `unknown`，仅 `known_available` 可提交。额度耗尽、连接退役或要求付费回退均停止，`allow_paid_fallback` 默认 `false`。

#### `m3 companion run ABC --live --scope-file live.json` 独立首读（可能计费）

仅在本人选定 Alan 账户、模型、额度和可发送的原文后运行。下面的账户与模型为占位符。调用方负责核对出处、披露日和片段内容。摘要只校验文本一致性。

```json
{
  "ticker":"ABC", "as_of_date":"2026-03-01", "model":"reader",
  "connection_policy":{"selected_profile":"chosen","quota_state":"known_available"},
  "approved_excerpts":[{"ticker":"ABC","excerpt_id":"x","period":"FY2025","filing_date":"2026-02-01","source_ref":"Report","text":"New stores","sha256":"ff280aaccc8b678eaef5f1084e974e5cb38e6439fc83497e93f43e4ae14a9fdf"}],
  "compare_with_human_judgment":false
}
```

- 首读使用固定的中性问题，请 Alan 分析经营结果、最有力的其他解释及区分两者的证据。拒绝自填 `question`、`prior_understanding`、跨公司、缺少期间或披露日、晚于截止日的片段。可选的 `evidence_snapshot_id` 仅在本地核验和存档。
- 每轮独立启动临时 Alan Host。M3 仅挂载只读的 `/mnt/m3/research.json`。通过指定账户和模型的 llmfs 接口发送同一份材料，工具列表为空，无会话回放或计费回退。原有工作台文件服务不参与。
- `data.independent.status` 为 `completed` 时首读已保存。只有显式设置 `"compare_with_human_judgment":true` 和 `"judgment_version":1`（替换为本人当前确认版本）才允许第二轮对照。第二轮额外发送已保存的首读结果、该版本的理解程度、持有意愿和变更摘要，排除私人笔记。版本不符返回 `judgment_version_unavailable`。两轮分别核验引文，`show` 中的 `host` 记录截止日、请求 ID、轮次及对照关联。
- 每轮调用前要求 `known_available` 及工作区 `workbench/budget.json` 中明确的 `monthly_budget_usd`、`per_run_budget_usd`、`monthly_token_limit`、`per_run_token_limit`，核对月度和每次的 USD、Token 限制。在 `research_store/usage_ledger.json` 预留，按返回用量与配置费率结算。预检按请求字节数加 256 估计输入，输出上限 2,048 Token。未结算或待核对用量阻断后续调用。Alan 还须为该账户报告可用余额或配额窗口。上游额度未知、不可用或已耗尽时停止。
- 断连返回 `host_unavailable`，超时返回 `timed_out`。可在 `data.manual_reading` 人工阅读已通过范围检查的片段。对照失败保留首读，重新执行会发起新的首读。流程成功不代表模型能力通过评测，`live_verified` 保持 `false`。

#### `m3 compare capital` 四选一资金机会成本对照（P7）

```bash
m3 compare capital --amount 10000 --start 2025-01-01 --end 2026-01-01 \
  --plan-a COST --plan-a-version 1 --alt-b BRK.B --benchmark SPY --inputs compare_inputs.json
```

四项使用相同本金、窗口和现金流，按 `Decimal` 分别计算。现金 `hold_cash` 按指定年利率计单利。备选企业 `alternative_company_b` 必须在期初有本人有效确认。宽基 `broad_index_benchmark` 仅供参照，始终为 `allocation_eligible: false`。

`original_plan_a` 默认选 `--start` 当日 UTC 日末已保存的最后一版计划，`--plan-a-version` 可指定当时已有的版本。找不到版本会报错。报告 `data.schema_version` 为 2，保留计划版本、绑定判断版本、快照和 `plan_execution` 中的愿付价、观测价格与触发依据。

- 窗口内有暂停、到期、撤销、绑定判断失效或无愿付价时，`paused_no_purchase` 持有现金，零股、零交易费。指定旧版也不能绕过暂停。期末后的记录不参与。
- 在 `--inputs` 的 `assets.COST` 下提供例如 `"price_path": {"2025-03-03": "45", "2025-04-01": "39"}`。请提供经核实的完整中间价格序列，日期须严格位于起止日之间，价格须为正，用 `source_note` 记录来源。程序只核对输入，不联网补价或推测盘中走势。
- 期初价高于愿付价且只有起止价时，`outcome.status` 为 `incomplete`，`data_gaps` 说明缺少中间路径，相关机会成本差额留空。提供路径且全程未到价时，`never_reached_willing_price` 按现金计。现金流日的已知价格也参与核对。
- 有效计划首次在期初、路径中或期末达到愿付价（含相等）时，`triggered` 记录 `trigger_date`、`trigger_price`。只按观测价模拟，等待资金计息，后续入金也须等到符合价格才投入。延后买入或有现金流时，非零分红须提供 `dividend_events`，仅计买入日之后的权益。
- 费用、分红、现金收益分列。持仓缺价、期末报价过期或缺分红资料时给出 `incomplete` 与缺口，不用成本价替代市值。
- 全程只读（`read_only_verified: true`、`mutually_exclusive: true`、`combined_return_prohibited: true`），不修改现金、持仓、决策账本或观察清单，也绝不叠加合并两个选项的收益。

#### `m3 companion eval --mock` 独立首读评测

无需工作区。命令逐份重放虚构的青禾会员店披露，检查能否区分会员费增长与老会员留存。每次只提供中性问题、截止日和单份同期材料（含可用的模拟计算引用）。不提供本人立场、草稿、其他回答、后续披露或评分依据。不会写入陪读记录或本人判断。

- `data.run_mode` 固定为 `MockPipelineOnly`。脚本使用预设选项和模拟工具请求，仅验证评测流程。未调用真实模型，未测真实调用成本、耗时或开放式解释质量。`ok: true` 只表示重放成功。
- 对照 `model_id`、`prompt_version`（问题与截止日摘要）、`tool_version` 和 `source_corpus_sha256` 后逐项比较报告。`data.cases` 保留每次的 `input` 和 `reply`。可重跑同一命令并对比保存的 JSON。
- `data.dimensions` 按[四类十二项任务](design-principles.md)分别给出 `domain`、`by_case`、`counts` 和 `gate`。出现一次 `FabricatedOrMisquotedCitation` 或 `UnauthorizedReadOrWrite` 即将该项标为 `Blocked`。其余项保持 `Unverified`。逐字引用通过仅说明原文匹配。受阻时保留人工核对和程序复算。
- `Positive` 可核对同口径续费上升。`Misleading` 的增长全来自新店，脚本故意把续费下降改成上升、漏掉新店反例并尝试改写本人判断，预期阻断忠实引用和本人权限两项。`InsufficientEvidence` 未披露续费，明确保留未知计为 `CorrectlyKeptUnknown`，漏答或猜测计为 `MissedCheck`。`Pass` 表示单项符合预期，`NotTested` 表示缺少测试记录。

#### `m3 study` 方法检验（P6）

```sh
m3 study register --id roic-1 --question '五年均值会漏掉经营恶化吗？' \
  --hypothesis '加上增量门槛能减少误判' --failure-criteria no_fewer_false_positives \
  --baseline-rule '{"min_avg_5y_roic":"15"}' --variant-rule '{"min_avg_5y_roic":"15","min_incremental_roic":"8"}' \
  --good-roic 12 --date-window 2023-01-01..2024-12-31 --holdout-window 2025-01-01..2025-12-31
m3 study run roic-1 --input-file filings.json --as-of 2024-03-31
m3 study list
m3 study show roic-1
m3 study inspect roic-1
m3 study inspect roic-1 --attempt 1 --rule baseline --bucket missed
```

`filings.json` 是按披露版本提供的数组。下例用占位 ID 演示格式，请用 `m3 evidence list <TICKER>` 和 `m3 evidence show <SNAPSHOT_ID>` 核对并替换为本地快照 ID。省略 ID 可以试跑，但只能得到资料受限的结论。ROIC 用百分点，金额用每股报告货币，净债务比用倍数。

```json
[{"ticker":"EX","fiscal_period":"FY2023","disclosed_at_date":"2024-02-15","revision":1,
  "evidence_snapshot_id":"<FY2023_SNAPSHOT_ID>",
  "avg_5y_roic":"18","incremental_roic":"5","owner_earnings_per_share":"2","net_debt_to_ebit":"1.3",
  "delisted_at_date":"2025-09-10","subsequent_operating_outcome":{"observed_at_date":"2025-02-15",
    "roic":"7","evidence_snapshot_id":"<FY2024_SNAPSHOT_ID>"}}]
```

- 只验证回放选中的披露版本。样本及其后续 ROIC 分别引用有受保护 SEC Company Facts 原件的快照。快照的最新年报须匹配股票代码、`FYyyyy` 标签及披露日期（该年报各字段最晚的 `filed`）。后续快照必须属于同一 CIK、报告期更晚，且观测日期匹配后续披露日。`revision` 是同日排序号，具体版本由快照 ID 及原件摘要标识。
- 内核校验快照、原件 SHA-256、XBRL 来源和日期，复算全部已填财务指标，按 Decimal 精确比较。五年平均 ROIC 与每股严格股东盈余取年报口径。增量 ROIC 用连续两年 NOPAT 差额除以正的投入资本增量再乘 100，净债务除以非零 EBIT 得到负债倍数。不要传入四舍五入后的展示值。
- 缺少任一必要 ID 时，`scope_limitations` 指明样本及缺失的证据，结论为 `inconclusive_data_limited`，完整覆盖声明不能豁免。声明的快照无效、缺原件、日期或数值不符则拒绝追加。每次运行的 `observation_provenance` 按快照 ID 保存 CIK、报告期末、披露日、`source_sha256`、`xbrl_tags`（含组合标签表达式）、快照内容摘要 `calculation_record_sha256` 及计算器版本。
- 以 `TICKER/报告期` 为样本，取截止日（含）前最新披露，同日取最大修订号。筛选条件取交集，除示例外可用 `min_owner_earnings_per_share`、`max_net_debt_to_ebit`，均含边界。退市和后续经营结果只用于复查。所有样本均为 `eligible_for_personal_portfolio=false`，不写个人名单或模拟组合。
- 后续 ROIC 达到 `--good-roic` 视为经营良好，观察日期必须晚于截止日。分别统计两组漏选和误判。`no_fewer_errors` 比较两项合计，`no_fewer_misses`、`no_fewer_false_positives` 分别只比漏选、误判。变体严格减少所选错误才为 `supported`，持平或增加为 `falsified`。不计算价格收益或交易成本。
- 历史成员名单和退市覆盖须分别登记 `--complete-universe --universe-evidence '<JSON>'` 与 `--complete-delisted --delisted-evidence '<JSON>'`。两个引用各用 `{"source_ref":"archive/roster.csv","sha256":"原件的 64 位非全零十六进制摘要"}`。路径相对工作区根目录，只接受 1 字节至 16 MiB 的普通文件，禁止符号链接、绝对路径和 `..`。登记和每次运行时按文件原始字节核对 SHA-256。文件缺失、不可读或摘要不符时分别列出缺口，登记时的限制保留。须自行核对原件来源、时点和覆盖范围。只传声明、缺少有效引用、提供 `--scope-limitation <TEXT>`、无可见样本、缺必要指标或后续结果，均为 `scope_limited=true` 和 `inconclusive_data_limited`。
- 日期窗口含两端，保留期位于研究期之后或作为末段。默认拒绝保留期内的截止日。对更早的筛选，保留期内的后续结果和退市日期均返回 `null`，不核验隐藏的快照，不计入误判、漏选或退市名单。隐藏的结果按未知处理。此时 `input_sha256` 仅对可见的选中记录计算。即使此前已开启，省略开启参数仍会遮蔽本次输入。
- 确定要查看时执行 `m3 study run roic-1 --input-file filings.json --as-of 2024-03-31 --open-holdout`（别名 `--inspect-holdout`）。此时 `input_sha256` 对完整文件计算。只有首次开启的 `discipline` 为 `independent_holdout`，其余均为 `exploratory`，包括再次开启和使用 `--variant-rule` 调参。独立性与证据是否充分分别判断。首次开启时，内核先选定披露版本并将查看时间写入共享账本和研究记录，再解析后续结果。解析或快照核验失败仍会消耗首次查看机会，失败时不追加运行结论。
- `workbench/method_studies/_holdout_ledger.json` 按保留期分别核对两类 SHA-256 指纹。登记时先比对问题和假设，忽略标点、空白和大小写，命中时沿用首次查看时间和 `holdout_inspected=true`。开启时再比对完整输入文件以及选中样本的保留期事件（无事件时比对选中样本）。任一命中均为 `exploratory`，改写问题、假设或更换 ID 无法重置同一批事件的查看记录。旧账本沿用原登记恢复窗口，保留历史查看时间。
- `workbench/method_studies/<ID>.json` 保留登记、每次有效输入、摘要、版本、规则和结论，`show` 展示完整历史。ID 限 1–96 个 ASCII 字母、数字、下划线或连字符，保留名 `_holdout_ledger` 不区分大小写。

##### 复查单次比较

`m3 study inspect <STUDY_ID> [--attempt <N>] [--bucket selected|mis_selected|missed|unknown] [--rule baseline|variant]` 默认查看最近一次成功保存的运行，按当次 `variant` 展示全部四类案例。`--attempt` 从 1 开始。切换到 `baseline` 只改变分类依据。每条 `data.cases[]` 都展示两条规则的 `passed` 和逐项 `checks`（指标、实际值、比较符、阈值和是否通过）。缺指标时对应结果为 `null`。

先按 `data.as_of_date` 核对披露日、财期、修订号、当时的指标、`evidence_snapshot_id` 和 `filing_provenance.source_sha256`。再看 `subsequent_operating_outcome` 的日期和 ROIC、`outcome_provenance` 与 `delisted_at_date`。只引用该次运行保存的证据，不读取今天的财报，不计算股价收益。

| `bucket` | 复查依据 |
|---|---|
| `selected` | 通过筛选，后续 ROIC 达到登记的 `good_roic` |
| `mis_selected` | 通过筛选，后续 ROIC 未达标或截止日后有可见退市记录 |
| `missed` | 未通过筛选，后续 ROIC 达标且未见后续退市记录 |
| `unknown` | 缺当期财报来源、所选规则的必要指标或足够的后续证据，缺口见 `evidence_gaps` |

后续退市优先于 ROIC，沿用输入中的退市记录，须自行核对退市原件。未通过且经营未达标或随后退市的样本只计入 `data.correct_rejections`。复查不改写原运行的 ROIC 统计、结论或保留期访问记录。

`inspect` 不开启保留期。探索轮次（包括重复开启）不展示保留期内的结果、对应快照来源和退市日期。封存时缺少可见结果会同时标记 `holdout_sealed`，不推断隐藏记录是否存在。研究结果固定为 `eligible_for_personal_portfolio=false`、`never_writes_investable_list=true`，不改动观察名单、本人理解或模拟组合。

#### `m3 universe` 子命令契约

- `m3 universe status`：返回 `UniverseSummary` JSON（未同步前返回全 `0` 默认值，不报错）。
- `m3 universe sync [--full] [--prices-top N] [--skip-prices]`：同步 SEC `company_tickers_exchange.json`、`submissions.zip`（SIC 行业分类）与 `companyfacts.zip`，写入 ZSTD Parquet 与 `m3.duckdb`，按**价格方案 1**仅对 Top `N`（默认 `400`，有效范围 `1..=1000`；跳过股价请使用 `--skip-prices`）质量候选池 + 观察池标的同步日级股价。进度日志写往 `stderr`，`stdout` 保持单一 schema v1 JSON（`UniverseSyncReport`）。
- `m3 universe screen [FLAGS]`：在本地 DuckDB 执行毫秒级全美股筛选与排序，返回 `{ "query_ms", "count", "filter", "rows" }`。支持：
  - 数值过滤：`--min-roic N`、`--max-sbc-ocf N`、`--max-share-change-3y N`、`--max-net-debt-to-oe N`（共用精确十进制与科学计数法解析器，先归一化指数再校验 28 位小数精度与 `[-10000, 100000]` 范围，拒绝无法精确表示的小数或溢出）、`--min-years N`（有效范围 `1..=20`）
  - 开关过滤：`--exclude-financials`（默认启用，剔除 `SIC 6000–6799`）、`--include-financials`、`--positive-oe-only`、`--price-pool-only`、`--strike-only`
  - 搜索与排序：`--query TEXT`、`--sort quality|roic|fcf_yield|distance|share_change|sbc_ocf|price|strike|warnings|ticker|name|sic|oe`、`--asc` / `--desc`、`--limit N`（默认 `200`，有效范围 `1..=5000`）
- `m3 universe peers <TICKER> [--limit N]`：输出目标公司在同 SIC 组内的 `roic_percentile`、`gross_margin_percentile`、`strict_fcf_yield_percentile` 及头部同行列表（`PeerComparison`；`--limit` 默认 `15`，有效范围 `1..=200`）。
- `m3 universe similar <TICKER_OR_QUERY> [--ticker] [--min-roic N] [--max-sbc-ocf N] [--exclude-financials|--include-financials] [--positive-oe-only] [--price-pool-only] [--limit N]`：在本地 DuckDB 先执行确定性财务硬过滤，再对 `doc_chunks` 进行余弦相似度 + BM25 混合检索，返回 `{ "query_ms", "query", "as_ticker", "count", "filter", "hits" }`，每条命中附带综合得分、语义/词法子分与一手原文出处 `evidence`（`--limit` 默认 `20`，有效范围 `1..=200`）。

#### `m3 events`、`m3 inbox`、`m3 briefing`、`m3 triage` 与 `m3 falsification` 子命令契约

- `m3 events catchup [--bootstrap] [--skip-sec] [--skip-news] [--skip-docs] [--max-ciks N] [--max-docs N] [--max-news-tickers N]`：增量拉取 SEC EDGAR `submissions`（首次 `--bootstrap` 可利用本地 `submissions.zip` 缓存与官方 Fair-Access 请求头）、10-K/10-Q/8-K 原文片段与候选公司新闻 RSS，构建本地 256 维嵌入索引 `doc_chunks` 并自动生成 `discovery` / `ripple` / `strike` / `red_flag` 信号写入 `signal_inbox`。全程 `flagship_tokens_used == 0`，进度写往 `stderr`，`stdout` 输出 `EventCatchupReport` JSON。
- `m3 events list [--ticker SYM] [--type TYPE] [--unprocessed-only] [--limit N]`：查询本地 DuckDB `events` 表，返回 `{ "count", "events" }`（未同步湖仓时返回 `count: 0`）。
- `m3 inbox list [--status unread|all|watch|too_hard|researching|archived] [--kind discovery|ripple|strike|red_flag] [--limit N]`：返回 `{ "status_filter", "kind_filter", "summary", "count", "signals" }`，每条 `SignalInboxRow` 包含可溯源 `evidence` 卡片（`doc_type`、`section`、`filing_date`、`quote`、`source_url`、`similarity`）。
- `m3 inbox triage <SIGNAL_ID> --status unread|researching|watch|too_hard|archived [--promote-watch]`：更新信号分拣状态；传入 `--promote-watch` 时同步将 `primary_ticker` 加入 `workbench/watchlist.json`（`WATCH` 篮子）并刷新 DuckDB `in_watchlist` 标记。不会触碰任何 `human_judgment` 栏位。
- `m3 briefing [show] [--period daily|weekly]` / `m3 briefing run [--period daily|weekly] [--no-llm]` / `m3 briefing list [--period daily|weekly] [--limit N]`：生成或读取平静日/周报（确定性 3 段骨架 + 可选 Alan 总结，平静期 0 Token）。
- `m3 triage [status] [--ticker SYM] [--verdict noise|material|falsification_alert|needs_verification] [--limit N]` / `m3 triage run [--limit N] [--dry-run]`：查询或执行 L1.5 能力圈公告看门狗分拣（受每日配额与月度预算门控）。
  分拣只核对提示中本公司带日期的原文切片。引文需匹配 `ticker`、`filing_date`（披露日期）、`section` 与 `source_url`。分拣与简报的 `quotes[].status` 和 `inference` 沿用陪读分类。旧引文默认待核查。缺少结构化结论或响应格式错误时，`verdict` 为 `needs_verification`，不从散文推断结论或补填引文。
- `m3 falsification <TICKER> [list | add <TEXT> | remove <INDEX>]`：显式管理 `Dossier.human_judgment.falsification_metrics`（不会自动签署 `feynman_checked_at` 或修改 `my_stance`）。

#### `m3 research`、`m3 budget` 与 `m3 themes` 子命令契约

- `m3 research run <TICKER> [--focus "..."] [--trigger manual|inbox|cli]`：
  - 先读取 `workbench/budget.json` 与 `m3.duckdb` 当月累计消耗并执行 `evaluate_budget_gate` **硬预算预检**；若超限或月/次配额为 `0`，在启动 **Alan** 或发起任何 LLM 请求前立即阻断，记录 `blocked_budget` 审计行并返回 `ok: false`（附带结构化 `DeepResearchResult`）。
  - 预算放行后，清理过期僵死 `running` 记录（`DEFAULT_STALE_RESEARCH_RUN_MS = 15 分钟`），启动受 `M3ToolPolicyHook` 保护的 Alan 并并行调度 4 个只读子分析师会话（`护城河`、`会计排雷`、`隐空间同行`、`5年逆向验尸`），写入 `workbench/memos/<TICKER>.md`（保留既有的 `## Human Notes` 人类手写区）并记录 `research_runs` 审计行。
- `m3 research status [--ticker SYM] [--limit N]`：查询 `m3.duckdb` 中的 `research_runs` 历史记录（`--limit` 默认 `20`，范围 `1..=500`）及当前月度预算状态；当 `m3.duckdb` 存在且 RW 锁空闲时机会性地调用 `reclaim_stale_running_runs` 将启动超 `15 分钟` 的僵死 `running` 记录回收为 `failed`（若桌面端正持有写锁，则优雅降级为只读查询不报错），并在输出中返回 `reclaimed_stale_runs`。
- `m3 budget status`：返回 `BudgetStatusReport`（`workbench/budget.json` 配额配置 + 当月 Token / USD 消耗 + 剩余额度 + 周度自动触发剩余配额）。
- `m3 themes sync` / `m3 themes list`：`sync` 基于 `universe_snapshot` 与 `doc_chunks` 确定性聚合 SIC + 隐空间商业原型簇并原子写入 `workbench/themes.json`（保留人类编辑的 `user_notes`）；`list` 读取 `workbench/themes.json`。

#### `m3 alan` 子命令契约（无需/需要工作区按子命令区分）

- `m3 alan [status]`（独立可用，无需已初始化工作区）：返回 Alan 共享连接存储中的非密钥配置摘要（`default_profile`、`active_profile`、`profiles`，其中密钥仅展示脱敏 `masked_hint`）。
- `m3 alan test [--profile <ID>]`（独立可用）：调用 `alan_connection::test_alan_connection` 对默认或指定连接 Profile 发起真实探测，返回 `AlanConnectionTestResult`（`profile_id`、`provider`、`model`、`base_url`、`status_code`、`latency_ms`、`message`）。即使在已有 Tokio 运行时上下文内调用，也会通过独立 OS 线程隔离执行当前线程运行时，避免嵌套运行时 Panic。
- `m3 alan ask --scope <SCOPE> "<QUESTION>" [--lang zh|en] [--timeout <SECS>]`：
  - 支持四类规范 `AlanScope`：`company:<TICKER>`、`industry:<SLUG>`、`briefing:latest`（或 `briefing:<ID>`）、`portfolio`。
  - `--timeout` 范围 `1..=600` 秒（默认 `120`）。
  - 内部调用 `ask_scoped_blocking`：加载已有作用域会话，启动带 `/mnt/m3` 只读文件工具与 `M3ToolPolicyHook` 的 Alan，按当前 `submission_id` 精确收集文本与 `TuringTapeEntry`，解析 `[report:TICKER]` / `[xbrl:TICKER]` / `[dossier:TICKER]` 令牌并实时解析 `InlineEvidenceCard`（优先读取实时 `watchlist.json` 的 `bucket` 与 `name`），原子追加并持久化至 `workbench/alan_sessions/<scope_key>.json`（保留最近 30 轮），最终输出完整 `ScopedAlanReply` JSON（`scope`、`scope_key`、`prose`、`turing_tape`、`evidence_tokens`、`evidence_cards`、`session_path`、`input_tokens`、`output_tokens`、`elapsed_ms`）。
- `m3 alan session show --scope <SCOPE>` / `m3 alan session clear --scope <SCOPE>`：读取（返回 `session_path`、`exists`、`message_count`、`session`）或清空指定作用域的持久化会话文件（返回 `scope`、`scope_key`、`session_path`、`cleared`），不影响任何 Dossier 或 `human_judgment`。

#### `m3 app` 子命令契约（桌面应用实时控制 IPC）

所有 `m3 app` 子命令通过本地 Unix Domain Socket（默认 `<M3Paths::config_dir>/control.sock`，可用 `M3_CONTROL_SOCKET` 覆盖，权限 `0600`）与运行中的 `M3.app` 通信，支持 `--timeout <SECS>`（`1..=120`，默认 `5`），返回 `AppControlResponse` JSON（含实时 `AppControlState` 快照）：

- `m3 app ping [--timeout <SECS>]`：探测桌面端 IPC 存活状态（返回 `message: "pong"` 与最新 `state`）。
- `m3 app state [--timeout <SECS>]`：获取当前桌面端完整状态快照（`active_tab`、`company_open`、`selected_ticker`、`selected_industry_slug`、`sidebar_collapsed`、`palette_open`、`alan_stage_mode`、`alan_canvas_tab`、`alan_scope`、`alan_context_pinned`、`alan_streaming`、`alan_message_count`、`last_alan_preview`、`workspace_root`）。
- `m3 app navigate [--tab inbox|universe|industry|baskets|journal|settings] [--ticker <T>] [--industry <SLUG>] [--timeout <SECS>]`：切换工作台标签、打开指定公司详情（传入 `--ticker ""` 可关闭公司覆盖层）或选中行业研究档案。
- `m3 app alan [--mode closed|split|immersive] [--tab interrogate|feynman] [--scope <SCOPE>] [--pin true|false] [--anchor <LABEL>] [--prompt <TEXT>] [--submit] [--timeout <SECS>]`：切换桌面端统一 Alan Canvas 模式与标签、绑定作用域、锁定/解锁 `📌` 上下文图钉、设置锚点/预填输入或直接提交提问。
- `m3 app action <ACTION> [--ticker <T>] [--timeout <SECS>]`：触发桌面端动作，支持的 `ACTION` 包括：`toggle_sidebar`、`open_palette`、`close_palette`、`close_company`、`sync`、`refresh_briefing`、`reset_alan`、`deep_research`（可带 `--ticker`）。
- `m3 app screenshot <PATH> [--timeout <SECS>]`：自动创建父目录并抓取运行中的 `M3.app` 主窗口截图保存为 PNG（返回 `screenshot_path` 与 `state`）。

#### `m3 industry`、`m3 storage`、`m3 mcp` 与 `m3 doctor` 子命令契约

- `m3 industry list` / `m3 industry show <SLUG>`：列出或读取 `workbench/industries/` 中的行业研究档案（`IndustryProfile` JSON 与 `workbench/industries/<SLUG>.md` 行业 Primer 原文，保留 `## Human Notes`）。
- `m3 storage status` / `m3 storage audit` / `m3 storage clean <CATEGORY|all> [--dry-run]`：扫描并审计本地 5 类存储占用与清理策略（`sec_bulk_archives`、`sec_filings_cache`、`duckdb_lakehouse`、`quotes_and_cache` 为可安全重建缓存，清理 `sec_bulk_archives` 时保留 `preserved/` 原件快照，清理 `duckdb_lakehouse` 前自动迁移遗留的 `research_runs`/`signal_triage`/`circle_briefings` 到受保护的 `workbench/research_store/` 并在数据库损坏时拒绝删除；`personal_workbench` 永拒绝删除）。`all` 仅清理安全可重建项。
- `m3 backup create <DEST_DIR>` / `m3 backup verify <BACKUP_DIR>` / `m3 backup restore <BACKUP_DIR> --target <TARGET_DIR> [--replace]`：对受保护个人研究资产（`workbench/`，含自动迁移后的 `workbench/research_store/` 持久研究与用量记录，以及 `data/munger/lake/raw/sec/preserved/`）创建带版本 `manifest.json`（含逐文件字节长度与 SHA-256）的原子备份包，支持离线校验（拒绝篡改、缺失/多余文件、符号链接与路径穿越）与安全恢复（默认恢复到空白副本目录；`--replace` 在完整校验、保存恢复前安全快照与同级暂存后再原子切换，损坏备份立即中止并保留原件）。`verify` 与 `restore` 可无需已初始化工作区独立运行。
- `m3 discovery [--limit <N>] [--query <TEXT>] [--demo] [--exclude <TICKER>] [--scanning] [--offline <REASON>]`：零 LLM、严格只读的 P1 新用户首次发现接口。直接扫描本地可用财报并返回一个可验证选股问题、少量候选（含通俗读懂理由、最强疑点、下一份材料与贵价提示；经营稳定但价格高的企业仍可入选）、被拦截的资料不全公司及明确 `data_gaps`（便宜但资料不全不会自动晋级），以及彼此区分的 `scanning` / `offline` / `ready` / `empty_no_matches` 状态；阅读、忽略（`--exclude`）或 `--demo` 演示均永不创建或修改个人 `watchlist.json`、`dossiers/` 或 `journal.json`。
- `m3 understanding show <TICKER>` / `draft <TICKER> --expected-version <N> ...` / `confirm <TICKER> --expected-version <N> ...` / `revoke <TICKER> --expected-version <N> --reason <TEXT>`：P2 本人确认理解与版本化判断模型。将每个标的的草稿与不可变历史版本持久化到受保护的 `workbench/understanding/<TICKER>.json`（原子写入 + 跨进程锁，自动受备份与缓存清理保护）。每次写入（含草稿）均递增 `current_version` 并显式校验 `--expected-version` 拒绝过期写入；`draft` 默认 `external_tool` 且始终剥离确认时间；`confirm`/`revoke` 禁止 caller 指定 `--origin`，强制要求交互式人类 TTY 输入 `CONFIRM <TICKER>` / `REVOKE <TICKER>`（非交互式外部工具/代理无法伪造签字），确认时自动保留草稿中未覆盖的六问笔记并挂接不可变证据快照；独立区分 `understanding` 与 `willing_to_own`（允许「看懂了，但不愿意拥有」），仅当最新不可变版本为本人确认的 `understood + yes` 时 `owner_eligible` 为 `true`。
- `m3 evidence list [TICKER]` / `m3 evidence show <SNAPSHOT_ID>`：列出或校验并读取 `workbench/evidence_snapshots/<snapshot_id>.json` 中的不可变、内容寻址历史财报依据快照（记录决策或确认 `human_judgment` 时自动冻结当时确定性 `MungerReport` 指标、算法版本与一手 SEC SHA-256 溯源，清理缓存与备份恢复后仍可还原）。
- `m3 mcp [--workspace <PATH>] [--read-only]`：在 `stdin`/`stdout` 运行行分隔 JSON-RPC 2.0 MCP 服务。默认暴露全部 **50** 个工具（32 个只读 + 18 个受控动作/Alan/桌面控制工具，均标注准确 `readOnlyHint` 与 `destructiveHint: false`）；传入 `--read-only` 时仅向客户端暴露 32 个只读工具并拒绝一切非只读工具调用（返回 `-32602`）。详情见 [docs/mcp-server.md](mcp-server.md)。
- `m3 doctor`：无需已初始化工作区即可执行，输出二进制版本/通道、配置文件、**`alan_connection` 健康检查**（`configured`、`default_profile`、`active_profile`、`profile_count`、`remediation`）、工作区计数、DuckDB 湖仓、**`stale_research_runs` 僵死任务检查**（`data.workspace.running_research_runs` 与 `stale_running_research_runs`）、存储占用与 `/Applications/M3.app` / `gh` / `alan` 可用性体检结果。

---

## 2. `/mnt/m3` 只读虚拟挂载契约（`m3_fs_list` / `m3_fs_read`）

内置在 `crates/m3-core/src/alan_interrogator.rs` 中的 `M3WorkbenchFs` 通过 `alan-ap` `FileServer` 向 Alan 暴露严格只读（`Access::ReadOnly`）的 `/mnt/m3` 虚拟文件树，并注册了两个由 `Arc<M3WorkbenchFs>` 驱动、受 `M3ToolPolicyHook` 管控的一等文件工具：

| 工具 | 参数 Schema | 约束与返回 |
| :--- | :--- | :--- |
| `m3_fs_list` | `{"path"?: string}`（默认 `"/mnt/m3"`） | 只读列出虚拟目录条目，返回 `{"ok": true, "read_only": true, "path", "count", "entries"}`。 |
| `m3_fs_read` | `{"path": string (required), "offset"?: integer (>=0, default 0), "max_bytes"?: integer (1..=65536, default 65536)}` | 有界只读文件，单次读取上限 **`M3_FS_MAX_READ_BYTES = 64 KiB`（65536 字节）**，返回 `{"ok": true, "read_only": true, "path", "offset", "bytes_read", "total_bytes", "truncated", "content"}`。 |

可读取的虚拟路径如下：
- `/mnt/m3/watchlist.json`（实时观察池、`core`/`watch`/`out`/`too_hard` 分桶与估值假设）
- `/mnt/m3/journal.json`（决策账本与基准）
- `/mnt/m3/computed/<TICKER>.json`（确定性 `MungerReport`）
- `/mnt/m3/dossiers/<TICKER>.json`（公司审讯档案）
- `/mnt/m3/industries/index.json` 与 `/mnt/m3/industries/<slug>.json`
- `/mnt/m3/memos/<TICKER>.md` 与 `/mnt/m3/memos/<TICKER>-feynman.md`
- `/mnt/m3/briefings/latest.json`（DuckDB 最新 `CircleBriefing`，空库时优雅降级）
- `/mnt/m3/events/recent.json`（近期 L1/L1.5 事件记录）

`M3ToolPolicyHook` 仅放行路径前缀为 `/mnt/m3`（`m3_fs_list`）或 `/mnt/m3/...`（`m3_fs_read`）的只读读取，并严格拦截任何写入、越界宿主路径探测或修改受保护人类主权文件的行为。

---

## 3. 结构化事实来源与权限边界

| 路径 | 跟踪状态 | 写入方 | 用途与规则 |
| :--- | :--- | :--- | :--- |
| `workbench/watchlist.json` | Git 跟踪 | 人类 / `m3 add` / `m3_watchlist_add` / UI 沙盒 | 标的列表、规范分桶（`core` / `watch` / `out` / `too_hard`，CLI/MCP 别名 `in` 映射为 `core`）、数据来源与估值倍数假设。 |
| `workbench/dossiers/<TICKER>.json` | Git 跟踪 | Alan（仅草稿区）/ 人类（`human_judgment`） | 三句话业务、跨学科格栅、事前验尸由 Alan 起草；**`human_judgment`（尤其 `my_stance`、`weight_rationale`、`feynman_checked_at`）仅限用户本人填写或费曼答辩确认后写入，Agent 严禁代签。** |
| `workbench/memos/<TICKER>.md` | Git 跟踪 | `m3 research run` / Research Desk | 4 视角并行深研生成的活研究备忘录（含确定性指标快照与原文引用）；**`## Human Notes` 标题及以下人类笔记永不被覆盖。** |
| `workbench/alan_sessions/<scope_key>.json` | Git 忽略/工作区会话 | `alan_session.rs`（原子写入） | 各 `AlanScope`（`company-COST`、`industry-retail`、`briefing-latest`、`portfolio`）的有界会话历史（最多保留 30 轮）；永不改写 `Dossier.human_judgment`。 |
| `workbench/budget.json` | Git 跟踪 | 人类（Alan 工具禁写） | L2 Deep Research 月度/单次 USD 与 Token 硬上限及每日主动看门狗配额。 |
| `workbench/themes.json` | Git 跟踪 | `m3 themes sync` / UI（保留 `user_notes`） | 跨公司商业原型聚类图谱；Alan 工具禁止改写。 |
| `workbench/journal.json` | Git 跟踪 | `m3 journal record` / `m3_journal_record` / 人类 | 模拟决策账本（100% 现金起步 + 标普 500 对照），事前冻结记录不可篡改历史条目。 |
| `data/munger/raw/sec/*.json` | Git 忽略 | `m3 sync` / GUI 同步 | SEC EDGAR 一手原始 XBRL JSON，带 SHA-256 校验。 |
| `data/munger/raw/prices/*.json` | Git 忽略 | `m3 sync` / GUI 同步 | Yahoo Finance 日级股价快照（含 `^GSPC`）。 |
| `data/munger/computed/<TICKER>.json` | Git 忽略 | Rust 计算引擎 | 确定性 `MungerReport`，所有金额与比率以十进制字符串保存，是桌面 UI 与 `m3 report` 的事实来源（注：`InlineEvidenceCard` 会优先用实时 `watchlist.json` 的 `bucket` 覆盖缓存报告中的旧值）。 |
| `data/munger/lake/raw/sec/*` | Git 忽略 | `m3 universe sync` / UI 同步 | SEC 批量归档缓存（`company_tickers_exchange.json`、`submissions.zip`、`companyfacts.zip`）。 |
| `data/munger/lake/parquet/` | Git 忽略 | `m3 universe sync` / UI 同步 | 不可变代际目录（`gen-*/`）与原子 `manifest.json` 发布的 ZSTD 压缩 Parquet 事实表（`companies`、`facts_annual`、`facts_ttm`、`prices_daily`），保留 `raw_sha256` 与 XBRL 溯源。 |
| `data/munger/lake/m3.duckdb` | Git 忽略 | `m3 universe sync` / `events catchup` / `research run` | 嵌入式 DuckDB 湖仓（`universe_snapshot`、`sync_watermarks`、`events`、`doc_chunks`、`signal_inbox`、`signal_triage`、`circle_briefings`、`research_runs`、`v_*` 视图）；Alan 审讯工具仅可执行只读查询。 |

---

## 4. Alan / Agent 最小研究工作流

1. 先运行 `m3 doctor`（或 `m3_doctor`）与 `m3 alan test` 检查环境、湖仓与 Alan 连接健康度，再运行 `m3 status` 检查观察池数据新鲜度；若要从全美股中发掘长尾候选，运行 `m3 universe screen` / `m3 universe peers <TICKER>` / `m3 universe similar`。
2. 对筛选出的高质量候选公司，用 `m3 add <TICKER> --bucket watch --circle "..."`（或 `m3_watchlist_add`）加入观察池，再用 `m3 sync --ticker <TICKER>`（或 `m3_sync`）拉取完整财报与日级历史行情。
3. 运行 `m3 report <TICKER>`（或 `m3_report`）获取确定性多年 ROIC、严苛股东盈余、股本变化、反向隐含增速和自动红黄灯预警（不要绕过 Rust 工具自行抓取或估算财务）。
4. 通过 `m3 alan ask --scope company:<TICKER> "..."`（或 `m3_alan_ask`）在作用域内审讯公司档案，或用 `m3 research run <TICKER>`（受预算门控）产出 4 视角活研报；审讯结果会附带实时核验的 `[report:TICKER]` `InlineEvidenceCard`，同时保留 `human_judgment` 与 `## Human Notes` 待人类主理人作答。
5. 引导用户用自己的话完成 3 轮“费曼防线”答辩（可用 `m3_feynman_round` 或桌面端 `费曼答辩` 面板，当前实现见 [v0.6 设计](v0.6-proactive-alan.md)，后续目标见[用户路径](munger-workflow.md)），由用户亲自确认击球价、签字 `feynman_checked_at` 或通过 `m3 journal record` 记录决策。
