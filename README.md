<p align="center">
  <img src="desktop/src-tauri/icons/icon.png" width="88" height="88" alt="BlockCell">
</p>

<h1 align="center">BlockCell</h1>

<p align="center"><strong>在自己的电脑或服务器上，运行一支 AI 智能体团队。</strong></p>

<p align="center">
  <a href="README.en.md">English</a> ·
  官网：<a href="https://blockcell.dev">https://blockcell.dev</a> ·
  <a href="#快速开始">快速开始</a> ·
  <a href="#desktop-插件开发">插件开发</a> ·
  <a href="docs/00_index.md">开发者文档</a> ·
  <a href="https://github.com/blockcell-labs/blockcell/releases/latest">下载</a>
</p>

<p align="center">
  <a href="RELEASE_NOTES_v0.2.0.md">v0.2.0 发布说明与升级指南</a> · Rust · <a href="LICENSE">MIT</a>
</p>

BlockCell 能在你授权的项目中读写代码、运行测试，也能分析表格、操作浏览器，或按计划把报告发到邮箱。你选择模型和工作目录，决定哪些操作需要先确认。

**Desktop、WebUI V2 和 CLI 共用同一套 Rust 运行时。** 你可以在桌面审阅文件变更，在终端把任务写进脚本，或通过**手机浏览器**查看远端机器上的工作进度。

![BlockCell Desktop 深色工作台：对话中的交互式图表对比两周的每日订单量](screenshot/desktop-zh.png)

*Desktop · 用示例订单数据对比两周走势。点击「本周」或「上周」切换数据系列，打开「查看明细」核对每天的数值。*

## 快速开始

### 1. 选择 Desktop 或 CLI

