use super::*;
use blockcell_core::path_policy::{expand_tilde, PathPolicy};
use serde_json::json;
use rusqlite::OptionalExtension;

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Action {
    List,
    Preview,
    Download,
    Changes,
    Diff,
}

#[derive(Deserialize)]
pub(super) struct RequestScope {
    agent: String,
    chat: String,
    action: Action,
    #[serde(default)]
    path: String,
    run: Option<String>,
}

pub(super) async fn handle(
    State(state): State<GatewayState>,
    AxumPath(id): AxumPath<String>,
    Query(scope): Query<RequestScope>,
) -> Response {
    let result =
        blockcell_core::blocking::spawn_blocking(move || respond(&state, &id, scope)).await;
    let mut response = match result {
        Ok(Ok(response)) => response,
        _ => (
            StatusCode::FORBIDDEN,
            Json(json!({"error":"项目或文件不可访问"})),
        )
            .into_response(),
    };
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        header::HeaderValue::from_static("no-store"),
    );
    response
}

fn respond(state: &GatewayState, id: &str, scope: RequestScope) -> anyhow::Result<Response> {
    let agent = resolve_requested_agent_id(&state.config, Some(&scope.agent))
        .map_err(anyhow::Error::msg)?;
    let registry = state.web_projects.snapshot();
    let (_, project) = registry
        .get(&agent)
        .into_iter()
        .flatten()
        .find(|(_, item)| item.id() == id)
        .ok_or_else(|| anyhow::anyhow!("unknown project"))?;
    let config = &state.config.security.path_access;
    let policy = if !config.enabled {
        PathPolicy::safe_default()
    } else if config.policy_file.trim().is_empty() {
        PathPolicy::load(&state.paths.path_access_file())
    } else {
        PathPolicy::load(&expand_tilde(config.policy_file.trim()))
    };
    let path = &scope.path;
    let base = &state.paths.base;
    let db = super::web_runs::database(&base.join("web_runs.sqlite"))?;
    let binding: Option<String> = db.query_row(
        "SELECT project FROM web_bindings WHERE agent=?1 AND chat=?2",
        [&agent, &scope.chat],
        |row| row.get(0),
    ).optional()?;
    let can_read = match binding {
        Some(bound) => bound == id,
        None => state.web_projects.browse_before_send()
            && matches!(scope.action, Action::List | Action::Preview | Action::Download),
    };
    anyhow::ensure!(can_read, "project mismatch");
    let data = match scope.action {
        Action::List => project.entries(&policy, path)?,
        Action::Preview => {
            let bytes = project.contents(&policy, path, 512 * 1024)?;
            anyhow::ensure!(!bytes.contains(&0), "binary");
            json!({"text":String::from_utf8(bytes)?})
        }
        Action::Download => {
            let bytes = project.contents(&policy, path, 20 * 1024 * 1024)?;
            return Ok((
                [
                    (header::CONTENT_TYPE, "application/octet-stream"),
                    (header::CONTENT_DISPOSITION, "attachment"),
                    (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
                ],
                bytes,
            )
                .into_response());
        }
        Action::Changes | Action::Diff => {
            let mut query = db.prepare("SELECT id,created FROM web_runs WHERE agent=?1 AND chat=?2 AND id NOT LIKE 'desktop:%' AND status<>'accepted' ORDER BY created DESC,rowid DESC LIMIT 50")?;
            let runs = query.query_map([&agent, &scope.chat], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })?;
            let mut changes = Vec::new();
            for row in runs {
                let (run, time) = row?;
                if matches!(scope.action, Action::Diff) {
                    if scope.run.as_ref() != Some(&run) {
                        continue;
                    }
                    let mut diff = project.changes(base, &policy, &scope.chat, &run, Some(path))?;
                    return Ok(
                        Json(diff.pop().ok_or_else(|| anyhow::anyhow!("missing diff"))?)
                            .into_response(),
                    );
                }
                for mut item in project.changes(base, &policy, &scope.chat, &run, None)? {
                    item["time"] = json!(time);
                    changes.push(item);
                }
            }
            anyhow::ensure!(matches!(scope.action, Action::Changes), "unknown run");
            json!({"changes":changes})
        }
    };
    Ok(Json(data).into_response())
}
