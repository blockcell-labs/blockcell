use super::*;
use std::sync::Arc;
// ---------------------------------------------------------------------------
// P1: Memory management endpoints
// ---------------------------------------------------------------------------

const MEMORY_GATEWAY_CHANNEL: &str = "webui";

fn memory_gateway_chat_id(agent_id: &str) -> String {
    format!("memory-manager:{}", agent_id)
}

async fn execute_memory_create_via_tool(
    state: &GatewayState,
    agent_id: &str,
    store: MemoryStoreHandle,
    req: serde_json::Value,
) -> blockcell_core::Result<serde_json::Value> {
    let agent_paths = state.paths.for_agent(agent_id);
    let chat_id = memory_gateway_chat_id(agent_id);
    let session_key = blockcell_core::build_session_key(MEMORY_GATEWAY_CHANNEL, &chat_id);

    let ctx = blockcell_tools::ToolContext {
        workspace: agent_paths.workspace(),
        sandbox_writable_roots: None,
        base: agent_paths.base.clone(),
        builtin_skills_dir: Some(state.paths.builtin_skills_dir()),
        active_skill_dir: None,
        session_key,
        channel: MEMORY_GATEWAY_CHANNEL.to_string(),
        account_id: None,
        sender_id: None,
        sender_role: None,
        chat_id,
        config: state.config.clone(),
        permissions: blockcell_core::types::PermissionSet::new(),
        task_manager: Some(Arc::new(state.task_manager.clone())),
        memory_store: Some(store),
        memory_file_store: None,
        ghost_memory_lifecycle: None,
        skill_file_store: None,
        session_search: None,
        outbound_tx: None,
        capability_registry: None,
        core_evolution: None,
        event_emitter: None,
        channel_contacts_file: Some(agent_paths.channel_contacts_file()),
        channel_contacts: None,
        response_cache: None,
        tool_results: Some(blockcell_host_services::tool_result_store(&agent_paths)),
        runtime_handle: None,
        agent_identity: None,
        skill_mutex: None,
        agent_type_registry: None,
        evolution_workflow_store: None,
    };

    state.tool_registry.execute("memory_upsert", ctx, req).await
}

#[derive(Deserialize, Default)]
pub(super) struct MemoryQueryParams {
    #[serde(default)]
    center: bool,
    #[serde(default)]
    offset: usize,
    q: Option<String>,
    scope: Option<String>,
    #[serde(rename = "type")]
    mem_type: Option<String>,
    limit: Option<usize>,
    agent: Option<String>,
}

/// GET /v1/memory — search/list memories
pub(super) async fn handle_memory_list(
    State(state): State<GatewayState>,
    Query(params): Query<MemoryQueryParams>,
) -> impl IntoResponse {
    let (agent, store) = match memory_store_for_agent(&state, params.agent.as_deref()) {
        Ok(value) => value,
        Err(err) => return Json(serde_json::json!({ "error": err })),
    };

    if params.center {
        return center_operation(
            state,
            agent,
            &["knowledge_read", "knowledge_search"],
            move |paths| {
                store.memory_center_json(
                    paths,
                    params.q.as_deref().unwrap_or_default(),
                    params.offset,
                    params.limit.unwrap_or(200),
                )
            },
        )
        .await;
    }
    let query = serde_json::json!({
        "query": params.q.unwrap_or_default(),
        "scope": params.scope,
        "type": params.mem_type,
        "top_k": params.limit.unwrap_or(20),
    });

    match store.query_json(query) {
        Ok(result) => Json(result),
        Err(e) => Json(serde_json::json!({ "error": format!("{}", e) })),
    }
}

