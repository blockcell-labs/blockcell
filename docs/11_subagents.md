# 第11篇：子智能体与任务并发 —— 让 AI 同时做多件事

[开发者目录](./00_index.md) · [English](./en/11_subagents.md)

---

## 问题：AI 一次只能做一件事

传统的 AI 对话是串行的：你问一个问题，AI 回答，然后你再问下一个。

但现实中，很多任务是可以并行的：

```
你: 帮我同时做三件事：
    1. 分析茅台最近一个月的走势
    2. 搜索今天的 AI 行业新闻
    3. 检查我的邮件里有没有重要的未读邮件
```

如果串行执行，可能需要 3-5 分钟。如果并行，30 秒就能完成。

blockcell 的**子智能体（Subagent）系统**解决了这个问题。

---

## 子智能体是什么

子智能体是一个**在后台独立运行的 AI 任务**。

主智能体可以派生多个子智能体，每个子智能体独立处理一个任务，完成后把结果报告给主智能体（或直接通知用户）。

```
主智能体
├── 子智能体1：分析茅台走势（后台运行）
├── 子智能体2：搜索 AI 新闻（后台运行）
└── 子智能体3：检查邮件（后台运行）
```

三个任务同时执行，互不干扰。

---

## 编程模式下的 AgentTeam

CLI、Desktop 和 WebUI V2 共享编程上下文。主 Agent 持有用户的完整目标，决定直接实现还是拆分。成员使用独立会话，在同一授权项目里工作；共享的是项目和编程规范，不是每一句对话，也不是额外权限。

| 动作 | 接口 | 语义 |
|---|---|---|
| 制订计划 | `update_plan` | 替换清单，每项填写 `step`、`status`，最多一项 `in_progress`；不会自动派工 |
| 独立交付 | `spawn_agent` | 主 Agent 传入唯一的 `name` 和完整 `task`，写明预期行为、边界及验证方法；不依赖先建计划 |
| 协调、返工 | `send_message` | 向已有成员补充接口约定或反例；忙碌成员下一步接收，空闲成员续接原会话 |
| 查看与等待 | `list_agents`、`wait_agent` | 主 Agent 可同时推进不冲突的工作；需要交付结果时才等待指定成员或全部成员 |

例如：解析器和渲染器约定数字 `0` 与缺失值不同。主 Agent 可以先把解析交给成员，同时处理渲染逻辑。以下是模型调用工具的参数，不是 CLI 命令：

```json
{"name":"parser","task":"实现数量解析，保留 0，区分空值和非法输入。沿用现有错误类型，运行解析器测试并报告改动文件和结果。"}
```

`agents.defaults.codingWorkers` 默认 3，范围 1–4，是并发上限，不是强制派工数量。依赖同一修改或尚未确定的接口应先串行处理。成员不能递归派工。主 Agent 核对实际差异，复查原有调用者、测试发现方式、边界条件和跨模块组合；未执行的验证需明确说明。成员报告完成不等于集成已通过。

下文的独立后台 `spawn` / `agent` 工具有各自的授权与生命周期，不是 AgentTeam 派工接口。

项目可以把通用约定放在工作区 `skills/<name>/SKILL.md`，显式标记为编程参考：

```markdown
---
name: api-guide
description: 项目 API 约定
metadata:
  blockcell:
    coding: true
---
新增接口沿用现有错误类型，并检查调用方的兼容性。
```

只有已启用、允许模型调用、不含可执行入口且未声明工具集的标准项目文档才可常驻。该标记不等于全局 `always`。主智能体在任务中激活的同类文档也会提供给后续成员，无需切换工具集。上下文压缩后恢复参考，续轮时按名称重新检查权限。脚本与受限 Skill 仍走独立流程。桌面授权项目不自动载入普通工作区的 Skill。

## spawn 工具：派生子智能体

派生子智能体使用 `spawn` 工具：

