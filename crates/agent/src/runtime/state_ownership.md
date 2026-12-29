# Runtime state ownership: R1 / T5

运行时负责能力装配与任务监督，会话状态按键共享，回合状态由单次执行器持有。自定义循环通过 `TurnContext` 访问回合能力。

## Runtime、Session 与 Turn

`AgentRuntime` 保存装配能力和运行时取消根节点。`SessionState` 是多个消息 fork 共享的索引集合。`TurnState` 按值属于单次执行器，不通过 Arc 共享。每次 `process_message` 进入可替换的 AgentLoop 前整体重置，包括提醒、手动压缩和提前失败路径；默认循环只在实际开始 turn 时分配 ID。嵌套技能沿用外层的计数，回合关闭后保留本轮核验结果供调用者读取，下一条消息不会读到旧结果。

## SessionState 的所有权边界

`AgentRuntime::with_services` 为独立 runtime 新建一个 `Arc<SessionState>`。它是一个 runtime 家族的会话索引状态集合，不是单一 session 对象。`fork_for_message_task` 只克隆这个 Arc，不能用该方法为另一个独立 Agent 构建执行器。独立 runtime 和 Independent 子运行时使用自己的集合。同一集合内按持久化会话键串行写入。消息执行器共享子任务监督器，本轮委派组只记录本轮启动的 Typed 任务。

成员各自使用 mutex / Arc，工具准入回调仍能克隆授权表句柄。`LightweightRuntimeHandle` 只共享 `SessionBudgets`，不持有整个 `SessionState` 或完整配置。最后一个 runtime 退出后，轻量句柄仍可读取原预算账本，但不会因此保留目录授权、文件观察、文本确认或脚本批准表。两个入口使用同一个 `tracker` 方法，释放表锁后再读取窗口快照。

| 字段 | 索引与含义 | 消息 fork | 独立 runtime / 子 Agent |
| --- | --- | --- | --- |
| `authorized_dirs` | 原有 session key + 规范目录 + PathOp；授权不跨会话、不跨操作 | 共享 | 新建，拒绝继承用户授权 |
| `file_observations` | 原有 session key + 解析文件路径，FileVersion 及淘汰次序 | 共享 | 新建，文件观察不是父权限 |
| `consumed_text_confirmations` | 原有 channel + sender + timestamp_ms + tool；一次确认的消费记录 | 共享，防止重复消费 | 新建 |
| `skill_script_approvals` | persisted session key + skill + script path + digest | 共享 | 新建，脚本变化仍需批准 |
| `budget_trackers` | canonical persisted history session key → 唯一 tracker Arc | 共享权威账本 | 新建子账本，按 `parent_budget` 归并 |

原容量及处理方式保持：授权表超过 256 时仅保留当前 session；文件观察最多 4096；文本消费记录到 1024 时拒绝新确认；脚本批准最多缓存 1024。预算表不是可淘汰缓存：历史 session 仍保留累计消耗，compaction、清理 history 及 context-window 查询都不重置额度。新建 runtime 才开始新的非持久化预算周期。

文本确认键没有新增 session、chat 或 account 字段，沿用原规则；因此不能把它的隔离保证描述为按完整会话键分区。路径授权、文件观察、脚本批准与预算仍按各自原键隔离。本轮没有统一 source session 与 persisted delivery session，也没有改变 cron 会话的既有归并。

## 其余字段逐项归属

以下各行明确列出未迁入 SessionState 的字段；消息 fork 策略保持原实现。

