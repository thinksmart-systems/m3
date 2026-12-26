# AGENTS.md — 协作与工程约束

## 0. 贡献者基线与组织级技能（单仓自足）

本仓库对独立 clone 保持自足（所有门禁均可由 `just --list` 发现）：

- 始终在独立分支/worktree 开发（禁止直推 `main`），保持小粒度单目标 PR（目标 `<400 LOC`），推送前运行 `just quality`、`just check` 与 `just test`。
- 测试坚持行为驱动（避免凑数单测），单元测试默认 mock 付费 LLM/外部 API；PR 描述与完工汇报必须列清已检查项、未检查项、残余风险与显式 `Operated runtime:`。
- 维护者若安装了可选的组织级 `thinksmart-systems/skills`，同时按需加载 **`tm`**（完整生命周期/7 层验证/Rust 护栏）与 **`nsh-desktop`**（NSH `0.10.0` + `nsh-ui-sdk` 桌面架构与无头测试规范）。

## 1. 项目阶段与定位

M3 是芒格价值研究工作台。桌面使用 Longbridge NSH `0.10.0` 与 `nsh-ui-sdk`（`apps/m3-nsh`），确定性内核位于 `crates/m3-core`，CLI 和 MCP 位于 `crates/m3-cli`。

- 涉及产品取舍或研究能力变更时，按[核心设计原则](docs/design-principles.md)说明要改善的判断、失败时的退路和复查依据。
- 先读 [README.md](README.md)、[ROADMAP.md](ROADMAP.md)、[CONTEXT.md](CONTEXT.md)、[docs/architecture.md](docs/architecture.md) 与 [docs/munger-workflow.md](docs/munger-workflow.md)。
- 区分已核验的一手财报事实（`data/munger/`）、AI 跨学科草稿（`dossier.draft_source`）、用户确认的判断（`dossier.human_judgment`）与决策账本记录（`workbench/journal.json`）。
- 原量化原型 `spikes/nautilus-trend/` 与 `docs/research/*` 作为**已归档的否定证据**完整保留，不再继续开发、修改或启动 `m3-paper`。
- 当前仅支持本地研究和模拟决定。路线图中的 P0–P8 是待验收的设计。具体交付以代码、测试及验收证据为准。旧版湖仓背景见 [docs/v2-architecture.md](docs/v2-architecture.md)。

## 2. 算术与 LLM 严格隔离（核心原则）

- **财务算术零 LLM 原则**：营收、毛利、EBIT、OCF、CapEx、SBC、回购、债务、股本、ROIC、严苛股东盈余、隐含增速、击球价等全部数值计算，必须由确定性 Rust 代码使用 `rust_decimal` 直接从一手官方财报数据（如 SEC EDGAR Company Facts XBRL）解析并计算，保留源数据 SHA-256 与 XBRL 标签溯源。**禁止让 LLM 估算、补全或口算财务报表数字。**
- **Alan / Agent** 只能在获准资料内解释生意、比较同行、查找反例和提出问题。遵循[陪读与复查流程](docs/munger-workflow.md)。禁止给出买卖建议或替用户下达仓位指令。
- **本人确认**：`human_judgment` 的 `my_stance`、`weight_rationale`、`falsification_metrics`、`feynman_checked_at` 和个人笔记只由本人填写或明确确认。禁止代填、伪造或把旧确认套在新内容上。已读、关注、答辩轮数和旧 `IN` 标签均不能替代本人确认。

## 3. M3 工程约束

桌面分层、零 UI 隔离、ObjC FFI 隔离与原子持久化遵循 **`nsh-desktop`**（桌面平台桥接隔离在 `apps/m3-nsh/src/platform_desktop.rs`）。在此基础上，M3 额外强制：

- 复用已有稳定 crate（`rust_decimal`、`serde`、`serde_json`、`sha2`、`reqwest`），所有金额、价格、股本、比率及估值计算使用 `rust_decimal::Decimal`；统计辅助的精度/舍入边界必须显式文档化。
- 生产执行链路禁止 `unwrap()` / `expect()`（由 workspace lint 强制）；网络请求（SEC EDGAR / Yahoo Finance）必须设置明确超时、Fair Access `User-Agent` 与请求节流，失败时保留既有本地缓存并输出可诊断错误，不得写入空值覆盖历史快照。
- 新增非平凡解析与计算逻辑必须附带单元测试，关键财报计算须经 `scripts/verify-xbrl-decimal.py`（Python `Decimal`）与一手原始 XBRL 数据核对一致。

## 4. 数据合规、密钥与分阶段交易安全门控

- 密钥不得进入源码、日志或版本库；保持 `.gitignore` 对 `data/`、`.env`、密钥和日志的隔离。
- 遵守外部数据源访问条款与 Fair Access 频率限制（SEC EDGAR 请求须带合规 `User-Agent` 并限制并发与频率；遇到 403/429/451 不绕过限制，如实诊断报错）。
- **交易边界**：当前与[路线图](ROADMAP.md)全部阶段只允许研究与模拟。禁止引入券商 SDK、交易密钥或实盘下单。个人组合只允许本人确认看懂且愿意拥有的标的。研究样本、AI 输出和模拟成绩不得直接取得投资资格。
- 未来若另行设计实盘，每笔真实买卖均须本人单独确认和独立的确定性 Rust 风控，保留资金与单标限额、禁用裸杠杆、限价保护、回撤熔断、审计和一键停止。任何一次授权都不能代替后续确认。

## 5. 决策记录不变性

- 研究中发现的否定结果、`Too Hard` 拒绝案例与预设决策账本均永久保留，不得为美化记录而事后删改。

## 6. M3 专属门禁与验证命令

完整验证阶梯、Change Impact Gate 流程与 `Operated runtime:` 报告规范见 **`tm`**。本仓库对应的 `just` 入口与 M3 专属棘轮参数：

- **常用门禁**：`just quality`（`fmt-check` + `lint` + `source-size` + `arch` + `governance-test`）、`just check`（含 `scripts/verify-xbrl-decimal.py`）、`just test`、`just deny`、`just unused-deps`、`just formal-check`（`formal/` 下模型的类型检查、固定轨迹和有界模拟）。
- **源文件体量棘轮**：`scripts/check-rust-source-size.sh` 限制新增 `.rs` ≤ `1,500` 行；`scripts/rust-source-size-baseline.txt` 只允许缩减。
- **Crate DAG 与安全门控棘轮**：`scripts/check-rust-architecture.sh` + `scripts/rust-dependency-baseline.txt` 强制 `m3-core` 零 UI/`nsh` 依赖、`m3-cli` 仅依赖 `m3-core` 与纯 Rust `nsh-ui-agent`（零 UI/`nsh-core` 依赖），以及全 workspace 零券商 SDK 依赖（Staged Safety Gate）。
- 保持 `CLAUDE.md` 为指向 `AGENTS.md` 的符号链接。
