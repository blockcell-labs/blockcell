# Blockcell 静态插件架构与开发指南

[开发者目录](./00_index.md) · [English](./en/18_static_plugins.md)

Blockcell 将插件实现编译进二进制，由宿主在启动时选择并创建实例。**使用已有插件只需修改配置；增加新的 Rust 实现需要注册并重新编译。** 宿主不会扫描目录或动态加载外部共享库。

如果你要控制某个 Agent 能使用哪些工具，或决定 Gateway 启动哪些渠道，请看「插件选择」。如果你要接入模型服务、知识源或存储后端，请先查「功能与扩展点」：这些能力有各自的配置入口，并不都使用 `plugins`。

## 1. 功能与扩展点

| 功能 | 提供的能力 | 如何选择或替换 |
| --- | --- | --- |
| 工具包 | 数据处理、文件操作、命令执行、HTTP、邮件、记忆、技能、NapCat 等 | `plugins` 选择 `tools.*`，工具策略和权限限制调用 |
| MCP | 外部服务提供的工具及按需发现 | `tools.mcp` 控制装配；`mcp.json` 定义服务，Agent 的 `allowedMcpServers`、`allowedMcpTools` 指定授权 |
| Skills | 技能发现、依赖检查、提示与脚本调度 | 技能目录提供资源，`tools.skills` 提供管理工具；技能开关和可用工具共同决定可用性 |
| 消息渠道 | 账号解析、入站监听、Webhook、出站发送、任务状态 | 根层 `plugins` 选择 `channel.*`，`channels.<名称>` 配置账号、凭据和连接方式 |
| 后台作业 | 记忆整理、心跳、维护、定时任务和进化 | 进程作业由根层选择，Agent 作业按各实例的有效插件计划装配 |
| 模型服务 | OpenAI 兼容、Anthropic 兼容、Ollama 三类协议；OpenAI 分为 Chat 和 Responses 两种接口 | `providers.<名称>` 与厂商预设确定协议、地址和凭据，由模型池创建适配器 |
| 记忆引擎 | 会话初始化、每轮结束后的记忆决策 | 宿主通过 `AgentServices::with_memory_engine` 注入 `MemoryEngine` |
| 记忆后端 | 结构化存储、向量索引、嵌入模型 | `MemoryBackendRegistry` 注册工厂，`memory` 下的后端字段选择实现 |
| 知识检索 | 用户画像、正式知识、会话、短期记忆、技能索引、知识图谱及自定义来源 | `SourceRegistry` 注册来源，`memory.knowledgeSystem.sources` 选择来源 |
| 运行时服务 | 会话存储、审计、联系人、知识索引、文件记忆、工具执行、Ghost 记忆提供者等 | 宿主通过 `AgentServices` 注入工厂或服务句柄 |

**判断扩展类型的关键是看谁调用它。** 模型主动调用的动作适合做工具；外部平台收发消息适合做渠道；进程持续运行的工作适合做后台作业；为提示上下文提供资料适合做知识源。只想换一个数据库索引或模型地址时，不需要新增工具或进程插件。

## 2. 宿主如何装配插件

```text
编译期：Rust 实现 + Cargo features → 当前二进制可用的实现
                                    │
启动时：配置 + 插件目录 ────────────→ HostPluginPlan
                                    ├─ 进程计划 → 渠道实例、后台作业
                                    └─ Agent 计划 → 工具目录、Cron、核心与技能进化作业

领域配置 + 服务工厂 ────────────────→ 模型池、记忆后端、知识源、AgentServices
                                    │
                       RuntimeBuilder::prepare → PreparedAgent
                                    │
                         ├─ 单次 CLI → 处理消息、等待后台任务、退出
                         └─ 交互 CLI / Gateway → 绑定通信与任务管理器、启动受监督的作业
```

三个入口都通过 [宿主装配器](../bin/blockcell/src/commands/runtime_builder/host.rs) 注入模型池、受限工具目录、记忆和工作流。Agent 身份在绑定共享任务管理器前确定，任务事件按身份投递。`/clear` 使用对应运行时的响应缓存。Gateway 为所有启用的 Agent 准备运行时并加载选中的 Cron 存储，全部成功后才启动 Agent 循环。