从 [GitHub Releases](https://github.com/blockcell-labs/blockcell/releases) 下载一个适合你的包，用同一版本的 `checksums.txt` 核对 SHA-256。Desktop 自带网关，**不需要另装 CLI**。

| 平台 | Desktop · `blockcell-desktop-…` | CLI · `blockcell-v…` |
| --- | --- | --- |
| macOS · Apple Silicon (`arm64`) / Intel (`amd64`) | `.dmg` | `.tar.gz` |
| Linux · x86_64 | `.deb` / `.AppImage` | `.tar.gz` |
| Windows · x86_64 | `.exe` 免安装版 / `.msi` 安装版 | `.zip` |

**Windows 单文件版**（v0.2.0 之后的版本）：下载 `blockcell-desktop-…-windows-amd64.exe`，可改名为 `BlockCell.exe`。双击打开桌面，或在 PowerShell 运行 `.\BlockCell.exe status`、`.\BlockCell.exe agent`。无需另外下载或解压 `blockcell.exe`。桌面界面依赖 WebView2；缺少运行时可选 MSI。配置与会话保存在 `%USERPROFILE%\.blockcell`，不会随 EXE 一起复制。升级请退出应用后更换 Desktop EXE 或安装新版 MSI，不要使用 CLI 的 `upgrade`。

**Desktop**：未配置模型时，首次启动会打开配置向导。默认可直接填写 OpenAI 兼容接口的 API 地址、API Key 和模型 ID，也可选择官方供应商或本地模型。点击「测试连接并开始使用」会发出一条可能计费的短请求，成功后自动保存并重启本地网关。跳过后可从会话首页「配置模型」重新打开。macOS 和 Windows 支持对话开发插件。普通项目文件夹授权仍仅支持 macOS。

**CLI**：解压后运行 `blockcell setup`。macOS 和 Linux 用户也可以先查看[安装脚本](install.sh)，再执行以下命令。开发者可直接[从源码构建](#从源码构建)。

```bash
curl -fsSL https://raw.githubusercontent.com/blockcell-labs/blockcell/main/install.sh | sh
export PATH="$HOME/.local/bin:$PATH"
blockcell --version
blockcell setup
```

向导会在 `~/.blockcell/` 下初始化工作区，并将模型配置写入 `config.json5`。第一次使用只需配置一个模型，可以跳过消息渠道。支持 DeepSeek、Anthropic、OpenAI 兼容接口和本地 Ollama 等，详见[模型与代理配置](docs/18_proxy_and_provider_config.md)。

### 2. 验证模型连接

在 Desktop 新会话里发送下面的订单问题，或在终端运行：

```bash
blockcell agent -m "上周有 930 笔订单，本周有 1185 笔。算出新增订单数和增长率，列出计算过程。"
```

预期结果是新增 **255 笔**，增长约 **27.4%**。不带 `-m` 运行 `blockcell agent` 即可连续对话。遇到连接问题时，先运行 `blockcell doctor` 检查环境。

### 3. 选择日常使用的入口

| 入口 | 如何启动 | 适合做什么 |
| --- | --- | --- |
| [Desktop](desktop/README.md) | 打开 BlockCell 桌面应用 | 查看运行轨迹、核对用量、预览文件、管理模型 |
| [WebUI V2](webui-v2/README.md) | 运行 `blockcell gateway`，或在 Desktop 开启「设置 → Web 远程访问」 | 从浏览器或手机查找会话、处理审批、查看产出 |
| [CLI](docs/17_cli_reference.md) | 在终端执行 `blockcell agent` | 交互开发、单次任务、脚本和会话回放 |

## 在 Desktop 查看任务进度和用量

长任务开始后，可以向上翻看之前的对话，或将下一条普通消息排队，等当前轮结束再发送。在「设置 → 外观 → 工作步骤」选择简洁、标准或详细，不影响最终回答。

| 想知道什么 | 打开会话右侧面板 |
| --- | --- |
| 为什么这一步等了很久？ | 「运行」按轮次展示模型请求、工具、审批和子任务。点「异常」筛选错误和重试。 |
| 这个会话一共用了多少 Token？ | 「上下文」查看累计输入、缓存读写、未缓存输入、输出和缓存命中率。未上报的值显示 `—`。 |
| 是什么占满了上下文？ | 「上下文占用」按系统提示词、工具定义、工具结果和消息拆分**最近一次主请求**的估算值，不是会话累计用量。 |

## 在浏览器里跟进任务

启动 `blockcell gateway` 后，打开 [http://localhost:18791/v2/](http://localhost:18791/v2/)。默认构建只提供 WebUI V2。未配置固定密码时，终端会显示本次启动的 **12 位临时密码**。网页密码与 API 令牌不同。

![BlockCell WebUI V2：浏览器展示 CSV 导出功能的验收清单，五项中还有三项待验证](screenshot/webui-v2-zh.png)

*WebUI V2 · 把示例发布笔记整理成可筛选的验收清单。勾选只改变卡片状态，不会执行测试或创建后台任务。*

浏览器访问的是**运行网关的机器**，不是浏览器所在设备的文件。独立网关默认不开放项目，可通过 `BLOCKCELL_WEB_PROJECTS` 指定目录；由 Desktop 托管时，在远程访问设置里选择共享项目。两种方式选一种即可。

> 登录者共享工作台，不具备多用户隔离。仅向可信人员提供密码；远程访问请使用可信网络和 HTTPS，不要直接向公网开放网关端口。详见[网关部署与认证](docs/08_gateway_mode.md)。

## 把一个编程任务交给 BlockCell

例如，订单导出时，备注中的换行符让一笔订单变成了两行。在对应的项目目录里，可以直接描述可复现的行为和验收条件：

```bash
blockcell agent --mode coding -m "修复 CSV 导出：备注里有换行、逗号或双引号时，重新读入仍应是一条完整记录。先用现有测试框架复现，再修复并运行相关测试。列出改动、实际执行的命令和未验证的情况。"
```

- **理解项目**：Agent 可以查看工作区快照、Git 变更和符号引用。LSP 查询需要本机安装对应的语言服务器。
- **按需分工**：小改动由主 Agent 直接处理。涉及多个模块时，主 Agent 可以把独立部分分给子 Agent，再整合改动，按原始要求验收。
- **检查结果**：用 `git diff` 审阅补丁。运行 `blockcell session list` 查找有事件日志的会话，再用 `blockcell session replay <会话 ID>` 查看模型请求、工具调用和执行结果。

也可以直接在普通对话中提出修改需求。涉及源码写入或运行验证时，Agent 可按需加载本轮的编程上下文。主、子 Agent 共享项目规则和工具规范，实际可用的文件和工具仍受授权策略约束。详见[子 Agent 协作](docs/11_subagents.md)和[路径访问策略](docs/22_path_access_policy.md)。

## Desktop 插件开发

**Skill 让 Agent 复用一套工作步骤，Desktop 插件则给你一个可以反复打开的交互界面。** 以个人记账为例，做成插件后，每天打开账本就能记一笔，不必每次都把流水发给模型。

### 在对话里做一个个人记账插件

在 macOS 或 Windows 桌面端新建对话，试着这样描述需求：

> 帮我做一个个人记账插件。左侧录入日期、分类、金额和备注，右侧按月显示收入、支出和结余，用环形图展示各类支出占比。每笔记录都能修改或删除。金额精确到分，账本只保存在本机，关闭后重新打开还能继续记账。

1. 在「插件开发计划」核对功能、验收标准和建议权限。这里的表单、统计和图表应属于同一个账本；若列出多个插件，可点「调整计划 → 合并为一个插件」。
2. 选择「确认创建并开发」，确认项目信任后，Desktop 会把对话关联到源码项目。开发授权不等于授予插件运行权限。
3. 源码校验通过后，点「预览插件」核对示例数据，再审阅源码和权限，安装并启用。**预览数据是临时的**，请在安装版中关闭并重新打开账本，确认记录能保留。

![个人记账插件预览：左侧录入收支，右侧展示月度结余、分类支出环形图和可编辑的流水明细](screenshot/desktop-ledger.png)

*仓库自带的记账模板 · 本月收入 3,000 元，购物 59 元、交通 6 元、餐饮 32.50 元，合计支出 97.50 元，结余 2,902.50 元。把午餐改为 30 元，结余应更新为 2,905 元。*

### 从源码试用记账模板

也可以直接改造[个人记账模板](desktop/examples/templates/ledger)。[`manifest.json`](desktop/examples/templates/ledger/manifest.json) 只声明工作区界面和插件私有存储两项能力；[`main.js`](desktop/examples/templates/ledger/main.js) 用整数分保存金额、按月汇总收支；[`styles.css`](desktop/examples/templates/ledger/styles.css) 负责布局和样式。运行这个模板不需要联网或调用模型。

在仓库根目录执行以下命令生成 `desktop/examples/templates/ledger.zip`。打开「插件中心」，点击「导入 ZIP」或把 ZIP 拖入页面，核对来源和权限后再确认安装。Windows 在线市场暂未开放。

```bash
(cd desktop/examples/templates/ledger && zip -X ../ledger.zip manifest.json main.js styles.css)
```

[插件开发指南](desktop/plugin-sdk/README.md) · [SDK v1 类型定义](desktop/plugin-sdk/index.d.ts) · [全部模板](desktop/examples/templates)

## 让重复工作自动运行

| 目标 | 可以怎么做 |
| --- | --- |
| 每周生成一份订单报告 | 把读取数据、校验总数和输出报告的步骤写成 [Skill](docs/24_skill_beginner.md)。在 Desktop 新建定时任务，用 `blockcell cron list` 查看。 |
| 把报告发到团队群 | 让网关持续运行，接入[飞书、Telegram、Slack、Discord 等渠道](docs/06_channels.md)，按账号把消息路由到[不同的 Agent](QUICKSTART.multi-agent.zh-CN.md)。 |
| 使用现有系统的数据 | 通过 [MCP](docs/19_mcp_servers.md) 连接外部工具，或用[浏览器自动化](docs/07_browser_automation.md)处理网页操作。 |
| 为不同工作选择模型 | 在[模型池](docs/20_provider_pool.md)中配置候选模型和故障降级，使用[模型路由](docs/28_model_router.md)按任务选择模型。 |

**技能可以持续改进。** 例如，订单表增加了新列，原有的 `weekly_orders` 技能开始解析失败。你可以通过[技能进化](docs/09_self_evolution.md)修复解析规则，用 `blockcell evolve show weekly_orders` 查看变更记录。若新版本表现不佳，可以回滚到已有的历史版本。

## 记忆、学习与数据边界

新配置默认关闭 **Ghost、自动记忆、自动学习**。需要时，在 Desktop 的「设置 → 进化与记忆」分别开启，保存后重启网关和正在运行的 CLI。关闭自动记忆并不影响手动管理记忆或会话压缩。

运行时在本机，不代表模型也在本机。使用远程模型时，模型服务会收到请求所需的上下文，其中可能包含代码片段和工具输出。处理敏感项目时，请先确认模型服务、目录授权和工具策略，并保护好 `~/.blockcell/config.json5` 中的凭据。

## 从源码构建

准备 Rust 1.96、Node.js 22.6+ 和 npm。默认 CLI 在编译时嵌入 WebUI V2，因此要先构建前端：

```bash
git clone https://github.com/blockcell-labs/blockcell.git
cd blockcell
npm --prefix webui-v2 ci
npm --prefix webui-v2 run build
cargo build --locked --release -p blockcell
export PATH="$PWD/target/release:$PATH"
blockcell --version
```

首次使用请继续运行 `blockcell setup`。仅需 API 和消息渠道时，用 `blockcell gateway --no-webui` 关闭网页监听。桌面应用使用单独的 Tauri 工程，见 [Desktop 开发说明](desktop/README.md#开发)。

## BlockCell 的命名故事

> 极简的单元，极繁的整体。

BlockCell 的名字源于《星际之门》里的**复制者（Replicators）**。一块小小的机械模块只能做几件简单的事。可当无数模块彼此连接，它们能组成一只机械蜘蛛，也能组成一艘战舰。

我们把这种想法带进了软件。**Block** 是积木，代表稳定的 Rust 运行内核和可组合的工具；**Cell** 是细胞，代表能从失败中学习、修正和演化的技能。两者合在一起，意味着你可以保留可靠的内核，同时让 Agent 不断学会新的做法。

[阅读完整命名故事 →](docs/14_name_origin.md)

## 文档与社区

- **入门**：[快速开始](QUICKSTART.zh-CN.md) · [全部文档](docs/00_index.md) · [CLI 命令](docs/17_cli_reference.md) · [更新日志](CHANGELOG.md)
- **开发**：[架构](docs/12_architecture.md) · [工具](docs/03_tools_system.md) · [记忆](docs/05_memory_system.md) · [技能进化](docs/09_self_evolution.md) · [Hook](docs/29_hook_system.md)
- **参与**：[贡献指南](CONTRIBUTING.md) · [报告问题](https://github.com/blockcell-labs/blockcell/issues) · [Discord](https://discord.gg/E8TXuHk9QZ) · [X](https://x.com/blockcell_ai)

BlockCell 采用 [MIT 许可证](LICENSE)。感谢 Rust、Tokio、SQLite、Rhai、OpenClaw 和 NanoClaw 社区。
