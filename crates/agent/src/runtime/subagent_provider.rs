//! 进程内 [`SubagentProvider`]：把现有 fork / typed agent 收编到统一的 provider 契约下。
//!
//! - Fork：继承父会话上下文，前台执行，句柄被丢弃且未取结果时自动取消；
//! - Typed：按 agent 类型定义后台执行，状态与取消经 TaskManager，结果回传到发起会话；

use super::*;
mod independent;
use blockcell_runtime_api::subagent::{
    SubagentHandle, SubagentKind, SubagentLineage, SubagentPermissions, SubagentProvider,
    SubagentRequest, SubagentStatus, ToolGrant,
};
use blockcell_runtime_api::workspace_isolation::{
    WorkspaceIsolationHandle, WorkspaceIsolationLeaseHandle,
};
use independent::IndependentRuntime;

fn spawn_with_mcp_scope<F>(future: F) -> tokio::task::JoinHandle<F::Output>
where
    F: std::future::Future + Send + 'static,
    F::Output: Send + 'static,
{
    tokio::spawn(blockcell_tool_api::mcp::scope_disabled(Vec::new(), future))
}

/// Upper bound for waiting on a typed subagent result. A task that stays
/// `Running` forever (stuck provider, lost lease) must not block the calling
/// tool indefinitely.
const TYPED_SUBAGENT_RESULT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30 * 60);

struct WorkspaceScopeGuard {
    manager: TaskManager,
    task_id: String,
}

impl Drop for WorkspaceScopeGuard {
    fn drop(&mut self) {
        self.manager.release_workspace_scope(&self.task_id);
    }
}

struct CodingWorker {
    schemas: Vec<serde_json::Value>,
    guidance: String,
    project: String,
    executor: blockcell_runtime_api::fork_tools::ForkToolExecutorHandle,
}

#[derive(Clone)]
struct SubagentInvocation {
    coding: Option<Arc<coding_context::CodingContext>>,
    team: Option<Arc<team::Team>>,
    message: InboundMessage,
    chat_pool: Option<Arc<ProviderPool>>,
    project: Option<Arc<crate::desktop_project::Grant>>,
    independent: IndependentRuntime,
    group: DelegationGroup,
    target: MainSessionTarget,
    /// Authorization source; the target session may instead store delivery history.
    /// A provider without an invocation must not infer this from the shared target.
    source_key: String,
    budget: BudgetTrackerHandle,
}

#[derive(Clone)]
pub struct InProcessSubagentProvider {
    children: Arc<background_tasks::LoopTasks>,
    parent_tools: HashSet<String>,
    sandboxed_shell_run: bool,
    toggles: blockcell_runtime_api::toggle_settings::ToggleSettingsHandle,
    budgets: Arc<session_state::SessionBudgets>,
    invocation: Option<SubagentInvocation>,
    model_prices: Vec<blockcell_core::config::ModelEntry>,
    provider_pool: Arc<ProviderPool>,
    /// 与 AgentRuntime 共享，始终读取当前主会话目标。
    main_session_target: Arc<std::sync::RwLock<Option<MainSessionTarget>>>,
    task_manager: TaskManager,
    session_store: SessionStoreHandle,
    audit_sink_factory: blockcell_runtime_api::audit::AuditSinkFactory,
    session_event_log: blockcell_runtime_api::session_event::SessionEventLogHandle,
    fork_tool_executor: blockcell_runtime_api::fork_tools::ForkToolExecutorHandle,
    workspace_isolation: WorkspaceIsolationHandle,
    paths: Paths,
    event_tx: Option<broadcast::Sender<String>>,
    outbound_tx: Option<mpsc::Sender<OutboundMessage>>,
    abort_token: AbortToken,
    agent_type_registry: crate::agent_types::AgentTypeRegistry,
    system_prompt_snapshots: crate::context::SystemPromptSnapshotReader,
    event_bus: EventBus,
    agent_id: Option<String>,
}

impl InProcessSubagentProvider {
    pub fn from_runtime(runtime: &AgentRuntime) -> Self {
        let mut installed = runtime.tool_registry.tool_names();
        runtime.filter_capability_tools(&mut installed);
        Self {
            children: runtime.children.clone(),
            parent_tools: installed.into_iter().collect(),
            sandboxed_shell_run: runtime.tool_policy.is_permissive()
                && matches!(runtime.config.tools.exec.shell_policy(), Ok(SandboxPolicy::WorkspaceWrite))
                && matches!(
                    ApprovalPolicy::parse(runtime.config.tools.exec.approval_policy.as_deref()),
                    Ok(ApprovalPolicy::WorkspaceAuto)
                ),
            toggles: runtime.services.toggle_settings(&runtime.paths),
            budgets: runtime.session_state.budget_trackers.clone(),
            invocation: None,
            model_prices: runtime.config.agents.defaults.model_pool.clone(),
            provider_pool: runtime.provider_pool.clone(),
            main_session_target: runtime.shared_session_target.clone(),
            task_manager: runtime.task_manager.clone(),
            session_store: runtime.session_store.clone(),
            audit_sink_factory: runtime.services.audit_sink_factory(),
            session_event_log: runtime.session_event_log.clone(),
            fork_tool_executor: runtime.services.fork_tool_executor(),
            workspace_isolation: runtime.services.workspace_isolation(),
            paths: runtime.paths.clone(),
            event_tx: runtime.event_tx.clone(),
            outbound_tx: runtime.outbound_tx.clone(),
            abort_token: runtime.abort_token.clone(),
            agent_type_registry: runtime.turn_registry().clone(),
            system_prompt_snapshots: runtime.context_builder.system_prompt_snapshot_reader(),
            event_bus: runtime.event_bus.clone(),
            agent_id: runtime.agent_id.clone(),
        }
    }

    pub(crate) fn for_invocation(mut self, runtime: &AgentRuntime, msg: &InboundMessage) -> Self {
        let session_key = persist_session_key_for(msg);
        self.invocation = Some(SubagentInvocation {
            coding: runtime.turn.coding.context.clone(),
            team: runtime.turn.team.clone(),
            message: msg.clone(),
            chat_pool: runtime
                .chat_pool
                .as_ref()
                .and_then(|pool| pool.borrow().clone()),
            project: crate::desktop_project::current_grant(),
            independent: IndependentRuntime::bind(
                runtime,
                &self.parent_tools,
                &self.toggles.disabled().tools,
            ),
            group: runtime.turn.delegations.clone(),
            source_key: msg.session_key(),
            budget: runtime.budget_tracker_for_session(&session_key),
            target: MainSessionTarget {
                channel: msg.channel.clone(),
                account_id: msg.account_id.clone(),
                chat_id: msg.chat_id.clone(),
                session_key,
                agent_id: self.agent_id.clone(),
            },
        });
        self
    }

    fn main_session_target(&self) -> Option<MainSessionTarget> {
        if let Some(invocation) = &self.invocation {
            return Some(invocation.target.clone());
        }
        self.main_session_target
            .read()
            .ok()
            .and_then(|guard| guard.clone())
    }

    pub(super) fn fork_abort_token(&self) -> AbortToken {
        blockcell_core::current_abort_token()
            .map(|token| token.child())
            .unwrap_or_else(|| self.abort_token.child())
    }

    fn acquire_slot(&self) -> Result<tokio::sync::OwnedSemaphorePermit> {
        self.invocation
            .as_ref()
            .map(|invocation| invocation.budget.clone())
            .unwrap_or_else(|| {
                self.budgets
                    .tracker("internal:subagent-admission", &Default::default(), &None)
            })
            .try_acquire_subagent()
            .map_err(|error| blockcell_core::Error::Tool(error.to_string()))
    }