开发常驻作业时，将可能失败的资源加载放在准备阶段。启动阶段先订阅关闭信号，再创建任务并立即交给宿主监督器。跨 Agent 的进程作业通过 `runtime_jobs` 注册，不从 HTTP 或 CLI 模块启动；单次命令不运行常驻作业。

### 目录、计划与实例

- **目录**说明有哪些实现。[`Descriptor`](../crates/core/src/plugin.rs) 声明插件 ID、作用域、依赖 `requires`、贡献 `contributions` 和可选替换关系 `replacement`。描述符不持有凭据、连接或运行中的任务。
- **计划**决定本次启动使用哪些实现。[`HostPluginPlan`](../bin/blockcell/src/commands/plugin_plan.rs) 收集工具包、作业和渠道目录，校验编译可用性、选择范围及依赖，再为各 Agent 派生工具计划。缺失依赖会报错，不会自动扩大选择范围。
- **实例**由各领域的工厂创建。渠道按账号创建路由和监听器；作业返回任务句柄；工具工厂返回工具实例。宿主负责跟踪任务、发送关闭信号及等待退出。

`Scope::Process` 表示由宿主进程统一管理，不表示每种插件只能有一个实例。例如一个 WhatsApp 插件可以管理多个账号。`Scope::Agent` 表示每个 Agent 都可以在上级允许的范围内选择该插件。

### 代码依赖方向

| 层次 | 主要代码 | 职责 |
| --- | --- | --- |
| 声明与校验 | [Core 插件目录](../crates/core/src/plugin.rs)、[公开配置](../crates/core/src/config/plugins.rs) | 描述插件、校验依赖、解析选择规则 |
| 接口契约 | [model-api](../crates/model-api/src/)、[channel-api](../crates/channel-api/src/)、[tool-api](../crates/tool-api/src/)、[runtime-api](../crates/runtime-api/src/) | 定义各领域共享的类型、接口和句柄 |
| 领域实现 | [providers](../crates/providers/src/)、[channels](../crates/channels/src/)、[tools](../crates/tools/src/)、[storage](../crates/storage/src/)、[dream](../crates/dream/src/) | 实现协议、工具、持久化和后台业务 |
| 宿主装配 | [host-services](../crates/host-services/src/services.rs)、[RuntimeBuilder](../bin/blockcell/src/commands/runtime_builder.rs) | 选择实现、注入工作区与资源、组装运行时 |
| Agent 执行 | [AgentServices](../crates/agent/src/runtime/services.rs)、[AgentRuntime](../crates/agent/src/runtime.rs) | 通过契约使用服务，协调会话、权限和执行顺序 |

开发时让宿主依赖具体实现，让 Agent 依赖所需接口。例如，NapCat 工具通过 `channel-api` 的连接接口发送请求，不需要导入 `channels` 的 WebSocket 实现。

## 3. 插件选择

### 可写入 `plugins` 的完整 ID