| 字段 | 所有者与消息 fork 策略 |
| --- | --- |
| `config`, `paths` | Agent 配置快照，fork 克隆；不将另一个 Agent 的配置注入现有 fork |
| `context_builder` | 克隆 builder；其内部 SessionContextCache、system prompt snapshots、skill index summary 继续按原方式共享，缓存前缀不改 |
| `provider_pool`, `context_compactor`, `pre_step_policies`, `agent_loop` | Agent 运行能力，fork 共享 Arc 或克隆已注册策略链 |
| `tool_registry` | fork 克隆原有 registry 并重新同步 scope view；不扩大能力授予 |
| `services` | 消息 fork 共享宿主后端表，定制时写时复制；Independent 通过绑定父目录和有效工具集合的 `ChildRuntimeFactory` 创建独立 runtime。Typed/Fork 使用受限执行器，不接收宿主服务表。 |
| `session_store`, `audit_logger` | fork 经原 services 工厂按相同 paths 重建访问器；每次 audit 工厂必须返回独立 logger，不复制 turn 内记录，不绕回具体构造 |
| `session_event_log` | 宿主工厂为 runtime 构造一次；消息 fork 与 observed fork/typed 共享 handle 和同一后端，recorder 不重复注册；独立子 runtime 保留工厂装配，standalone observed fork 无显式端口时保留本地兼容 |
| `outbound_tx`, `inbound_tx`, `confirm_tx`, `event_tx` | 宿主装配的通信句柄，fork 克隆 |
| `task_manager`, `agent_id` | 继承同一 Agent 的任务管理器及身份；不同 Agent 应新建 runtime，不通过改写 message fork 身份隔离状态 |
| `memory_store`, `memory_file_store`, `ghost_memory_lifecycle`, `skill_file_store` | Agent 已装配能力，fork 继承；缺少文件存储时保留原初始化回退 |
| `capability_registry`, `core_evolution`, `evolution_worker`, `skill_evolution_worker`, `evolution_workflow_store` | 宿主装配能力，fork 克隆，后台生命周期没有迁入 SessionState |
| `system_event_store`, `system_event_orchestrator`, `system_event_emitter` | Agent 事件基础设施，fork 克隆 |
| `main_session_target` | fork 克隆当时的投递目标；不是调用授权来源 |
| `shared_session_target` | Agent 内共享的最近主会话投递目标；invocation 显式目标优先 |
| `cap_request_cooldown` | 每个消息执行器重新建空表，保持原行为；没有将其改成跨消息冷却 |
| `channel_contacts` | 宿主工厂提供入站 upsert 和 MessageTool 查询后端，消息 fork 共享 handle；ToolContext 显式携带该 handle，只有未注入的旧入口查询才使用 channel_contacts_file。联系人格式仍未增加 account 字段 |
| `path_policy`, `tool_policy`, `event_bus`, `event_tx_slot` | 原有 Agent 策略或基础设施，fork 按原方式克隆 |
| `turn.id`, `turn.current_step` | 消息 / turn 私有，fork 重置为 None |
| `turn.tool_search_calls`, `turn.step_counter` | turn 私有，fork 归零；同一 turn 的嵌套 skill loop 继续复用计数 |
| `candidate_scope` | fork 重置为 None，避免带入父执行器的进化候选 scope |
| `response_cache` | fork 克隆共享原缓存，session key、stub 格式与缓存前缀不改 |
| `memory_system` | fork 重置为 None，再按会话获取，不带入上一 turn 的可变实例 |
| `session_memory_systems` | 保留原共享的会话索引 MemorySystemPool，未迁入本轮 SessionState |
| `memory_injector_needs_reload`, `memory_injector_init_failed` | 原有共享原子标记，不改变记忆加载和重试策略 |
| `abort_token` | 消息私有，调用方显式传入 runtime token 的 child；不存入会话集合 |
| `runtime_handle` | fork 重建 invocation 能力快照，避免复用父消息句柄 |
| `learning_coordinator`, `skill_mutex`, `agent_type_registry`, `write_guard` | 已装配的协调能力，fork 共享 / 克隆；本轮不改学习或写保护周期 |
| `parent_budget` | 子 runtime 的显式父账本链接，fork 克隆；不从最近投递目标推断 |
| `steering`, `steering_sender` | 每条消息由调用方新建并传入 |
| `active_steering_registry` | fork 置 None；run loop 持有路由注册生命周期 |
| `background_tasks_enabled` | 继承 Agent 策略值 |
| `background_task_handles` | fork 新建空列表；由运行循环启动的消息在结束时移交给 `LoopTasks` |
| `turn.verification_command`, `turn.verification_reason`, `turn.llm_failure` | 消息私有，fork 和每次入口重置 |
| `forced_interaction_mode`, `one_shot_cli_auto_coding` | 继承宿主已选执行策略，不当作另一个 Agent 的 turn 状态 |

## Invocation、预算与取消链

同一预算组最多并行执行四个子任务。配置有限预算时，同组模型请求独占预留，竞争者立即收到错误；实际消耗在返回后结算，单次请求可能超额。Typed 和 Independent 在发布运行状态时登记取消令牌；取消、成功、失败仅有一个终态提交者。

