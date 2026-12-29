# 第12篇：blockcell 架构深度解析 —— 为什么用 Rust 写 AI 框架

[开发者目录](./00_index.md) · [English](./en/12_architecture.md)

**当前结构（2026-12-11）**：workspace 共 19 个成员，包含独立的 Memory、Learning 领域 crate。Agent 使用纯领域策略及 kernel/API/security，具体后端由宿主通过 host-services 显式装配；scheduler 默认依赖图不引入 Dream/Agent。下方整体架构与 Crate 结构描述本批工作区，其余章节保留既有设计和历史示例，不能作为当前依赖或验收结论。

本批计划见 [Agent 宿主装配迁移](design/2026-12-11-agent-host-services-migration.md)，批38实现与验收见 [Memory/Learning 领域边界](design/2026-12-11-memory-learning-domain-boundaries.md)，前批边界与验收见 [Agent 运行时解耦复审](design/2026-12-11-agent-runtime-decoupling-review.md) 和 [最终边界审计](design/2026-12-11-agent-runtime-final-boundary-audit.md)。前序设计见 [内核与实现拆分记录](design/2026-12-10-static-plugin-kernel-split.md)、[AgentServices 构造注入](design/2026-12-10-static-plugin-agent-services.md) 与 [工具体执行端口](design/2026-12-10-static-plugin-tool-execution.md)。

**本批状态：Memory/Learning领域与scheduler默认链已完成，当前macOS范围M1–M5为5/5。** 完整Rust工作区3458通过、0失败、17既有ignored，实际进程及最终产物证据见上方批38记录；精简/全feature另做编译和图验证。跨平台验证按用户要求暂缓，不宣称Linux/Windows或其他未运行平台完成。

---

## 开篇：一个反直觉的选择

AI 框架通常用 Python 写。LangChain、AutoGPT、CrewAI……几乎所有知名的 AI 智能体框架都是 Python。

blockcell 选择了 Rust。

这不是为了"炫技"，而是有深思熟虑的工程理由。本篇从架构角度深度解析 blockcell 的设计决策。

---

## 整体架构图

此图表示**运行时装配与消息流**，不是 Cargo 依赖图。宿主选择具体实现，通过 API 契约向 Agent 注入句柄与工厂。

```mermaid
flowchart TD
    entry["CLI / Desktop / WebUI V2 / Gateway"] --> host["bin/blockcell：宿主装配"]
    channels["渠道消息"] --> router["AgentRouter / RuntimePool"]
    router --> agent["Agent：回合执行、上下文与任务编排"]
    host --> services["host-services：选择工具、存储、技能等后端"]
    host --> provider["选择 Provider 实现"]
    services -. "经 runtime-api / tool-api 注入服务" .-> agent
    provider -. "经 model-api 注入模型接口" .-> agent
    host --> router
    host --> scheduler["scheduler：通用后台调度"]
    host --> dream["Dream：宿主业务插件"]
    agent --> outbound["响应与出站消息"]
```

Memory/Learning 提供独立领域策略，Agent 负责运行时调用与编排；文件、数据库、工具执行和技能目录等具体后端由宿主显式选择。运行时调用某个已注入的工具或存储端口，并不表示 Agent crate 依赖 tools/storage 的具体实现。

---

## 当前版本补充：多 Agent 运行时池

当前版本的 blockcell 已不是“单个 `AgentRuntime` 处理所有入口”的结构，而是：

- `default` agent 继续复用 `~/.blockcell/` 根目录
- 非 `default` agent 使用 `~/.blockcell/agents/<ID>/` 下的独立 `workspace / sessions / audit`
- Gateway 会为启用的 agent 建立独立 runtime，并按 `channelAccountOwners.<channel>.<accountId>` → `channelOwners.<channel>` 的优先级路由外部消息
- `intentRouter` 负责把“意图 → 工具集合”的映射完全放进配置，而不是写死在运行时代码里
- `TaskManager` 会把后台任务状态持久化到 `workspace/.blockcell/tasks/`；重启后未完成任务会以失败状态恢复，不会自动重放执行；实时进度仍以 WebUI/Gateway 事件为准

这套设计让“多 agent + 可配置工具路由 + WebUI 实时任务视图”成为默认能力，而不再依赖过期的文件快照。

---

## 当前版本补充：SystemEventOrchestrator 与后台主动汇报

blockcell 现在多了一条结构化的后台事件链路，用来承接“系统在后台做了什么，何时该主动告诉用户”：