pub(super) async fn center_operation(
    state: GatewayState,
    agent: String,
    tools: &'static [&'static str],
    operation: impl FnOnce(&Paths) -> blockcell_core::Result<serde_json::Value> + Send + 'static,
) -> Json<serde_json::Value> {
    let result = tokio::task::spawn_blocking(move || {
        let paths = state.paths.for_agent(&agent);
        if paths.workspace().is_symlink()
            || paths.base.is_symlink()
            || (agent != "default" && state.paths.base.join("agents").is_symlink())
        {
            return Err(blockcell_core::Error::Validation(
                "不允许通过符号链接访问工作区".into(),
            ));
        }
        let config = state.load_config_or_snapshot();
        let profile = config.tool_profile(Some(&agent));
        let settings = blockcell_storage::toggle_settings::JsonToggleSettings::for_paths(&paths);
        for tool in tools {
            if profile.is_some_and(|profile| profile.denies_tool(tool)) {
                return Err(blockcell_core::Error::Validation(format!(
                    "当前智能体不允许使用 {tool}"
                )));
            }
            settings.check_tool_enabled(tool)?;
        }
        for path in [
            paths.memory_dir(),
            paths.user_md(),
            paths.memory_md(),
            paths.knowledge_index_db(),
            paths.memory_dir().join(".snapshots"),
        ] {
            if path.is_symlink() {
                return Err(blockcell_core::Error::Validation(
                    "记忆中心不允许符号链接".into(),
                ));
            }
        }
        operation(&paths)
    })
    .await;
    Json(match result {
        Ok(Ok(value)) => value,
        Ok(Err(error)) => serde_json::json!({"error": error.to_string()}),
        Err(error) => serde_json::json!({"error": error.to_string()}),
    })
}

#[derive(Deserialize)]
pub(super) struct MemoryReview {
    id: String,
    file: String,
    expected: String,
    action: String,
    content: Option<String>,
    other: Option<MergePreview>,
}

#[derive(Deserialize)]
struct MergePreview {
    id: String,
    expected: String,
}

pub(super) async fn handle_memory_review(
    State(state): State<GatewayState>,
    Query(agent): Query<AgentScopedQuery>,
    Json(review): Json<MemoryReview>,
) -> impl IntoResponse {
    use blockcell_core::Error;
    use blockcell_storage::memory_file_store::{MemoryFileStore, MemoryFileTarget};
    let (agent, _) = match memory_store_for_agent(&state, agent.agent.as_deref()) {
        Ok(value) => value,
        Err(error) => return Json(serde_json::json!({"error": error})),
    };
    let tools: &'static [&str] = if matches!(review.action.as_str(), "forget" | "merge") {
        &["knowledge_read", "knowledge_forget", "memory_manage"]
    } else {
        &["knowledge_read", "memory_manage"]
    };
    center_operation(state, agent, tools, move |paths| {
        let target = match review.file.as_str() {
            "USER.md" => MemoryFileTarget::User,
            "memory/MEMORY.md" => MemoryFileTarget::Memory,
            _ => return Err(Error::Validation("无效的记忆文件".into())),
        };
        let replacement = match (review.action.as_str(), review.content.as_deref()) {
            ("confirm", None) => Some(review.expected.as_str()),
            ("correct" | "merge", Some(content)) => Some(content),
            ("forget", None) => None,
            _ => return Err(Error::Validation("无效的记忆操作".into())),
        };
        let mut files = MemoryFileStore::open(paths)?;
        let index = Arc::new(blockcell_storage::KnowledgeIndex::open(
            &paths.knowledge_index_db(),
        )?);
        files.set_knowledge_index(index, "USER.md", "memory/MEMORY.md");
        files.set_write_guard(Arc::new(
            blockcell_runtime_api::write_guard::WriteGuard::new(paths.base.clone()),
        ));
        match (review.action.as_str(), review.other, replacement) {
            ("merge", Some(other), Some(content)) => files.merge_entries(
                target,
                (&review.id, &review.expected),
                (&other.id, &other.expected),
                content,
            )?,
            ("merge", _, _) | (_, Some(_), _) => {
                return Err(Error::Validation("合并预览无效".into()))
            }
            _ => files.review_entry(target, &review.id, &review.expected, replacement)?,
        }
        Ok(serde_json::json!({"status": "ok"}))
    })
    .await
}

