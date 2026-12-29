# BlockCell v0.2.0｜桌面工作台、WebUI V2 与编程团队

**2026-12-29** · 相比 `v0.1.8` · [官网](https://blockcell.dev)

BlockCell 新增独立的 **Desktop 桌面应用**和面向浏览器、手机的 **WebUI V2**。它们和 CLI 共用同一套 Rust 编程内核。你可以从终端发起代码修改，在桌面工作台审阅文件，也可以从手机查看网关任务的进度、处理审批。

## 升级前请注意

| 如果你正在使用… | 升级到 v0.2.0 后 |
| --- | --- |
| 旧版 WebUI | `blockcell gateway` 默认只提供 WebUI V2。打开 `http://localhost:18791/v2/`，原来的 `/` 会自动跳转。只需要 API 时可加 `--no-webui`。 |
| 自建反向代理或登录页 | 保留 `/v2/` 路径前缀，并转发需要的 API 和 WebSocket 请求。默认构建不再提供 `/v1/auth/login`；自建网页登录请迁移到 `/v1/auth/web-login`。 |
| 自动生成的网页密码 | 新密码为 12 位字母数字组合，不再带 `bc_` 前缀。独立网关未设固定密码时，每次启动会在终端显示新密码。已有固定密码和 API 令牌不变。 |
| Ghost、自动记忆或自动学习 | 新配置中三项均默认关闭，已有显式配置保留。可在 Desktop「设置 → 进化与记忆」分别开启，保存后重启网关和已运行的 CLI。 |

同一 IP 连续输错 5 次密码后，第 6 次起需要图形验证码。网页密码与 API 令牌不能互换。确需旧版页面时，可从源码启用 `webui-legacy`；该兼容入口后续可能移除，不要将其暴露到公网。

## 新功能

### Desktop：从对话到可重复使用的工具

- 在桌面工作台授权项目、预览文件、审阅改动，查看任务、审批和产出。对话中的图表支持切换数据系列和查看明细。
- macOS Desktop 支持从对话创建插件项目。可以先预览和审阅源码，再按需授权、安装，后续回到原对话继续修改。
- 插件 SDK v1 提供界面组件、类型定义和示例模板。例如，个人记账模板使用本地私有存储，按月汇总收支、展示支出分布，运行时无需模型调用。

### WebUI V2：从浏览器和手机跟进工作

- 可以搜索会话、查看工作动态、处理审批、检查项目文件和下载产出。独立网关与 Desktop 均可托管 WebUI V2，无需同时启动两套服务。
- 独立网关默认不开放项目，按需设置 `BLOCKCELL_WEB_PROJECTS`。Desktop 用户可在「设置 → Web 远程访问」选择共享项目，在可信局域网内扫码登录。
- 项目文件留在运行网关的机器上。登录者共享工作台，不具备多用户隔离；只向可信人员提供访问权限，远程部署请使用 HTTPS。

### 编程团队：按需分工，统一验收

- 主 Agent 可以直接完成小改动，也可以把独立模块交给子 Agent，再整合变更并按原始需求验收。`agents.defaults.codingWorkers` 默认值为 `3`，可设为 `1` 至 `4`。
- 主、子 Agent 复用经过项目授权过滤的工作区快照。Git 检查和 LSP 查询在三端共用，改进了语言服务器会话复用、超时处理和诊断刷新。
- 改进文件编辑、补丁、计划更新和长会话压缩。验证失败时保留执行命令、工作目录和工作区版本，便于区分未执行的检查和实际失败的测试。

## 运行时与可观测性

- 网关同步会话进度和审批回执，支持查询模型与向量请求的 Token 用量。使用 `blockcell session list` 和 `blockcell session replay <session-id>` 可回看有事件日志的会话。
- Responses 接口支持 SSE 流式输出和 JSON 响应。工具参数完整并收到终止事件后才交付工具调用，避免执行截断的请求。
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

[快速开始](https://github.com/blockcell-labs/blockcell/blob/v0.2.0/QUICKSTART.zh-CN.md) · [网关部署与登录迁移](https://github.com/blockcell-labs/blockcell/blob/v0.2.0/docs/08_gateway_mode.md) · [Desktop 开发](https://github.com/blockcell-labs/blockcell/blob/v0.2.0/desktop/README.md) · [插件 SDK](https://github.com/blockcell-labs/blockcell/blob/v0.2.0/desktop/plugin-sdk/README.md) · [完整变更对比](https://github.com/blockcell-labs/blockcell/compare/v0.1.8...v0.2.0)