- `HeartbeatService` 仍然只是**定时 Prompt 注入器**
  - 它继续读取 `HEARTBEAT.md` 并向 Agent 投递内部消息
  - 它**不负责**事件聚合、摘要合并、主动通知编排
- `AgentRuntime::run_loop` 的 `tick_interval` 分支里新增了 `SystemEventOrchestrator` 调用
  - 负责读取 `system_event store`
  - 将 `Critical` 事件转成即时通知
  - 将 `Normal` 事件压入 `main session summary queue`
  - 在到达阈值或等待超时后，统一渲染为简洁摘要并投递
- Phase 1 只接入两个 producer：
  - `TaskManager`：后台子任务生命周期事件（`task.created / running / completed / failed`）
  - `CronService`：定时任务派发生命周期事件（`cron.job_started / completed / failed`）

当前限制也需要明确：

- 只支持 `MainSession` 汇总与投递
- 事件存储与摘要队列都还是**进程内内存**，重启后不会恢复
- 主会话目标通过“每个 agent 最近一次交互式入站消息”记忆
- 若当前 agent 还没有主会话目标，事件仍会被记录，但不会强行外发

这意味着 blockcell 的“主动性”已经开始从某个 prompt/agent 的临时判断，下沉为平台级基础设施。

---

## Crate 结构

当前 Cargo workspace 有 **19 个成员**：1 个可执行宿主与 18 个库 crate。

```
blockcell/
├── bin/blockcell/          # CLI/Gateway 入口，显式选择插件与装配运行时
└── crates/
    ├── core/               # 配置、路径、共享类型、错误
    ├── kernel/             # 事件总线、作用域、Waterfall 等运行时机制
    ├── model-api/          # 模型调用契约
    ├── runtime-api/        # 运行时服务、持久化等端口与 DTO
    ├── tool-api/           # 工具契约、目录与执行端口
    ├── security/           # 共享安全规则与受限扫描机制
    ├── memory/             # 独立 Memory 领域：记忆提取、注入与恢复策略
    ├── learning/           # 独立 Learning 领域：学习决策、协调、去重与节流
    ├── agent/              # Agent 回合执行、上下文、意图与任务编排
    ├── host-services/      # 宿主默认服务装配，显式绑定具体后端
    ├── dream/              # Dream 业务插件，显式使用 Agent 与宿主服务
    ├── tools/              # 50+ 内置工具 + 工具注册表
    ├── skills/             # Rhai 引擎、技能管理、进化服务
    ├── storage/            # SQLite 记忆、会话、工作流、账本与 RabitQ 向量索引
    ├── channels/           # 消息渠道适配器
    ├── providers/          # LLM Provider 客户端
    ├── scheduler/          # 通用后台调度，Dream 兼容入口按 feature 启用
    └── updater/            # 自升级工具
```

以下是**关键 workspace crate 的 normal 依赖边**，箭头从使用方指向被依赖方；省略第三方依赖与部分共享契约边，不表示运行时消息流：

```
bin/blockcell → agent / host-services / dream / scheduler
              → tools / storage / skills / providers / channels / updater

agent → memory / learning
      → core / kernel / model-api / runtime-api / tool-api / security
memory → core / runtime-api / model-api / security
learning → memory / core / runtime-api / model-api / tool-api

host-services → agent / memory / tools / storage / skills
              → core / model-api / runtime-api / tool-api
dream → agent / host-services / storage / core / model-api

scheduler（默认）→ core / runtime-api / skills / storage
scheduler（显式 dream feature）→ dream
```

Agent 的 normal/build 依赖不包含 tools、storage、skills 或 host-services；集成测试使用这些实现的 dev-dependency 不属于生产依赖边。Memory/Learning 的领域算法归各自 crate，Agent 保留运行时编排与必要的兼容转发，不保留一份旧领域算法副本。

`host-services` 依赖具体实现并构造服务，再由可执行宿主注入 Agent。`bin/blockcell → dream → agent/host-services` 是正常的宿主业务装配路径；它不意味着 scheduler 默认也依赖 Dream 或 Agent。

scheduler 的 `dream` 兼容 feature 仍显式启用 `dep:blockcell-dream`，保留旧公共导入路径。默认 feature 为 `napcat`，其中 `blockcell-dream?/napcat` 仅在 Dream 已被启用时转发 feature，不会自行启用 Dream；因此默认 scheduler 的 workspace 依赖仅为 core/runtime-api/skills/storage。此处描述声明与边界，最终解析图及 Rust 回归结果由主线程验证后统一记录。

---

