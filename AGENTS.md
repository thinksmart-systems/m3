# AGENTS.md — 协作与工程约束

## 0. 组织级工作流与桌面技能（必读路由）

本仓库遵循 ThinkSmart Systems 统一工程规范，通用流程不在此重复展开，请按当前阶段按需加载以下组织级 skill：

- **`thinksmart-workflow`**（`~/.agents/skills/thinksmart-workflow/SKILL.md`）：分支/Worktree 生命周期、PR 与 Squash Merge、7 层验证阶梯、Change Impact Gate、`Operated runtime:` 声明、Rust 护栏（lints/ratchets/property/fuzz/mutation/formal）与 OpenSpec 协作纪律。
- **`nsh-desktop`**（`~/.agents/skills/nsh-desktop/SKILL.md`）：Longbridge NSH `0.8.0` + `nsh-ui-sdk` 桌面架构与测试规范（core 零 UI 隔离、macOS/ObjC FFI 隔离、薄视图层、原子持久化、headless/实窗验证）。

## 1. 项目阶段与定位

Project M3 当前处于 **`v0.6.5` 统一 Alan 芒格价值研究工作台已交付，迈向 `v0.7 → v1.0` 自主投研与受控程序化交易闭环** 的演进阶段。桌面界面使用 Longbridge NSH `0.8.0` + `nsh-ui-sdk`（`apps/m3-nsh`），确定性内核位于 `crates/m3-core`（macOS 主力 + iOS-ready `M3Paths` 抽象，零 UI 框架依赖），命令行入口位于 `crates/m3-cli`（`m3`）。

- 先读 [README.md](README.md)、[ROADMAP.md](ROADMAP.md)、[CONTEXT.md](CONTEXT.md)、[docs/architecture.md](docs/architecture.md)、[docs/v2-architecture.md](docs/v2-architecture.md) 与 [docs/munger-workflow.md](docs/munger-workflow.md)。
- 区分已核验的一手财报事实（`data/munger/`）、AI 跨学科草稿（`dossier.draft_source`）、用户确认的判断（`dossier.human_judgment`）与决策账本记录（`workbench/journal.json`）。
- 原量化原型 `spikes/nautilus-trend/` 与 `docs/research/*` 作为**已归档的否定证据**完整保留，不再继续开发、修改或启动 `m3-paper`。
- 当前已交付基线（`v0.6.5`）仅运行本地研究与模拟决策账本（`PAPER RESEARCH`），**不连接券商或发起真实交易**；后续 `v0.7 → v1.0` 演进路线见 [ROADMAP.md](ROADMAP.md)。

## 2. 算术与 LLM 严格隔离（核心原则）

- **财务算术零 LLM 原则**：营收、毛利、EBIT、OCF、CapEx、SBC、回购、债务、股本、ROIC、严苛股东盈余、隐含增速、击球价等全部数值计算，必须由确定性 Rust 代码使用 `rust_decimal` 直接从一手官方财报数据（如 SEC EDGAR Company Facts XBRL）解析并计算，保留源数据 SHA-256 与 XBRL 标签溯源。**禁止让 LLM 估算、补全或口算财务报表数字。**
- **Alan / Agent 的职责边界**：LLM 仅读取 Rust 生成的结构化 `MungerReport` 与官方原文（10-K 业务描述、财报电话会记录），执行[芒格审讯工作流](docs/munger-workflow.md)（能力圈三句话过滤、跨学科格栅透视、5 年逆向事前验尸、管理层避重就轻检测）。**禁止输出“建议买入/卖出”或替用户给出仓位指令。**
- **人类主权与费曼防线**：`workbench/dossiers/*.json` 中的 `human_judgment`（`my_stance`、`weight_rationale`、`falsification_metrics`、`feynman_checked_at`）只能由用户本人填写或在与用户费曼问答通过后由用户确认写入；**Agent 不得替用户伪造或代填人类判断。**

## 3. M3 工程约束

桌面分层、零 UI 隔离、ObjC FFI 隔离与原子持久化遵循 **`nsh-desktop`**（桌面平台桥接隔离在 `apps/m3-nsh/src/platform_desktop.rs`）。在此基础上，M3 额外强制：

- 复用已有稳定 crate（`rust_decimal`、`serde`、`serde_json`、`sha2`、`reqwest`），所有金额、价格、股本、比率及估值计算使用 `rust_decimal::Decimal`；统计辅助的精度/舍入边界必须显式文档化。
- 生产执行链路禁止 `unwrap()` / `expect()`（由 workspace lint 强制）；网络请求（SEC EDGAR / Yahoo Finance）必须设置明确超时、Fair Access `User-Agent` 与请求节流，失败时保留既有本地缓存并输出可诊断错误，不得写入空值覆盖历史快照。
- 新增非平凡解析与计算逻辑必须附带单元测试，关键财报计算须经 `scripts/verify-xbrl-decimal.py`（Python `Decimal`）与一手原始 XBRL 数据核对一致。

## 4. 数据合规、密钥与分阶段交易安全门控

- 密钥不得进入源码、日志或版本库；保持 `.gitignore` 对 `data/`、`.env`、密钥和日志的隔离。
- 遵守外部数据源访问条款与 Fair Access 频率限制（SEC EDGAR 请求须带合规 `User-Agent` 并限制并发与频率；遇到 403/429/451 不绕过限制，如实诊断报错）。
- **分阶段交易安全门控（Staged Safety Gate）**：
  - `v0.4.x – v0.6.5`：仅限研究与模拟账本（`PAPER RESEARCH`），严禁引入券商密钥或实盘下单。
  - `v0.7`：落地策略引擎、基于本地湖仓的防前视回测与零门槛内置 `Paper Broker`。
  - `v0.8 – v1.0`：按 [ROADMAP.md](ROADMAP.md) 接入可选 `BrokerAdapter`（Longbridge / Alpaca）及自主组合管理，所有订单意图必须经过硬编码的确定性 Rust `RiskEngine`（资金池上限、单标上限、禁用裸杠杆、限价保护带、回撤熔断、审计账本、一键 Kill Switch），且必须以人类明确授权的 Mandate 与通过风控门禁测试为前提。

## 5. 决策记录不变性

- 研究中发现的否定结果、`Too Hard` 拒绝案例与预设决策账本均永久保留，不得为美化记录而事后删改。

## 6. M3 专属门禁与验证命令

完整验证阶梯、Change Impact Gate 流程与 `Operated runtime:` 报告规范见 **`thinksmart-workflow`**。本仓库对应的 `just` 入口与 M3 专属棘轮参数：

- **常用门禁**：`just quality`（`fmt-check` + `lint` + `source-size` + `arch` + `governance-test`）、`just check`（含 `scripts/verify-xbrl-decimal.py`）、`just test`、`just deny`、`just unused-deps`、`just formal-check`（`formal/risk_engine.qnt` 与 `formal/backtest_pit.qnt`）。
- **源文件体量棘轮**：`scripts/check-rust-source-size.sh` 限制新增 `.rs` ≤ `1,500` 行；`scripts/rust-source-size-baseline.txt` 只允许缩减。
- **Crate DAG 与安全门控棘轮**：`scripts/check-rust-architecture.sh` + `scripts/rust-dependency-baseline.txt` 强制 `m3-core` 零 UI/`nsh` 依赖、`m3-cli` 仅依赖 `m3-core`，以及全 workspace 零券商 SDK 依赖（Staged Safety Gate）。
- 保持 `CLAUDE.md` 为指向 `AGENTS.md` 的符号链接。