| 作用域 | 插件 ID | 用途 |
| --- | --- | --- |
| Agent | `tools.filesystem`、`tools.filesystem.operations`、`tools.data`、`tools.crypto` | 文件读写与检索、文件操作、数据处理、加解密 |
| Agent | `tools.execution`、`tools.discovery`、`tools.mcp` | 命令和技能脚本、`tool_search`、MCP 服务 |
| Agent | `tools.planning`、`tools.agents`、`tools.scheduler`、`tools.alerts`、`tools.messaging` | 计划、委派与任务、定时作业、提醒、消息 |
| Agent | `tools.memory`、`tools.memory.maintenance`、`tools.sessions.recall`、`tools.knowledge`、`tools.skills` | 记忆访问与维护、会话回忆、知识图谱、技能管理 |
| Agent | `tools.web`、`tools.browser`、`tools.http`、`tools.email`、`tools.streams`、`tools.network` | 搜索与抓取、浏览器、HTTP、邮件、订阅、网络监控 |
| Agent | `tools.camera`、`tools.audio.transcription`、`tools.audio.speech`、`tools.images`、`tools.video`、`tools.ocr` | 拍摄、语音转写与合成、图像、视频、文字识别 |
| Agent | `tools.system`、`tools.apps`、`tools.termux`、`tools.toggles`、`tools.community`、`tools.charts`、`tools.office` | 系统与进化、应用、Termux、开关、社区、图表与文档 |
| Agent | `tools.napcat.groups`、`tools.napcat.users`、`tools.napcat.messages`、`tools.napcat.extensions` | NapCat 群组、用户、消息与扩展工具 |
| Process | `job.dream`、`job.heartbeat`、`job.ghost_maintenance` | Dream 记忆整理、心跳、Ghost 维护 |
| Agent | `job.cron`、`job.core_evolution`、`job.skill_evolution` | 定时执行、核心进化、技能进化 |
| Process | `channel.telegram`、`channel.whatsapp`、`channel.discord`、`channel.slack` | Telegram、WhatsApp、Discord、Slack |
| Process | `channel.feishu`、`channel.lark`、`channel.dingtalk`、`channel.wecom` | 飞书、Lark、钉钉、企业微信 |
| Process | `channel.qq`、`channel.napcat`、`channel.weixin` | QQ、NapCat、微信 |

公开 ID 以 [`PUBLIC_PLUGINS`](../crates/core/src/config/plugins.rs) 为准。渠道与 NapCat 工具包还必须包含在当前构建中。`data_process` 等工具名、模型厂商名和知识源 ID 都不能直接写入 `plugins`。

### 按进程和 Agent 缩小范围

配置文件为 `~/.blockcell/config.json5`。下面的例子在整个进程中排除 Telegram 和 Dream，只对 `support` 这个 Agent 排除数据处理工具包。示例假设当前构建包含 Telegram。

```json5
{
  plugins: { exclude: ["channel.telegram", "job.dream"] },
  agents: {
    list: [
      { id: "support", plugins: { exclude: ["tools.data"] } }
    ]
  }
}
```

选择按 `plugins` → `agents.defaults.plugins` → `agents.list[].plugins` 逐层生效。根层可选择两种作用域；后两层只能选择 Agent 插件。一个 Agent 的局部选择不会改变其他 Agent 的工具目录。

| 写法 | 含义 |
| --- | --- |
| 省略 `plugins` | 根层使用当前构建的默认组合；子层继承上级允许的范围 |
| `exclude: ["tools.data"]` | 移除数据处理包，保留其余默认工具组合 |
| `only: ["tools.data"]` | 只装配数据处理工具包，不追加其他默认工具包；写在根层还会排除全部渠道和 Dream |
| `only: []` | 在该层不选择任何插件；写在 Agent 层不会关闭进程渠道和作业 |

只想关掉某一项时使用 `exclude`。`only` 是完整白名单，不是增量添加。未知、未编译、重复、作用域错误的 ID，以及同时出现在 `only` 和 `exclude` 中的 ID 都会报错。子层不能用 `only` 恢复上级排除的插件。

**插件选择不等于授权。** 选中工具包后，调用仍须通过工具策略、权限范围、路径限制及必要的用户确认。选中渠道后，还需要启用渠道、提供有效账号配置并为 Gateway 指定归属。修改插件组合后重启对应宿主；配置保存或 reload 不会替换正在运行的实例。

### 配置的保存与生效

- **并发编辑**：`GET /v1/config` 返回 `_revision`，结构化 PUT 必须原样带回；`GET /v1/config/raw` 返回 `content` 和 `revision`，原文 PUT 同时提交两者。保存成功后使用响应的 `revision`。冲突时保留草稿，重新读取并合并，不要只替换版本号重试。
- **局部保存**：`PATCH /v1/config` 的 `network` 域提交 `previous` 和 `value`，只比较网络设置；`models` 域提交 `revision`、`providers`、`modelPool`、`model` 和 `provider`。修改服务地址、协议或代理时不能沿用掩码密钥。