    fn lineage(agent_id: &str, target: Option<&MainSessionTarget>) -> SubagentLineage {
        SubagentLineage {
            agent_id: agent_id.to_string(),
            parent_session_id: target
                .map(|target| target.session_key.clone())
                .unwrap_or_else(|| "internal:default".to_string()),
            parent_agent_id: target.and_then(|target| target.agent_id.clone()),
        }
    }

    /// 把显式授予的工具权限解析为禁用工具列表。
    fn resolve_disallowed_tools(
        permissions: &SubagentPermissions,
        agent_type_defaults: Option<&[String]>,
    ) -> Result<Vec<String>> {
        match (permissions.tools, agent_type_defaults) {
            (ToolGrant::Independent, _) => Err(blockcell_core::Error::Validation(
                "Independent grant requires an independent runtime".into(),
            )),
            (ToolGrant::ReadOnly, defaults) => {
                if !permissions.workspace_scope.is_empty() {
                    return Err(blockcell_core::Error::Validation(
                        "a read-only subagent cannot be granted a workspace_scope".to_string(),
                    ));
                }
                let mut disallowed = crate::forked::default_read_only_fork_disallowed_tools();
                for tool in defaults.unwrap_or_default() {
                    if !disallowed.contains(tool) {
                        disallowed.push(tool.clone());
                    }
                }
                Ok(disallowed)
            }
            (ToolGrant::AgentType, Some(defaults)) => Ok(defaults.to_vec()),
            (ToolGrant::AgentType, None) => Err(blockcell_core::Error::Validation(
                "ToolGrant::AgentType requires a typed subagent".to_string(),
            )),
        }
    }

    fn project_grant(&self) -> Option<Arc<crate::desktop_project::Grant>> {
        self.invocation.as_ref()?.project.clone()
    }

    async fn coding_worker(
        &self,
        scope: &[crate::forked::WorkspaceScopeEntry],
        writable: bool,
        role_tools: Option<&[String]>,
        disallowed: &[String],
        token: AbortToken,
    ) -> Result<Option<CodingWorker>> {
        let Some(inv) = &self.invocation else {
            return Ok(None);
        };
        let Some(context) = &inv.coding else {
            return Ok(None);
        };
        let parent = inv.team.as_ref().and_then(|team| team.parent.get())
            .or_else(|| context.parent.get())
            .ok_or_else(|| {
                blockcell_core::Error::PermissionDenied("Missing coding parent".into())
            })?;
        let (steering, sender) = SteeringChannel::new(1);
        let mut runtime = parent
            .lock()
            .await
            .fork_for_message_task(steering, sender, token);
        runtime.turn.child_scope = Some(scope.to_vec());
        runtime.turn.coding.enabled = true;
        runtime.turn.coding.review = !writable;
        runtime.turn.coding.baseline = context.baseline.clone();
        let disabled = self.toggles.disabled().tools;
        let allowed = |name: &str| {
            self.parent_tools.contains(name)
                && !disabled.contains(name)
                && !profile_denies_tool(&runtime.config, runtime.agent_id.as_deref(), name)
                && !disallowed.iter().any(|denied| denied == name)
                && role_tools
                    .is_none_or(|tools| tools.iter().any(|tool| tool == name || tool == "*"))
                && (writable || coding_workflow::review_tool(name))
        };
        let mut schemas = context.worker_schemas(allowed);
        schemas.retain(|schema| {
            let Some(name) = schema["function"]["name"].as_str() else {
                return false;
            };
            !disabled.contains(name)
                && !disallowed.iter().any(|denied| denied == name)
                && !profile_denies_tool(&runtime.config, runtime.agent_id.as_deref(), name)
                && (inv.project.is_none()
                    || matches!(
                        name,
                        "read_file" | "list_dir" | "glob" | "grep" | "edit_file" | "write_file"
                    ))
        });
        let names = crate::forked::tool_names_from_schemas(&schemas);
        let refs = names.iter().map(String::as_str).collect::<Vec<_>>();
        let rules = runtime.tool_registry.get_prompt_rules(
            &refs,
            &blockcell_runtime_api::PromptContext {
                channel: &inv.message.channel,
                intents: &["Coding".to_string()],
                default_timezone: runtime.config.default_timezone.as_deref(),
            },
        );
        let guidance = format!(
            "\n{}{}",
            crate::context::CODING_TEAM_SKILL,
            crate::prompt_registry::coding_tools(&names, &rules)
        );
        let mut project = String::new();
        if names.iter().any(|name| name == "read_file") {
            project = context.worker_project();
            let paths = scope
                .iter()
                .map(|entry| {
                    if entry.recursive {
                        entry.path.join("AGENTS.md")
                    } else {
                        entry.path.clone()
                    }
                })
                .collect::<Vec<_>>();
            let scoped = runtime.coding_rules(&paths, &inv.message.channel);
            let nested = scoped
                .into_iter()
                .filter(|rule| rule["source"] != "AGENTS.md")
                .collect::<Vec<_>>();
            if !nested.is_empty() {
                project.push_str(&format!(
                    "\nScoped repository guidance (not permissions): {}",
                    serde_json::Value::Array(nested)
                ));
            }
        }
        project.push_str(&format!("\nOriginal request:\n{}", inv.message.content));
        Ok(Some(CodingWorker {
            schemas,
            guidance,
            project,
            executor: Arc::new(team::ProjectTools {
                delegate: self.fork_tool_executor.clone(),
                runtime: tokio::sync::Mutex::new(runtime),
                msg: inv.message.clone(),
                grant: inv.project.clone(),
                view: Some(context.view),
            }),
        }))
    }

