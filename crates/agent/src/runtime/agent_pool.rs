use super::workspace_coordinator::SharedWorkspace;
use super::*;
use serde_json::{json, Value};
use std::collections::BTreeSet;

#[derive(Default)]
pub(super) struct Delivery {
    pub files: BTreeSet<String>,
    pub removed: BTreeSet<String>,
    pub evidence: Vec<(task_progress::ToolEvidence, bool)>,
    pub summary: String,
    pub failed: bool,
    pub errors: usize,
    pub checks: usize,
}

impl Delivery {
    pub fn status(&self) -> &'static str {
        if self.failed {
            "failed"
        } else if self.files.is_empty() {
            "no_confirmed_edits"
        } else {
            "reported"
        }
    }
}

pub(super) struct Assignment {
    pub name: String,
    pub goal: Value,
    pub transcript: Vec<ChatMessage>,
    pub context: Arc<coding_context::CodingContext>,
    pub tools: Vec<Value>,
    pub names: Vec<String>,
    pub delivery: Delivery,
}

impl Assignment {
    pub(super) fn simplify_plan(tools: &mut [Value]) {
        for schema in tools {
            let function = &mut schema["function"];
            if function["name"] != "update_plan" {
                continue;
            }
            function["description"] =
                json!("Replace your local checklist. At most one step may be in progress.");
            let params = &mut function["parameters"];
            params["additionalProperties"] = json!(false);
            params["required"] = json!(["plan"]);
            if let Some(fields) = params["properties"].as_object_mut() {
                fields.retain(|key, _| key == "plan");
            }
            let item = &mut params["properties"]["plan"]["items"];
            item["additionalProperties"] = json!(false);
            item["required"] = json!(["step", "status"]);
            if let Some(fields) = item["properties"].as_object_mut() {
                fields.retain(|key, _| matches!(key.as_str(), "step" | "status"));
                for field in fields.values_mut().filter_map(Value::as_object_mut) {
                    field.remove("description");
                }
            }
        }
    }

    pub fn objective(&self) -> ChatMessage {
        let goal = self
            .goal
            .to_string()
            .replace('<', "\\u003c")
            .replace('>', "\\u003e");
        ChatMessage::user(&format!(
            "<team-task>{goal}</team-task>\n{}",
            agent_team::TEAM_REMINDER
        ))
    }
}

pub(super) struct MemberSession {
    pub scope: Option<Vec<crate::forked::WorkspaceScopeEntry>>,
    pub parent: AgentRuntime,
    pub msg: InboundMessage,
    pub workspace: SharedWorkspace,
    pub context: Arc<coding_context::CodingContext>,
    pub tools: Vec<Value>,
    pub names: Vec<String>,
    pub transcript: Vec<ChatMessage>,
}

impl AgentRuntime {
    pub(super) fn policy_channel<'channel>(&self, channel: &'channel str) -> &'channel str {
        if self.turn.assignment.is_some() && self.turn.child_scope.is_some() {
            "ws"
        } else {
            channel
        }
    }

    pub(super) fn team_session(&self) -> Self {
        let (steering, sender) = SteeringChannel::new(1);
        let mut session = self.fork_for_message_task(steering, sender, self.abort_token.child());
        session.background_tasks_enabled = false;
        session.forced_interaction_mode = Some(InteractionMode::Coding);
        session.turn.plugin_fallback.clone_from(&self.turn.plugin_fallback);
        session.outbound_tx = None;
        session.event_tx = None;
        session
    }
}

impl Drop for MemberSession {
    fn drop(&mut self) {
        self.parent.abort_token.cancel();
    }
}

impl MemberSession {
    pub async fn run_task(
        &mut self,
        name: &str,
        goal: Value,
        session_id: &str,
        origin: (&str, &str),
        team: Arc<agent_team::AgentTeam>,
    ) -> Option<Delivery> {
        let parent_key = persist_session_key_for(&self.msg);
        let mut child = self.parent.team_session();
        child.turn.child_scope = self.scope.clone();
        child.turn.workspace = Some(self.workspace.clone());
        child.turn.agent_team = Some(team);
        child.turn.assignment = Some(Assignment {
            name: name.into(),
            goal,
            transcript: std::mem::take(&mut self.transcript),
            context: self.context.clone(),
            tools: self.tools.clone(),
            names: self.names.clone(),
            delivery: Delivery::default(),
        });
        let mut msg = self.msg.clone();
        if self.scope.is_some() {
            msg.channel = "coding_member".into();
            child.confirm_tx = None;
        }
        msg.chat_id = session_id.to_owned();
        let key = msg.session_key();
        self.parent
            .dispatch_event(
                &self.msg,
                &parent_key,
                &mut AgentEvent::SubagentSpawn {
                    task_id: session_id.to_owned(),
                    tool_name: origin.0.into(),
                    call_id: origin.1.into(),
                },
            )
            .await;
        let usage_session = blockcell_core::token_usage::web_session(&parent_key);
        let identity = AgentIdentity::fork_child(session_id.to_owned(), parent_key);
        let driver = child.agent_loop.clone();
        let token = child.abort_token.clone();
        let run = scope_agent_context(
            identity,
            scope_abort_token(
                token.clone(),
                blockcell_core::token_usage::scope(
                    "subagent",
                    usage_session,
                    driver.run(agent_loop::TurnContext::new(&mut child, msg.clone())),
                ),
            ),
        );
        let result = tokio::select! {
            result = run => result,
            _ = token.cancelled() => return None,
        };
        let assignment = child.turn.assignment.take().unwrap();
        self.transcript = assignment.transcript;
        let mut delivery = assignment.delivery;
        delivery.failed |= result.is_err() || child.turn.llm_failure.is_some();
        let error = result.as_ref().err().map(ToString::to_string);
        delivery.summary = result.unwrap_or_else(|err| err.to_string());
        if child.turn.id.is_some() {
            child
                .end_turn(&msg, &key, delivery.summary.clone(), error)
                .await;
        }
        Some(delivery)
    }

    pub async fn completed(&self, session_id: &str, success: bool, summary: String) {
        self.parent
            .dispatch_event(
                &self.msg,
                &persist_session_key_for(&self.msg),
                &mut AgentEvent::SubagentCompleted {
                    task_id: session_id.to_owned(),
                    success,
                    summary,
                },
            )
            .await;
    }
}