- **保存**：CLI `config set`、Gateway 结构化与原文配置接口、渠道和 Ghost 局部修改共用[宿主配置校验](../bin/blockcell/src/commands/host_config.rs)。Core 负责 JSON5、字段和基础选择规则，宿主负责当前构建的插件目录、各 Agent 的有效计划、记忆后端和知识源。校验通过后才原子替换文件。
- **读取**：`Config::load_or_default` 仅在内存中补齐默认值，不创建或改写文件。配置页面展示磁盘内容，不代表正在运行的插件组合。磁盘损坏时，部分只读视图可展示启动快照；局部更新不会用快照覆盖损坏文件。可通过原文接口提交修复后的完整 JSON5。
- **校验**：`POST /v1/config/reload` 只检查磁盘配置，不启动工厂、替换实例或证明外部服务可用。
- **生效**：`HostPluginPlan` 绑定启动时启用的 Agent 及其插件选择。新增 Agent 或改变插件组合需要重启。已启动的 Ghost 定时维护服务按周期读取自身业务参数，读取失败时保留上次有效参数并重试。

### 插件管理 API

以下接口需要管理凭据，默认 WebUI V2 的登录会话不具备此权限。静态插件选择与 Desktop 的前端插件管理是不同机制。

配置页中的插件目录使用 `GET /v1/config/plugins`。每行包含 `id`、`scope`、`requires` 和保存后的选择结果。`selected` 表示计划选中，`not_compiled` 表示当前构建不可用，`excluded` 和 `not_included` 分别表示被排除和未进入白名单；`path` 指向决定该结果的配置位置。Agent 级插件的 `agents` 显示各 Agent 的结果，进程级插件不参与 Agent 选择。

`PUT /v1/config/plugins` 接收 `previous` 和 `selection` 两个根层选择对象。`previous` 必须与磁盘中的当前选择一致；冲突后应刷新再编辑。`selection` 缺省 `only` 时继承可用集合，`only: []` 则清空选择。保存不修改 Agent 覆盖项。`restartRequired` 比较磁盘与启动配置解析出的插件集合，不是服务健康检查，也不表示凭据或其他设置已生效。

### MCP 与技能的调用边界

`tools.mcp` 不代表允许调用任何服务。Agent 可按服务名授权，也可以只授权一个完整的 `服务名__工具名`。例如 `agents.defaults.allowedMcpTools: ["reports__summary"]`。管理端的服务目录不代表某个 Agent 的授权。仅需发现工具时可以选择 `tools.discovery`，无需同时装配命令执行包。

技能使用目录内的 `meta.yaml`、`meta.json` 或 `SKILL.md` 元数据。`name` 是调用名，目录相对路径用于定位资源。`requires.tools` 是必需依赖；声明多种候选工具时，至少一种可用才可调度。声明不会授予权限。Rhai 通过父注册表调用已声明工具，不能恢复被排除的包，也不能代替用户确认。查看目录时区分 `enabled`（开关）与 `available`（当前是否可用）。

### 示例：将 WhatsApp 账号交给指定 Agent

```json5
{
  agents: { list: [{ id: "support" }] },
  channels: {
    whatsapp: {
      enabled: true,
      defaultAccountId: "service",
      accounts: {
        service: { enabled: true, bridgeUrl: "ws://127.0.0.1:3001" }
      }
    }
  },
  channelAccountOwners: { whatsapp: { service: "support" } }
}
```

这里假设本地 WhatsApp 桥已在示例地址运行。`defaultAccountId` 决定未指定账号时从哪个账号发送；`channelAccountOwners` 决定入站消息交给哪个 Agent。两者用途不同。账号没有单独绑定时，Gateway 查找 `channelOwners.<渠道名>`；交互 CLI 不启动明确归属其他 Agent 的账号。

## 4. 开发一个可选工具包

以 `tools.data` 为例：插件 ID 是 `tools.data`，模型看到的工具名是 `data_process`。一个包可以提供多个工具，用户按包选择，模型按工具名调用。