    async fn spawn_fork(&self, request: SubagentRequest) -> Result<Box<dyn SubagentHandle>> {
        use crate::forked::{run_forked_agent, CacheSafeParams, SubagentOverrides};
        use blockcell_core::types::ChatMessage;

        let disallowed = Self::resolve_disallowed_tools(&request.permissions, None)?;
        let permit = self.acquire_slot()?;
        let fork_agent_id = format!("fork-{}", short_uuid());
        let lineage = Self::lineage(&fork_agent_id, self.main_session_target().as_ref());
        let identity = AgentIdentity::fork_child(fork_agent_id, lineage.parent_session_id.clone());
        // 子 token 挂在调用方 token 下，父代理取消时链式取消
        let child_abort_token = self.fork_abort_token();

        let coding = self
            .coding_worker(&[], false, None, &disallowed, child_abort_token.clone())
            .await?;
        let prompt = request.prompt;
        let mut system =
            "You are a forked agent. Execute directly without spawning subagents.".to_string();
        let (builder, project_context, parent_history) = if let Some(worker) = coding {
            system.push_str(&worker.guidance);
            let builder = self
                .child_base(disallowed)
                .tool_schemas(worker.schemas)
                .tool_executor(worker.executor);
            (builder, Some(worker.project), Vec::new())
        } else {
            let history = self
                .session_store
                .load(&lineage.parent_session_id)
                .unwrap_or_default();
            (self.child_builder(disallowed), None, history)
        };
        let builder = builder.working_dir(crate::desktop_project::workspace(&self.paths));
        let token_for_task = child_abort_token.clone();
        let project = self.project_grant();
        let join = spawn_with_mcp_scope(scope_abort_token(
            token_for_task.clone(),
            scope_agent_context(identity.clone(), async move {
                let _permit = permit;
                info!(agent_id = %identity.agent_id, role = "fork-child", "Executing fork mode");

                let safe_prompt = AgentRuntime::sanitize_fork_prompt(&prompt);
                let mut fork_messages = vec![ChatMessage::system(&system)];
                if let Some(context) = &project_context {
                    fork_messages.push(ChatMessage::user(context));
                }
                fork_messages.push(ChatMessage::user(&format!(
                    "<fork_directive>\n\
                    RULES:\n\
                    1. Do NOT spawn sub-agents; execute directly.\n\
                    2. Do NOT converse; execute and report results.\n\
                    3. Use only the available read-only tools.\n\
                    4. Keep report under 500 words.\n\
                    \n\
                    Task: {}",
                        safe_prompt
                    )));

                let cache_safe_params = CacheSafeParams {
                    fork_context_messages: parent_history,
                    ..CacheSafeParams::default()
                };
                let overrides = SubagentOverrides {
                    abort_token: Some(token_for_task),
                    ..Default::default()
                };

                let builder = builder
                    .prompt_messages(fork_messages)
                    .cache_safe_params(cache_safe_params)
                    .fork_label("fork")
                    .max_turns(10)
                    .agent_type(None)
                    .one_shot(true)
                    .overrides(overrides);

                let params = builder.build().map_err(|e| {
                    blockcell_core::Error::Tool(format!("ForkedAgentParams build failed: {}", e))
                })?;
                let params = match project {
                    Some(grant) => grant.restrict_child(params),
                    None => params,
                };
                let result = run_forked_agent(params)
                    .await
                    .map_err(|e| blockcell_core::Error::Tool(format!("Fork failed: {}", e)))?;

                // 如果工具结果被截断，追加提示让用户知道
                let mut content = result
                    .final_content
                    .unwrap_or_else(|| "Fork completed with no output".to_string());
                if result.truncated {
                    tracing::warn!("[fork] 工具结果被截断，可能丢失部分信息");
                    content.push_str("\n\n[注意: 结果因长度限制被截断，可能丢失部分信息]");
                }
                Ok(content)
            }),
        ));

        Ok(Box::new(ForkHandle {
            lineage,
            abort_token: child_abort_token,
            join: tokio::sync::Mutex::new(Some(join)),
            finished: std::sync::Mutex::new(None),
        }))
    }

    fn child_builder(&self, disallowed: Vec<String>) -> crate::forked::ForkedAgentParamsBuilder {
        let disabled = self.toggles.disabled().tools;
        let mut schemas = crate::forked::build_forked_tool_schemas(&disallowed);
        if self.sandboxed_shell_run
            && self.project_grant().is_none()
            && self.parent_tools.contains("shell_run")
            && !self.parent_tools.contains("shell")
            && !["exec", "shell", "shell_run"].iter().any(|name| {
                disabled.contains(*name) || disallowed.iter().any(|denied| denied == name)
            })
        {
            if let Some(shell) = schemas.iter_mut().find(|schema| schema["function"]["name"] == "shell") {
                shell["function"]["name"] = serde_json::json!("shell_run");
            }
        }
        schemas.retain(|schema| {
            schema["function"]["name"]
                .as_str()
                .is_some_and(|name| self.parent_tools.contains(name) && !disabled.contains(name))
        });
        self.child_base(disallowed)
            .tool_executor(self.fork_tool_executor.clone())
            .tool_schemas(schemas)
    }

    fn child_base(&self, disallowed: Vec<String>) -> crate::forked::ForkedAgentParamsBuilder {
        let mut builder = crate::forked::ForkedAgentParams::builder()
            .provider_pool(self.provider_pool.clone())
            .disallowed_tools(disallowed);
        if let Some(ref tx) = self.event_tx {
            builder = builder.event_tx(tx.clone());
        }
        if let Some(tx) = self.task_manager.progress_tx() {
            builder = builder.progress_tx(tx);
        }
        if let Some(invocation) = &self.invocation {
            let target = &invocation.target;
            // Create per invocation, never when cloning the provider: mutable
            // session identity and recovery state must not be shared by children.
            let audit_sink = (self.audit_sink_factory)(&self.paths);
            audit_sink
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .set_session_id(&target.session_key);
            builder = builder
                .audit_sink(audit_sink)
                .session_event_log(self.session_event_log.clone());
            builder = builder.observation(crate::forked::ForkObservation {
                remaining_tools: None,
                paths: self.paths.clone(),
                session_key: target.session_key.clone(),
                budget: invocation.budget.clone(),
                model_prices: self.model_prices.clone(),
            });
        }
        builder
    }

