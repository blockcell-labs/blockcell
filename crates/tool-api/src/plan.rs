use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueueTask {
    pub id: String,
    pub acceptance: String,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default)]
    pub finding: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<String>,
}

impl QueueTask {
    pub fn parse_plan(steps: &[serde_json::Value]) -> Result<Vec<Self>, String> {
        if !steps.iter().any(|item| item.get("id").is_some()) {
            return Ok(Vec::new());
        }
        if steps.len() > 64 {
            return Err("A team plan supports at most 64 tasks".into());
        }
        let mut ids = std::collections::HashSet::new();
        let mut tasks = Vec::new();
        for (index, item) in steps.iter().enumerate() {
            let task = Self::deserialize(item).map_err(|error| {
                let id = item["id"].as_str().unwrap_or("no id");
                format!("Task {} ({id}): {error}. Copy id, step and acceptance on every row, including completed tasks.", index + 1)
            })?;
            if task.id.is_empty()
                || task.id.len() > 64
                || !task
                    .id
                    .chars()
                    .all(|ch| ch.is_alphanumeric() || matches!(ch, '-' | '_' | '.'))
                || task.acceptance.trim().is_empty()
                || task.acceptance.chars().count() > 800
                || !item["step"]
                    .as_str()
                    .is_some_and(|step| !step.trim().is_empty() && step.chars().count() <= 800)
                || [
                    "target",
                    "files",
                    "module",
                    "workspace_scope",
                    "mode",
                    "role",
                    "independent",
                ]
                .iter()
                .any(|field| item.get(field).is_some())
                || !matches!(
                    task.decision.as_deref(),
                    None | Some("rework" | "takeover" | "cancel" | "blocked")
                )
                || (task.decision.is_some() && item["status"] == "completed")
            {
                return Err(format!("Task {} requires a short id, step and acceptance; omit roles, file scopes and conflicting decisions", index+1));
            }
            if task.depends_on.len() > 64
                || !task.depends_on.iter().all(|id| ids.contains(id))
                || !ids.insert(task.id.clone())
            {
                return Err(format!(
                    "Task {} must have a unique id and depend only on earlier ids",
                    task.id
                ));
            }
            tasks.push(task);
        }
        Ok(tasks)
    }
}

pub const MAX_MODULE_FILES: usize = 10;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FunctionalModule {
    pub module: String,
    pub files: Vec<String>,
    pub acceptance: String,
}

impl FunctionalModule {
    pub fn from_step(step: &serde_json::Value) -> Result<Self, &'static str> {
        let spec = Self::deserialize(step).map_err(|_| "requires module, files and acceptance")?;
        if spec.module.is_empty()
            || spec.module.len() > 64
            || spec
                .module
                .chars()
                .any(|ch| !(ch.is_alphanumeric() || matches!(ch, '-' | '_' | '.')))
            || spec.acceptance.trim().is_empty()
            || spec.acceptance.chars().count() > 400
            || step["target"]
                .as_str()
                .is_some_and(|target| !target.is_empty())
        {
            return Err("needs a short module id, acceptance (1–400 characters) and files instead of target");
        }
        if !(1..=MAX_MODULE_FILES).contains(&spec.files.len()) {
            return Err("requires 1–10 workspace-relative files");
        }
        let mut paths = Vec::<PathBuf>::new();
        for file in &spec.files {
            let path = PathBuf::from(file.to_lowercase());
            if file.trim().is_empty()
                || file.len() > 512
                || file.contains('\\')
                || file.chars().any(char::is_control)
                || file.split('/').any(|part| matches!(part, "" | "." | ".."))
                || paths
                    .iter()
                    .any(|other| other.starts_with(&path) || path.starts_with(other))
            {
                return Err("requires distinct workspace-relative file paths without traversal");
            }
            paths.push(path);
        }
        Ok(spec)
    }
}
