use super::{AgentRuntime, ChatMessage, ToolCallRequest, ToolOutcome};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::Path;

const MAX_ACTIONS: usize = 256;

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Action {
    digest: String,
    confirmed: bool,
}

#[derive(Clone, Default)]
pub(super) struct Journal(Vec<Action>);

impl AgentRuntime {
    pub(super) fn recovery_action(&self, call: &ToolCallRequest) -> Option<Action> {
        let name = match call.name.as_str() {
            name @ ("write_file" | "edit_file" | "apply_patch") => name,
            "shell" | "shell_run" | "exec" => {
                let command = call
                    .arguments
                    .get("command")
                    .or_else(|| call.arguments.get("cmd"))?
                    .as_str()?;
                if blockcell_tool_api::evidence::is_plain_read_command(command)
                    || self
                        .services
                        .tool_runtime()
                        .command_intent_with_policy(
                            &call.arguments,
                            &self.config.agents.defaults.verification,
                            false,
                        )
                        .is_some()
                {
                    return None;
                }
                "shell"
            }
            _ => return None,
        };
        let mut args = call.arguments.clone();
        let fields = args.as_object_mut()?;
        fields.remove("task_contract");
        fields.remove("verification");
        if name == "shell" {
            fields.remove("timeout_secs");
            fields.remove("yield_time_ms");
            if fields.get("action").and_then(Value::as_str) == Some("run") {
                fields.remove("action");
            }
            if let Some(cmd) = fields.remove("cmd") {
                fields.entry("command").or_insert(cmd);
            }
        }
        args.sort_all_objects();
        let mut hash = Sha256::new();
        hash.update(name);
        hash.update([0]);
        hash.update(args.to_string());
        Some(Action {
            digest: format!("{:x}", hash.finalize()),
            confirmed: false,
        })
    }
}

impl Journal {
    pub(super) fn resume(metadata: &Value, history: &[ChatMessage], root: &Path) -> Self {
        let pending = &metadata["pending_reply"];
        let snapshot = &pending["recovery"];
        if snapshot["root"] != json!(root)
            || !pending["turn_id"].is_string()
            || !pending["after_id"]
                .as_str()
                .is_some_and(|id| history.iter().any(|row| row.id.as_deref() == Some(id)))
            || !snapshot["actions"]
                .as_array()
                .is_some_and(|items| items.len() <= MAX_ACTIONS)
        {
            return Self::default();
        }
        Self(serde_json::from_value(snapshot["actions"].clone()).unwrap_or_default())
    }

    pub(super) fn save(&self, metadata: &mut Value, root: &Path) {
        metadata["pending_reply"]["recovery"] = json!({"root": root, "actions": self.0});
    }

    pub(super) fn begin(&mut self, action: Action) {
        if self.0.len() == MAX_ACTIONS {
            self.0.remove(0);
        }
        self.0.push(action);
    }

    pub(super) fn finish(&mut self, outcome: ToolOutcome, running: bool) {
        match outcome {
            ToolOutcome::Succeeded => self.0.last_mut().unwrap().confirmed = !running,
            ToolOutcome::Unknown | ToolOutcome::Cancelled => (),
            _ => {
                self.0.pop();
            }
        }
    }

    pub(super) fn denial(&self, action: &Action) -> Option<String> {
        let previous = self
            .0
            .iter()
            .rev()
            .find(|item| item.digest == action.digest)?;
        let status = if previous.confirmed {
            "previously succeeded"
        } else {
            "unconfirmed"
        };
        Some(format!("RECOVERY_REPLAY_BLOCKED: identical action {status} before interruption. Not executed again. Inspect the current workspace and reconcile any user changes. Do not bypass this guard or assume current success; ask for explicit retry if needed."))
    }

    pub(super) fn hint(&self) -> Option<String> {
        if self.0.is_empty() {
            return None;
        }
        let confirmed = self.0.iter().filter(|item| item.confirmed).count();
        let unknown = self.0.len() - confirmed;
        Some(format!("\n\nInterrupted turn: {confirmed} previously successful actions, {unknown} unconfirmed. Reconcile current files and running processes before continuing. Never replay prior side effects blindly. Historical results are not fresh verification or authorization."))
    }
}