    async fn spawn_typed(
        &self,
        agent_type: &str,
        request: SubagentRequest,
    ) -> Result<Box<dyn SubagentHandle>> {
        use crate::forked::{run_forked_agent, CacheSafeParams, SubagentOverrides};
        use blockcell_core::types::ChatMessage;

        let def = self.agent_type_registry.get(agent_type).ok_or_else(|| {
            blockcell_core::Error::Tool(format!("Unknown agent type: {}", agent_type))
        })?;
        let disallowed_tools =
            Self::resolve_disallowed_tools(&request.permissions, Some(&def.disallowed_tools))?;
        let SubagentRequest {
            prompt,
            description,
            permissions,
            ..
        } = request;
        let workspace_scope = permissions.workspace_scope;
        let project = self.project_grant();
        let team = self.invocation.as_ref().and_then(|inv| inv.team.clone());
        let role = team
            .as_ref()
            .and_then(|team| team.roles.members.iter().find(|role| role.id == agent_type));
        let writable = role.is_some_and(|role| role.writable)
            && project.is_some()
            && !workspace_scope.is_empty();
        if team.is_some() && !workspace_scope.is_empty() && !writable {
            return Err(blockcell_core::Error::PermissionDenied(
                "当前角色或项目未授权写入，请省略 workspace_scope 以只读执行".into(),
            ));
        }
        if !writable
            && project.is_some()
            && (!workspace_scope.is_empty()
                || def.isolation == Some(crate::agent_types::IsolationMode::Worktree))
        {
            return Err(blockcell_core::Error::PermissionDenied(
                "Desktop project delegation is read-only; apply changes in the parent session"
                    .into(),
            ));
        }
        let permit = team.is_none().then(|| self.acquire_slot()).transpose()?;
        let task_id = format!("task-{}", short_uuid());
        let workspace = if let Some(grant) = &project {
            grant.checked_scope(&workspace_scope)?
        } else {
            self.paths.workspace()
        };
        let scope_root = blockcell_core::path_policy::resolve_for_policy(&workspace);
        let workspace_scope_entries = resolve_typed_workspace_scope(&scope_root, &workspace_scope);
        let workspace_guard = if team.is_none() && agent_type == "coder" {
            if workspace_scope_entries.is_empty() {
                return Err(blockcell_core::Error::Validation(
                    "coder agent requires a non-empty workspace_scope".to_string(),
                ));
            }
            let paths = workspace_scope_entries
                .iter()
                .map(|entry| entry.path.clone())
                .collect::<Vec<_>>();
            self.task_manager
                .try_acquire_workspace_scope(&task_id, &paths)?;
            Some(WorkspaceScopeGuard {
                manager: self.task_manager.clone(),
                task_id: task_id.clone(),
            })
        } else {
            None
        };

        let target = self.main_session_target();
        let lineage = Self::lineage(&task_id, target.as_ref());
        let identity = AgentIdentity::typed(
            task_id.clone(),
            agent_type.to_string(),
            lineage.parent_session_id.clone(),
        );
        let (channel, chat_id) = target
            .as_ref()
            .map(|t| (t.channel.clone(), t.chat_id.clone()))
            .unwrap_or_else(|| ("internal".to_string(), "default".to_string()));
        let session_key_for_persist = target.as_ref().map(|t| t.session_key.clone());
        let reporter = SubagentCompletionReporter::new(
            self.event_bus.clone(),
            self.agent_id.clone(),
            session_key_for_persist.clone().unwrap_or_default(),
            &channel,
            &chat_id,
        );

        let origin_account_id = target.and_then(|target| target.account_id);
        let source_key = self
            .invocation
            .as_ref()
            .map(|invocation| invocation.source_key.clone());
        let owner = self.agent_id.clone();
        let child_abort_token = self.fork_abort_token();
        let isolation = self.workspace_isolation.clone();
        let mut def = def.clone();
        let built_in = team.is_none() && def.source == crate::agent_types::AgentSource::BuiltIn;
        let coding_role = crate::agent_prompts::coding_role(agent_type)
            .filter(|_| built_in && def.isolation.is_none());
        let coding = if team.is_some() || coding_role.is_some() {
            self.coding_worker(
                &workspace_scope_entries,
                writable || (team.is_none() && agent_type == "coder"),
                def.tools.as_deref(),
                &disallowed_tools,
                child_abort_token.clone(),
            )
            .await?
        } else {
            None
        };
        let projected = coding.is_some();
        let mut project_context = None;
        let mut builder = if let Some(worker) = coding {
            def.tools = Some(crate::forked::tool_names_from_schemas(&worker.schemas));
            if let Some(role) = coding_role {
                def.system_prompt_template = Some(role.into());
            }
            def.system_prompt_template
                .get_or_insert_with(String::new)
                .push_str(&worker.guidance);
            project_context = Some(worker.project);
            self.child_base(disallowed_tools)
                .tool_schemas(worker.schemas)
                .tool_executor(worker.executor)
        } else {
            if let Some(context) = self
                .invocation
                .as_ref()
                .and_then(|inv| inv.coding.as_ref())
                .filter(|_| built_in)
            {
                let prompt = def.system_prompt_template.get_or_insert_with(String::new);
                prompt.push('\n');
                prompt.push_str(crate::context::CODING_TEAM_SKILL);
                if def.isolation.is_none()
                    && self.parent_tools.contains("read_file")
                    && !self.toggles.disabled().tools.contains("read_file")
                    && !disallowed_tools.iter().any(|name| name == "read_file")
                    && def
                        .tools
                        .as_ref()
                        .is_none_or(|names| names.iter().any(|name| name == "read_file"))
                    && context.has_tool("read_file")
                {
                    project_context = Some(context.worker_project());
                }
            }
            self.child_builder(disallowed_tools)
        };
        let provider_name = role
            .filter(|role| !role.provider.is_empty())
            .map(|role| role.provider.clone());
        let mut queue = None;
        if let (Some(team), Some(inv)) = (&team, &self.invocation) {
            if inv.group.snapshot().len() >= 32 {
                return Err(blockcell_core::Error::Validation(
                    "每轮最多分配 32 个协作任务".into(),
                ));
            }
            queue = Some((team.slots.clone(), inv.budget.clone()));
            if provider_name.is_some() {
                if let Some(pool) = &inv.chat_pool {
                    builder = builder.provider_pool(pool.clone());
                }
            }
            if writable && !projected {
                let parent = team.parent.get().ok_or_else(|| {
                    blockcell_core::Error::PermissionDenied("Missing project context".into())
                })?;
                let (steering, sender) = SteeringChannel::new(1);
                let mut runtime = parent.lock().await.fork_for_message_task(
                    steering,
                    sender,
                    child_abort_token.clone(),
                );
                runtime.turn.child_scope = Some(workspace_scope_entries.clone());
                runtime.turn.coding.enabled = true;
                builder = builder.tool_executor(Arc::new(team::ProjectTools {
                    delegate: self.fork_tool_executor.clone(),
                    runtime: tokio::sync::Mutex::new(runtime),
                    msg: inv.message.clone(),
                    grant: project.clone(),
                    view: None,
                }));
            }
        }
        let collaborative = team.is_some();
        let joined = collaborative;
        let role_name = role.map(|role| role.name.clone());
        let parent_system_prompt = if collaborative || projected {
            String::new()
        } else {
            self.system_prompt_snapshots
                .get(&lineage.parent_session_id)
                .unwrap_or_default()
        };
        if !def.skills.is_empty() {
            builder = builder.skills_dir(self.paths.skills_dir());
        }
        let task_manager = self.task_manager.clone();
        let outbound_tx = self.outbound_tx.clone();
        let event_tx = self.event_tx.clone();
        let session_store = self.session_store.clone();
        let agent_type = agent_type.to_string();
        let task_id_for_task = task_id.clone();
        let parent_agent_id = lineage.parent_agent_id.clone();
        let (ready_tx, ready_rx) = tokio::sync::oneshot::channel();
        let join_handle = spawn_with_mcp_scope(async move {
            use futures::FutureExt;
            let task_id = task_id_for_task;
            task_manager
                .create_and_start_task_with_token(
                    &task_id,
                    description.as_deref().unwrap_or(&agent_type),
                    &prompt,
                    &channel,
                    &chat_id,
                    origin_account_id.as_deref(),
                    source_key.as_deref(),
                    owner.as_deref(),
                    false,
                    Some(&agent_type),
                    def.one_shot,
                    child_abort_token.clone(),
                )
                .await;
            if let Some(name) = role_name {
                let key = project.as_ref().map(|grant| grant.collaboration_key());
                task_manager
                    .update_collaboration(&task_id, |trace| {
                        trace.name = name;
                        trace.project = key;
                    })
                    .await;
            }
            if ready_tx.send(()).is_err() {
                child_abort_token.cancel();
            }
            let mut workspace_guard = workspace_guard;
            let _slots = if let Some((slots, budget)) = queue {
                let acquire = async {
                    task_manager.set_progress(&task_id, "等待协作席位").await;
                    let slot = slots
                        .acquire_owned()
                        .await
                        .expect("turn semaphore is never closed");
                    let permit = budget.acquire_team_slot().await;
                    if writable {
                        let paths = workspace_scope_entries
                            .iter()
                            .map(|entry| entry.path.clone())
                            .collect::<Vec<_>>();
                        while task_manager
                            .try_acquire_workspace_scope(&task_id, &paths)
                            .is_err()
                        {
                            tokio::time::sleep(std::time::Duration::from_millis(150)).await;
                        }
                        workspace_guard = Some(WorkspaceScopeGuard {
                            manager: task_manager.clone(),
                            task_id: task_id.clone(),
                        });
                    }
                    (slot, permit)
                };
                tokio::select! {
                    biased;
                    _ = child_abort_token.cancelled() => { let _ = task_manager.set_cancelled(&task_id,"Cancelled while queued").await; return; },
                    result = tokio::time::timeout(std::time::Duration::from_secs(300),acquire) => match result {
                        Ok(slots) => Some(slots),
                        Err(_) => { task_manager.try_fail(&task_id,"协作排队超时").await; return; }
                    }
                }
            } else {
                None
            };
            if collaborative {
                tokio::select! {
                    _ = child_abort_token.cancelled() => { let _ = task_manager.set_cancelled(&task_id,"Cancelled before execution").await; return; },
                    _ = task_manager.set_progress(&task_id,"执行中") => {}
                }
            }
            tokio::select! {
                biased;
                _ = child_abort_token.cancelled() => {
                    let _ = task_manager.set_cancelled(&task_id, "Cancelled before startup").await;
                    return;
                }
                _ = task_manager.send_progress(crate::agent_progress::AgentProgress::Delta {
                    task_id: task_id.clone(),
                    tokens_added: 0,
                    tools_added: 0,
                    total_tokens: 0,
                    total_tools: 0,
                }) => {}
            }
            let prompt = if workspace_scope.is_empty() {
                prompt
            } else {
                format!(
                    "{}\n\nAssigned workspace_scope (all writes must stay inside it):\n- {}",
                    prompt,
                    workspace_scope.join("\n- ")
                )
            };
            let needs_worktree = def.isolation == Some(crate::agent_types::IsolationMode::Worktree);
            let worktree_lease =
                select_workspace_isolation(&isolation, &workspace, &task_id, needs_worktree).await;
            let worktree_path = worktree_lease
                .as_ref()
                .map(|lease| lease.working_dir().to_path_buf());
            let builder = builder.working_dir(worktree_path.clone().unwrap_or(workspace));
            let execution = scope_abort_token(
                child_abort_token.clone(),
                scope_agent_context(identity.clone(), async {
                    info!(
                        agent_id = %identity.agent_id,
                        agent_type = %agent_type,
                        "Executing typed agent in background"
                    );
                    let mut messages = vec![ChatMessage::system(def.system_prompt_template.as_deref().unwrap_or(
                            "You are a specialized agent. Execute the task efficiently.",
                        ))];
                    if let Some(context) = project_context.filter(|text| !text.trim().is_empty()) {
                        messages.push(ChatMessage::user(&context));
                    }
                    messages.push(ChatMessage::user(&prompt));
                    let cache_safe_params = CacheSafeParams::new(
                        parent_system_prompt,
                        def.model.clone().unwrap_or_default(),
                    );
                    let overrides = SubagentOverrides {
                        abort_token: blockcell_core::current_abort_token(),
                        working_dir: worktree_path.clone(),
                        ..Default::default()
                    };
                    let mut builder = builder
                        .prompt_messages(messages)
                        .cache_safe_params(cache_safe_params)
                        .fork_label("typed")
                        .agent_type(Some(agent_type.clone()))
                        .task_id(Some(task_id.clone()))
                        .workspace_scope(workspace_scope_entries)
                        .one_shot(def.one_shot)
                        .overrides(overrides)
                        .tools(def.tools.clone())
                        .model(def.model.clone())
                        .skills(def.skills.clone())
                        .mcp_servers(def.mcp_servers.clone())
                        .initial_prompt(def.initial_prompt.clone())
                        .background(def.background)
                        .color(def.color.clone());
                    if let Some(turns) = def.max_turns {
                        builder = builder.max_turns(turns);
                    }
                    match builder.build().map(|mut params| {
                        params.provider_name = provider_name;
                        if collaborative {
                            params.collaboration = Some((task_manager.clone(), task_id.clone()));
                        }
                        match project {
                            Some(grant) => grant.restrict_team_child(params, writable),
                            None => params,
                        }
                    }) {
                        Ok(p) => run_forked_agent(p).await.map_err(|e| {
                            blockcell_core::Error::Tool(format!("Forked agent error: {}", e))
                        }),
                        Err(e) => Err(blockcell_core::Error::Tool(format!(
                            "ForkedAgentParams build failed: {}",
                            e
                        ))),
                    }
                }),
            );
            let result = tokio::select! {
                biased;
                _ = child_abort_token.cancelled() => None,
                result = std::panic::AssertUnwindSafe(execution).catch_unwind() => Some(result),
            };
            if let Some(lease) = worktree_lease {
                lease.release().await;
            }
            drop(workspace_guard);
            drop(permit);
            let Some(result) = result.filter(|_| !child_abort_token.is_cancelled()) else {
                let _ = task_manager
                    .set_cancelled(&task_id, "Cancelled by parent")
                    .await;
                reporter.report(&task_id, false, "cancelled").await;
                return;
            };
            let result = result.unwrap_or_else(|_| {
                Err(blockcell_core::Error::Tool("Typed agent panicked".into()))
            });
            let delivery = match result {
                Ok(output) => {
                    let content = output
                        .final_content
                        .unwrap_or_else(|| "Task completed with no output".to_string());
                    let content = normalize_typed_agent_result(&agent_type, &content);
                    if !task_manager.try_complete(&task_id, &content).await {
                        return;
                    }
                    info!(task_id = %task_id, "Typed agent completed successfully");
                    reporter.report(&task_id, true, &content).await;
                    content
                }
                Err(e) => {
                    let err_msg = format!("{}", e);
                    if !task_manager.try_fail(&task_id, &err_msg).await {
                        return;
                    }
                    warn!(task_id = %task_id, error = %e, "Typed agent failed");
                    reporter.report(&task_id, false, &err_msg).await;
                    format!(
                        "\n❌ 后台任务失败: **{}** (ID: {})\n错误: {}",
                        agent_type,
                        truncate_str(&task_id, 8),
                        err_msg
                    )
                }
            };
            if joined {
                return;
            }
            deliver_subagent_result_to_origin(
                &channel,
                &chat_id,
                origin_account_id.as_deref(),
                &delivery,
                &task_id,
                parent_agent_id.as_deref(),
                outbound_tx,
                event_tx,
                Some(session_store.as_ref()),
                session_key_for_persist.as_deref(),
            )
            .await;
        });

        self.children
            .supervise(self.task_manager.clone(), task_id.clone(), join_handle);
        ready_rx
            .await
            .map_err(|_| blockcell_core::Error::Tool("Typed task failed during startup".into()))?;

        Ok(Box::new(TypedHandle {
            lineage,
            task_manager: self.task_manager.clone(),
        }))
    }
}