## 为什么选择 Rust

### 理由一：内存安全 = 可信计算基

blockcell 的设计理念是 **TCB（Trusted Computing Base，可信计算基）**。

Rust 宿主是整个系统的安全边界。AI 生成的代码（Rhai 脚本）在这个边界内运行，无法突破。

Python 的问题是：内存错误、类型错误、并发问题都可能在运行时出现，很难在编译期发现。Rust 的所有权系统在编译期就排除了这些问题。

```rust
// Rust 编译器会在编译期拒绝这段代码
fn bad_code() {
    let data = vec![1, 2, 3];
    let ref1 = &data;
    data.push(4);  // 错误：不能在有不可变借用时修改
    println!("{:?}", ref1);
}
```

### 理由二：异步并发 = 高效多任务

blockcell 需要同时处理：
- 多个消息渠道的轮询
- 多个后台任务的执行
- 定时任务的调度
- WebSocket 连接的维护

Rust 的 `tokio` 异步运行时让这一切都在**单进程内高效运行**，没有 Python GIL 的限制：

```rust
// 多个任务并发运行，互不阻塞
tokio::select! {
    msg = inbound_rx.recv() => { /* 处理新消息 */ }
    _ = tick_interval.tick() => { /* 定时维护 */ }
    _ = shutdown_signal() => { break; }
}
```

### 理由三：单二进制 = 简单部署

Python 应用部署需要：
- Python 环境
- pip 依赖
- 虚拟环境
- 可能还需要 Docker

blockcell 编译后是**一个单独的二进制文件**，直接运行，零依赖：

```bash
# 就这么简单
./blockcell gateway
```

### 理由四：性能 = 低成本运行

在云服务器上运行 AI 智能体，计算成本主要来自 LLM API 调用，而不是框架本身。

但 Rust 的低内存占用（通常 < 50MB）意味着你可以在最便宜的 VPS 上运行 blockcell，而 Python 框架可能需要 200-500MB 内存。

---

## 关键设计模式

### 模式一：Trait 对象实现多态

blockcell 大量使用 Rust 的 Trait 对象（`dyn Trait`）实现多态，这让不同的实现可以互换：

```rust
// Provider trait：所有 LLM 提供商的统一接口
pub trait Provider: Send + Sync {
    async fn chat(&self, messages: Vec<ChatMessage>, tools: Vec<Tool>) 
        -> Result<ChatResponse>;
}

let provider: Box<dyn Provider> = match config.api_type {
    ApiType::OpenAI => openai(&context)?,
    ApiType::OpenAIResponses => responses(&context)?,
    ApiType::Anthropic => anthropic(&context)?,
    ApiType::Ollama => ollama(&context)?,
};
```

### 模式二：Arc<dyn Trait> 跨线程共享

子智能体需要访问主智能体的资源（TaskManager、MemoryStore 等），通过 `Arc<dyn Trait>` 安全共享：

```rust
// 类型别名，简化使用
pub type TaskManagerHandle = Arc<dyn TaskManagerOps + Send + Sync>;
pub type MemoryStoreHandle = Arc<dyn MemoryStoreOps + Send + Sync>;
pub type CapabilityRegistryHandle = Arc<Mutex<CapabilityRegistry>>;

// ToolContext 携带所有共享资源
pub struct ToolContext {
    pub config: Arc<Config>,
    pub task_manager: Option<TaskManagerHandle>,
    pub memory_store: Option<MemoryStoreHandle>,
    pub capability_registry: Option<CapabilityRegistryHandle>,
    // ...
}
```

### 模式三：Channel 解耦消息流

消息的流转通过 `tokio::mpsc` channel 解耦：

```
stdin/Telegram/Slack → inbound_tx → AgentRuntime
AgentRuntime → outbound_tx → 打印/Telegram/Slack
AgentRuntime → confirm_tx → 用户确认
```

这让消息来源和处理逻辑完全解耦，添加新渠道只需要往 `inbound_tx` 发消息。

### 模式四：JSON Schema 驱动的工具系统

每个工具都通过 JSON Schema 描述自己：

```rust
pub trait Tool: Send + Sync {
    fn name(&self) -> &str;
    fn schema(&self) -> Value;        // JSON Schema
    fn validate(&self, params: &Value) -> Result<()>;
    async fn execute(&self, params: Value, ctx: ToolContext) -> Result<Value>;
}
```

这个设计的好处：
1. LLM 通过 schema 知道如何调用工具
2. 参数在执行前经过 schema 验证
3. 添加新工具只需实现 trait，不需要修改核心代码

