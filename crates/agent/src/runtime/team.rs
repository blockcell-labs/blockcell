use super::*;
use crate::agent_types::AgentTypeRegistry;
use blockcell_core::config::TeamConfig;
use blockcell_runtime_api::fork_tools::{
    ForkToolExecutor, ForkToolExecutorHandle, ForkToolRequest, ForkedAgentError, ToolPermission,
    WorkspaceScopeEntry,
};
use serde_json::{json, Value};

pub(super) fn write_targets<'args>(
    name: &str,
    args: &'args Value,
) -> std::result::Result<&'args [Value], &'static str> {
    match (name, args.get("files")) {
        ("edit_file" | "write_file", None) => Ok(std::slice::from_ref(args)),
        ("apply_patch" | "write_file", Some(files))
            if args.get("path").is_none() && args.get("file_path").is_none() =>
        {
            files
                .as_array()
                .filter(|files| (1..=10).contains(&files.len()))
                .map(Vec::as_slice)
                .ok_or("Expected 1–10 child write targets")
        }
        _ => Err("Ambiguous child write paths"),
    }
}

pub(super) struct ProjectTools {
    pub delegate: ForkToolExecutorHandle,
    pub runtime: tokio::sync::Mutex<AgentRuntime>,
    pub msg: InboundMessage,
    pub grant: Option<Arc<crate::desktop_project::Grant>>,
    pub view: Option<coding::View>,
}

impl ProjectTools {
    fn resolve(
        &self,
        name: &str,
        input: &Value,
    ) -> std::result::Result<ToolCallRequest, ForkedAgentError> {
        let mut call = ToolCallRequest {
            id: format!("team-{}", uuid::Uuid::new_v4()),
            name: name.into(),
            arguments: input.clone(),
            thought_signature: None,
        };
        if let Some(view) = self.view {
            view.resolve(&mut call);
        }
        if coding_context::backing_tool(name) != Some(call.name.as_str()) {
            return Err(ForkedAgentError::ToolError(
                "Unsupported coding child tool or arguments".into(),
            ));
        }
        if let Some(args) = call.arguments.as_object_mut() {
            if args.contains_key("path") && args.contains_key("paths") {
                return Err(ForkedAgentError::ToolError("Ambiguous child path".into()));
            }
            if let Some(path) = args.remove("file_path") {
                if args.contains_key("path") || args.contains_key("paths") {
                    return Err(ForkedAgentError::ToolError("Ambiguous child path".into()));
                }
                args.insert("path".into(), path);
            }
        }
        Ok(call)
    }
}

#[async_trait::async_trait]
impl ForkToolExecutor for ProjectTools {
    fn validate_inputs(
        &self,
        name: &str,
        input: &serde_json::Value,
        dir: &Option<PathBuf>,
        scope: &[WorkspaceScopeEntry],
    ) -> std::result::Result<(), ForkedAgentError> {
        let call = self.resolve(name, input)?;
        let args = &call.arguments;
        let validate = |name, args: &Value| self.delegate.validate_inputs(name, args, dir, scope);
        match call.name.as_str() {
            "read_file" => {
                if let Some(paths) = args["paths"].as_array() {
                    for path in paths {
                        validate("read_file", &json!({"file_path":path}))?;
                    }
                }
                if args.get("path").is_some() || !args["paths"].is_array() {
                    validate("read_file", &json!({"file_path":args["path"]}))?;
                }
            }
            "write_file" | "edit_file" | "apply_patch" => {
                if scope.is_empty() {
                    return Err(ForkedAgentError::ToolError(
                        "Missing child write scope".into(),
                    ));
                }
                for file in write_targets(name, args)
                    .map_err(|error| ForkedAgentError::ToolError(error.into()))?
                {
                    if file.get("delete").is_some() || file.get("move_to").is_some() {
                        return Err(ForkedAgentError::ToolError(
                            "No delegated moves or deletes".into(),
                        ));
                    }
                    if name == "write_file"
                        || (name == "apply_patch" && file.get("content").is_some())
                    {
                        validate(
                            "write_file",
                            &json!({"file_path":file["path"],"content":file["content"]}),
                        )?;
                    } else {
                        let edits = file["edits"]
                            .as_array()
                            .map(Vec::as_slice)
                            .unwrap_or_else(|| std::slice::from_ref(file));
                        for edit in edits {
                            validate(
                                "edit_file",
                                &json!({
                                    "file_path":file["path"],
                                    "old_string":edit.get("old_text").or_else(||edit.get("old_string")),
                                    "new_string":edit.get("new_text").or_else(||edit.get("new_string")),
                                }),
                            )?;
                        }
                    }
                }
            }
            other => validate(other, args)?,
        }
        Ok(())
    }

    async fn execute(
        &self,
        request: ForkToolRequest,
    ) -> std::result::Result<String, ForkedAgentError> {
        let name = request.name.as_str();
        if self.view.is_none()
            && !matches!(name, "read_file" | "write_file" | "edit_file")
        {
            return self.delegate.execute(request).await;
        }
        if request.disallowed_tools.contains(&request.name)
            || !matches!(
                (request.can_use_tool)(name, &request.input),
                ToolPermission::Allow
            )
        {
            let reason = "Child tool permission denied";
            if let Some(observer) = &request.denial_observer {
                observer(name, reason);
            }
            return Err(ForkedAgentError::ToolError(reason.into()));
        }
        self.validate_inputs(
            name,
            &request.input,
            &request.working_dir,
            &request.workspace_scope,
        )?;
        let call = self.resolve(name, &request.input)?;
        let mut runtime = self.runtime.lock().await;
        let output = if let Some(grant) = &self.grant {
            crate::desktop_project::scope(
                (**grant).clone(),
                Box::pin(runtime.run_tool_pipeline(&call, &self.msg, None, None, None)),
            )
            .await
        } else {
            Box::pin(runtime.run_tool_pipeline(&call, &self.msg, None, None, None)).await
        };
        if output.outcome == ToolOutcome::Succeeded {
            Ok(if name == "project_context" {
                coding::summarize(&runtime.turn.coding, &output.text)
            } else {
                output.text
            })
        } else {
            Err(ForkedAgentError::ToolError(output.text))
        }
    }
}