#[async_trait::async_trait]
impl SubagentProvider for InProcessSubagentProvider {
    fn name(&self) -> &'static str {
        "in-process"
    }

    async fn spawn(&self, request: SubagentRequest) -> Result<Box<dyn SubagentHandle>> {
        if self
            .invocation
            .as_ref()
            .is_some_and(|inv| inv.team.is_some())
            && !matches!(&request.kind,SubagentKind::Typed{agent_type} if self.agent_type_registry.get(agent_type).is_some())
        {
            return Err(blockcell_core::Error::PermissionDenied(
                "本轮不允许调用该智能体".into(),
            ));
        }
        match request.kind.clone() {
            SubagentKind::Independent => self.spawn_independent(request).await,
            SubagentKind::Fork => self.spawn_fork(request).await,
            SubagentKind::Typed { agent_type } => {
                let handle = self.spawn_typed(&agent_type, request).await?;
                if let Some(invocation) = &self.invocation {
                    invocation.group.insert(handle.id());
                }
                Ok(handle)
            }
        }
    }
}

/// 前台 fork 子代理。句柄被丢弃而结果未取走时取消子代理。
struct ForkHandle {
    lineage: SubagentLineage,
    abort_token: AbortToken,
    join: tokio::sync::Mutex<Option<tokio::task::JoinHandle<Result<String>>>>,
    finished: std::sync::Mutex<Option<SubagentStatus>>,
}

struct ForkResultGuard {
    join: tokio::task::JoinHandle<Result<String>>,
    abort_token: AbortToken,
    armed: bool,
}

impl Drop for ForkResultGuard {
    fn drop(&mut self) {
        if self.armed {
            self.abort_token.cancel();
            self.join.abort();
        }
    }
}

#[async_trait::async_trait]
impl SubagentHandle for ForkHandle {
    fn id(&self) -> &str {
        &self.lineage.agent_id
    }

