use super::*;
use blockcell_agent::desktop_project::WebProject;
use rusqlite::{params, Connection, OptionalExtension};
use serde_json::{json, Value};

pub(super) type Registry = HashMap<String, Vec<(String, WebProject)>>;

pub(super) enum Catalog {
    Configured(Arc<Registry>),
    #[cfg(feature = "webui-v2")]
    Desktop(super::desktop_web::Sharing),
}

impl Default for Catalog {
    fn default() -> Self { Self::Configured(Arc::default()) }
}

impl Catalog {
    pub(super) fn browse_before_send(&self) -> bool {
        match self {
            Self::Configured(_) => false,
            #[cfg(feature = "webui-v2")]
            Self::Desktop(_) => true,
        }
    }

    pub(super) fn snapshot(&self) -> Arc<Registry> {
        match self {
            Self::Configured(registry) => registry.clone(),
            #[cfg(feature = "webui-v2")]
            Self::Desktop(sharing) => sharing.snapshot(),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    name: String,
    agent: String,
    path: std::path::PathBuf,
}

pub(super) fn load() -> anyhow::Result<Registry> {
    let Some(raw) = std::env::var_os("BLOCKCELL_WEB_PROJECTS") else {
        return Ok(Registry::new());
    };
    let mut registry = Registry::new();
    for entry in serde_json::from_str::<Vec<Entry>>(&raw.to_string_lossy())? {
        let name = entry.name.trim();
        anyhow::ensure!(
            !name.is_empty() && !entry.agent.trim().is_empty(),
            "项目名和智能体不能为空"
        );
        let project = WebProject::open(&entry.path, &entry.agent)?;
        let projects = registry.entry(entry.agent).or_default();
        anyhow::ensure!(
            !projects
                .iter()
                .any(|(label, item)| label == name || item.id() == project.id()),
            "重复项目：{name}"
        );
        projects.push((name.into(), project));
    }
    Ok(registry)
}

#[derive(Deserialize)]
pub(super) struct Scope {
    agent: Option<String>,
}

pub(super) async fn check_desktop(
    state: &GatewayState,
    agent: &str,
    chat: &str,
    token: Option<&str>,
    turn: Option<String>,
) -> Result<(), &'static str> {
    let requested = match token {
        Some(token) => Some(
            blockcell_agent::desktop_project::ticket_project_id(token, agent, chat)
                .await
                .map_err(|_| "项目授权失效，请重新打开项目")?,
        ),
        None => None,
    };
    let path = state.paths.base.join("web_runs.sqlite");
    let agent = agent.to_string();
    let chat = chat.to_string();
    let allowed = blockcell_core::blocking::spawn_blocking(move || -> rusqlite::Result<bool> {
        let mut db = super::web_runs::database(&path)?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if let Some(id) = &requested {
            tx.execute("INSERT OR IGNORE INTO web_bindings(agent,chat,project) VALUES (?1,?2,?3)", params![agent,chat,id])?;
        }
        let bound: Option<String> = tx.query_row("SELECT project FROM web_bindings WHERE agent=?1 AND chat=?2",params![agent,chat],|row| row.get(0)).optional()?;
        if bound != requested { return Ok(false); }
        if let Some(id) = turn {
            tx.execute("DELETE FROM web_runs WHERE created < unixepoch()-2592000 AND (status<>'accepted' OR instance<>?1)",[super::web_runs::instance()])?;
            tx.execute("INSERT INTO web_runs(id,agent,chat,proof,payload,instance,status) VALUES (?1,?2,?3,X'',X'',?4,'accepted')",params![id,agent,chat,super::web_runs::instance()])?;
        }
        tx.commit()?;
        Ok(true)
    }).await;
    match allowed {
        Ok(Ok(true)) => Ok(()),
        Ok(Ok(false)) => Err("该会话已绑定其他项目，请打开原项目或新建会话"),
        _ => Err("无法核对项目绑定，请稍后重试"),
    }
}

pub(super) async fn list(
    State(state): State<GatewayState>,
    Query(scope): Query<Scope>,
) -> Json<Value> {
    let agent = match resolve_requested_agent_id(&state.config, scope.agent.as_deref()) {
        Ok(agent) => agent,
        Err(error) => return Json(json!({"error":error})),
    };
    let catalog = state.web_projects.clone();
    let selected = agent.clone();
    let projects = blockcell_core::blocking::spawn_blocking(move || {
        catalog.snapshot().get(&selected).into_iter().flatten()
            .map(|(name, project)| json!({"id":project.id(),"name":name})).collect::<Vec<_>>()
    });
    let path = state.paths.base.join("web_runs.sqlite");
    let result = blockcell_core::blocking::spawn_blocking(move || -> rusqlite::Result<_> {
        let db = super::web_runs::database(&path)?;
        let mut query = db.prepare("SELECT chat, project FROM web_bindings WHERE agent=?1")?;
        let rows = query.query_map([agent], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        rows.collect::<rusqlite::Result<HashMap<_, _>>>()
    })
    .await;
    let projects = projects.await.unwrap_or_default();
    match result {
        Ok(Ok(bindings)) => Json(json!({"projects":projects,"bindings":bindings,"browseBeforeSend":state.web_projects.browse_before_send()})),
        _ => Json(json!({"error":"无法读取项目绑定"})),
    }
}

pub(super) fn authorize(
    db: &Connection,
    registry: &Registry,
    agent: &str,
    chat: &str,
    requested: Option<&Value>,
    base: &std::path::Path,
    run: &str,
) -> rusqlite::Result<Result<Option<String>, ()>> {
    let bound: Option<String> = db
        .query_row(
            "SELECT project FROM web_bindings WHERE agent=?1 AND chat=?2",
            params![agent, chat],
            |row| row.get(0),
        )
        .optional()?;
    let Some(requested) = requested else {
        return Ok(if bound.is_none() { Ok(None) } else { Err(()) });
    };
    let Some((_, project)) = registry
        .get(agent)
        .into_iter()
        .flatten()
        .find(|(_, item)| Some(item.id()) == requested.as_str())
    else {
        return Ok(Err(()));
    };
    if bound.as_deref().is_some_and(|id| id != project.id()) {
        return Ok(Err(()));
    }
    let Ok(token) = project.issue(agent, chat, base, run) else {
        return Ok(Err(()));
    };
    db.execute(
        "INSERT OR IGNORE INTO web_bindings(agent,chat,project) VALUES (?1,?2,?3)",
        params![agent, chat, project.id()],
    )?;
    Ok(Ok(Some(token)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_binding_is_scoped_and_cannot_be_replaced() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path().join("project");
        std::fs::create_dir(&root).unwrap();
        let project = WebProject::open(&root, "default").unwrap();
        let other = WebProject::open(directory.path(), "default").unwrap();
        let first = json!(project.id());
        let second = json!(other.id());
        let registry = Registry::from([(
            "default".into(),
            vec![("first".into(), project), ("other".into(), other)],
        )]);
        let db = super::super::web_runs::database(&directory.path().join("runs.sqlite")).unwrap();
        let submit = |agent, request| {
            authorize(
                &db,
                &registry,
                agent,
                "chat",
                request,
                directory.path(),
                "run",
            )
            .unwrap()
        };
        assert!(submit("support", Some(&first)).is_err());
        let raw_path = json!(root);
        assert!(submit("default", Some(&raw_path)).is_err());
        assert_eq!(submit("default", None), Ok(None));
        let token = submit("default", Some(&first)).unwrap().unwrap();
        assert_ne!(submit("default", Some(&first)).unwrap().unwrap(), token);
        assert!(submit("default", Some(&second)).is_err());
        assert!(submit("default", None).is_err());
        assert_eq!(submit("support", None), Ok(None));
        std::fs::rename(&root, directory.path().join("old")).unwrap();
        assert!(submit("default", Some(&first)).is_err());
        #[cfg(unix)]
        {
            std::fs::create_dir(&root).unwrap();
            assert!(submit("default", Some(&first)).is_err());
        }
    }
}