**第一步：实现工具。** 在 `crates/tools` 中实现 `Tool` 的 `schema`、`validate` 和异步 `execute`。从 `ToolContext` 读取当前工作区、会话和服务，不要自行推断 Agent 路径。可参考[完整工具实现示例](../tests/fixtures/acceptance_delivery/tool_package.rs)。

**第二步：注册工厂。** 在 [`BUILTIN_PACKAGES`](../crates/tools/src/builtin_plugins.rs) 中使用 `package!`。下面的 `data` 是接收 `&BuiltinToolContext`、返回 `Vec<Arc<dyn Tool>>` 的工厂。

```rust
package!("tools.data", data, &["data_process"]),
```

宏从工具名生成 `Scope::Agent` 描述符和贡献清单。需要声明依赖时可使用 `selectable_package` 显式传入 `Descriptor`。每个工具名只能由一个包提供，工厂实际返回的 `schema.name` 集合必须与声明一致。

**第三步：公开选择入口。** 假设新包叫 `tools.report`，在 [Core 的 `public_plugins!`](../crates/core/src/config/plugins.rs) 中添加 `TOOLS_REPORT => ("tools.report", Scope::Agent),`，并在注册项中引用该常量。宿主从工具目录收集描述符，不需要在 Agent 消息循环中增加分支。

**第四步：验证行为。** 分别测试默认选择、`only`、`exclude` 和两个 Agent 使用不同配置的情况。确认排除后工厂不执行、工具不出现在目录中、直接调用也不能绕过限制。普通工具使用常规注册路径，不使用 `register_host_granted` 绕过授权。

## 5. 开发渠道或后台作业

### 消息渠道

1. 在 Core 声明渠道与账号配置，登记 `channel.<名称>` 和 `Scope::Process`。在 `crates/channels` 与 CLI 的 `Cargo.toml` 中声明并转发 Cargo feature。
2. 在 [account.rs](../crates/channels/src/account.rs) 中将配置展开为独立账号。每个实例只接收自己的渠道配置，通过 `ChannelContext` 获取身份、归属、媒体目录、入站队列和关闭信号。
3. 在 [factories.rs](../crates/channels/src/manager/factories.rs) 创建 `ChannelInstance`。需要复用长连接时返回对应的 `ChannelSender`；仅使用 Webhook 的渠道可以不提供监听器工厂。
4. 在 [`channel_plugins!`](../crates/channels/src/manager/plugins.rs) 绑定账号解析、发送、监听器工厂和可选的 Webhook 工厂。在 [schema.rs](../crates/channels/src/schema.rs) 声明管理字段、类型与敏感信息掩码。
5. 验证未编译、未选择、停用、无效账号、跨账号收发、重连及关闭。Webhook 还要验证签名、请求大小限制和未选择时路由不存在。

宿主使用 `ChannelManager::assemble` 创建路由，`prepare_listeners` 返回待运行的任务，`dispatch_outbound_msg` 按渠道与账号发送。Gateway 通过 `webhook_router` 挂载路由。协议代码不放进 CLI 或 Gateway 的启动函数。详见[渠道插件说明](../crates/channels/README.md)。

### 执行与委派

实现 `AgentLoop::run` 时通过 `TurnContext` 读取消息、预算快照和取消状态，接收会话追加输入、登记后台任务，或调用 `run_default()`。不要在策略中重新装配运行时。通过 `RuntimeHandle::subagents()` 发起 Fork、Typed 或 Independent 委派；子任务的工具授权受父级限制，后台结果按来源账号回传。有限预算下同一预算组一次只接受一个在途模型请求，并发冲突会被拒绝；费用按实际用量结算，单次请求仍可能超额。

### 后台作业

进程作业还受业务开关和宿主能力约束，例如 Dream 需要 `memory.memorySystem.layer6.enabled`，心跳需要入站通道。Agent 作业在宿主的 Agent 计划中选择，进化服务由 `AgentWorkflows` 装配。`tools.scheduler` 提供管理工具，`job.cron` 控制定时执行，两者独立。外部渠道返回投递错误时，Cron 记录 `DeliveryFailed`，不会为补发而重新推理。WebSocket 确认仅代表本地广播，不代表客户端已读。