pub(super) fn annotate_task(
    annotation: &mut serde_json::Value,
    task: &crate::task_manager::TaskInfo,
) {
    if task.collaboration.is_none() || !crate::task_manager::is_terminal_status(&task.status) {
        return;
    }
    let excerpt = |value: &str| value.chars().take(2048).collect::<String>();
    annotation["collaboration_task"] = serde_json::json!({
        "id":task.id, "label":excerpt(&task.label), "status":task.status,
        "agent_id":task.agent_id, "agent_type":task.agent_type,
        "origin_chat_id":task.origin_chat_id, "origin_channel":task.origin_channel,
        "origin_account_id":task.origin_account_id, "created_at":task.created_at,
        "started_at":task.started_at, "completed_at":task.completed_at,
        "task_description":"", "result":task.result.as_deref().map(excerpt),
        "error":task.error.as_deref().map(excerpt), "collaboration":task.collaboration,
    });
}

pub(super) struct Team {
    pub parent: std::sync::OnceLock<tokio::sync::Mutex<AgentRuntime>>,
    pub registry: AgentTypeRegistry,
    pub roles: TeamConfig,
    pub slots: Arc<tokio::sync::Semaphore>,
    pub instruction: String,
}

impl Team {
    pub fn for_message(msg: &InboundMessage) -> Result<Option<Arc<Self>>> {
        let Some(value) = msg
            .metadata
            .get("team_roles")
            .filter(|_| msg.channel == "ws")
        else {
            return Ok(None);
        };
        let mut roles: TeamConfig = serde_json::from_value(value.clone())?;
        roles.validate()?;
        let mut registry = AgentTypeRegistry::new_empty();
        let mut instruction = if roles.members.is_empty() {
            "Work alone. Do not delegate.".to_owned()
        } else {
            format!("{} Use agent(subagent_type, prompt, description) for each assignment in one parallel batch. Provide self-contained context and distinct goals, including separate user requests. Use force=true for distinct assignments to the same role. For permitted project edits specify disjoint workspace_scope relative files or directories; without scope all roles are read-only. Children cannot run commands. Wait via list_tasks(wait_ms=90000), verify changes yourself, report failures and synthesize one response. Available roles:",
                if msg.metadata["team_mode"] == "selected" { "The user explicitly requests delegation to ALL listed roles. Do not substitute other roles." } else { "Delegate independent parts of complex work when useful; answer simple questions directly." })
        };
        if !roles.members.is_empty() && msg.metadata["team_mode"] != "selected" {
            match roles.strategy.as_str() {
                "parallel" => {
                    instruction.insert_str(0, "Prefer parallel delegation for independent work. ")
                }
                "minimal" => instruction
                    .insert_str(0, "Delegate only when specialist help is clearly needed. "),
                _ => {}
            }
        }
        instruction = format!(
            "Coordinator: {}. {}\n{}",
            roles.lead_name, roles.lead_prompt, instruction
        );
        let builtins = AgentTypeRegistry::new();
        for role in &mut roles.members {
            if role.prompt.trim().is_empty() {
                if let Some(default) = TeamConfig::builtins()
                    .iter()
                    .find(|item| item.id == role.id)
                {
                    role.prompt.clone_from(&default.prompt);
                }
            }
            role.writable &= crate::desktop_project::active();
            if role.provider.is_empty() {
                let selection = &msg.metadata["model_selection"];
                role.provider = selection["provider"].as_str().unwrap_or_default().into();
                role.model = selection["model"].as_str().unwrap_or_default().into();
            }
            let mut def = builtins.get("coder").unwrap().clone();
            def.agent_type = role.id.clone();
            def.when_to_use = format!(
                "{}: {} ({})",
                role.name,
                role.description,
                if role.writable {
                    "scoped edits"
                } else {
                    "read only"
                }
            );
            instruction.push_str(&format!("\n- {}: {}", role.id, def.when_to_use));
            def.model = (!role.model.is_empty()).then(|| role.model.clone());
            def.system_prompt_template = Some(format!("You are {}. {}\n{}\nReturn evidence, changed paths and limitations to the coordinator. Never delegate.",role.name,role.description,role.prompt));
            def.tools = Some(
                [
                    "read_file",
                    "list_dir",
                    "glob",
                    "grep",
                    "write_file",
                    "edit_file",
                ]
                .into_iter()
                .filter(|name| role.writable || !matches!(*name, "write_file" | "edit_file"))
                .map(String::from)
                .collect(),
            );
            registry.register(def);
        }
        Ok(Some(Arc::new(Self {
            parent: Default::default(),
            registry,
            slots: Arc::new(tokio::sync::Semaphore::new(roles.max_parallel)),
            roles,
            instruction,
        })))
    }
}

impl AgentRuntime {
    pub(super) fn turn_registry(&self) -> &AgentTypeRegistry {
        self.turn
            .team
            .as_ref()
            .map_or(&self.agent_type_registry, |team| &team.registry)
    }
}
