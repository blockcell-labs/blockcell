# 更新日志

所有值得注意的变更都会记录在此文件中。

格式基于 [Keep a Changelog](https://keepachangelog.com/en/1.0.0/)，
并遵循 [语义化版本](https://semver.org/spec/v2.0.0.html)。

## [Unreleased]

## [0.2.2] - 2027-01-02

[发布说明与下载选择](RELEASE_NOTES_v0.2.2.md) · [快速开始](QUICKSTART.zh-CN.md) · [English](CHANGELOG.en.md)

- **编程任务**：区分上游明确拒绝、参数错误和上下文超限。明确拒绝后不再自动重试或切换模型；中断后保留团队交付状态和待验收文件。
- **补丁与上下文**：`apply_patch` 支持直接提交文本补丁，兼容原有结构化调用。自动压缩后优先保留新建文件记录。
- **Desktop**：修复阶段消息丢失 Markdown 格式的问题，清理未通过验收的回复草稿。
- **构建与发布**：改进 Intel Mac 的 DMG 打包与签名校验。以根目录 `Cargo.toml` 为版本来源，支持一键同步和发布前校验。

## [0.2.1] - 2027-01-01

[发布说明与下载选择](RELEASE_NOTES_v0.2.1.md) · [快速开始](QUICKSTART.zh-CN.md) · [English](CHANGELOG.en.md)

- **Windows 单文件版**：Desktop 将 CLI 和网关整合进同一个 EXE，可双击启动，也可在终端传入 CLI 参数。保留 MSI 安装包。
- **模型配置**：首次启动可直接填写 OpenAI 兼容接口地址、密钥和模型 ID，测试通过后保存并重启网关。
- **Windows 插件**：支持在对话中开发和预览插件，也可在插件中心导入或拖入本地 ZIP。
- **后台命令**：减少 Windows 工具执行时弹出的命令行窗口，修复非 UTF-8 输出可能混入 Shell 结束标记的问题。

## [0.2.0] - 2026-12-31

[发布说明与下载选择](RELEASE_NOTES_v0.2.0.md) · [快速开始](QUICKSTART.zh-CN.md) · [English](CHANGELOG.en.md)

### 升级注意事项

- `blockcell gateway` 默认只托管 [WebUI V2](docs/08_gateway_mode.md)，`/` 跳转到 `/v2/`。旧页面与 `/v1/auth/login` 改为仅兼容构建提供，后续版本可能移除。`--no-webui` 仍可关闭页面监听。
- 自建登录页迁移到 `/v1/auth/web-login`，反向代理须保留 `/v2/` 前缀并转发工作台所需的 API 和 WebSocket 请求。
- CLI 和 Desktop 自动生成的网页密码改为无前缀的 12 位字母数字组合，不改写固定密码或 API 令牌。同一 IP 连续输错 5 次后，第 6 次起须通过服务端图形验证码校验；持续失败仍会限流。
- 新配置默认关闭 Ghost、自动记忆和自动学习，保留已有显式设置。可在 Desktop「设置 → 进化与记忆」分别启用，保存后重启网关和运行中的 CLI。
- `intentRouter.toolSelection` 默认使用 `rank`，按 Agent 的静态能力集提供工具，避免「继续」等短回复导致工具丢失。依赖原有逐轮意图裁剪的配置请显式设为 `gate`，并复核[工具权限](docs/21_intent_router_profiles.md)。
- 默认源码构建前先执行 `npm --prefix webui-v2 ci` 和 `npm --prefix webui-v2 run build`。发布、容器和安装脚本改用 V2 产物。

### 新增

- **Desktop**：新增独立桌面应用，对话支持交互卡片、折叠工作步骤、排队消息编辑与删除、文件与图片预览。右侧「运行」按轮展示模型请求、重试、工具、审批、子任务和压缩记录。
- **会话统计**：Desktop「上下文」区分累计用量与最近一次主请求的上下文估算。可查看缓存命中率、读写、未缓存输入和输出，未上报的值不按零计算。网关新增 `GET /v1/session-stats` 和 `GET /v1/session-trajectory`；CLI 回放显示运行阶段。
- **插件开发（macOS）**：普通对话可提出插件开发计划，支持调整、合并和确认后绑定项目。交付前检查文件、清单、脚本语法和入口。开发、隔离预览与安装运行分别授权。新增 [SDK v1、组件和示例](desktop/plugin-sdk/README.md)。
- **WebUI V2**：浏览器和手机可跟进同一网关的会话、任务、审批与产出。独立网关通过 `BLOCKCELL_WEB_PROJECTS` 选择共享项目，Desktop 在「Web 远程访问」管理共享范围。
- **编程团队**：三端复用编程上下文、按授权过滤的项目快照、Git 检查和 LSP 查询。主 Agent 可直接完成小改动，或按模块派工并负责集成验收。`agents.defaults.codingWorkers` 默认为 `3`，范围 `1` 至 `4`。
- **发行包**：CLI 与 Desktop 统一打包，覆盖 macOS arm64 / x86_64、Linux x86_64 和 Windows x86_64。Desktop 内置同版本网关，发布附件包含 `checksums.txt` 和 CLI 更新清单。

### 改进与修复

- 普通对话可按源码写入、项目检查等实际操作在本轮加载编程上下文。先加载项目规则再执行相关写入；只出计划的请求不会因此获得写权限。改进 LSP 会话复用、超时处理和诊断刷新。
- 改进 Desktop 的启动主题同步、小屏窗口布局、右键菜单与图片路径解析。向上阅读时不再被进度刷新拉回底部；重试、停止和断线时区分临时草稿与已返回的内容。
- 长会话压缩尽量保留成对问答，当前待处理请求不并入旧摘要，超长消息按预算保留首尾。模型请求区分响应头、首个有效输出和流中断，诊断信息过滤常见凭据。
- 验证失败保留命令、执行上下文与工作区版本，验证反馈遵循当前任务约束。Responses 流式调用报告工具生成进度，保留错误分类与已返回的用量，并校验终态。递归 `grep` 逐文件执行读策略并限制元数据大小。
- `exec` 在结果中返回规范化工作目录，使省略目录、`.` 和等价绝对路径的检查证据一致；源码编辑前的 shell 探查不再关闭基线收集。
- Responses 的文本、工具参数及推理摘要等完整 SSE 快照使用总响应大小限制，避免合法的大快照被单事件限制提前拒绝；增量和未知事件仍受原限制。
- 本机评测双时钟 watchdog 在退出时清理进程组，兼容主进程提前退出；轮询等待不超过剩余预算，截止时间后观察到的退出按超时处理。
- 工具连续失败提示按恢复周期去重，避免旧失败在后续每轮重复扩大上下文；Coding 提示补充关联入口与分支的覆盖要求。
- Responses provider 支持真实 SSE 流式请求，增量传递正文与推理内容；兼容返回 JSON 的网关，仅在收到终止事件后交付完整工具调用，拒绝残缺或无效的工具参数。
- `grep` 正式支持 `path` 限定工作区内的文件或目录，保留工作区相对路径与 `glob` 过滤；拒绝未知参数和越界路径，避免静默扩大搜索范围。
- Coding 提示补充逐项行为复现、命令退出码检查和测试筛选范围说明；CLI 将检查成功显示为 `check-passed`，避免将局部测试通过表述为整个任务已验证。

### 工具权限

- 静态模式下移除 Coding 的额外 schema 隐藏，授权工具统一进入发现目录，搜索后同轮补全 light schema，工具顺序保持稳定。
- profile 拒绝与能力上限统一约束 skill、MCP 发现、ghost/provider 追加、只读预取和执行管线；shell 别名与规范名称同时受 policy 限制。
- 宿主在运行时注册的工具（ghost memory provider、`register_scoped` 作用域工具）重新计入能力集：这类名字由宿主代码产生、且运行时才确定，无法预先写进 profile；`denyTools` 仍最后生效。
- `exec` 改为仅在存在沙箱后端（seatbelt / bubblewrap / landlock）时移出能力集——此时它会绕过沙箱。全权限后端保留 `exec`，因为 `approvalPolicy: workspace-auto` 正是为它设计的审批档位。

## [0.1.8] - 2026-10-22

本版本由两条主线组成：**Agent Runtime 架构演进**（吸收新一代 Agent Runtime 的可组合、可观察、可拦截、可回放设计，同时保留 Self-Evolution / Ghost Learning 能力），以及**全仓安全与正确性收口**（覆盖全部 crate 的多轮审查，把工具准入、沙箱边界、路径与凭据处理收敛到统一原语）。目标是把“能跑”提升到“可解释、可回放、可审计”。

### 新增

- **Runtime Kernel**：新增事件总线（`EventBus`）、串行拦截链（`Waterfall`）与统一作用域原语（`ScopedRegistry` / `ScopeGuard`），事件按优先级、作用域过滤派发，listener 支持超时与故障隔离（fail-open / fail-closed）。
- **Agent 生命周期事件**：新增 `agent/pre-step`、`agent/request`、`agent/request-error`、`turn/start`、`turn/end`、`step/start`、`step/end`、`tool/pre-execute`、`tool/post-execute`、`tool/result`、`model/response`、`assistant/attempt`、`memory/write`、`subagent/spawn`、`subagent/completed`、`evolution/deployed`、`compaction/start`、`compaction/end`，并按 Durable / Live / Capability 分类一致性语义。
- **Guarded Tool Pipeline**：把工具开关、Policy、危险操作、路径访问、Shell 提权等安全检查集中到统一管线，具体工具不再自行处理权限、审批与审计。
- **失败语义**：新增 `FailureKind`、`Idempotency` 与 `ToolOutcome`，区分失败 / 被拒绝 / 取消 / 超时 / 未开始 / 未知；结果未知时不自动重试而是先对账；模型请求错误按类型决定恢复策略（上下文超限先压缩再重试、限流退避、认证失败换 provider）。
- **Session Event Log**：新增追加式会话事件日志（JSONL 侧车、`schema_version`、单调 `seq`、保留期清理），transcript 仍为主存储、事件日志渐进并行。
- **会话回放与评估**：新增 `blockcell session list / replay / verify`，从事件日志重放回合、步骤、模型请求与工具调用；新增 `SessionMetrics` 计算回合 / 步骤 / 工具结论 / 重试 / token / 时长等评估指标。
- **PromptRegistry**：系统提示词改为可插拔 `PromptSection` 注册表拼装，支持作用域覆盖、模板变量解析与完整性校验；新增 `PromptContribution` 与信任级别，学习技能与候选行为以低信任边界注入。
- **Agent Loop 契约**：`AgentLoop` 与默认 Loop 实现分离，一次 turn 的驱动方式可替换。
- **能力 seam**：新增 `SandboxPolicy` / `SandboxProvider`（本机 macOS Seatbelt / Linux Landlock+seccomp，不可用时要求审批）、`ShellExecutor`、`FilesystemBackend`（`LocalFilesystem`）、`BrowserBackend`（`CdpBrowserBackend`）、`SubagentProvider`（fork 与 typed agent 统一契约，句柄提供状态 / 取消 / 结果）。
- **Tool 三层定义**：`ToolDefinition` = `ToolSchema`（模型可见）+ `ToolExecutionSpec`（权限与幂等声明）+ `ToolPresentation`（展示），展示层与执行权限解耦。
- **压缩抽象**：压缩摘要抽象为 `ContextCompactor` 策略（`ModelSummaryCompactor` / `ExtractiveCompactor`）。
- **`agent/pre-step` 决策门**：收拢预算、压缩与上下文注入，并支持可注册策略链改写或终止本步。
- **进化隔离**：新增 Evolution Candidate Scope 与进化信任边界，候选技能 / 提示 / 策略只对显式进入候选评估的视图可见。
- **审计与执行环境**：工具调用审计携带 `call_id`、执行结论与回合 `trace_id`，并记录工具声明的执行环境（`ExecutionEnvironment`），与 `tool/call` 事件同名对齐；被拒绝、超出上限、未开始的调用同样写入审计。
- **技能版本可观测**：`skill/load` 事件记录技能当前版本，`SessionMetrics` 按 `技能@版本` 统计回合成败，`blockcell session replay` 展示技能版本与回合统计。
- **子 Agent 预算归并**：子 Agent 的 LLM 消耗归并到发起会话的预算，后台代理不再绕过全局成本控制。

### 调整

- **工具链固定为 Rust 1.96.0**：新增 `rust-toolchain.toml`，`rust-version` 由 1.85 提到 1.96；Docker 构建镜像与发布工作流同步到 1.96.0（此前分别是漂移的 `rust:1`、1.92.0）。原 1.85 下限实际不可构建——`home` / `ignore` / `image` 已要求 1.88。
- Hook 与 WebSocket 工具事件统一接入 EventBus，保留原 `hooks.yaml` 配置兼容。
- ToolRegistry 接入统一 Scope，工具可按 agent / session / 进化候选作用域注册，同名时更具体作用域覆盖。
- Ghost 回合复盘改为消费 Session Event Log，工具结论 / 记忆写入 / 模型错误不再从 transcript 推断。
- 事件日志写入移出 async 线程（`spawn_blocking`），listener 默认 30s 超时。
- 锁文件改为长期同步锚点，避免 unlink 破坏互斥。
- `create_docx` 改用 `docx-rs` 原生生成，不再依赖 python-docx。
- **执行环境与准入解耦**：`exec` / `exec_local` / `exec_skill_script` 如实声明 `FullAccess`（无沙箱运行但不逐次确认），危险命令仍由 `DangerousOperation` 按内容把关；只有 `sandbox_policy=full-access` 的 `shell` 需要逐次确认。
- **每消息 runtime 派生**：由长生命周期 runtime 派生轻量消息级执行器，共享响应缓存、进化 worker、学习协调器、授权目录与预算跟踪，隔离 abort / steering / turn，消除每消息的磁盘重建。
- **Layer 4 MemorySystem 提升为会话级共享**，保留跨轮追踪状态。
- **策略引擎优先级改为 Deny > Ask > Allow**（同级按声明顺序），不再是 first-match-wins。
- **fork 工具权限默认 fail-closed**：未显式提供 `can_use_tool` 时按 fork 声明的 `tool_schemas` 派生白名单。
- **阻塞原语统一包装**：同步 SQLite 与跨进程锁不再直接跑在 `async fn`（`run_store_blocking` / `run_blocking`）；工具自开 SQLite 补 `WAL` 与 `busy_timeout`；cron 的 `operation_lock` 只护短临界区。
- **外部输入处理收敛到共享原语**：Python 字符串转义、文件名净化、`~` 路径展开、渠道路径与文件名净化、响应体限读、SSRF 校验、配置密钥掩码与还原，不再各模块手写副本。

### 性能

- 主循环对只读工具调用并发预取（`read_file` / `list_dir` / `glob` / `grep` / `rg` / `code_search` / `session_search` / `web_fetch` / `web_search`），命中后跳过工具体执行，重叠彼此独立的 I/O 延迟。
- MemorySystem 池改为 LRU 淘汰并提升为会话级共享，长生命周期进程不再线性增长。
- 向量检索复用 id 映射，不再每次全表解码。
- 热路径去重：BFS 语句复用、brief 查询合并；`reload_skills` 增加指纹门控，未变更时不再重扫。
- 提示词缓存对齐：`prompt_cache_key` 纳入 tools 与 model 指纹，补齐 Anthropic 第四缓存断点，新增 `fork_alignment_misses` 指标。

### 安全

- 修复 `chart_generate` 样式字段未转义导致的 Python 脚本注入；技能脚本内嵌套工具调用不再绕过准入检查（嵌套上下文无法确认，`ask` 视为拒绝）。
- 修复 `path_glob` 路径穿越、`exec_local` / `exec_skill_script` 路径逃逸、授权根逃逸与管理权限缺失。
- 修复 updater 验签绕过，以及 `network_monitor` / `video_process` 绕过 SSRF 防线；出站 HTTP 统一走 `safe_client_builder()` + `ensure_url_allowed()` + 重定向策略。
- 修复网关与 CLI 明文回显凭据（统一掩码 + 写入侧还原）、raw-key 加密泄露到 argv、`.env` 权限过宽与空模板覆盖真实环境变量、`encrypt` 工具 IV 持久化与算法声明。
- 收紧沙箱与命令执行边界：修复 Seatbelt 敏感读 `deny` 被全局 `allow` 覆盖、持久 shell 会话跨通道串扰、复用会话时 `full-access` 声明漏判、危险命令双重确认与归属错误。
- 补资源上限：IM 入站媒体下载、OOXML 解压、CSV 解析、Whisper 上传、工具响应体大小、非 UTF-8 安全扫描。

### 修复

- 并发与一致性：并发编辑丢更新、事务升级、`fs2` 文件锁、审计哈希链跨进程互斥、进化触发互斥、能力注册表跨进程合并保存、`toggles` 与网关共享同一跨进程文件锁、确认队列发送侧超时与容量耗尽后的重放。
- 记忆与知识库：`knowledge_forget` 逐项先写墓碑并在删除失败时撤销本次墓碑、同库遗忘用文件锁互斥、`memory restore` 同 `dedup_key` 自动顶替、记忆正文长度上限、FTS 版本门控、改为一次性去重迁移。
- 调度：cron 周期溢出、7 字段表达式、DST 空档计算、长任务移出 `operation_lock`。
- 技能：指纹增加流式内容哈希（避免同长度同 mtime 改写漏检）、目录符号链接不递归、`activate_skill` 快照配对、capability 历史碰撞。
- 存储与备份：快照复制成功后再淘汰旧备份，失败时清理半成品；审计锁增加超时。
- 配置：JSON5 环境变量注入与注释顺序保留、未知键保留、`config set` 静默丢键、`alerts` 规则文件并发写。
- Provider 与渠道：Gemini 默认路由 404、`sender_role` 透传、通知 `security.mainSessionKey` 可指定可信目标、typed 子代理复用父 `memory_file_store`。
- 运行时：畸形工具参数日志不再保留原文前缀；`exec_local` 仅在执行前选择解释器，运行错误与超时不再触发重跑；文本审批按工具与完整 JSON 参数匹配；预取预算收紧；`PromptOnly` 覆盖缺少 previous/system 限定词的 override 指令（仍是启发式，不是完整注入防御）。
- 未验证读隔离前禁用不完整的 Linux Landlock 后端选择，回退到显式审批；不宣称实现 Linux 原生读隔离。
- 工具安全检查作用于 listener 改写后的最终参数，关闭参数改写绕过 Policy / 危险操作 / 路径检查的漏洞。
- release 构建保留 panic unwind，恢复 listener 与任务监管的 panic 隔离。
- 清空会话时持锁删除事件日志并清理锁文件。
- step 编号在回合内唯一且每个 step 都有 `step/end`；回合异常退出时补发 `turn/end`。
- 工具事件统一归属到持久化会话；强制技能路由回合补发 `turn/end`。
- 能力注册表仅兼容跳过已移除的 `dynamic_library` 条目，其余反序列化失败仍报错。

### 测试与门禁

- 新增本地门禁 `make test`（`cargo fmt --all --check` + `cargo test --workspace` + coding-eval + 三个基础设施脚本），`make hooks` 安装 `pre-push` 钩子。
- 修复 coding-eval 验收可“零测试通过”的假通过。
- 补齐 MCP client 协议级测试（真实 stdio JSON-RPC）、cron 时区 / DST / 6 与 7 字段、updater ed25519 验签与版本比较、evolution 部署链路（generate → audit → compile → contract → deploy → observe → rollback）、技能热更新四路径、提示词缓存对齐回归。
- 沙箱升级用例改为确定性驱动，不再依赖宿主状态；迁移测试改为断言 fail-closed 行为。
- 全仓 `cargo fmt` 与 `clippy -D warnings` 清零。

### 文档

- 同步 `docs/03`、`09`、`12`、`17`、`20` 与实现（含 `-v` 接线与 pool 命名）。
- 开发过程文档（审查报告、修复计划、分解稿）不再进入版本库，仅保留正式设计文档。

### 移除

- 移除原生动态库能力进化路径。

## [0.1.7] - 2026-06-28

### 新增
- 新增 ModelRouter 智能路由与连接阶段自动降级，支持 `manual`、`cost_optimized`、`quality_first` 和 `latency_first` 路由策略。
- 新增 Tool Policy 执行策略系统，支持工具名 glob、`|` 多模式、渠道/路径条件、`allow` / `ask` / `deny` 决策、规则组继承和 simulation mode。
- 新增全局 Token / 成本预算控制，按会话跟踪 LLM 用量，避免长任务或异常循环失控消耗。
- 新增 Steering Channel 实时消息注入，允许在 Agent 执行期间继续接收用户指令并注入当前轮次。
- 新增 Agent 生命周期 Hook：`session_start`、`user_prompt`、`pre_tool_use`、`post_tool_use`、`agent_stop`，可通过 `~/.blockcell/hooks.yaml` 执行本机命令。
- 新增审计日志 SHA-256 hash chain 防篡改校验，并补充 SessionStart、SessionEnd、ProviderCall、BudgetEvent 等审计事件。
- 新增 MCP 工具按需发现：当允许的 MCP 工具数量较大时，仅向模型暴露 `mcp_search_tools`，远端工具保持可执行但默认不注入 system prompt。
- 新增 GitHub Actions CI 与多平台 Release 构建流程。

### 调整
- 更新 2026-06 Provider 与默认模型预设，包括 DeepSeek、OpenAI、Anthropic、Gemini、Ollama、GLM、Qwen 等模型族。
- WebUI 改用 `React.lazy` + `Suspense` 分块加载，并优化系统动态区域的按钮布局。
- Gateway 事件广播改为轻量 `WsEventRouting`，避免在路由阶段复制 content/token 等大字段。
- Token 估算与流式读取路径减少无缓存重复计算、历史深拷贝和单行缓冲分配。
- Ghost 配置热重载与 Cron sync 按 mtime 判断是否需要重读配置，减少不必要的读盘和解析。
- SQLite 记忆查询、写入、删除和 maintenance 操作迁移到 `spawn_blocking`，降低阻塞 Tokio worker 的风险。
- 大文件继续按职责拆分，覆盖 runtime、agent、gateway、config、openai、memory、evolution、consolidator 等模块。
- 全仓库 Rust 版本统一为 1.85。

### 修复
- 修复 Gateway API 普通接口接受 URL `?token=` 导致 token 进入访问日志或 Referer 的风险；仅保留 WebSocket 与文件下载/serve 等必要入口。
- 修复 WebSocket / outbound 广播缺少会话隔离、跨会话泄漏，以及任意 WS 客户端可批准其他会话确认请求的问题。
- 修复文件读取/上传缺少大小限制、本地图片 serve 边界、`url_decode` 多字节 UTF-8、CLI Unicode 光标编辑、Home/End/Delete 键处理等问题。
- 修复 `http_request` SSRF 风险、`exec_local` / `exec_skill_script` 路径逃逸、危险 `rm` 命令绕过、超时子进程残留和 symlink 写入逃逸。
- 修复 Ghost review TOCTOU、路径穿越、阻塞主流程、节流泄漏，以及 `.snapshots` / `.skill_file_store.lockdir` 被误扫描的问题。
- 修复 Dream / Session / Auto / Compact 记忆链路中的并发、原子性、事务提交、恢复、锁释放、预算和 Unicode panic 问题。
- 修复 skill evolution 与 core evolution 中状态机、回滚、staging 路径、跨流程污染、无限重试、Python 语法检查和代码围栏注入等安全稳定性问题。
- 修复 OpenAI 兼容 streaming 工具调用、MCP 短名工具加载、hash 算法使用、浏览器导航竞态、CDP 监听器泄漏和 semver 预发布解析问题。
- 修复 Windows 原子写入、路径分隔符、临时目录清理、跨进程锁误删、配置丢失和 schema 不一致等兼容性问题。

### 文档
- 新增 ModelRouter 智能路由与自动降级文档。
- 新增 Hook 生命周期事件系统文档。
- 更新 README / README.en，补充 v0.1.7 的安全、审计、路由和 Hook 能力说明。
- 新增 v0.1.7 Release 说明文档。

## [0.1.6] - 2026-05-09

### 新增
- 新增 Ghost Native 学习闭环：在 turn end、pre-compress、session rotate、session end、delegation end 等边界捕获可复用经验，并沉淀到 `USER.md`、`MEMORY.md` 与 workspace skills。
- 新增 Ghost 学习审计账本与后台 review，记录 episode、review run 和受限工具动作，后台学习失败不会阻塞主对话。
- 新增 Typed Agent 与自定义 Agent 加载能力，支持用户级和项目级 Markdown agent 定义、工具范围、模型、技能、MCP、one-shot、权限模式和后台执行配置。
- 新增多智能体任务增强：checkpoint、AbortToken 链式取消、任务进度事件、任务持久化和结果注入改进。
- 新增统一斜杠命令体系，覆盖 `/help`、`/tasks`、`/skills`、`/tools`、`/learn`、`/clear`、`/compact`、`/session-metrics`、`/log` 等命令，并支持 Gateway/Channel 统一处理。
- 新增 7 层记忆系统指标、熔断器和 `/session-metrics` 观察入口。
- 新增 30+ 个记忆与压缩阈值配置项，可通过 `config.json5` 调整。
- 新增 OpenClaw 技能格式解析、gbrain skills 兼容加载，以及 RabitQ 可选向量索引后端。

### 调整
- DeepSeek 默认体验升级到 DeepSeek V4 Pro 方向，支持 1M 上下文、`reasoningEffort` 配置和 thinking/reasoning 参数注入。
- WebUI 支持 thinking/reasoning 内容流式显示，并改进连接状态、LLM 页面默认值和 agent progress 事件处理。
- skill 加载、CLI 自动补全、Gateway skills/search 与 SkillIndex 统一支持技能包/category 递归扫描和 meta-only skill 可见。
- 技能描述读取统一为 `meta.yaml`/`meta.json` → `SKILL.md` frontmatter → `SKILL.md` 正文，修复多行 YAML description 与搜索权重问题。
- 核心进化与 skill evolution 迁移到 durable workflow，使用 SQLite workflow store、claim/lease、step checkpoint 和后台 worker 推进长流程，避免阻塞 Agent 主循环。
- 记忆系统继续以 SQLite + FTS5 为主存储，并可选接入 RabitQ 做语义向量召回。
- 自学习写入链路增加统一安全扫描、写入守护、快照和撤销能力。

### 修复
- 修复 DeepSeek DSML 工具调用标签解析、跨 delta 分片过滤和 `reasoning_content` 丢失导致的请求错误。
- 修复 WebUI 与 CLI 中 thinking/reasoning 内容不显示、重复输出或日志缺失的问题。
- 修复 skill pack 深层 category、composite name 截断、子 skill 不可见、空目录误注册为 skill 等问题。
- 修复核心进化 tick 阻塞 select 循环导致 Agent 无法响应用户输入的问题。
- 修复多智能体任务生命周期、forked 子代理取消链路、结果注入、任务持久化和 Auto Memory 触发判断问题。
- 修复 Windows 配置原子写入、Python 脚本执行、session_id 冒号路径、versioning 路径分隔符等兼容性问题。
- 修复记忆压缩比例除零 panic、中文文本 UTF-8 边界 panic、配置传播缺失、SQL 注入/安全扫描/写入守护相关问题。

### 文档
- 新增 Ghost Native 学习设计文档。
- 新增统一斜杠命令、session metrics、OpenClaw 兼容、记忆阈值配置、日志命令、intent classifier/loadAllTools、自学习框架等设计文档。
- 更新 Ghost Maintenance 文档，明确它与嵌入式 Ghost 学习的边界。

## [0.1.5] - 2026-04-05

### 新增
- 统一技能运行时，支持 `rhai` 脚本执行链路。
- 增强技能版本管理、审计、演化与服务管理能力。
- 新增 Weixin、QQ 和 NapCatQQ 频道支持。
- 增加 memory 向量索引支持。
- 扩展 WebUI 在聊天、演化与连接状态方面的交互能力。
- 补充技能、CLI、provider 配置、MCP server 和路径访问策略等文档。

### 调整
- 简化技能执行模型与历史处理逻辑。
- 优化消息与工具调用流程，提升核心模块运行一致性。
- 增强 WeCom 长连接支持，并优化频道启动与状态展示。
- 优化 WebUI 聊天体验、消息渲染和前端测试覆盖。
- 更新定时任务的 cron / 时区处理逻辑。

### 修复
- 修复 provider 兼容性问题和部分配置边界情况。
- 修复 gateway / agent / scheduler 的稳定性问题以及重复输出问题。
- 修复路径解析、默认模型调用和媒体处理相关 bug。
- 修复 gateway 断开时 WebUI 卡顿问题。
- 修复 storage / tools / gateway 之间的 memory 规则不一致问题。

### 文档
- 补充并更新了大量中文与英文文档，覆盖技能、渠道、memory、provider 配置和 CLI 使用。
- 新增技能开发相关的 workflow / rules 文档。

## [0.1.4] - 2026-03-25

### 新增
- 当前追踪分支的首次公开版本。
- 核心 agent、provider、storage、scheduler、channels 和 skills 工作区 crate。
- 基础 WebUI 与 gateway 集成。