在 [`PROCESS_JOBS`](../bin/blockcell/src/commands/runtime_jobs.rs) 中注册 `ProcessJobRegistration`，提供 `Scope::Process` 描述符、唯一的 worker 名、关键性、排除提示和启动工厂。工厂签名为 `fn(ProcessJobContext<'_>) -> anyhow::Result<JobStart>`，可参考[作业工厂示例](../tests/fixtures/acceptance_delivery/process_job.rs)。

| 工厂结果 | 宿主行为 |
| --- | --- |
| `Started(handle)` | 立即登记任务句柄，关停时通知任务并等待退出 |
| `Disabled` / `Unavailable` | 业务关闭或允许降级的依赖不可用；不登记任务，跳过依赖该作业的后续作业 |
| `Err` | 终止启动，由入口回滚已登记任务；工厂清理自己尚未交付的资源 |

计划排除的作业不会调用启动工厂。用 `requires` 声明作业依赖，不要依靠注册表顺序或固定延时。若希望用户可单独选择这个作业，还需在 `public_plugins!` 中登记对应的 Process ID。

## 6. 扩展模型、记忆与知识库

### 接入模型服务

先判断服务使用哪种协议。如果兼容 OpenAI Chat、OpenAI Responses、Anthropic 或 Ollama，优先使用已有适配器。仅地址、凭据或模型名不同时，配置 `providers.<名称>` 即可。需要共享厂商默认值时，在 [`PROVIDER_PRESETS`](../crates/core/src/config/provider.rs) 定义预设。

只有请求、流式事件或工具调用的协议确实不同时，才需要扩展 `ApiType`，在 [providers](../crates/providers/src/) 实现 `Provider`，并在[协议工厂](../crates/providers/src/factory/plugins.rs) 中添加分派。模型名前缀用于选择厂商，不用于覆盖协议。详见[代理与 Provider 配置](18_proxy_and_provider_config.md)和[模型池](20_provider_pool.md)。

### 添加知识源

内置来源有 `user-profile`、`knowledge`、`session`、`short-term`、`skill-index` 和 `knowledge-graph`。省略 `sources` 时使用前五项；显式列表会替换默认列表，空列表表示不选择检索来源。

下面的示例增加一个只读的内存 FAQ 来源，按查询文本匹配条目，不需要新增数据库或修改 Agent 消息循环。

```rust
use blockcell_core::Result;
use blockcell_knowledge::{KnowledgeRequest, KnowledgeSource, SourceRegistry};
use std::sync::Arc;

struct TeamFaq(Vec<String>);

impl KnowledgeSource for TeamFaq {
    fn id(&self) -> &'static str { "team-faq" }

    fn search(&self, request: &KnowledgeRequest<'_>) -> Result<Vec<String>> {
        Ok(self.0.iter()
            .filter(|entry| entry.contains(request.query))
            .take(request.limit)
            .cloned()
            .collect())
    }
}

fn knowledge_sources(entries: Vec<String>) -> Result<SourceRegistry> {
    let mut sources = SourceRegistry::default();
    sources.register(Arc::new(TeamFaq(entries)))?;
    Ok(sources)
}
```

接入宿主时有两个位置必须使用相同的注册内容：

1. **启动预检**：在 [`HostPluginPlan::from_config`](../bin/blockcell/src/commands/plugin_plan.rs) 选择知识源时使用包含 `team-faq` 的注册表。只修改运行时注入，启动时会报未知来源。
2. **运行时装配**：通过 `services.with_knowledge_sources(sources)` 将注册表传给 `AgentServices`。建议由同一工厂构建两处目录，避免预检和执行使用不同的来源集合。

注册并重新编译后，在配置中选择来源：

```json5
{
  memory: {
    knowledgeSystem: { sources: ["knowledge", "session", "team-faq"] }
  }
}
```

[`RetrievalOrchestrator`](../crates/knowledge/src/lib.rs) 汇集结果、去重并限制条数。来源 ID 未注册或重复属于配置错误；已注册来源在一次查询中返回错误时，检索器记录告警并继续查询其他来源。多 Agent 部署中，私有资料应按 `request.paths` 或当前 Agent 的服务工厂隔离。