| 路径 | 来源与预算 | 取消与隔离 |
| --- | --- | --- |
| 消息任务 | run loop 为每条消息 fork，工具上下文使用当前消息创建 invocation handle | runtime token → message token；receipt 取消使用该 message token |
| fork provider | `for_invocation` 固定 source session、persisted target 和权威 budget；`ForkObservation` 将模型消耗记到父账本 | 优先 task-local token 的 child；缺失时改为捕获的 runtime token 的 child，修复原有无父 token 回退 |
| typed provider | 使用同一 invocation source / target / budget；工作范围和工具权限仍经显式 grant；typed cache-safe prompt 构造未改 | 捕获的 runtime token → typed child，并注册到 TaskManager；不共享父 turn 状态 |
| Independent provider | source/history 使用原 `msg.session_key()`；报告和父 budget 使用原 persisted key；子 runtime 构造后、首个 tracker 前设置 `parent_budget` | 从已捕获的 runtime token 派生 child；子 runtime 独立 SessionState，不继承父授权 / 文件观察 |
| 无 invocation 的通用 handle | 保持原能力：可以读取最近投递目标，但不会据此猜测 invocation budget 或授权来源 | fork 缺少 task-local 时仍连接已捕获的 runtime token；不为通用 handle 新增预算来源 |

`LightweightRuntimeHandle::context_window_snapshot` 与 runtime 的 budget lookup 使用同一个 SessionState 内的表。`parent_budget` 必须像原实现一样在创建首个 session tracker 前挂载；setter 不会重写已有 tracker 的父链，已创建通用 handle 的快照也不自动更新。本轮未改变该初始化约束。

`ActiveMessageTasks` 按 `ActiveConversationKey` 保留每个活动会话的任务 ID、会话邮箱、发起身份、取消令牌、实际任务的 abort 句柄和监督任务。邮箱保留完整消息，只有相同身份的可追加文本能被当前回合消费；其余输入在回合结束后交接。完成通知还要匹配任务 ID；监督任务 join 后按通道身份注销共享路由，避免旧循环删掉后来注册的同键通道。外部 `/cancel-task` 仍先校验来源和任务归属。消息任务被中止时，监督任务会尝试结束仍在运行的任务记录，并处理 receipt；同步 Drop 不保证异步清理已完成。

`MessageRuntime` 在消息正常结束、panic 或被取消时把已登记的记忆提取、Nudge 和待审核任务交给本循环的 `LoopTasks`。定时事件只移交本次新增的句柄。后续完成通知或 tick 回收已结束的任务。根令牌取消、关闭信号和入站关闭都会停止活动消息并等待后台任务，宽限期后请求 abort 再 join。直接取消循环时最后一个 owner 只请求 abort。独立调用 `process_message` 的宿主仍应显式调用 `wait_for_background_tasks`；这不是对未登记任务或阻塞线程的强制终止保证。

`ForkHandle::result` 取走 JoinHandle 后由 ForkResultGuard 持有；等待 future 被取消时先取消 fork token 再 abort，避免句柄从 ForkHandle 移走后失去取消 owner。正常结果解除保护并保留原状态/预算/观察。取消不会向父或同级传播，任务析构仍需调度，不等于取消路径已 join。

## 回归用例

- `runtime/tests/state_ownership.rs`：message fork 共享 SessionState、独立 Agent 隔离、turn 计数重建、授权按 session / op 隔离、文件观察和脚本批准按 key 隔离、文本确认跨消息只消费一次、父预算累计及独立周期、轻量 handle 保留同一账本、fork 的 task-local / runtime 取消来源。
- `runtime/run_loop.rs::ownership_tests`：任务守卫 Drop 传播子 token 取消；正常移除不额外取消 token。
- `runtime/tests/state_ownership.rs` 还覆盖提醒早退、强制取消循环、同键路由换代、根令牌退出及消息后台任务移交。`runtime/learning/boundary_effects.rs` 验证 Nudge 审核登记并排空。
- 保留原 `budget_ledger`、消息 fork cache / Layer4、delegation baseline 与 provider usage 用例。

本轮没有迁移所有会话相关缓存，没有把现有所有字段机械改成 SessionState 成员，没有将 `set_agent_id` 改为重建 runtime，也没有声称所有 legacy 子任务和外部资源已经统一生命周期回收。