---

## 工具能力与发现

默认 `intentRouter.toolSelection: "rank"` 使用当前 profile 的静态能力集，合并 `coreTools` 与各 `intentTools` 组。短回复或切换话题不会自动移除编辑工具。`tool_search` 用于发现已授权能力，不绕过 `denyTools`、路径策略或审批。仅兼容模式 `"gate"` 按本轮意图裁剪。详见[配置示例](./21_intent_router_profiles.md)。

---

## Rhai 脚本引擎的选择

为什么选择 Rhai 而不是 Lua 或 JavaScript？

| 特性 | Rhai | Lua | JavaScript (Deno) |
|------|------|-----|-------------------|
| 纯 Rust 实现 | ✅ | ❌ | ❌ |
| 类型安全 | ✅ | ❌ | 部分 |
| 沙箱隔离 | ✅ | 需配置 | 需配置 |
| 语法友好 | ✅ | 一般 | ✅ |
| 嵌入复杂度 | 低 | 中 | 高 |
| 二进制大小 | 小 | 中 | 大 |

Rhai 是专为 Rust 嵌入设计的脚本语言，零外部依赖，天然沙箱，语法接近 Rust/JavaScript，是技能层的完美选择。

---

## SQLite 与 RabitQ 的战略性使用

blockcell 在几个核心地方使用 SQLite：

1. **记忆系统**：`memory.db`，SQLite 主存储 + FTS5 全文搜索 + 向量同步队列
2. **知识图谱**：`knowledge_graphs/*.db`，实体关系图
3. **会话历史**：`sessions.db`，对话记录
4. **持久化工作流**：进化 workflow、租约、step checkpoint
5. **Ghost 学习账本**：episode、review run、受限工具动作和 review checkpoint

为什么不用 PostgreSQL 或 Redis？

- **零运维**：SQLite 是文件，不需要启动服务
- **足够快**：对于单用户场景，SQLite 的性能绰绰有余
- **可移植**：整个数据库就是一个文件，备份/迁移极简单
- **FTS5**：内置全文搜索，不需要 Elasticsearch

RabitQ 只作为可选增强层使用：开启 `memory.vector` 后，blockcell 会把记忆 embedding 同步到 RabitQ，并在检索时融合 FTS5 和向量候选；不开启时，SQLite + FTS5 仍然是完整可用的默认路径。

---

## 安全设计

### 路径安全

```rust
fn is_path_safe(&self, path: &Path) -> bool {
    let workspace = Paths::workspace();
    // 规范化路径，防止 ../../../etc/passwd 攻击
    if let Ok(canonical) = path.canonicalize() {
        canonical.starts_with(&workspace)
    } else {
        false
    }
}
```

### 目录级授权缓存

一次授权，目录内所有文件自动允许：

```rust
// 用户授权了 /Users/alice/Desktop/project/
// 后续访问该目录内任何文件都不再询问
authorized_dirs: HashSet<PathBuf>
```

### Gateway 认证

健康检查和网页登录无需预先持有令牌。受保护的 HTTP API 校验 Bearer；WebSocket 使用认证子协议或握手认证头。WebUI V2 的 `web2_` 凭据有独立的路径限制、过期和撤销机制，不能替代长期管理令牌。详见[认证与部署](./08_gateway_mode.md)。

---

## 自升级系统

blockcell 有一个完整的自升级流程：

```
1. 检查 manifest（版本清单）—— HTTPS 强制、限 1MB、禁止 https→http 重定向降级
2. 下载新版本 —— 流式 SHA-256 与 manifest 声明比对，限 256MB
3. 验证签名（ed25519-dalek）—— 由 autoUpgrade.requireSignature 门控
   （默认值 = 编译期是否嵌入公钥；未配置公钥时该步骤不可用）
4. 应用前重建信任链 —— 从 staging 元数据重新构造签名载荷并重新验签 + 重算 SHA-256，
   覆盖"下载与安装之间被篡改"的窗口
5. 维护窗口检查 → 切换前健康检查（--version / --self-check / 动态库依赖）
6. 原子替换（同目录临时文件 + rename；先备份当前版本，failed 版本保留供取证）
7. 切换后健康检查失败 → 自动回滚到备份版本
```

签名载荷把 `channel / version / os / arch / url / sha256` 全部纳入签名，从构造上封死
"把旧版本的合法签名产物重新包装成伪造的新版本"。

