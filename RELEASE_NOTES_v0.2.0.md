# BlockCell v0.2.0｜桌面工作台、WebUI V2 与编程团队

[官网](https://blockcell.dev) · [English](https://github.com/blockcell-labs/blockcell/blob/v0.2.0/RELEASE_NOTES_v0.2.0.en.md) · [与 v0.1.8 对比](https://github.com/blockcell-labs/blockcell/compare/v0.1.8...v0.2.0)

**BlockCell 现在有三个入口：Desktop、WebUI V2 和 CLI。** 三端共用同一套 Rust 编程内核。你可以在桌面发起一次代码修复，查看每一步改了什么、为什么重试、用了多少 Token；开启 Web 远程访问后，还能从手机跟进同一网关上的任务和审批。

## 选择安装包

Desktop 内置同版本网关，不必另装 CLI。只想用终端或在服务器上运行 WebUI V2，下载 CLI 即可。

| 系统 | Desktop（`blockcell-desktop-v0.2.0-…`） | CLI（`blockcell-v0.2.0-…`） |
| --- | --- | --- |
| macOS · Apple Silicon / Intel | `darwin-arm64.dmg` / `darwin-amd64.dmg` | `darwin-arm64.tar.gz` / `darwin-amd64.tar.gz` |
| Linux · x86_64 | `linux-amd64.deb` / `linux-amd64.AppImage` | `linux-amd64.tar.gz` |
| Windows · x86_64 | `windows-amd64.msi` / `windows-amd64.exe` | `windows-amd64.zip` |

在 [GitHub Releases](https://github.com/blockcell-labs/blockcell/releases/tag/v0.2.0) 下载，用 `checksums.txt` 核对 SHA-256。**原生项目授权和桌面插件目前仅支持 macOS。** 首次使用可在 Desktop 选择「配置模型」，或在终端运行 `blockcell setup`。

## 升级前请注意

| 如果你正在使用… | 升级到 v0.2.0 后 |
| --- | --- |
| 旧版 WebUI | `blockcell gateway` 默认只提供 WebUI V2。打开 `http://localhost:18791/v2/`，原来的 `/` 会自动跳转。只需要 API 时可加 `--no-webui`。 |
| 自建反向代理或登录页 | 保留 `/v2/` 路径前缀，并转发需要的 API 和 WebSocket 请求。默认构建不再提供 `/v1/auth/login`；自建网页登录请迁移到 `/v1/auth/web-login`。 |
| 自动生成的网页密码 | 新密码为 12 位字母数字组合，不再带 `bc_` 前缀。独立网关未设固定密码时，每次启动会在终端显示新密码。已有固定密码和 API 令牌不变。 |
| 按意图裁剪工具的自定义 Agent | 默认 `intentRouter.toolSelection` 为 `rank`，工具范围取自配置的能力集，不再因一句「继续」而丢失。若依赖旧的逐轮裁剪，请显式设为 `gate`，并检查 `denyTools` 和目录权限。 |
| Ghost、自动记忆或自动学习 | 新配置中三项均默认关闭，已有显式配置保留。可在 Desktop「设置 → 进化与记忆」分别开启，保存后重启网关和已运行的 CLI。 |

同一 IP 连续输错 5 次密码后，第 6 次起需要图形验证码。网页密码与 API 令牌不能互换。确需旧版页面时，可从源码启用 `webui-legacy`；该兼容入口后续可能移除，不要将其暴露到公网。

## 新功能

### Desktop：看清任务执行过程

- 对话分开展示阶段回复、工作步骤和最终答案。可切换简洁、标准、详细三种视图；向上阅读时暂停自动跟随，下一条普通消息可排队、编辑或删除。
- 打开右侧「运行」，按轮次查看模型请求、工具调用、审批、子任务和压缩记录。点「异常」筛选失败与重试，定位耗时环节。
- 打开「上下文」，查看会话累计用量、缓存命中率、缓存读写、未缓存输入和输出。最近一次主请求的系统提示词、工具定义及消息占用单独估算，不等同于账单。模型未上报的指标显示为 `—`。
- 支持交互图表和文件、图片预览；改进右键菜单、小屏窗口布局和启动时的主题同步，减少浅色主题下的黑闪。

### macOS 插件：把一次对话变成日常工具

例如，发送「帮我做一个个人记账插件，按月统计收支并显示分类占比」。在「插件开发计划」核对功能、验收标准和建议权限，可调整或合并插件。确认后才创建项目，开发授权不会自动授予插件联网等运行权限。

Desktop 检查清单、脚本语法和入口。源码校验通过后，可以隔离预览、审阅代码，再安装启用。预览数据不会写入正式账本。SDK v1 提供界面组件、类型定义和[个人记账模板](https://github.com/blockcell-labs/blockcell/tree/v0.2.0/desktop/examples/templates/ledger)。

### WebUI V2：从浏览器和手机跟进工作

- 可以搜索会话、查看工作动态、处理审批、检查项目文件和下载产出。独立网关与 Desktop 均可托管 WebUI V2，无需同时启动两套服务。
- 独立网关默认不开放项目，按需设置 `BLOCKCELL_WEB_PROJECTS`。Desktop 用户可在「设置 → Web 远程访问」选择共享项目，在可信局域网内扫码登录。
- 项目文件留在运行网关的机器上。登录者共享工作台，不具备多用户隔离；只向可信人员提供访问权限，远程部署请使用 HTTPS。

### 编程团队：按需分工，统一验收

- 普通问答无需先选编程模式。涉及源码修改或项目验证时，运行时可在本轮补充项目规则和编程上下文，不会把无关的后续对话锁定在编程模式。
- 主 Agent 可以直接完成小改动，也可以把独立模块交给子 Agent，再整合变更并按原始需求验收。`agents.defaults.codingWorkers` 默认值为 `3`，可设为 `1` 至 `4`。
- 主、子 Agent 复用经过项目授权过滤的工作区快照。Git 检查和 LSP 查询在三端共用，改进了语言服务器会话复用、超时处理和诊断刷新。
- 改进文件编辑、补丁、计划更新和长会话压缩。验证失败时保留执行命令、工作目录和工作区版本，便于区分未执行的检查和实际失败的测试。

## 运行时与可观测性

- 网关新增 `GET /v1/session-stats` 和 `GET /v1/session-trajectory`。CLI 可用 `blockcell session list` 和 `blockcell session replay <session-id>` 回看有事件日志的会话。
- 长对话压缩尽量保留成对的问答，将尚未处理的最新请求留在摘要之外。超长消息按预算保留首尾。
- 模型请求区分等待响应头、首个有效输出和流中断。Responses 接口兼容 SSE 和 JSON，收到完整参数和终止事件后才交付工具调用。
- `grep` 支持按路径和文件模式缩小检索范围，递归搜索逐文件检查读取权限。MCP 客户端、钉钉连接和 GitHub 技能下载自动使用当前构建版本。

## 从源码升级

在 `v0.2.0` 源码根目录使用 Rust 1.96、Node.js 22.6+ 和 npm。默认 CLI 在编译时嵌入 WebUI V2，**先构建前端，再编译 Rust**：

```bash
npm --prefix webui-v2 ci
npm --prefix webui-v2 run build
cargo build --locked --release -p blockcell
./target/release/blockcell --version
```

预期输出为 `blockcell 0.2.0`。首次使用可运行 `./target/release/blockcell setup`。以上命令构建 CLI 和内嵌网页，Desktop 使用独立的 Tauri 工程。

[快速开始](https://github.com/blockcell-labs/blockcell/blob/v0.2.0/QUICKSTART.zh-CN.md) · [网关部署与登录迁移](https://github.com/blockcell-labs/blockcell/blob/v0.2.0/docs/08_gateway_mode.md) · [Desktop 指南](https://github.com/blockcell-labs/blockcell/blob/v0.2.0/desktop/README.md) · [插件 SDK](https://github.com/blockcell-labs/blockcell/blob/v0.2.0/desktop/plugin-sdk/README.md) · [更新日志](https://github.com/blockcell-labs/blockcell/blob/v0.2.0/CHANGELOG.md)