### 替换记忆实现

| 要替换的部分 | 配置字段 | 内置实现 | 注册方法 |
| --- | --- | --- | --- |
| 结构化存储 | `memory.storeBackend` | `sqlite` | `register_store` |
| 向量索引 | `memory.vector.indexBackend` | `rabitq` | `register_index` |
| 嵌入模型 | `memory.vector.embeddingBackend` | `openai-compatible` | `register_embedding` |

以上方法属于 [`MemoryBackendRegistry`](../crates/host-services/src/memory.rs)。扩展时让配置预检和实际打开后端的代码使用相同的工厂目录。`StoreFactory` 返回具体的 `MemoryStore`，不能仅凭一个新 ID 接入任意数据库；向量索引和嵌入工厂则分别通过 `VectorIndex`、`Embedder` 接口提供实现。

如果要改变的是会话初始化或轮后处理策略，实现 [`MemoryEngine`](../crates/memory/src/engine.rs) 的 `start` 和 `after_turn`，通过 `AgentServices::with_memory_engine` 注入。替换知识索引使用 `with_knowledge_index_factory`；增加检索来源使用 `with_knowledge_sources`。三者分别决定**怎样处理记忆、怎样访问索引、从哪里查找资料**。详见[记忆系统](05_memory_system.md)。

### 意图、提示与学习策略

宿主通过 `AgentServices::with_intent_policy` 注入 `IntentClassificationPolicy`，替换内置分类与配置扩展规则。分类只提供意图提示，不授予工具权限；采用静态工具范围且关闭 `lexicalHints` 时跳过分类。未注入策略时使用内置分类和启用的配置规则。

实现 `PromptSection` 并向 `runtime.context_builder().prompt_registry()` 注册章节。`modes()` 声明适用的交互模式，默认适用全部模式；非编码章节可返回 `InteractionMode::NON_CODING`。候选作用域内容按候选行为渲染，不作为系统指令。

`AgentServices::with_learning_policy` 接收 `blockcell_learning::LearningPolicy`。`nudge_config` 决定技能提醒参数，`decide_ghost` 决定学习边界的审核动作。审核预约、并发限制与释放由协调器管理，策略不负责启动后台任务。

### 运行时事件与观测

日志、指标和通知插件实现 `blockcell_kernel::AgentEventObserver`，通过 `runtime.event_bus().register_observer(spec, observer)` 注册。`observe` 只读访问上下文和事件；失败会记录告警，不会拒绝工具。宿主保留返回的 `ScopeId`，在插件关闭时调用同一总线的 `unregister(id)`。总线按派发快照排序，调用前按注册 ID 再取一次监听器；已注销的排队项会跳过，已取出的回调不会被取消。

`ListenerSpec` 的优先级按从小到大排列，同级按注册顺序执行。多 Agent 共享总线时，使用 `ScopeTarget::AgentSession { agent_id, session_id }` 同时限定两个标识；`Session` 只匹配会话名。需要拒绝调用或改写参数的插件实现 `AgentEventListener`，仅 `ToolPreExecute.arguments` 能在成功返回 `Continue` 后提交。

会话日志的 `tool/call` 记录尝试，`admitted` 表示是否通过准入。WebSocket 只为通过准入的调用发送 `tool_call_start`，被拒绝的调用仍有结果。使用 `agent_id`、`session_id`、`turn_id`、`call_id` 关联调用，审计中的 `trace_id` 对应回合 ID。内置输出会遮蔽结构化工具参数和结果中的凭据字段，插件自行导出数据时也要脱敏，不能假定自由文本没有敏感信息。

### 工具权限与审批

非 WebSocket 渠道按提示回复 `yes <request_id>` 或 `no <request_id>`。单独回复 `yes`、`no` 或回复其他编号不会消费待审批请求。

插件注册决定宿主可以构建哪些工具，不代表每个 Agent 都可以调用。Agent 的 `denyTools` 同时用于运行时、CLI 直接调用、技能嵌套调用和 MCP 搜索过滤。MCP 搜索只提供发现能力，不发放调用授权。