```rust
// updater/manager.rs::apply —— 应用前重建信任链（简化示意）
let metadata = self.load_staged_update_metadata()?;      // current.json
if staging_path != expected_path || version != metadata.version {
    return Err(Error::Validation("Staged update does not match persisted metadata".into()));
}
Sha256Verifier::verify_file(staging_path, &metadata.sha256)?;   // 重新比对摘要
if self.config.auto_upgrade.require_signature {
    let manifest = metadata.as_manifest();
    self.verify_signature(&manifest, &manifest.artifacts[0])?;  // 重新验签
}
```

原子替换不是简单的"单份 `.bak` + rename"：`AtomicSwitcher` 用文件锁（PID 存活检查 +
陈旧锁恢复）、带时间戳的多份备份、切换前后健康检查，失败时自动恢复备份。

> 契约注意：CLI 的 `upgrade download` → `upgrade apply` 路径允许安装 staging 中已持久化的
> 版本（即"手动升级/降级"语义），`min_host_version` 只在 `update_flow`（自动升级）里检查；
> 且 `requireSignature` 可被显式关闭，此时信任退化为"manifest 与产物同源的 SHA-256"。

---

## 与其他框架对比

| 特性 | blockcell | LangChain | AutoGPT | CrewAI |
|------|-----------|-----------|---------|--------|
| 语言 | Rust | Python | Python | Python |
| 内存安全 | ✅ 编译期 | ❌ 运行时 | ❌ | ❌ |
| 自我进化 | ✅ | ❌ | 部分 | ❌ |
| 消息渠道 | ✅ 5个 | 需插件 | ❌ | ❌ |
| 本地模型 | ✅ Ollama | ✅ | ✅ | ✅ |
| 单二进制 | ✅ | ❌ | ❌ | ❌ |
| 内置金融工具 | ✅ | ❌ | ❌ | ❌ |
| 浏览器自动化 | ✅ CDP | 需插件 | ❌ | ❌ |

---

## 扩展与验证

新增工具或渠道时，先确认所属领域及宿主装配位置。工具实现、插件注册、Agent 授权是三件事；只加一条系统提示不会让工具获得权限。渠道除了收发消息，还要处理账户归属、启动失败回滚及关闭。参见[静态插件开发](./18_static_plugins.md)和[贡献指南](../CONTRIBUTING.md)。

从仓库根目录构建默认网页并验证网关：

```bash
make webui-dist
cargo test --locked -p blockcell commands::gateway::
```

---

## 小结

blockcell 的架构设计体现了几个核心原则：

1. **Rust 宿主 = 可信计算基**：安全、稳定、不可变
2. **Rhai 技能 = 可变层**：灵活、可进化、沙箱隔离
3. **Trait 对象 = 可扩展性**：工具、Provider、渠道都可插拔
4. **Channel 解耦 = 可维护性**：消息流清晰，组件独立
5. **SQLite + 可选 RabitQ = 零运维主存储与语义增强**：默认简单可靠，需要语义召回时再开启向量索引

这套架构让 blockcell 在保持高性能和安全性的同时，具备了极强的可扩展性——无论是添加新工具、新渠道，还是让 AI 自己进化出新能力。

---

## 阶段总结

读到这里，你已经完成了系列前 12 篇的核心篇章。到目前为止，我们覆盖了：

| 篇 | 主题 |
|----|------|
| 01 | 项目整体介绍 |
| 02 | 5分钟快速上手 |
| 03 | 50+ 内置工具详解 |
| 04 | Rhai 技能系统 |
| 05 | SQLite + 可选 RabitQ 记忆系统 |
| 06 | 多渠道接入 |
| 07 | CDP 浏览器自动化 |
| 08 | Gateway 服务模式 |
| 09 | 自我进化系统 |
| 10 | 金融场景实战 |
| 11 | 子智能体并发 |
| 12 | 架构深度解析 |

接下来，系列会继续进入消息处理与自进化生命周期、名字由来、幽灵智能体，以及 Hub 社区与技能分发等主题。

blockcell 是一个还在快速发展的开源项目。如果你觉得它有用，欢迎：
- ⭐ 给项目 Star
- 🐛 提交 Issue 报告问题
- 🔧 提交 PR 贡献代码
- 📢 分享给更多开发者

---
---

*上一篇：[子智能体与任务并发 —— 让 AI 同时做多件事](./11_subagents.md)*
*下一篇：[消息处理与自进化生命周期](./13_message_processing_and_evolution.md)*

*项目地址：https://github.com/blockcell-labs/blockcell*
*官网：https://blockcell.dev*