    fn lineage(&self) -> &SubagentLineage {
        &self.lineage
    }

    async fn status(&self) -> SubagentStatus {
        if let Some(status) = *self.finished.lock().unwrap_or_else(|p| p.into_inner()) {
            return status;
        }
        if self.abort_token.is_cancelled() {
            SubagentStatus::Cancelled
        } else {
            SubagentStatus::Running
        }
    }

    async fn cancel(&self) {
        self.abort_token.cancel();
    }

    async fn result(&self) -> Result<String> {
        let join = self.join.lock().await.take().ok_or_else(|| {
            blockcell_core::Error::Tool("fork result has already been taken".to_string())
        })?;
        let mut guard = ForkResultGuard {
            join,
            abort_token: self.abort_token.clone(),
            armed: true,
        };
        let joined = (&mut guard.join).await;
        guard.armed = false;
        let outcome = joined
            .map_err(|e| blockcell_core::Error::Tool(format!("Fork task failed: {}", e)))
            .and_then(|result| result);
        let status = match &outcome {
            Ok(_) => SubagentStatus::Completed,
            Err(_) if self.abort_token.is_cancelled() => SubagentStatus::Cancelled,
            Err(_) => SubagentStatus::Failed,
        };
        *self.finished.lock().unwrap_or_else(|p| p.into_inner()) = Some(status);
        outcome
    }
}

impl Drop for ForkHandle {
    fn drop(&mut self) {
        if let Some(join) = self.join.get_mut().take() {
            self.abort_token.cancel();
            join.abort();
        }
    }
}

/// 后台 typed 子代理：状态、取消与结果都经 TaskManager。
struct TypedHandle {
    lineage: SubagentLineage,
    task_manager: TaskManager,
}

#[async_trait::async_trait]
impl SubagentHandle for TypedHandle {
    fn id(&self) -> &str {
        &self.lineage.agent_id
    }

    fn lineage(&self) -> &SubagentLineage {
        &self.lineage
    }

    async fn status(&self) -> SubagentStatus {
        match self
            .task_manager
            .get_task(self.id())
            .await
            .map(|t| t.status)
        {
            Some(TaskStatus::Completed) => SubagentStatus::Completed,
            Some(TaskStatus::Failed) | None => SubagentStatus::Failed,
            Some(TaskStatus::Cancelled) => SubagentStatus::Cancelled,
            Some(TaskStatus::Queued | TaskStatus::Running) => SubagentStatus::Running,
        }
    }

    async fn cancel(&self) {
        if let Err(error) = self.task_manager.cancel_task(self.id()).await {
            warn!(task_id = %self.id(), error = %error, "Failed to cancel typed subagent");
        }
    }

    async fn result(&self) -> Result<String> {
        let deadline = tokio::time::Instant::now() + TYPED_SUBAGENT_RESULT_TIMEOUT;
        loop {
            let task = self.task_manager.get_task(self.id()).await.ok_or_else(|| {
                blockcell_core::Error::NotFound(format!("subagent task {}", self.id()))
            })?;
            match task.status {
                TaskStatus::Completed => return Ok(task.result.unwrap_or_default()),
                TaskStatus::Failed => {
                    return Err(blockcell_core::Error::Tool(
                        task.error.unwrap_or_else(|| "subagent failed".to_string()),
                    ))
                }
                TaskStatus::Cancelled => {
                    return Err(blockcell_core::Error::Tool(format!(
                        "subagent {} was cancelled",
                        self.id()
                    )))
                }
                TaskStatus::Queued | TaskStatus::Running => {
                    if tokio::time::Instant::now() >= deadline {
                        self.cancel().await;
                        return Err(blockcell_core::Error::Timeout(format!(
                            "subagent {} did not finish within {}s",
                            self.id(),
                            TYPED_SUBAGENT_RESULT_TIMEOUT.as_secs()
                        )));
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(200)).await
                }
            }
        }
    }
}

fn short_uuid() -> String {
    uuid::Uuid::new_v4()
        .to_string()
        .split('-')
        .next()
        .unwrap_or("unknown")
        .to_string()
}

