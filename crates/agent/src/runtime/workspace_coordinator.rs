use super::*;
use blockcell_core::path_policy::{PathOp, PolicyAction};
use serde_json::Value;

pub(super) type SharedWorkspace = Arc<WorkspaceCoordinator>;

pub(super) struct WorkspaceCoordinator {
    gate: tokio::sync::Mutex<()>,
    plan: plan_queue::SharedPlan,
}

#[derive(PartialEq, Eq)]
pub(super) enum Revision {
    Missing,
    Content(String),
    Metadata(FileVersion),
}

fn revision(runtime: &AgentRuntime, path: &Path) -> Option<Revision> {
    let resolved = resolve_for_policy(path);
    let root = crate::desktop_project::workspace(&runtime.paths);
    if !resolved.starts_with(resolve_for_policy(&root)) {
        return None;
    }
    let observer = runtime.services.tool_file_observation();
    let Some(version) = tool_pipeline::file_version(observer.as_ref(), path).ok()? else {
        return Some(Revision::Missing);
    };
    if !path.symlink_metadata().is_ok_and(|meta| meta.is_file()) {
        return None;
    }
    if runtime.path_policy.evaluate(&resolved, PathOp::Read) == PolicyAction::Deny
        || version.len > 16 * 1024 * 1024
    {
        return Some(Revision::Metadata(version));
    }
    observer
        .read_snapshot(path)
        .ok()
        .map(|snapshot| Revision::Content(snapshot.sha256))
}

impl WorkspaceCoordinator {
    pub fn new(plan: plan_queue::SharedPlan) -> SharedWorkspace {
        Arc::new(Self {
            gate: Default::default(),
            plan,
        })
    }

    pub async fn enter(&self, name: &str) -> Option<tokio::sync::MutexGuard<'_, ()>> {
        match name {
            "read_file" | "edit_file" | "write_file" | "apply_patch" | "file_ops" | "exec"
            | "shell" | "shell_run" | "shell_input" | "shell_poll" | "job_output"
            | "update_plan" => Some(self.gate.lock().await),
            _ => None,
        }
    }

    pub fn snapshots(
        runtime: &AgentRuntime,
        name: &str,
        args: &Value,
    ) -> Vec<(PathBuf, Option<Revision>)> {
        let operations = match (name, args["action"].as_str()) {
            ("file_ops", Some("delete")) => [args["path"].as_str(), None],
            ("file_ops", Some("move" | "rename")) => {
                [args["path"].as_str(), args["destination"].as_str()]
            }
            ("file_ops", Some("copy")) => [None, args["destination"].as_str()],
            _ => [None, None],
        };
        team::write_targets(name, args)
            .unwrap_or_default()
            .iter()
            .flat_map(|file| {
                [
                    file["path"].as_str().or(file["file_path"].as_str()),
                    file["move_to"].as_str(),
                ]
            })
            .chain(operations)
            .flatten()
            .map(|name| runtime.resolve_path(name))
            .map(|path| {
                let before = revision(runtime, &path);
                (path, before)
            })
            .collect()
    }

    pub fn reconcile(
        runtime: &mut AgentRuntime,
        files: Vec<(PathBuf, Option<Revision>)>,
        succeeded: bool,
    ) {
        let root = crate::desktop_project::workspace(&runtime.paths);
        for (path, before) in files {
            let after = revision(runtime, &path);
            let changed = before.is_some() && after.is_some() && before != after;
            let needs_read = changed || before.is_none() || after.is_none();
            let removed = after == Some(Revision::Missing);
            let created = before == Some(Revision::Missing);
            let relative = path
                .strip_prefix(&root)
                .unwrap_or(&path)
                .components()
                .collect::<PathBuf>()
                .to_string_lossy()
                .into_owned();
            let coding = &mut runtime.turn.coding;
            let mut restored = false;
            if coding.enabled && (succeeded || changed) {
                let baseline = coding
                    .write_baselines
                    .entry(relative.clone())
                    .or_insert(before);
                restored = succeeded
                    && matches!(after, Some(Revision::Missing | Revision::Content(_)))
                    && *baseline == after;
                if restored {
                    coding.written.remove(&relative);
                } else {
                    coding.written.insert(relative.clone());
                }
                if restored || removed {
                    coding.unread_changes.remove(&relative);
                } else if needs_read {
                    coding.unread_changes.insert(relative.clone());
                }
            }
            if !changed {
                continue;
            }
            let Some(shared) = &runtime.turn.workspace else {
                continue;
            };
            shared.plan.lock().unwrap().record_change(
                &relative,
                runtime.turn.assignment.is_none(),
                removed,
                created,
            );
            if let Some(assignment) = runtime.turn.assignment.as_mut() {
                if restored {
                    assignment.delivery.files.remove(&relative);
                    assignment.delivery.removed.remove(&relative);
                    continue;
                }
                if removed {
                    assignment.delivery.removed.insert(relative.clone());
                } else {
                    assignment.delivery.removed.remove(&relative);
                }
                assignment.delivery.files.insert(relative);
                assignment.delivery.edits += 1;
            }
        }
    }
}
