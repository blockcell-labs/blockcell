use async_trait::async_trait;
use blockcell_core::{Error, Result};
use blockcell_tool_api::plan::{FunctionalModule, QueueTask};
use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

use crate::{Tool, ToolContext, ToolSchema};

const MAX_PLAN_SESSIONS: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum PlanStatus {
    Pending,
    InProgress,
    Completed,
}

impl PlanStatus {
    fn as_str(&self) -> &'static str {
        match self {
            Self::Pending => "pending",
            Self::InProgress => "in_progress",
            Self::Completed => "completed",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Execution {
    Serial,
    Parallel,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct PlanItem {
    step: String,
    status: PlanStatus,
    #[serde(flatten, default, skip_serializing_if = "Option::is_none")]
    task: Option<QueueTask>,
    #[serde(flatten, default, skip_serializing_if = "Option::is_none")]
    module: Option<FunctionalModule>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    target: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    execution: Option<Execution>,
}

#[derive(Debug, Clone)]
struct StoredPlan {
    items: Vec<PlanItem>,
    revision: u64,
    injected_revision: u64,
}

#[derive(Default)]
struct SessionPlanStore {
    plans: HashMap<String, StoredPlan>,
    recency: VecDeque<String>,
}

impl SessionPlanStore {
    fn touch(&mut self, session_key: &str) {
        self.recency.retain(|key| key != session_key);
        self.recency.push_back(session_key.to_string());
        while self.recency.len() > MAX_PLAN_SESSIONS {
            if let Some(evicted) = self.recency.pop_front() {
                self.plans.remove(&evicted);
            }
        }
    }
}

static PLAN_STORE: Lazy<Mutex<SessionPlanStore>> =
    Lazy::new(|| Mutex::new(SessionPlanStore::default()));

pub struct UpdatePlanTool;

fn parse_plan(params: &Value) -> Result<Vec<PlanItem>> {
    crate::evidence::ExecutionAnnotations::parse(params)?;
    let plan = params
        .get("plan")
        .and_then(Value::as_array)
        .ok_or_else(|| Error::Validation("Missing required array parameter: plan".to_string()))?;
    let tasks = QueueTask::parse_plan(plan).map_err(Error::Validation)?;
    let mut in_progress = 0usize;
    let mut modules = std::collections::HashSet::new();
    let mut items = Vec::with_capacity(plan.len());
    for (index, item) in plan.iter().enumerate() {
        let step = item
            .get("step")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|step| !step.is_empty())
            .ok_or_else(|| {
                Error::Validation(format!("plan item {} requires a non-empty step", index + 1))
            })?;
        let task = tasks.get(index).cloned();
        let module = if task.is_none()
            && ["module", "files", "acceptance"]
                .iter()
                .any(|key| item.get(*key).is_some())
        {
            let spec = FunctionalModule::from_step(item)
                .map_err(|reason| Error::Validation(format!("plan item {} {reason}", index + 1)))?;
            if !modules.insert(spec.module.clone()) || plan.len() > 64 || step.chars().count() > 400
            {
                return Err(Error::Validation(format!("plan item {} needs a unique module id, at most 64 steps and 400 characters per module step", index + 1)));
            }
            Some(spec)
        } else {
            None
        };
        let status_value = item
            .get("status")
            .cloned()
            .or_else(|| {
                (task.is_some() || module.is_some() || item["target"].is_string())
                    .then(|| json!("pending"))
            })
            .ok_or_else(|| Error::Validation(format!("plan item {} requires status", index + 1)))?;
        let status: PlanStatus = serde_json::from_value(status_value).map_err(|_| {
            Error::Validation(format!(
                "plan item {} status must be pending, in_progress, or completed",
                index + 1
            ))
        })?;
        if status == PlanStatus::InProgress {
            in_progress += 1;
        }
        let execution = match item.get("execution") {
            Some(value) => Some(serde_json::from_value(value.clone()).map_err(|_| {
                Error::Validation(format!(
                    "plan item {} execution must be serial or parallel",
                    index + 1
                ))
            })?),
            None if item["independent"] == true => Some(Execution::Parallel),
            None if item.get("independent").is_some() => Some(Execution::Serial),
            None if module.is_some() || task.is_some() => Some(Execution::Serial),
            None => None,
        };
        items.push(PlanItem {
            step: step.to_string(),
            task,
            module,
            status,
            execution,
            target: item
                .get("target")
                .and_then(Value::as_str)
                .filter(|target| !target.is_empty() && target.len() <= 512)
                .map(str::to_owned),
        });
    }
    if in_progress > 1 && tasks.is_empty() {
        return Err(Error::Validation(
            "plan may contain at most one in_progress step".to_string(),
        ));
    }
    Ok(items)
}

fn render_plan(items: &[PlanItem], heading: &str) -> String {
    let mut rendered = format!("## {heading}\n");
    if items.is_empty() {
        rendered.push_str("(no active plan)");
        return rendered;
    }
    for item in items {
        let label = item
            .module
            .as_ref()
            .map(|spec| format!("{}: ", spec.module))
            .or_else(|| item.task.as_ref().map(|task| format!("{}: ", task.id)))
            .unwrap_or_default();
        rendered.push_str(&format!(
            "- [{}] {label}{}\n",
            item.status.as_str(),
            item.step
        ));
    }
    rendered.trim_end().to_string()
}

fn update_plan(session_key: &str, items: Vec<PlanItem>) -> (bool, u64) {
    let mut store = PLAN_STORE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    store.touch(session_key);
    if let Some(stored) = store.plans.get(session_key) {
        if stored.items == items {
            return (false, stored.revision);
        }
    }
    let revision = store
        .plans
        .get(session_key)
        .map(|stored| stored.revision.saturating_add(1))
        .unwrap_or(1);
    store.plans.insert(
        session_key.to_string(),
        StoredPlan {
            items,
            revision,
            injected_revision: 0,
        },
    );
    (true, revision)
}

/// Replace a session plan from the same JSON shape accepted by `update_plan`.
pub fn replace_plan_for_session(session_key: &str, params: &Value) -> Result<bool> {
    let items = parse_plan(params)?;
    Ok(update_plan(session_key, items).0)
}

/// Return the current plan once after each change for incremental runtime-context injection.
pub fn take_changed_plan_context(session_key: &str) -> Option<String> {
    let mut store = PLAN_STORE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    store.touch(session_key);
    let stored = store.plans.get_mut(session_key)?;
    if stored.injected_revision == stored.revision {
        return None;
    }
    stored.injected_revision = stored.revision;
    Some(render_plan(&stored.items, "Current Plan"))
}

/// Return the complete plan without changing incremental injection state.
pub fn render_plan_for_recovery(session_key: &str) -> Option<String> {
    let mut store = PLAN_STORE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    store.touch(session_key);
    let stored = store.plans.get(session_key)?;
    if stored.items.iter().any(|item| item.task.is_some()) {
        let mut items = stored.items.clone();
        for item in &mut items {
            if let Some(task) = &mut item.task {
                task.decision = None;
            }
        }
        return Some(format!("## Current Plan (Recovery)\n{}", json!({"plan":items})));
    }
    Some(render_plan(&stored.items, "Current Plan (Recovery)"))
}

#[async_trait]
impl Tool for UpdatePlanTool {
    fn coding_exposure(&self) -> crate::base_packs::CodingExposure {
        crate::base_packs::CodingExposure::primary()
    }

    fn accepts_execution_annotations(&self) -> bool {
        true
    }

    fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: "update_plan".to_string(),
            description: "Replace the current session plan with a structured list of steps. Use pending, in_progress, or completed; at most one step may be in_progress.".to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "plan": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "step": {"type": "string"},
                                "target": {"type":"string", "maxLength":512, "description":"Workspace-relative output file, if any."},
                                "status": {
                                    "type": "string",
                                    "enum": ["pending", "in_progress", "completed"]
                                }
                            },
                            "required": ["step", "status"]
                        }
                    }
                },
                "required": ["plan"]
            }),
        }
    }

    fn validate(&self, params: &Value) -> Result<()> {
        parse_plan(params).map(|_| ())
    }

    async fn execute(&self, ctx: ToolContext, params: Value) -> Result<Value> {
        let items = parse_plan(&params)?;
        let rendered = render_plan(&items, "Current Plan");
        let steps = json!(items);
        let (changed, revision) = update_plan(&ctx.session_key, items);
        Ok(json!({
            "task_contract": params.get("task_contract"),
            "changed": changed,
            "revision": revision,
            "plan": rendered,
            "steps": steps,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Tool, ToolContext};
    use serde_json::json;

    #[test]
    fn compact_plan_recovery_keeps_snapshot_fields_not_transient_decisions() {
        let session = format!("recovery-{}", uuid::Uuid::new_v4());
        let args = json!({"plan":[
            {"id":"aspect","step":"Group traits","status":"completed","acceptance":"retain values"},
            {"id":"query","step":"Match groups","status":"pending","acceptance":"match all",
             "depends_on":["aspect"],"execution":"parallel","decision":"takeover"}
        ]});
        replace_plan_for_session(&session, &args).unwrap();
        let recovery = render_plan_for_recovery(&session).unwrap();
        assert!(recovery.contains("retain values") && recovery.contains("match all"));
        assert!(recovery.contains(r#""depends_on":["aspect"]"#));
        assert!(recovery.contains("parallel") && !recovery.contains("takeover"));
    }

    #[test]
    fn team_plan_roundtrips_dependencies_and_rejects_ambiguous_jobs() {
        let plan = json!({"plan":[
            {"id":"first","step":"Parse","acceptance":"accept valid input","execution":"serial"},
            {"id":"second","step":"Render","acceptance":"render output","execution":"parallel","depends_on":["first"]}
        ]});
        let parsed = json!(parse_plan(&plan).unwrap());
        assert_eq!(parsed[1]["depends_on"], json!(["first"]));
        assert_eq!(parsed[1]["acceptance"], "render output");
        for (field, invalid) in [
            ("id", json!("first")),
            ("depends_on", json!(["second"])),
            ("depends_on", json!(["unknown"])),
            ("acceptance", json!("")),
            ("target", json!("one.rs")),
        ] {
            let mut bad = plan.clone();
            bad["plan"][1][field] = invalid;
            assert!(parse_plan(&bad).is_err(), "{bad}");
        }
    }

    fn context(session_key: &str) -> ToolContext {
        let workspace = std::env::temp_dir();
        ToolContext {
            workspace: workspace.clone(),
            sandbox_writable_roots: None,
            base: workspace,
            builtin_skills_dir: None,
            active_skill_dir: None,
            session_key: session_key.to_string(),
            channel: "cli".to_string(),
            account_id: None,
            sender_id: None,
            sender_role: None,
            chat_id: "test-chat".to_string(),
            config: blockcell_core::Config::default(),
            permissions: crate::PermissionSet::new(),
            task_manager: None,
            memory_store: None,
            memory_file_store: None,
            ghost_memory_lifecycle: None,
            skill_file_store: None,
            session_search: None,
            outbound_tx: None,
            capability_registry: None,
            core_evolution: None,
            event_emitter: None,
            channel_contacts_file: None,
            channel_contacts: None,
            response_cache: None,
            tool_results: None,
            runtime_handle: None,
            agent_identity: None,
            skill_mutex: None,
            agent_type_registry: None,
            evolution_workflow_store: None,
        }
    }

    fn steps() -> serde_json::Value {
        json!([
            {"step": "inspect code", "status": "completed"},
            {"step": "implement fix", "status": "in_progress"},
            {"step": "run tests", "status": "pending"}
        ])
    }

    #[tokio::test]
    async fn functional_module_plan_preserves_scope_and_acceptance() {
        let item = json!({"step":"Reject invalid spans", "module":"parser", "execution":"parallel",
            "files":["src/parser.ts", "test/parser.ts"], "acceptance":"Zero spans throw ParseError"});
        let result = UpdatePlanTool
            .execute(context("module-plan"), json!({"plan":[item]}))
            .await
            .unwrap();
        let mut expected = item.clone();
        expected["status"] = json!("pending");
        assert_eq!(result["steps"][0], expected);
        assert!(parse_plan(&json!({"plan":[item,item]})).is_err());
        for invalid in [
            json!({"files":["../escape"]}),
            json!({"files":["src", "src/lib.rs"]}),
            json!({"files":[]}),
            json!({"acceptance":" "}),
            json!({"target":"extra.rs"}),
        ] {
            let mut bad = item.clone();
            bad.as_object_mut()
                .unwrap()
                .extend(invalid.as_object().unwrap().clone());
            assert!(parse_plan(&json!({"plan":[bad]})).is_err());
        }
    }

    #[tokio::test]
    async fn update_plan_round_trips_execution_and_accepts_legacy_independence() {
        let session = format!("execution-{}", uuid::Uuid::new_v4());
        let items = json!([
            {"step":"design","status":"completed","execution":"serial"},
            {"step":"add fixture","target":"one.txt","execution":"parallel"},
            {"step":"add example","target":"two.txt","independent":true},
            {"step":"integrate","status":"pending","execution":"serial","independent":true},
            {"step":"dependent","target":"three.txt","independent":false},
            {"step":"unspecified","target":"four.txt"}
        ]);
        let output = UpdatePlanTool
            .execute(context(&session), json!({"plan":items}))
            .await
            .unwrap();
        assert_eq!(output["steps"][0]["execution"], "serial");
        assert_eq!(output["steps"][1]["execution"], "parallel");
        assert_eq!(output["steps"][2]["execution"], "parallel");
        assert_eq!(output["steps"][3]["execution"], "serial");
        assert_eq!(output["steps"][4]["execution"], "serial");
        assert!(output["steps"][5].get("execution").is_none());
        assert!(UpdatePlanTool
            .validate(&json!({"plan":[
                {"step":"unknown","target":"one.txt","execution":"auto"}
            ]}))
            .is_err());
    }

    #[tokio::test]
    async fn update_plan_round_trips_optional_file_targets() {
        let session = format!("targets-{}", uuid::Uuid::new_v4());
        let items = json!([{"step":"change API","status":"pending","target":"src/api.rs"}]);
        let output = UpdatePlanTool
            .execute(context(&session), json!({"plan":items}))
            .await
            .unwrap();
        assert_eq!(output["steps"], items);
    }

    #[tokio::test]
    async fn update_plan_stores_plan_per_session() {
        let session_a = format!("plan-a-{}", uuid::Uuid::new_v4());
        let session_b = format!("plan-b-{}", uuid::Uuid::new_v4());
        let output = UpdatePlanTool
            .execute(context(&session_a), json!({"plan": steps()}))
            .await
            .unwrap();
        assert_eq!(output["steps"], steps());

        assert!(render_plan_for_recovery(&session_a)
            .unwrap()
            .contains("implement fix"));
        assert!(render_plan_for_recovery(&session_b).is_none());
    }

    #[tokio::test]
    async fn changed_plan_is_injected_once_but_recovery_remains_available() {
        let session = format!("plan-incremental-{}", uuid::Uuid::new_v4());
        UpdatePlanTool
            .execute(context(&session), json!({"plan": steps()}))
            .await
            .unwrap();

        let first = take_changed_plan_context(&session).unwrap();
        assert!(first.contains("## Current Plan"));
        assert!(first.contains("[in_progress] implement fix"));
        assert!(take_changed_plan_context(&session).is_none());
        assert!(render_plan_for_recovery(&session)
            .unwrap()
            .contains("[completed] inspect code"));
    }

    #[test]
    fn file_units_without_status_are_pending_not_completed() {
        let items = parse_plan(&json!({"plan":[
            {"step":"inspect","target":""}, {"step":"implement","target":"src/api.rs"}
        ]}))
        .unwrap();
        assert!(items.iter().all(|item| item.status == PlanStatus::Pending));
        assert!(parse_plan(&json!({"plan":[{"step":"implement"}]})).is_err());
        assert!(parse_plan(&json!({"plan":[
            {"step":"implement","target":"src/api.rs","status":"wrong"}
        ]}))
        .is_err());
    }

    #[test]
    fn update_plan_rejects_invalid_status_and_multiple_in_progress_steps() {
        let tool = UpdatePlanTool;
        assert!(tool
            .validate(&json!({"plan": [{"step": "x", "status": "unknown"}]}))
            .is_err());
        assert!(tool
            .validate(&json!({"plan": [
                {"step": "x", "status": "in_progress"},
                {"step": "y", "status": "in_progress"}
            ]}))
            .is_err());
    }

    #[test]
    fn update_plan_schema_is_structured() {
        let schema = UpdatePlanTool.schema();
        assert_eq!(schema.name, "update_plan");
        assert_eq!(schema.parameters["properties"]["plan"]["type"], "array");
        assert_eq!(
            schema.parameters["properties"]["plan"]["items"]["properties"]["status"]["enum"],
            json!(["pending", "in_progress", "completed"])
        );
    }
}