```json
{
  "tool": "spawn",
  "params": {
    "task": "分析茅台（600519）最近一个月的走势，计算 MA20 和 MACD，生成分析报告",
    "label": "茅台走势分析",
    "notify_on_complete": true
  }
}
```

参数说明：
- `task`：子智能体要完成的任务描述
- `label`：任务标签，用于在任务列表中识别
- `notify_on_complete`：完成后是否通知（通过当前渠道）

---

## `agent` 工具：Fork 模式与 Typed Agent

在非团队调用场景下，`agent` 工具和 `spawn` 的定位不同：

- 省略 `subagent_type`：进入 **Fork 模式**，同步执行并直接返回结果。编程 Fork 只接收团队上下文、原始需求和本次任务，不复制父会话历史；其他 Fork 保持原有的历史继承方式。
- 指定 `subagent_type`：进入 **Typed Agent 模式**，后台启动指定类型的 agent，返回 `task_id` 并进入 `/tasks` 进度视图
- 同类型 Typed Agent 默认会做重复运行检查；确实需要并行启动时可传 `force: true`

内置类型包括：

| 类型 | 适用场景 |
|------|----------|
| `explore` | 快速、只读地探索代码库 |
| `plan` | 设计实现方案、拆解架构步骤 |
| `coder` | 在指定文件范围内实现变更，返回修改和验证情况 |
| `reviewer` | 只读复核改动，按严重程度报告问题 |
| `verification` | 只读分析边界条件，尝试发现反例 |
| `tester` | 在权限允许时执行指定的测试、检查或构建 |
| `viper` | 编写生产代码、重构和实现功能 |
| `general` | 无法归入专门类型的复杂多步任务 |

调用示例：

```json
{
  "tool": "agent",
  "params": {
    "subagent_type": "explore",
    "prompt": "检查 crates/agent 中任务取消链路的实现，列出关键文件和潜在风险",
    "description": "取消链路检查"
  }
}
```

如果不传 `subagent_type`，则是 Fork 模式：

```json
{
  "tool": "agent",
  "params": {
    "prompt": "基于当前对话上下文，整理一份简短的实现风险清单"
  }
}
```

### 自定义 Agent 定义

Typed Agent 可以从 Markdown 文件加载：

- 用户级：`~/.blockcell/workspace/agents/*.md`
- 项目级：`<project>/.blockcell/agents/*.md`
- 加载顺序：内置 → 用户级 → 项目级；后加载的同名 Agent 会覆盖前者

示例 `~/.blockcell/workspace/agents/code-reviewer.md`：

```markdown
---
name: code-reviewer
description: "Use this agent when a completed implementation needs review."
tools: "read_file, grep, glob, exec"
max_turns: 30
one_shot: true
permission_mode: Inherit
color: blue
---

# Code Reviewer

Review changed files, identify bugs and regressions, and report findings with severity and file locations.
```

常用 frontmatter 字段：

| 字段 | 说明 |
|------|------|
| `name` | Agent 类型名，3-50 个字母/数字/连字符，必填 |
| `description` | 使用场景描述，会注入给主 Agent 作为选择依据，必填 |
| `tools` | 允许工具白名单，逗号分隔；缺省表示不额外限制 |
| `disallowed_tools` | 禁止工具列表，逗号分隔 |
| `max_turns` | 最大轮次限制 |
| `one_shot` | 是否一次性任务；一次性 Agent 完成后不能继续被发送消息 |
| `permission_mode` | `Inherit` 或 `Bubble` |
| `isolation` | `None` 或 `Worktree`，代码实现类 Agent 可用 worktree 隔离 |
| `model` | 覆盖使用的模型；缺省继承父 Agent |
| `skills` | 预加载 skill 名称，逗号分隔 |
| `mcp_servers` | 可引用的 MCP server 列表 |
| `initial_prompt` | 首轮提示注入 |
| `background` | 是否始终后台运行 |
| `color` | UI 展示颜色 |

为避免递归失控，运行时会自动禁止自定义 Agent 再调用 `agent` 和 `spawn`。