/// POST /v1/memory — create/update a memory
pub(super) async fn handle_memory_create(
    State(state): State<GatewayState>,
    Query(agent): Query<AgentScopedQuery>,
    Json(req): Json<serde_json::Value>,
) -> impl IntoResponse {
    let (agent_id, store) = match memory_store_for_agent(&state, agent.agent.as_deref()) {
        Ok(value) => value,
        Err(err) => return Json(serde_json::json!({ "error": err })),
    };

    match execute_memory_create_via_tool(&state, &agent_id, store, req).await {
        Ok(result) => Json(result),
        Err(e) => Json(serde_json::json!({ "error": format!("{}", e) })),
    }
}

/// DELETE /v1/memory/:id — delete a memory
pub(super) async fn handle_memory_delete(
    State(state): State<GatewayState>,
    AxumPath(id): AxumPath<String>,
    Query(agent): Query<AgentScopedQuery>,
) -> impl IntoResponse {
    let (_, store) = match memory_store_for_agent(&state, agent.agent.as_deref()) {
        Ok(value) => value,
        Err(err) => return Json(serde_json::json!({ "error": err })),
    };

    match store.soft_delete(&id) {
        Ok(_) => Json(serde_json::json!({ "status": "deleted", "id": id })),
        Err(e) => Json(serde_json::json!({ "error": format!("{}", e) })),
    }
}