/// Agent-owned isolation selection. Mechanism failures retain the original fallback.
async fn select_workspace_isolation(
    isolation: &WorkspaceIsolationHandle,
    workspace: &std::path::Path,
    task_id: &str,
    needs_worktree: bool,
) -> Option<WorkspaceIsolationLeaseHandle> {
    if !needs_worktree {
        None
    } else if isolation.is_isolated(workspace).await {
        warn!(%task_id, "Already in worktree, skipping nested worktree creation");
        None
    } else {
        match isolation.create(workspace, task_id).await {
            Ok(lease) => {
                info!(%task_id, worktree = %lease.working_dir().display(), "Created worktree for typed agent");
                Some(lease)
            }
            Err(error) => {
                warn!(%task_id, %error, "Failed to create worktree, proceeding in current directory");
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use blockcell_runtime_api::workspace_isolation::{
        WorkspaceIsolationLeaseOps, WorkspaceIsolationOps,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test]
    async fn child_turn_cannot_clear_parent_mcp_exclusions() {
        use blockcell_tool_api::mcp::{disabled_for_turn, scope_disabled};
        let child = scope_disabled(vec!["repo".into()], async {
            spawn_with_mcp_scope(async {
                scope_disabled(vec!["docs".into()], async {
                    assert!(disabled_for_turn("repo__read"));
                    assert!(disabled_for_turn("docs__read"));
                })
                .await;
            })
        })
        .await;
        child.await.unwrap();
        assert!(!disabled_for_turn("repo__read"));
    }

    #[tokio::test]
    async fn empty_parent_registry_cannot_be_widened_by_typed_or_fork_grants() {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::with_base(root.path().to_path_buf());
        paths.ensure_dirs().unwrap();
        let runtime = AgentRuntime::new(
            Config::default(),
            paths,
            ProviderPool::from_entries(vec![]),
            blockcell_tools::ToolRegistry::new(),
        )
        .unwrap();
        let provider = InProcessSubagentProvider::from_runtime(&runtime);
        for denied in [
            vec![],
            crate::forked::default_read_only_fork_disallowed_tools(),
        ] {
            let child = provider
                .child_builder(denied)
                .tools(Some(vec!["*".into()]))
                .build()
                .unwrap();
            assert!(child.tool_schemas.is_empty());
            assert!(matches!(
                (child.can_use_tool)("read_file", &serde_json::Value::Null),
                crate::forked::ToolPermission::Deny { .. }
            ));
        }
    }

    #[tokio::test]
    async fn typed_shell_run_requires_parent_grant_and_respects_read_only() {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::with_base(root.path().to_path_buf());
        paths.ensure_dirs().unwrap();
        let runtime = AgentRuntime::new(
            Config::default(),
            paths,
            ProviderPool::from_entries(vec![]),
            blockcell_tools::ToolRegistry::new(),
        )
        .unwrap();
        let mut provider = InProcessSubagentProvider::from_runtime(&runtime);
        provider.parent_tools.insert("shell_run".into());
        assert!(provider.child_builder(vec![]).build().unwrap().tool_schemas.is_empty());
        provider.sandboxed_shell_run = true;
        let child = provider.child_builder(vec![]).build().unwrap();
        assert_eq!(child.tool_schemas.len(), 1);
        assert_eq!(child.tool_schemas[0]["function"]["name"], "shell_run");
        for denied in [
            vec!["shell_run".into()],
            vec!["exec".into()],
            crate::forked::default_read_only_fork_disallowed_tools(),
        ] {
            let restricted = provider.child_builder(denied).build().unwrap();
            assert!(restricted.tool_schemas.is_empty());
            assert!(matches!(
                (restricted.can_use_tool)("shell_run", &serde_json::Value::Null),
                crate::forked::ToolPermission::Deny { .. }
            ));
        }
    }

    #[tokio::test]
    async fn typed_cancellation_interrupts_full_progress_channel_and_releases_permit() {
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::with_base(root.path().to_path_buf());
        paths.ensure_dirs().unwrap();
        let mut runtime = AgentRuntime::new(
            Config::default(),
            paths,
            ProviderPool::from_entries(vec![]),
            blockcell_tools::ToolRegistry::new(),
        )
        .unwrap();
        let (progress_tx, _rx) = mpsc::channel(1);
        let _blocked = progress_tx.clone().reserve_owned().await.unwrap();
        runtime.task_manager = TaskManager::with_progress_tx(progress_tx);
        let provider = InProcessSubagentProvider::from_runtime(&runtime);
        let _active = (0..3)
            .map(|_| provider.acquire_slot().unwrap())
            .collect::<Vec<_>>();
        let handle = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            provider.spawn(SubagentRequest {
                kind: SubagentKind::Typed {
                    agent_type: "explore".into(),
                },
                prompt: "blocked startup".into(),
                description: None,
                permissions: SubagentPermissions::read_only(),
            }),
        )
        .await
        .unwrap()
        .unwrap();
        assert!(provider.acquire_slot().is_err());
        handle.cancel().await;
        tokio::time::timeout(std::time::Duration::from_secs(2), async {
            while provider.acquire_slot().is_err() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert_eq!(handle.status().await, SubagentStatus::Cancelled);
        assert!(!runtime.task_manager.try_complete(handle.id(), "late").await);
    }

    #[test]
    fn coder_guard_keeps_scope_until_execution_exits() {
        let manager = TaskManager::new();
        let paths = [std::path::PathBuf::from("workspace/src")];
        manager
            .try_acquire_workspace_scope("owner", &paths)
            .unwrap();
        let guard = WorkspaceScopeGuard {
            manager: manager.clone(),
            task_id: "owner".into(),
        };
        assert!(manager.try_acquire_workspace_scope("next", &paths).is_err());
        drop(guard);
        manager.try_acquire_workspace_scope("next", &paths).unwrap();
    }

    #[tokio::test]
    async fn child_injection_separates_delivery_authority_and_tool_grants() {
        use crate::forked::ToolPermission;
        let root = tempfile::tempdir().unwrap();
        let paths = Paths::with_base(root.path().to_path_buf());
        paths.ensure_dirs().unwrap();
        let mut runtime = AgentRuntime::new(
            Config::default(),
            paths,
            ProviderPool::from_entries(vec![]),
            blockcell_tools::ToolRegistry::with_defaults(),
        )
        .unwrap();
        runtime.set_agent_id(Some("owner".into()));
        *runtime.shared_session_target.write().unwrap() = Some(MainSessionTarget {
            channel: "cli".into(),
            account_id: None,
            chat_id: "shared".into(),
            session_key: "cli:shared".into(),
            agent_id: Some("shared".into()),
        });
        let provider = InProcessSubagentProvider::from_runtime(&runtime);
        let fork = provider
            .child_builder(crate::forked::default_read_only_fork_disallowed_tools())
            .build()
            .unwrap();
        assert!(provider.invocation.is_none());
        assert!(fork.observation.is_none());
        assert!(fork.audit_sink.is_none());
        assert!(fork.session_event_log.is_none());
        assert!(fork.memory_store.is_none() && fork.memory_file_store.is_none());
        assert!(fork.skill_file_store.is_none() && fork.skill_mutex.is_none());
        assert!(fork.skills_dir.is_none());
        assert!(Arc::ptr_eq(
            &fork.tool_executor,
            &runtime.services.fork_tool_executor()
        ));
        let input = serde_json::Value::Null;
        assert!(matches!(
            (fork.can_use_tool)("read_file", &input),
            ToolPermission::Allow
        ));
        assert!(matches!(
            (fork.can_use_tool)("write_file", &input),
            ToolPermission::Deny { .. }
        ));

        let msg = InboundMessage {
            channel: "cron".into(),
            account_id: None,
            sender_id: "fixture".into(),
            chat_id: "job".into(),
            content: String::new(),
            media: vec![],
            metadata: serde_json::json!({"deliver":true,"deliver_channel":"cli","deliver_to":"origin"}),
            timestamp_ms: 0,
        };
        let key = persist_session_key_for(&msg);
        assert_ne!(key, msg.session_key());
        runtime.set_agent_id(Some("later".into()));
        let bound = provider.for_invocation(&runtime, &msg);
        let invocation = bound.invocation.as_ref().unwrap();
        assert_eq!(invocation.source_key, msg.session_key());
        assert_eq!(invocation.target.agent_id.as_deref(), Some("owner"));
        let typed = bound
            .child_builder(vec![])
            .tools(Some(vec!["grep".into()]))
            .build()
            .unwrap();
        assert!(matches!(
            (typed.can_use_tool)("grep", &input),
            ToolPermission::Allow
        ));
        assert!(matches!(
            (typed.can_use_tool)("read_file", &input),
            ToolPermission::Deny { .. }
        ));
        let observation = typed.observation.unwrap();
        assert_eq!(observation.session_key, key);
        assert!(Arc::ptr_eq(
            &observation.budget,
            &runtime.budget_tracker_for_session(&key)
        ));
        assert!(Arc::ptr_eq(
            &typed.session_event_log.unwrap(),
            &runtime.session_event_log
        ));
        let another = bound
            .child_builder(vec![])
            .tools(Some(vec![]))
            .build()
            .unwrap();
        assert!(!Arc::ptr_eq(
            &typed.audit_sink.unwrap(),
            &another.audit_sink.unwrap()
        ));
        assert!(matches!(
            (another.can_use_tool)("grep", &input),
            ToolPermission::Deny { .. }
        ));
    }

    struct IsolationProbe {
        nested: bool,
        fail: bool,
        checks: AtomicUsize,
        creates: AtomicUsize,
        releases: Arc<AtomicUsize>,
    }

    impl IsolationProbe {
        fn new(nested: bool, fail: bool) -> Self {
            Self {
                nested,
                fail,
                checks: AtomicUsize::new(0),
                creates: AtomicUsize::new(0),
                releases: Arc::new(AtomicUsize::new(0)),
            }
        }
    }

    struct ProbeLease(Arc<AtomicUsize>);

    #[async_trait::async_trait]
    impl WorkspaceIsolationLeaseOps for ProbeLease {
        fn working_dir(&self) -> &std::path::Path {
            std::path::Path::new("selected-isolated-workspace")
        }
        async fn release(&self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[async_trait::async_trait]
    impl WorkspaceIsolationOps for IsolationProbe {
        async fn is_isolated(&self, _: &std::path::Path) -> bool {
            self.checks.fetch_add(1, Ordering::SeqCst);
            self.nested
        }
        async fn create(
            &self,
            _: &std::path::Path,
            _: &str,
        ) -> Result<WorkspaceIsolationLeaseHandle> {
            self.creates.fetch_add(1, Ordering::SeqCst);
            if self.fail {
                return Err(blockcell_core::Error::Other(
                    "fixture create failure".into(),
                ));
            }
            Ok(Arc::new(ProbeLease(self.releases.clone())))
        }
    }

    #[tokio::test]
    async fn isolation_decision_skips_disabled_and_nested_and_preserves_create_failure_fallback() {
        for (required, nested, fail, checks, creates) in [
            (false, false, false, 0, 0),
            (true, true, false, 1, 0),
            (true, false, true, 1, 1),
        ] {
            let probe = Arc::new(IsolationProbe::new(nested, fail));
            let isolation: WorkspaceIsolationHandle = probe.clone();
            assert!(select_workspace_isolation(
                &isolation,
                std::path::Path::new("virtual-workspace"),
                "task",
                required
            )
            .await
            .is_none());
            assert_eq!(probe.checks.load(Ordering::SeqCst), checks);
            assert_eq!(probe.creates.load(Ordering::SeqCst), creates);
            assert_eq!(probe.releases.load(Ordering::SeqCst), 0);
        }
    }

    #[tokio::test]
    async fn selected_isolation_lease_keeps_backend_identity_until_agent_releases_it() {
        let probe = Arc::new(IsolationProbe::new(false, false));
        let isolation: WorkspaceIsolationHandle = probe.clone();
        let lease = select_workspace_isolation(
            &isolation,
            std::path::Path::new("virtual-workspace"),
            "task",
            true,
        )
        .await
        .unwrap();
        assert_eq!(
            lease.working_dir(),
            std::path::Path::new("selected-isolated-workspace")
        );
        let guard_lease = lease.clone();
        assert!(Arc::ptr_eq(&lease, &guard_lease));
        drop(lease);
        assert_eq!(probe.releases.load(Ordering::SeqCst), 0);
        guard_lease.release().await;
        assert_eq!(probe.releases.load(Ordering::SeqCst), 1);
        assert_eq!(probe.creates.load(Ordering::SeqCst), 1);
    }

    struct ForkDropProbe {
        token: AbortToken,
        dropped: Option<tokio::sync::oneshot::Sender<bool>>,
    }

    impl Drop for ForkDropProbe {
        fn drop(&mut self) {
            if let Some(sender) = self.dropped.take() {
                let _ = sender.send(self.token.is_cancelled());
            }
        }
    }

    fn fork_handle(token: AbortToken, join: tokio::task::JoinHandle<Result<String>>) -> ForkHandle {
        ForkHandle {
            lineage: SubagentLineage {
                agent_id: "result-owner".into(),
                parent_session_id: "cli:result-owner".into(),
                parent_agent_id: Some("default".into()),
            },
            abort_token: token,
            join: tokio::sync::Mutex::new(Some(join)),
            finished: std::sync::Mutex::new(None),
        }
    }

    #[tokio::test]
    async fn dropping_polled_fork_result_cancels_token_and_destroys_child_task() {
        let parent = AbortToken::new();
        let token = parent.child();
        let descendant = token.child();
        let sibling = parent.child();
        let (started_tx, started_rx) = tokio::sync::oneshot::channel();
        let (dropped_tx, dropped_rx) = tokio::sync::oneshot::channel();
        let probe = ForkDropProbe {
            token: descendant.clone(),
            dropped: Some(dropped_tx),
        };
        let join = tokio::spawn(async move {
            let _probe = probe;
            started_tx.send(()).unwrap();
            std::future::pending::<Result<String>>().await
        });
        tokio::time::timeout(std::time::Duration::from_secs(2), started_rx)
            .await
            .unwrap()
            .unwrap();
        let handle = fork_handle(token.clone(), join);
        let mut result = handle.result();
        assert!(futures::poll!(result.as_mut()).is_pending());
        assert!(handle.join.lock().await.is_none());
        drop(result);
        assert!(token.is_cancelled());
        assert!(descendant.is_cancelled());
        assert!(!parent.is_cancelled());
        assert!(!sibling.is_cancelled());
        assert!(
            tokio::time::timeout(std::time::Duration::from_secs(2), dropped_rx)
                .await
                .expect("fork task survived cancelled result waiter")
                .expect("fork task did not report its destruction")
        );
        assert_eq!(handle.status().await, SubagentStatus::Cancelled);
        assert!(handle.result().await.is_err());
    }

    #[tokio::test]
    async fn completed_fork_result_keeps_output_and_does_not_cancel_its_token() {
        let token = AbortToken::new();
        let descendant = token.child();
        let (finish_tx, finish_rx) = tokio::sync::oneshot::channel::<String>();
        let (dropped_tx, dropped_rx) = tokio::sync::oneshot::channel();
        let probe = ForkDropProbe {
            token: descendant.clone(),
            dropped: Some(dropped_tx),
        };
        let join = tokio::spawn(async move {
            let _probe = probe;
            Ok(finish_rx.await.unwrap())
        });
        let handle = fork_handle(token.clone(), join);
        let mut result = handle.result();
        assert!(futures::poll!(result.as_mut()).is_pending());
        assert!(handle.join.lock().await.is_none());
        finish_tx.send("unchanged fork result".into()).unwrap();
        let output = tokio::time::timeout(std::time::Duration::from_secs(2), result)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(output, "unchanged fork result");
        assert!(
            !tokio::time::timeout(std::time::Duration::from_secs(2), dropped_rx)
                .await
                .unwrap()
                .unwrap()
        );
        assert_eq!(handle.status().await, SubagentStatus::Completed);
        assert!(!token.is_cancelled());
        assert!(!descendant.is_cancelled());
        assert!(handle.result().await.is_err());
        drop(handle);
        assert!(!token.is_cancelled());
    }

    #[tokio::test]
    async fn failed_fork_result_preserves_the_original_error_without_cancelling_token() {
        let token = AbortToken::new();
        let join = tokio::spawn(async {
            Err(blockcell_core::Error::Tool("original fork failure".into()))
        });
        let handle = fork_handle(token.clone(), join);
        let error = tokio::time::timeout(std::time::Duration::from_secs(2), handle.result())
            .await
            .unwrap()
            .unwrap_err();
        assert!(
            matches!(error, blockcell_core::Error::Tool(message) if message == "original fork failure")
        );
        assert_eq!(handle.status().await, SubagentStatus::Failed);
        assert!(!token.is_cancelled());
        drop(handle);
        assert!(!token.is_cancelled());
    }

    #[test]
    fn permissions_must_be_granted_explicitly() {
        let read_only = InProcessSubagentProvider::resolve_disallowed_tools(
            &SubagentPermissions::read_only(),
            None,
        )
        .unwrap();
        assert_eq!(
            read_only,
            crate::forked::default_read_only_fork_disallowed_tools()
        );

        // 只读授权与 agent 类型的禁用列表取并集，而不是被类型默认放宽
        let defaults = vec!["custom_tool".to_string()];
        let typed_read_only = InProcessSubagentProvider::resolve_disallowed_tools(
            &SubagentPermissions::read_only(),
            Some(&defaults),
        )
        .unwrap();
        assert!(typed_read_only.contains(&"custom_tool".to_string()));
        assert!(read_only.iter().all(|tool| typed_read_only.contains(tool)));

        assert_eq!(
            InProcessSubagentProvider::resolve_disallowed_tools(
                &SubagentPermissions::agent_type(vec!["src".into()]),
                Some(&defaults),
            )
            .unwrap(),
            defaults
        );
        assert!(InProcessSubagentProvider::resolve_disallowed_tools(
            &SubagentPermissions::agent_type(Vec::new()),
            None,
        )
        .is_err());
        assert!(InProcessSubagentProvider::resolve_disallowed_tools(
            &SubagentPermissions {
                tools: ToolGrant::ReadOnly,
                workspace_scope: vec!["src".into()],
            },
            None,
        )
        .is_err());
    }
}