---

## 实际演示

```
你: 帮我同时分析茅台、平安、宁德三只股票的技术面，
    分析完成后汇总给我

AI: 好的，我来派生三个子智能体并行分析...

    [spawn] 茅台走势分析 → task_001
    [spawn] 平安走势分析 → task_002
    [spawn] 宁德走势分析 → task_003

    三个分析任务已在后台启动，预计 1-2 分钟完成。
    你可以用 /tasks 查看进度，完成后我会汇总结果。
```

在等待期间，你可以继续和 AI 对话，不会被阻塞：

```
你: /tasks

任务状态：
  ✓ 茅台走势分析 (task_001) - 完成
  ⟳ 平安走势分析 (task_002) - 运行中（已用时 45s）
  ⟳ 宁德走势分析 (task_003) - 运行中（已用时 45s）

你: 顺便帮我查一下今天的 BTC 价格
AI: 比特币当前价格：$68,523...
    [后台任务继续运行，不受影响]
```

---

## 任务管理

### `/tasks` 命令

在交互模式下，输入 `/tasks` 可以查看所有后台任务：

```
你: /tasks

任务摘要：运行中 2 | 已完成 5 | 失败 0

运行中：
  ⟳ [task_002] 平安走势分析 (已用时 1m 23s)
  ⟳ [task_003] 宁德走势分析 (已用时 1m 23s)

最近完成：
  ✓ [task_001] 茅台走势分析 (耗时 52s)
  ✓ [msg_abc]  查询BTC价格 (耗时 3s)
```

### `list_tasks` 工具

AI 也可以主动查询任务状态：

```json
{
  "tool": "list_tasks",
  "params": {
    "status": "running"
  }
}
```

---

## 非阻塞消息处理

子智能体系统还解决了另一个问题：**长时间任务不阻塞对话。**

在旧版本中，如果 AI 在执行一个需要 5 分钟的任务（比如抓取 100 个网页），你在这 5 分钟内无法和它对话。

现在，每条消息都在独立的后台任务中处理：

```rust
// runtime.rs 中的实现
async fn run_loop(&mut self) {
    loop {
        select! {
            // 收到新消息
            Some(msg) = inbound_rx.recv() => {
                let task_id = format!("msg_{}", uuid::Uuid::new_v4());
                // 立即注册任务
                task_manager.create_task(&task_id, &msg.content).await;
                // 在后台处理，不阻塞循环
                tokio::spawn(run_message_task(msg, task_id, ...));
            }
            // 定时 tick（进化、维护等）
            _ = tick_interval.tick() => {
                self.tick().await;
            }
        }
    }
}
```

这意味着你可以：
- 发送一个长任务，然后立即发送另一个问题
- 两个任务并行处理，都会得到回复

---

## 独立后台子智能体的工具限制

子智能体有一个受限的工具集，不能使用某些"危险"工具：

**独立子智能体可能使用的工具（以实际授权为准，非编程 Worker 默认工具清单）：**
- 文件读写（工作目录内）
- 网络请求（web_search, web_fetch, http_request）
- 数据处理（data_process, chart_generate）
- 金融数据（finance_api, blockchain_rpc）
- 浏览器（browse）
- 查询任务状态（list_tasks）

**子智能体不能使用：**
- `agent`（不能再启动 Fork/Typed Agent，防止递归委派）
- `spawn`（不能再派生子智能体，防止无限递归）
- `message`（不能直接发消息到渠道）
- `cron`（不能创建定时任务）

这个限制防止了子智能体失控，保证了系统的可控性。

---

## 实际应用场景

### 场景一：并行数据收集

```
你: 帮我收集以下 10 个竞争对手的官网信息，
    整理成一份对比表格

AI: 我来派生 10 个子智能体并行抓取...
    [spawn × 10]
    预计 2 分钟完成，完成后生成对比表格。
```

### 场景二：多市场同步监控