/// GET /v1/memory/stats — memory statistics
pub(super) async fn handle_memory_stats(
    State(state): State<GatewayState>,
    Query(agent): Query<MemoryQueryParams>,
) -> impl IntoResponse {
    let (agent_id, store) = match memory_store_for_agent(&state, agent.agent.as_deref()) {
        Ok(value) => value,
        Err(err) => return Json(serde_json::json!({ "error": err })),
    };

    if agent.center {
        return center_operation(
            state,
            agent_id,
            &["knowledge_read", "knowledge_search"],
            move |paths| Ok(store.memory_center_json(paths, "", 0, 0)?["stats"].take()),
        )
        .await;
    }
    match store.stats_json() {
        Ok(mut result) => {
            if let Some(stats) = result.as_object_mut() {
                stats.insert(
                    "configuredBackends".into(),
                    super::super::memory::configured_backends(&state.config),
                );
            }
            Json(result)
        }
        Err(e) => Json(serde_json::json!({ "error": format!("{}", e) })),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::to_bytes;
    use blockcell_agent::TaskManager;
    use blockcell_channels::ChannelManager;
    use blockcell_core::{build_session_key, Paths};
    use blockcell_skills::{EvolutionService, EvolutionServiceConfig};
    use serde_json::{json, Value};
    use std::collections::HashMap;
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex as StdMutex};
    use tokio::sync::{broadcast, mpsc, Mutex};

    struct CaptureMemoryStore {
        last_upsert: StdMutex<Option<Value>>,
        upsert_calls: StdMutex<usize>,
    }

    impl CaptureMemoryStore {
        fn new() -> Self {
            Self {
                last_upsert: StdMutex::new(None),
                upsert_calls: StdMutex::new(0),
            }
        }

        fn last_upsert(&self) -> Option<Value> {
            self.last_upsert.lock().expect("last_upsert lock").clone()
        }

        fn upsert_calls(&self) -> usize {
            *self.upsert_calls.lock().expect("upsert_calls lock")
        }
    }

    impl blockcell_tools::MemoryStoreOps for CaptureMemoryStore {
        fn upsert_json(&self, params_json: Value) -> blockcell_core::Result<Value> {
            *self.last_upsert.lock().expect("last_upsert lock") = Some(params_json.clone());
            *self.upsert_calls.lock().expect("upsert_calls lock") += 1;
            Ok(json!({
                "id": "mem-1",
                "scope": params_json.get("scope").cloned().unwrap_or(Value::Null),
                "type": params_json.get("type").cloned().unwrap_or(Value::Null),
                "title": params_json.get("title").cloned().unwrap_or(Value::Null),
                "content": params_json.get("content").cloned().unwrap_or(Value::Null),
                "summary": params_json.get("summary").cloned().unwrap_or(Value::Null),
                "tags": [],
                "source": params_json.get("source").cloned().unwrap_or(Value::Null),
                "channel": params_json.get("channel").cloned().unwrap_or(Value::Null),
                "session_key": params_json.get("session_key").cloned().unwrap_or(Value::Null),
                "importance": params_json.get("importance").cloned().unwrap_or(json!(0.5)),
                "created_at": "2026-03-25T00:00:00Z",
                "updated_at": "2026-03-25T00:00:00Z",
                "last_accessed_at": null,
                "access_count": 0,
                "expires_at": params_json.get("expires_at").cloned().unwrap_or(Value::Null),
                "deleted_at": null,
                "dedup_key": params_json.get("dedup_key").cloned().unwrap_or(Value::Null),
            }))
        }

        fn query_json(&self, _params_json: Value) -> blockcell_core::Result<Value> {
            Ok(json!([]))
        }

        fn soft_delete(&self, _id: &str) -> blockcell_core::Result<bool> {
            Ok(false)
        }

        fn batch_soft_delete_json(&self, _params_json: Value) -> blockcell_core::Result<usize> {
            Ok(0)
        }

        fn restore(&self, _id: &str) -> blockcell_core::Result<bool> {
            Ok(false)
        }

        fn stats_json(&self) -> blockcell_core::Result<Value> {
            Ok(json!({}))
        }

        fn generate_brief(
            &self,
            _long_term_max: usize,
            _short_term_max: usize,
        ) -> blockcell_core::Result<String> {
            Ok(String::new())
        }

        fn generate_brief_for_query(
            &self,
            _query: &str,
            _max_items: usize,
        ) -> blockcell_core::Result<String> {
            Ok(String::new())
        }

        fn upsert_session_summary(
            &self,
            _session_key: &str,
            _summary: &str,
        ) -> blockcell_core::Result<()> {
            Ok(())
        }

        fn get_session_summary(
            &self,
            _session_key: &str,
        ) -> blockcell_core::Result<Option<String>> {
            Ok(None)
        }

        fn maintenance(&self, _recycle_days: i64) -> blockcell_core::Result<(usize, usize)> {
            Ok((0, 0))
        }
    }

    fn test_gateway_state(memory_store: blockcell_tools::MemoryStoreHandle) -> GatewayState {
        let config = Config::default();
        let paths = Paths::with_base(PathBuf::from("/tmp/blockcell-gateway-memory-tests"));
        let (inbound_tx, _inbound_rx) = mpsc::channel(4);
        let (ws_broadcast, _) = broadcast::channel(4);
        let channel_manager = Arc::new(ChannelManager::assemble(
            config.clone(),
            paths.clone(),
            inbound_tx.clone(),
            &[],
        ));
        let evolution_service = Arc::new(Mutex::new(EvolutionService::new(
            paths.skills_dir(),
            EvolutionServiceConfig::default(),
        )));

        GatewayState {
            web_projects: Default::default(),
            chat_pools: Default::default(),
            needs_model_setup: false,
            inbound_tx,
            task_manager: TaskManager::new(),
            config,
            config_write_lock: Arc::new(Mutex::new(())),
            paths,
            api_token: None,
            ws_broadcast,
            pending_confirms: Default::default(),
            pending_channel_confirms: Arc::new(Mutex::new(HashMap::new())),
            memory_store: Some(memory_store.clone()),
            memory_stores: Arc::new(HashMap::from([("default".to_string(), memory_store)])),
            cron_services: Arc::new(HashMap::new()),
            tool_registry: Arc::new(ToolRegistry::with_defaults()),
            evaluation: test_evaluation(),
            command_tools: Default::default(),
            web_password: "test-password".to_string(),
            login_rate_limiter: Arc::new(Mutex::new(LoginRateLimiter::default())),
            web_access: Default::default(),
            channel_manager,
            evolution_service,
            response_caches: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    async fn response_json(response: impl IntoResponse) -> Value {
        let response = response.into_response();
        let body = to_bytes(response.into_body(), 1024 * 1024)
            .await
            .expect("read response body");
        serde_json::from_slice(&body).expect("response json")
    }

    #[tokio::test]
    async fn gateway_state_clones_share_one_config_write_lock() {
        let store: blockcell_tools::MemoryStoreHandle = Arc::new(CaptureMemoryStore::new());
        let state = test_gateway_state(store);
        let cloned = state.clone();

        let guard = state.config_write_lock.lock().await;
        assert!(cloned.config_write_lock.try_lock().is_err());
        drop(guard);
        assert!(cloned.config_write_lock.try_lock().is_ok());
    }

    #[tokio::test]
    async fn memory_center_scopes_reads_and_checks_review_targets() {
        let directory = tempfile::tempdir().unwrap();
        let paths = Paths::with_base(directory.path().to_owned());
        paths.ensure_dirs().unwrap();
        std::fs::write(paths.user_md(), "- [id:one] [source:inferred] 中文回答\n").unwrap();
        let store =
            blockcell_storage::MemoryStore::open(&paths.memory_dir().join("memory.db")).unwrap();
        let mut state = test_gateway_state(Arc::new(
            blockcell_storage::memory_adapter::MemoryStoreAdapter::new(store),
        ));
        state.paths = paths;
        let query = || {
            Query(MemoryQueryParams {
                center: true,
                ..Default::default()
            })
        };
        let data = response_json(handle_memory_list(State(state.clone()), query()).await).await;
        assert_eq!(data["stats"]["profile"], 1, "{data}");
        for (agent, file, success) in [
            ("unknown", "USER.md", false),
            ("default", "../USER.md", false),
            ("default", "USER.md", true),
        ] {
            let request = MemoryReview {
                id: "one".into(),
                file: file.into(),
                expected: "中文回答".into(),
                action: "confirm".into(),
                content: None,
                other: None,
            };
            let result = response_json(
                handle_memory_review(
                    State(state.clone()),
                    Query(AgentScopedQuery {
                        agent: Some(agent.into()),
                    }),
                    Json(request),
                )
                .await,
            )
            .await;
            assert_eq!(result["status"] == "ok", success, "{result}");
        }
        let data = response_json(handle_memory_list(State(state), query()).await).await;
        assert_eq!(data["entries"][0]["item"]["source"], "user_statement");
    }

    #[tokio::test]
    async fn markdown_editor_reads_missing_without_creating_and_checks_revisions() {
        let directory = tempfile::tempdir().unwrap();
        let paths = Paths::with_base(directory.path().to_owned());
        paths.ensure_dirs().unwrap();
        let mut state = test_gateway_state(Arc::new(CaptureMemoryStore::new()));
        state.paths = paths.clone();
        let request = |body| {
            handle_markdown_document(
                State(state.clone()),
                Query(AgentScopedQuery::default()),
                Json(serde_json::from_value(body).unwrap()),
            )
        };
        for path in ["USER.md", "memory/MEMORY.md", "SOUL.md", "AGENTS.md"] {
            let result = request(json!({"path":path,"action":"read"})).await.0;
            assert_eq!(result["exists"], false, "{result}");
            assert!(!paths.workspace().join(path).exists());
            let save = json!({"path":path,"action":"save","content":"新建内容"});
            let result = request(save.clone()).await.0;
            assert_eq!(result["content"], "新建内容", "{result}");
            assert!(request(save).await.0["error"].is_string());
        }
        for path in [
            "../USER.md",
            "user.md",
            "memory/shadow/USER.md",
            "memory/memory.md",
            "config.json",
        ] {
            assert!(request(json!({"path":path,"action":"read"})).await.0["error"].is_string());
        }
    }

    #[tokio::test]
    async fn memory_center_merge_requires_two_matching_previews() {
        let directory = tempfile::tempdir().unwrap();
        let paths = Paths::with_base(directory.path().to_owned());
        paths.ensure_dirs().unwrap();
        let original = "- [id:one] 中文\n- [id:two] 简洁";
        std::fs::write(paths.user_md(), original).unwrap();
        let store =
            blockcell_storage::MemoryStore::open(&paths.memory_dir().join("memory.db")).unwrap();
        let mut state = test_gateway_state(Arc::new(
            blockcell_storage::memory_adapter::MemoryStoreAdapter::new(store),
        ));
        state.paths = paths;
        for expected in ["旧内容", "简洁"] {
            let request = serde_json::from_value(json!({"file":"USER.md", "action":"merge", "id":"one", "expected":"中文", "other":{"id":"two", "expected":expected}, "content":"简洁中文"})).unwrap();
            let result = response_json(
                handle_memory_review(
                    State(state.clone()),
                    Query(AgentScopedQuery::default()),
                    Json(request),
                )
                .await,
            )
            .await;
            let current = std::fs::read_to_string(state.paths.user_md()).unwrap();
            if expected == "旧内容" {
                assert!(result["error"].is_string());
                assert_eq!(current, original);
            } else {
                assert_eq!(result["status"], "ok", "{result}");
                assert!(current.contains("简洁中文") && !current.contains("[id:two]"));
            }
        }
    }

    #[tokio::test]
    async fn test_handle_memory_create_ignores_request_provenance_fields() {
        let store = Arc::new(CaptureMemoryStore::new());
        let state = test_gateway_state(store.clone());

        let body = response_json(
            handle_memory_create(
                State(state),
                Query(AgentScopedQuery::default()),
                Json(json!({
                    "title": "Pinned fact",
                    "content": "User prefers concise answers",
                    "scope": "short_term",
                    "type": "fact",
                    "source": "user",
                    "channel": "ghost",
                    "session_key": "ghost:hijack"
                })),
            )
            .await,
        )
        .await;

        assert_eq!(body["status"], json!("saved"));

        let captured = store.last_upsert().expect("captured upsert");
        assert_eq!(captured["source"], json!("tool"));
        assert_eq!(captured["channel"], json!(MEMORY_GATEWAY_CHANNEL));
        assert_eq!(
            captured["session_key"],
            json!(build_session_key(
                MEMORY_GATEWAY_CHANNEL,
                &memory_gateway_chat_id("default")
            ))
        );
    }

    #[tokio::test]
    async fn test_handle_memory_create_rejects_long_term_in_favor_of_canonical_files() {
        let store = Arc::new(CaptureMemoryStore::new());
        let state = test_gateway_state(store.clone());

        let body = response_json(
            handle_memory_create(
                State(state),
                Query(AgentScopedQuery::default()),
                Json(json!({
                    "content": "User prefers concise answers",
                    "scope": "long_term",
                    "type": "preference"
                })),
            )
            .await,
        )
        .await;

        let error = body["error"].as_str().unwrap_or_default();
        assert!(error.contains("memory_manage"));
        assert!(error.contains("canonical"));
        assert_eq!(store.upsert_calls(), 0);
    }

    #[tokio::test]
    async fn test_handle_memory_create_rejects_missing_content_before_store() {
        let store = Arc::new(CaptureMemoryStore::new());
        let state = test_gateway_state(store.clone());

        let body = response_json(
            handle_memory_create(
                State(state),
                Query(AgentScopedQuery::default()),
                Json(json!({
                    "scope": "long_term",
                    "type": "fact"
                })),
            )
            .await,
        )
        .await;

        assert!(body["error"]
            .as_str()
            .unwrap_or_default()
            .contains("Missing required parameter: content"));
        assert_eq!(store.upsert_calls(), 0);
    }
}