`ToolPolicy` 对 Shell 调用检查原始名称、`shell` 和最终动作名，按 `deny`、`ask`、`allow` 的优先级选择结果。工具策略文件缺失时使用默认规则；文件存在但无法读取、解析或版本不受支持时拒绝调用。CLI 直接调用与技能嵌套调用不能发起交互审批，遇到 `ask` 时拒绝执行。

`tools.exec.sandboxPolicy` 支持 `read-only`、`workspace-write`、`full-access`。`workspace-auto` 不自动批准 Shell 超出配置范围的权限请求。工具作者应声明执行环境和确认要求，嵌套调用必须传递宿主的路径准入回调，不能把外层确认当作新调用的授权。

### 持久化与数据生命周期

默认 Agent 保留原向量路径。命名 Agent 的绝对路径向量库及配套文件按 Agent 隔离，共享 URI 使用独立表名。历史共享索引不能可靠区分来源，命名 Agent 应从自己的数据重建索引。

切换版本前停止活跃宿主，保留锁文件。升级器需要独占宿主活动锁并确认失败时可以安全恢复；存在非默认插件选择或未决 Cron 执行记录时，无法确认旧版本能执行相同限制，自动切换也会被拒绝。不要删除配置、执行记录或锁文件来绕过检查。

插件使用宿主传入的 `Paths` 定位数据。`default` 使用根目录，命名 Agent 使用 `agents/<目录名>`。配置校验会拒绝映射到同一目录名的不同启用 Agent。插件不要自行拼接 Agent ID 或会话键作为文件名。

`blockcell-storage` 内部的 SQLite 写库通过 `sqlite::open` 配置连接，在同一个 `IMMEDIATE` 事务内执行建表、索引重建和版本更新。各存储模块提供自己的初始化函数，不在其中另开事务。初始化失败会回滚本次迁移；知识索引遇到更高的库版本会拒绝打开。只读图谱查询不执行迁移。

会话追加通过 `SessionStore` 持锁更新，消息和元数据一次替换。清理时先删除事件日志和计数标记，再删除主文件。多文件删除不是原子事务，失败后可以重试；锁文件保留用于后续同步。

## 7. 验证与排查

在仓库根目录按扩展范围运行：

```bash
cargo fmt --all -- --check
cargo test --locked -p blockcell-tools
cargo test --locked -p blockcell-knowledge
cargo test --locked -p blockcell-channels --no-default-features
cargo check --locked -p blockcell --no-default-features --tests
make webui-dist
cargo test --locked --workspace
```

验证用户实际使用的 CLI 和 Gateway 入口时，先构建当前二进制，再运行本地集成测试：

```bash
npm --prefix webui-v2 ci
npm --prefix webui-v2 run build
cargo build --locked -p blockcell
BLOCKCELL_TEST_BINARY="$PWD/target/debug/blockcell" python3 -B tests/test_plugin_public_config.py
```

| 现象 | 优先检查 |
| --- | --- |
| 配置提示 `unknown plugin` | 是否把内部包名或工具名当成公开 ID；新 ID 是否已登记到 `PUBLIC_PLUGINS` |
| 配置提示 `unavailable in this build` | 当前二进制是否编译了对应 feature；`exclude` 中的 ID 同样需要可用 |
| 工具或渠道意外消失 | 从根层开始检查 `only`，再检查默认 Agent 和具体 Agent 的选择 |
| 目录中能看到工具，但调用被拒绝 | 检查工具策略、作用域、路径、开关和确认要求，不要通过扩大插件选择绕过授权 |
| 渠道已配置但没有收到消息 | 用 `blockcell channels status` 查看离线配置，再查 Gateway 的 `GET /v1/channels/status`、账号归属及协议日志 |
| 新知识源或记忆后端在启动时被拒绝 | 检查启动预检与运行时是否使用相同的注册表 |

渠道状态中的 `running` 表示监听任务正在执行，`webhookReady` 表示路由已挂载。两者都不代表第三方平台已认证成功；端到端验证需要实际收发一条消息。