```
你: 帮我同时监控 A 股、港股、美股的开盘情况，
    有异常波动立即告诉我

AI: 派生三个监控子智能体...
    [spawn] A股开盘监控
    [spawn] 港股开盘监控
    [spawn] 美股开盘监控（美东时间）
```

### 场景三：长报告生成

```
你: 帮我写一份 2025 年 AI 行业深度报告，
    需要搜索大量资料，可能需要一段时间

AI: 好的，我在后台开始生成，
    这个任务预计需要 5-10 分钟。
    你可以继续做其他事情，完成后我会通知你。

    [spawn] AI行业深度报告 → task_xyz

你: 好的，顺便帮我查一下今天的天气
AI: 今天北京天气：晴，15°C...
    [后台报告生成继续进行]
```

---

## TaskManager：任务追踪系统

所有任务（包括普通消息和子智能体任务）都由 `TaskManager` 统一管理：

```rust
struct TaskInfo {
    id: String,
    label: String,
    status: TaskStatus,  // Queued / Running / Completed / Failed
    created_at: DateTime,
    started_at: Option<DateTime>,
    completed_at: Option<DateTime>,
    progress: Option<String>,  // 进度描述
    result: Option<String>,    // 完成结果摘要
    error: Option<String>,     // 失败原因
    origin_channel: Option<String>,  // 来自哪个渠道
}
```

任务完成后，结果通过 `outbound_tx` 发送回原始渠道（CLI、Telegram、Slack 等）。

补充说明：当前版本虽然仍用 `TaskManager` 统一管理普通消息任务与子智能体任务，但只有**真正的后台子任务**会发出 `system_event` 并进入主会话摘要队列。普通对话消息对应的内部运行任务仅用于并发控制与取消，不会主动打扰用户。

---

## 与 Gateway 模式结合

在 Gateway 模式下，可以通过 HTTP API 查询任务状态：

```bash
# 查询所有运行中的任务
curl http://localhost:18790/v1/tasks?status=running \
  -H "Authorization: Bearer 你的token"

# 响应
{
  "tasks": [
    {
      "id": "task_001",
      "label": "茅台走势分析",
      "status": "running",
      "started_at": "2025-02-18T08:30:00Z",
      "progress": "正在计算技术指标..."
    }
  ]
}
```

---

## 小结

blockcell 的子智能体系统：

- **并发执行**：多个任务同时运行，互不阻塞
- **非阻塞对话**：长任务在后台，不影响继续聊天
- **任务追踪**：`/tasks` 命令随时查看进度
- **安全隔离**：子智能体有受限工具集，防止失控
- **跨渠道通知**：任务完成后通过原始渠道通知用户

这让 blockcell 从一个"一次只能做一件事"的助手，变成了一个真正的**多任务 AI 工作台**。
---

## 任务归属、查询与取消

typed 子 Agent（指定 `subagent_type`）在后台运行并返回 `task_id`。任务归属**发起调用的会话**
（`channel` + `chat_id` + `session_key`），不是全局 main session，因此：

- `list_tasks` 只能看到本会话发起的任务；跨会话查询返回空。
- `cancel_task(task_id)` 先校验归属再取消；跨会话任务返回 `Task not found`，重复取消幂等。
- 子 Agent 的工具调用同样写审计：每次调用记 `tool_call`；被 `disallowed_tools` 或 `can_use_tool`
  拒绝时额外记 `permission_decision{decision:"Deny", matched_rule:"subagent_permissions"}`，
  因此"越权尝试"是可追溯的（结果同时是 `tool/result{is_error:true}`）。

取消后任务状态为 `cancelled`，`list_tasks(status="cancelled")` 可查，汇总统计里单独计数。

*上一篇：[金融场景实战 —— 用 blockcell 监控股票和加密货币](./10_finance_use_case.md)*
*下一篇：[blockcell 架构深度解析 —— 为什么用 Rust 写 AI 框架](./12_architecture.md)*

*项目地址：https://github.com/blockcell-labs/blockcell*
*官网：https://blockcell.dev*
