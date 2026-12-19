use super::*;
use blockcell_runtime_api::toggle_settings::ToggleSettingsOps;
#[cfg(test)]
mod catalog_tests;

// ---------------------------------------------------------------------------
// P1: Tools / Skills / Evolution endpoints
// ---------------------------------------------------------------------------

/// GET /v1/tools — list all registered tools
pub(super) async fn handle_tools(State(registry): State<Arc<ToolRegistry>>) -> impl IntoResponse {
    let names = registry.tool_names();
    let tools: Vec<serde_json::Value> = names
        .iter()
        .map(|name| {
            if let Some(tool) = registry.get(name) {
                let schema = tool.schema();
                let presentation = registry.presentation(name).unwrap_or_default();
                serde_json::json!({
                    "name": schema.name,
                    "description": presentation.description.as_ref().unwrap_or(&schema.description),
                    "visibility": presentation.visibility,
                    "group": presentation.group,
                    "order": presentation.order,
                })
            } else {
                serde_json::json!({ "name": name })
            }
        })
        .collect();

    let count = tools.len();
    Json(serde_json::json!({
        "tools": tools,
        "count": count,
    }))
}

struct GatewaySkills {
    manager: blockcell_skills::SkillManager,
    disabled: std::collections::HashSet<String>,
}

impl GatewaySkills {
    async fn load(state: &GatewayState) -> anyhow::Result<Self> {
        Self::load_for(state, state.paths.clone()).await
    }

    async fn load_for(state: &GatewayState, paths: Paths) -> anyhow::Result<Self> {
        let evaluation = state.evaluation.clone();
        blockcell_core::blocking::spawn_blocking(move || {
            let settings =
                blockcell_storage::toggle_settings::JsonToggleSettings::for_paths(&paths)
                    .disabled();
            let mut manager = super::super::skills::selected_skill_manager(
                &evaluation.config,
                &evaluation.registry,
                settings.tools,
            );
            manager.discover_from_paths(&paths)?;
            Ok(Self {
                manager,
                disabled: settings.skills,
            })
        })
        .await?
    }

    fn entries(&self, paths: &Paths, query: Option<&str>) -> Vec<serde_json::Value> {
        let workspace = paths.skills_dir();
        let builtin = paths.builtin_skills_dir();
        let mut results = Vec::new();
        for skill in self.manager.all_skills() {
            let dir = &skill.path;
            let (source, root) = if dir.starts_with(&workspace) {
                ("user", &workspace)
            } else {
                ("builtin", &builtin)
            };
            let Ok(relative) = dir.strip_prefix(root) else {
                continue;
            };
            let id = relative.to_string_lossy().replace('\\', "/");
            let enabled = !self.disabled.contains(&skill.name);
            let mut entry = serde_json::json!({
                "id": id,
                "name": skill.name,
                "category": id.rsplit_once('/').map_or("", |(category, _)| category),
                "source": source,
                "has_rhai": dir.join("SKILL.rhai").is_file(),
                "has_py": dir.join("SKILL.py").is_file(),
                "has_md": dir.join("SKILL.md").is_file(),
                "description": skill.meta.description,
                "meta": skill.meta,
                "enabled": enabled,
                "available": enabled && skill.available,
                "unavailable_reason": skill.unavailable_reason,
            });
            if let Some(query) = query {
                let mut score = 0;
                let mut fields = Vec::new();
                for (field, weight, text) in [
                    ("name", 10, skill.name.clone()),
                    ("description", 8, skill.meta.description.clone()),
                    ("meta", 2, entry["meta"].to_string()),
                    (
                        "skill_md",
                        3,
                        skill
                            .load_prompt_bundle()
                            .unwrap_or_default()
                            .chars()
                            .take(500)
                            .collect(),
                    ),
                ] {
                    if text.to_lowercase().contains(query) {
                        score += weight;
                        fields.push(field);
                    }
                }
                if score == 0 {
                    continue;
                }
                entry["score"] = serde_json::json!(score);
                entry["matched_fields"] = serde_json::json!(fields);
            }
            results.push(entry);
        }
        if query.is_some() {
            results.sort_by_key(|entry| std::cmp::Reverse(entry["score"].as_u64()));
        }
        results
    }
}

pub(super) async fn handle_skills(
    State(state): State<GatewayState>,
    Query(query): Query<AgentScopedQuery>,
) -> impl IntoResponse {
    let paths = match resolve_requested_agent_id(&state.config, query.agent.as_deref()) {
        Ok(agent) => state.paths.for_agent(&agent),
        Err(error) => return Json(serde_json::json!({"error":error})),
    };
    match GatewaySkills::load_for(&state, paths.clone()).await {
        Ok(catalog) => {
            let skills = catalog.entries(&paths, None);
            Json(serde_json::json!({"skills": skills, "count": skills.len()}))
        }
        Err(error) => Json(serde_json::json!({"error": error.to_string()})),
    }
}

pub(super) async fn cron_skill_kind(
    state: &GatewayState,
    agent: &str,
    name: &str,
) -> anyhow::Result<&'static str> {
    let catalog = GatewaySkills::load_for(state, state.paths.for_agent(agent)).await?;
    let skill = catalog
        .manager
        .get(name)
        .filter(|skill| skill.available && !catalog.disabled.contains(&skill.name))
        .ok_or_else(|| anyhow::anyhow!("技能未安装、已停用或依赖未就绪，请重新选择"))?;
    if skill.path.join("SKILL.rhai").is_file() {
        Ok("rhai")
    } else if skill.path.join("SKILL.py").is_file() {
        Ok("python")
    } else {
        Ok("markdown")
    }
}

#[cfg(test)]
#[test]
fn skill_catalog_selects_overrides_before_search_and_separates_status() -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let paths = Paths::with_base(temp.path().to_owned());
    let builtin = paths.managed_builtin_skills_dir().join("canonical");
    let selected = paths.skills_dir().join("group/alias");
    std::fs::create_dir_all(&builtin)?;
    std::fs::create_dir_all(&selected)?;
    std::fs::write(builtin.join("SKILL.md"), "builtin-only")?;
    std::fs::write(
        selected.join("meta.yaml"),
        "name: canonical\ndescription: selected-only\ntools: [probe__echo]",
    )?;
    let mut manager = blockcell_skills::SkillManager::new();
    manager.sync_skill_tools(Default::default());
    manager.discover_from_paths(&paths)?;
    let catalog = GatewaySkills {
        manager,
        disabled: Default::default(),
    };
    let entries = catalog.entries(&paths, None);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0]["id"], "group/alias");
    assert_eq!(entries[0]["name"], "canonical");
    assert_eq!(entries[0]["enabled"], true);
    assert_eq!(entries[0]["available"], false);
    assert!(catalog.entries(&paths, Some("builtin-only")).is_empty());
    assert_eq!(catalog.entries(&paths, Some("selected-only")).len(), 1);
    Ok(())
}

#[derive(Deserialize)]
pub(super) struct SkillSearchRequest {
    query: String,
}

pub(super) async fn handle_skills_search(
    State(state): State<GatewayState>,
    Json(req): Json<SkillSearchRequest>,
) -> impl IntoResponse {
    match GatewaySkills::load(&state).await {
        Ok(catalog) => {
            let results = catalog.entries(&state.paths, Some(&req.query.to_lowercase()));
            Json(
                serde_json::json!({"results": results, "count": results.len(), "query": req.query}),
            )
        }
        Err(error) => Json(serde_json::json!({"error": error.to_string()})),
    }
}

/// GET /v1/evolution — list evolution records (lightweight: strips heavy fields for list view)
pub(super) async fn handle_evolution(State(state): State<GatewayState>) -> impl IntoResponse {
    let records_dir = state.paths.workspace().join("evolution_records");
    let mut records = Vec::new();

    if let Ok(entries) = std::fs::read_dir(&records_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("json") {
                if let Ok(content) = tokio::fs::read_to_string(&path).await {
                    if let Ok(mut record) = serde_json::from_str::<serde_json::Value>(&content) {
                        // Strip heavy fields not needed for the list view
                        if let Some(patch) = record.get_mut("patch").and_then(|p| p.as_object_mut())
                        {
                            patch.remove("diff");
                        }
                        if let Some(ctx) = record.get_mut("context").and_then(|c| c.as_object_mut())
                        {
                            ctx.remove("source_snippet");
                            ctx.remove("tool_schemas");
                        }
                        // Strip feedback_history bodies (keep attempt/stage/timestamp only)
                        if let Some(hist) = record
                            .get_mut("feedback_history")
                            .and_then(|h| h.as_array_mut())
                        {
                            for entry in hist.iter_mut() {
                                if let Some(obj) = entry.as_object_mut() {
                                    obj.remove("previous_code");
                                    obj.remove("feedback");
                                }
                            }
                        }
                        records.push(record);
                    }
                }
            }
        }
    }

    // Sort by updated_at descending
    records.sort_by(|a, b| {
        let ta = a.get("updated_at").and_then(|v| v.as_i64()).unwrap_or(0);
        let tb = b.get("updated_at").and_then(|v| v.as_i64()).unwrap_or(0);
        tb.cmp(&ta)
    });

    let count = records.len();
    Json(serde_json::json!({
        "records": records,
        "count": count,
    }))
}

/// GET /v1/evolution/:id — single evolution record detail
pub(super) async fn handle_evolution_detail(
    State(state): State<GatewayState>,
    AxumPath(evolution_id): AxumPath<String>,
) -> impl IntoResponse {
    // Try skill evolution records first
    let records_dir = state.paths.workspace().join("evolution_records");
    let path = records_dir.join(format!("{}.json", evolution_id));
    if path.exists() {
        if let Ok(content) = tokio::fs::read_to_string(&path).await {
            if let Ok(record) = serde_json::from_str::<serde_json::Value>(&content) {
                return Json(serde_json::json!({ "record": record, "kind": "skill" }));
            }
        }
    }

    // Try tool evolution records (from CoreEvolution)
    let cap_records_dir = state.paths.workspace().join("tool_evolution_records");
    let cap_path = cap_records_dir.join(format!("{}.json", evolution_id));
    if cap_path.exists() {
        if let Ok(content) = tokio::fs::read_to_string(&cap_path).await {
            if let Ok(record) = serde_json::from_str::<serde_json::Value>(&content) {
                return Json(serde_json::json!({ "record": record, "kind": "tool_evolution" }));
            }
        }
    }

    Json(serde_json::json!({ "error": "not_found" }))
}

/// GET /v1/evolution/tool-evolutions — list core tool evolution records
pub(super) async fn handle_evolution_tool_evolutions(
    State(state): State<GatewayState>,
) -> impl IntoResponse {
    let records_dir = state.paths.workspace().join("tool_evolution_records");
    let mut records = Vec::new();

    if let Ok(entries) = std::fs::read_dir(&records_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("json") {
                if let Ok(content) = tokio::fs::read_to_string(&path).await {
                    if let Ok(record) = serde_json::from_str::<serde_json::Value>(&content) {
                        records.push(record);
                    }
                }
            }
        }
    }

    // Sort by created_at descending
    records.sort_by(|a, b| {
        let ta = a.get("created_at").and_then(|v| v.as_i64()).unwrap_or(0);
        let tb = b.get("created_at").and_then(|v| v.as_i64()).unwrap_or(0);
        tb.cmp(&ta)
    });

    let count = records.len();
    Json(serde_json::json!({
        "records": records,
        "count": count,
    }))
}

/// GET /v1/pool/status — return model pool configuration and runtime status
pub(super) async fn handle_pool_status(
    State(state): State<GatewayState>,
    Query(query): Query<AgentScopedQuery>,
) -> impl IntoResponse {
    let resolved = query
        .agent
        .as_deref()
        .and_then(|agent| state.config.resolve_agent_spec(agent));
    if query.agent.is_some() && resolved.is_none() {
        return Json(serde_json::json!({"error":"未找到智能体"}));
    }
    let defaults = resolved
        .as_ref()
        .map(|agent| &agent.defaults)
        .unwrap_or(&state.config.agents.defaults);
    let using_pool = !defaults.model_pool.is_empty();

    // Build pool entries from config for status display
    let entries: Vec<serde_json::Value> = if using_pool {
        defaults
            .model_pool
            .iter()
            .map(|e| {
                serde_json::json!({
                    "model": e.model,
                    "provider": e.provider,
                    "weight": e.weight,
                    "priority": e.priority,
                    "toolCallMode": e.tool_call_mode,
                })
            })
            .collect()
    } else {
        // Single model legacy mode
        vec![serde_json::json!({
            "model": defaults.model,
            "provider": defaults.provider,
            "weight": 1,
            "priority": 1,
            "toolCallMode": "native",
        })]
    };

    let selection_entries: Vec<_> = state
        .chat_models(query.agent.as_deref().unwrap_or("default"))
        .into_iter()
        .map(|entry| serde_json::json!({"provider": entry.provider, "model": entry.model}))
        .collect();
    Json(serde_json::json!({
        "selection_entries": selection_entries,
        "using_pool": using_pool,
        "model_selection": true,
        "entries": entries,
        "evolution_model": defaults.evolution_model,
        "evolution_provider": defaults.evolution_provider,
    }))
}

/// Persona files that can be edited via the WebUI
pub(super) const PERSONA_FILES: &[&str] = &["AGENTS.md", "SOUL.md"];

/// GET /v1/persona/files — list persona files with their content
pub(super) async fn handle_persona_list(State(state): State<GatewayState>) -> impl IntoResponse {
    let workspace = state.paths.workspace();
    let mut files = Vec::new();

    for name in PERSONA_FILES {
        let path = workspace.join(name);
        let exists = !path.is_symlink() && tokio::fs::try_exists(&path).await.unwrap_or(false);
        let content = if exists {
            tokio::fs::read_to_string(&path).await.unwrap_or_default()
        } else {
            String::new()
        };
        files.push(serde_json::json!({
            "name": name,
            "exists": exists,
            "content": content,
            "size": content.len(),
        }));
    }

    Json(serde_json::json!({ "files": files }))
}

#[derive(Deserialize)]
pub(super) struct PersonaFileQuery {
    name: String,
}

#[derive(Deserialize)]
pub(super) struct PersonaWriteRequest {
    name: String,
    content: String,
}

/// GET /v1/persona/file?name=AGENTS.md — read a persona file
pub(super) async fn handle_persona_read(
    State(state): State<GatewayState>,
    Query(params): Query<PersonaFileQuery>,
) -> impl IntoResponse {
    // Validate file name
    if !PERSONA_FILES.contains(&params.name.as_str()) {
        return Json(serde_json::json!({ "error": "Invalid file name" }));
    }
    let path = state.paths.workspace().join(&params.name);
    let exists = !path.is_symlink() && tokio::fs::try_exists(&path).await.unwrap_or(false);
    let content = if exists {
        tokio::fs::read_to_string(&path).await.unwrap_or_default()
    } else {
        String::new()
    };
    Json(serde_json::json!({
        "name": params.name,
        "content": content,
        "exists": exists,
    }))
}

/// PUT /v1/persona/file — write a persona file
pub(super) async fn handle_persona_write(
    State(state): State<GatewayState>,
    Json(req): Json<PersonaWriteRequest>,
) -> impl IntoResponse {
    // Validate file name
    if !PERSONA_FILES.contains(&req.name.as_str()) {
        return Json(serde_json::json!({ "status": "error", "message": "Invalid file name" }));
    }
    let path = state.paths.workspace().join(&req.name);
    let lock_path = state.paths.base.join(".workspace-markdown.lockdir");
    let content = req.content.clone();
    let result = tokio::task::spawn_blocking(move || {
        let _lock = blockcell_storage::learning_file_lock::OwnerAwareFileLock::acquire(&lock_path)?;
        if path.is_symlink() || path.parent().is_some_and(|parent| parent.is_symlink()) {
            return Err(std::io::Error::other("不允许编辑符号链接"));
        }
        blockcell_core::file_store::atomic_write(&path, content.as_bytes())
    })
    .await
    .unwrap_or_else(|error| Err(std::io::Error::other(error)));
    match result {
        Ok(_) => {
            Json(serde_json::json!({ "status": "ok", "name": req.name, "size": req.content.len() }))
        }
        Err(e) => Json(serde_json::json!({ "status": "error", "message": format!("{}", e) })),
    }
}

#[derive(Deserialize)]
pub(super) struct EvolutionTriggerRequest {
    skill_name: String,
    description: String,
}

/// POST /v1/evolution/trigger — manually trigger a skill evolution
pub(super) async fn handle_evolution_trigger(
    State(state): State<GatewayState>,
    Json(req): Json<EvolutionTriggerRequest>,
) -> impl IntoResponse {
    // Use EvolutionService so active_evolutions is properly updated and tick() can drive the pipeline
    let evo = state.evolution_service.lock().await;
    match evo
        .trigger_manual_evolution(&req.skill_name, &req.description)
        .await
    {
        Ok(evolution_id) => {
            let mut response = serde_json::json!({
                "status": "triggered",
                "evolution_id": evolution_id,
            });
            let mut event = serde_json::json!({
                "type": "evolution_triggered",
                "skill_name": req.skill_name,
                "evolution_id": evolution_id,
            });
            let settings =
                blockcell_storage::toggle_settings::JsonToggleSettings::for_paths(&state.paths);
            if let Err(error) = settings.set_skill_enabled(&req.skill_name, false).await {
                warn!(%evolution_id, skill = %req.skill_name, %error, "Evolution accepted but skill disable failed");
                response["warning"] = serde_json::json!(
                    "Evolution accepted, but failed to disable the skill. Disable it separately; do not retry the trigger."
                );
                event["warning"] = response["warning"].clone();
            }
            let _ = state.ws_broadcast.send(event.to_string());
            Json(response)
        }
        Err(e) => Json(serde_json::json!({
            "status": "error",
            "error": format!("{}", e),
        })),
    }
}

/// POST /v1/evolution/:id/resume — resume a stopped evolution
pub(super) async fn handle_evolution_resume(
    State(state): State<GatewayState>,
    AxumPath(evolution_id): AxumPath<String>,
) -> impl IntoResponse {
    let records_dir = state.paths.workspace().join("evolution_records");
    let path = records_dir.join(format!("{}.json", evolution_id));

    if path.exists() {
        let record_data = match tokio::fs::read_to_string(&path).await {
            Ok(data) => data,
            Err(e) => {
                return Json(
                    serde_json::json!({ "error": format!("Failed to read record: {}", e) }),
                )
            }
        };

        let mut record: serde_json::Value = match serde_json::from_str(&record_data) {
            Ok(r) => r,
            Err(e) => {
                return Json(
                    serde_json::json!({ "error": format!("Failed to parse record: {}", e) }),
                )
            }
        };

        // Check if evolution is stopped
        let status = record.get("status").and_then(|s| s.as_str()).unwrap_or("");
        if status != "Stopped" {
            return Json(serde_json::json!({
                "error": format!("Evolution is not stopped (status: {})", status)
            }));
        }

        // Get the previous status from context if available, otherwise default to Triggered
        let previous_status = record
            .get("context")
            .and_then(|c| c.get("stopped_from_status"))
            .and_then(|s| s.as_str())
            .unwrap_or("Triggered");

        // Restore to previous status
        record["status"] = serde_json::Value::String(previous_status.to_string());
        record["updated_at"] = serde_json::Value::Number(serde_json::Number::from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs(),
        ));

        // Remove stop reason from context
        if let Some(context) = record.get_mut("context").and_then(|c| c.as_object_mut()) {
            context.remove("stop_reason");
            context.remove("stopped_from_status");
        }

        // Save updated record
        if let Err(e) =
            tokio::fs::write(&path, serde_json::to_string_pretty(&record).unwrap()).await
        {
            return Json(serde_json::json!({ "error": format!("Failed to save record: {}", e) }));
        }

        // Broadcast WS event
        let _ = state.ws_broadcast.send(
            serde_json::json!({
                "type": "evolution_resumed",
                "id": evolution_id,
            })
            .to_string(),
        );

        return Json(serde_json::json!({
            "status": "resumed",
            "id": evolution_id,
            "message": "Evolution resumed successfully"
        }));
    }

    Json(serde_json::json!({ "error": "Evolution record not found" }))
}

/// POST /v1/evolution/:id/stop — stop an in-progress evolution
pub(super) async fn handle_evolution_stop(
    State(state): State<GatewayState>,
    AxumPath(evolution_id): AxumPath<String>,
) -> impl IntoResponse {
    // Try skill evolution records
    let records_dir = state.paths.workspace().join("evolution_records");
    let path = records_dir.join(format!("{}.json", evolution_id));

    if path.exists() {
        // Read the record to check status and get skill_name
        let record_data = match tokio::fs::read_to_string(&path).await {
            Ok(data) => data,
            Err(e) => {
                return Json(
                    serde_json::json!({ "error": format!("Failed to read record: {}", e) }),
                )
            }
        };

        let mut record: serde_json::Value = match serde_json::from_str(&record_data) {
            Ok(r) => r,
            Err(e) => {
                return Json(
                    serde_json::json!({ "error": format!("Failed to parse record: {}", e) }),
                )
            }
        };

        // Check if evolution is in progress
        let status = record.get("status").and_then(|s| s.as_str()).unwrap_or("");
        let in_progress_states = [
            "Triggered",
            "Generating",
            "Generated",
            "Auditing",
            "AuditPassed",
            "CompilePassed",
            "RollingOut",
        ];

        if !in_progress_states.contains(&status) {
            return Json(serde_json::json!({
                "error": format!("Evolution is not in progress (status: {})", status)
            }));
        }

        // Save current status before stopping so we can resume from it
        let current_status = status.to_string();

        // Update status to Stopped (not Failed, so it can be resumed)
        record["status"] = serde_json::Value::String("Stopped".to_string());
        record["updated_at"] = serde_json::Value::Number(serde_json::Number::from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_secs(),
        ));

        // Add stop reason and save previous status to context
        if let Some(context) = record.get_mut("context").and_then(|c| c.as_object_mut()) {
            context.insert(
                "stop_reason".to_string(),
                serde_json::Value::String("Manually stopped by user".to_string()),
            );
            context.insert(
                "stopped_from_status".to_string(),
                serde_json::Value::String(current_status),
            );
        }

        // Save updated record
        if let Err(e) =
            tokio::fs::write(&path, serde_json::to_string_pretty(&record).unwrap()).await
        {
            return Json(serde_json::json!({ "error": format!("Failed to save record: {}", e) }));
        }

        // Clean up in-memory EvolutionService state
        if let Some(skill_name) = record.get("skill_name").and_then(|s| s.as_str()) {
            let evo_guard = state.evolution_service.lock().await;
            let _ = evo_guard.delete_records_by_skill(skill_name).await;
        }

        // Broadcast WS event
        let _ = state.ws_broadcast.send(
            serde_json::json!({
                "type": "evolution_stopped",
                "id": evolution_id,
            })
            .to_string(),
        );

        return Json(serde_json::json!({
            "status": "stopped",
            "id": evolution_id,
            "message": "Evolution stopped successfully"
        }));
    }

    Json(serde_json::json!({ "error": "Evolution record not found" }))
}

/// DELETE /v1/evolution/:id — delete a single evolution record
pub(super) async fn handle_evolution_delete(
    State(state): State<GatewayState>,
    AxumPath(evolution_id): AxumPath<String>,
) -> impl IntoResponse {
    // Try skill evolution records first
    let records_dir = state.paths.workspace().join("evolution_records");
    let path = records_dir.join(format!("{}.json", evolution_id));
    if path.exists() {
        // Read skill_name before deleting so we can clean up EvolutionService state
        let skill_name = tokio::fs::read_to_string(&path)
            .await
            .ok()
            .and_then(|c| serde_json::from_str::<serde_json::Value>(&c).ok())
            .and_then(|v| {
                v.get("skill_name")
                    .and_then(|s| s.as_str())
                    .map(|s| s.to_string())
            });

        return match tokio::fs::remove_file(&path).await {
            Ok(_) => {
                // Clean up in-memory EvolutionService state so the skill can be re-triggered
                if let Some(ref sn) = skill_name {
                    let evo_guard = state.evolution_service.lock().await;
                    let _ = evo_guard.delete_records_by_skill(sn).await;
                }
                // Broadcast WS event for real-time UI refresh
                let _ = state.ws_broadcast.send(
                    serde_json::json!({
                        "type": "evolution_deleted",
                        "id": evolution_id,
                    })
                    .to_string(),
                );
                Json(serde_json::json!({ "status": "deleted", "id": evolution_id }))
            }
            Err(e) => Json(serde_json::json!({ "error": format!("{}", e) })),
        };
    }

    // Try tool evolution records
    let cap_records_dir = state.paths.workspace().join("tool_evolution_records");
    let cap_path = cap_records_dir.join(format!("{}.json", evolution_id));
    if cap_path.exists() {
        return match tokio::fs::remove_file(&cap_path).await {
            Ok(_) => {
                let _ = state.ws_broadcast.send(
                    serde_json::json!({
                        "type": "evolution_deleted",
                        "id": evolution_id,
                    })
                    .to_string(),
                );
                Json(serde_json::json!({ "status": "deleted", "id": evolution_id }))
            }
            Err(e) => Json(serde_json::json!({ "error": format!("{}", e) })),
        };
    }

    Json(serde_json::json!({ "error": "not_found" }))
}

/// POST /v1/evolution/test — test a completed skill with input
#[derive(Deserialize)]
pub(super) struct EvolutionTestRequest {
    skill_name: String,
    input: String,
}

pub(super) async fn handle_evolution_test(
    State(state): State<GatewayState>,
    Json(req): Json<EvolutionTestRequest>,
) -> impl IntoResponse {
    let catalog = match GatewaySkills::load(&state).await {
        Ok(catalog) => catalog,
        Err(error) => {
            return Json(serde_json::json!({"status": "failed", "error": error.to_string()}))
        }
    };
    if catalog.disabled.contains(&req.skill_name)
        || !catalog
            .manager
            .get(&req.skill_name)
            .is_some_and(|skill| skill.available)
    {
        return Json(serde_json::json!({
            "status": "failed",
            "error": format!("Skill '{}' is not available", req.skill_name),
        }));
    }

    let evaluation = &state.evaluation;
    let test_pool = match blockcell_providers::create_provider_pool(&evaluation.config) {
        Ok(p) => p,
        Err(e) => {
            return Json(serde_json::json!({
                "status": "failed",
                "error": format!("No LLM provider configured: {}", e),
            }));
        }
    };

    let tool_registry = evaluation.registry.evaluation_view();
    let mut runtime = match super::super::runtime_builder::RuntimeBuilder::from_registry(
        &evaluation.config,
        &state.paths,
        &test_pool,
        tool_registry,
    ) {
        Ok(r) => r,
        Err(e) => {
            return Json(serde_json::json!({
                "status": "failed",
                "error": format!("Failed to create test runtime: {}", e),
            }));
        }
    };

    if let Some(store) = state.memory_store.clone() {
        runtime.set_memory_store(store);
    }

    if let Err(e) = runtime.init_memory_file_store() {
        warn!(error = %e, "Failed to initialize file memory store");
    }

    let start = std::time::Instant::now();

    let inbound = InboundMessage {
        channel: "webui_test".to_string(),
        account_id: None,
        sender_id: "webui_test".to_string(),
        chat_id: format!("test_{}", chrono::Utc::now().timestamp_millis()),
        content: req.input.clone(),
        media: vec![],
        metadata: serde_json::json!({
            "skill_test": true,
            "skill_name": req.skill_name,
            "forced_skill_name": req.skill_name,
            "skill_run_mode": "test",
        }),
        timestamp_ms: chrono::Utc::now().timestamp_millis(),
    };

    match runtime.process_message(inbound).await {
        Ok(response) => Json(serde_json::json!({
            "status": "completed",
            "skill_name": req.skill_name,
            "result": response,
            "duration_ms": start.elapsed().as_millis() as u64,
            "dispatch": "skill_kernel",
        })),
        Err(e) => Json(serde_json::json!({
            "status": "failed",
            "skill_name": req.skill_name,
            "error": format!("{}", e),
        })),
    }
}

/// POST /v1/evolution/test-suggest — generate a test input suggestion for a skill via LLM
#[derive(Deserialize)]
pub(super) struct EvolutionTestSuggestRequest {
    skill_name: String,
}

pub(super) async fn handle_evolution_test_suggest(
    State(state): State<GatewayState>,
    Json(req): Json<EvolutionTestSuggestRequest>,
) -> impl IntoResponse {
    let catalog = match GatewaySkills::load(&state).await {
        Ok(catalog) => catalog,
        Err(error) => return Json(serde_json::json!({"error": error.to_string()})),
    };
    let Some(skill) = catalog.manager.get(&req.skill_name) else {
        return Json(serde_json::json!({
            "error": format!("Skill '{}' not found", req.skill_name),
        }));
    };

    let meta_yaml = serde_yaml::to_string(&skill.meta).unwrap_or_default();
    let skill_card = blockcell_skills::SkillManager::build_skill_card(skill);
    let prompt_bundle = skill
        .load_prompt_bundle()
        .or_else(|| skill.load_md())
        .unwrap_or_default();

    let mut context = format!(
        "Skill name: {}\nDescription: {}\nLayout: {}\nWhen to use: {}\nOutputs: {}\nAllowed tools: {}\nSupports local execution: {}\nLocal entrypoints: {}\n\n## meta.yaml\n{}\n\n## Prompt bundle\n{}",
        skill_card.name,
        skill_card.description,
        skill_card.execution_layout,
        skill_card.when_to_use,
        skill_card.outputs,
        if skill_card.allowed_tools.is_empty() {
            "(none)".to_string()
        } else {
            skill_card.allowed_tools.join(", ")
        },
        skill_card.supports_local_exec,
        if skill_card.local_exec_entrypoints.is_empty() {
            "(none)".to_string()
        } else {
            skill_card.local_exec_entrypoints.join(", ")
        },
        meta_yaml,
        prompt_bundle
    );
    if skill_card.supports_local_exec {
        context.push_str(
            "\n\n## Notes\nThis skill may execute local scripts through `exec_local`, but test input generation should still be based on the manual and the user-visible skill contract. The listed local entrypoints are the only relative paths that should be considered for local execution.",
        );
    }

    let system_prompt =
        "You are a test case generation assistant. Based on the provided skill description, generate a specific, ready-to-use test input.\n\
        Requirements:\n\
        1. Only output the test input text itself, no explanations, titles, or formatting\n\
        2. The test input should be natural language a user would actually say\n\
        3. Choose the most core functionality scenario of the skill\n\
        4. Input should be specific, including necessary parameters (e.g. city name, stock ticker)\n\
        5. Output in the same language as the skill description and SKILL.md manual"
            .to_string();

    let user_prompt = format!(
        "Based on the following skill information, generate an appropriate test input:\n\n{}\n\nOutput the test input text directly:",
        context
    );

    // Call LLM directly for a lightweight suggestion
    use blockcell_core::types::ChatMessage;

    let suggestion_pool = match blockcell_providers::create_provider_pool(&state.config) {
        Ok(p) => p,
        Err(e) => {
            return Json(serde_json::json!({
                "error": format!("No LLM provider configured: {}", e),
            }));
        }
    };

    let messages = vec![
        ChatMessage::system(&system_prompt),
        ChatMessage::user(&user_prompt),
    ];

    let chat_result = if let Some((pidx, p)) = suggestion_pool.acquire() {
        let r = p.chat(&messages, &[]).await;
        match &r {
            Ok(_) => suggestion_pool.report(pidx, blockcell_providers::CallResult::Success),
            Err(e) => suggestion_pool.report(
                pidx,
                blockcell_providers::ProviderPool::classify_error(&format!("{}", e)),
            ),
        }
        r
    } else {
        return Json(serde_json::json!({ "error": "No healthy provider available" }));
    };

    match chat_result {
        Ok(resp) => {
            let suggestion = resp.content.unwrap_or_default().trim().to_string();
            Json(serde_json::json!({
                "skill_name": req.skill_name,
                "suggestion": suggestion,
            }))
        }
        Err(e) => Json(serde_json::json!({
            "error": format!("Failed to generate suggestion: {}", e),
        })),
    }
}

/// GET /v1/evolution/versions/:skill — get version history for a skill
pub(super) async fn handle_evolution_versions(
    State(state): State<GatewayState>,
    AxumPath(skill_name): AxumPath<String>,
) -> impl IntoResponse {
    let catalog = match GatewaySkills::load(&state).await {
        Ok(catalog) => catalog,
        Err(error) => return Json(serde_json::json!({"error": error.to_string()})),
    };
    let Some(history_file) = catalog
        .manager
        .get(&skill_name)
        .map(|skill| skill.path.join("version_history.json"))
        .filter(|file| file.is_file() && !file.is_symlink())
    else {
        return Json(serde_json::json!({
            "skill_name": skill_name,
            "versions": [],
            "current_version": "v1",
        }));
    };

    match tokio::fs::read_to_string(&history_file).await {
        Ok(content) => match serde_json::from_str::<serde_json::Value>(&content) {
            Ok(history) => Json(history),
            Err(_) => Json(serde_json::json!({
                "skill_name": skill_name,
                "versions": [],
                "current_version": "v1",
            })),
        },
        Err(_) => Json(serde_json::json!({
            "skill_name": skill_name,
            "versions": [],
            "current_version": "v1",
        })),
    }
}

/// GET /v1/evolution/tool-versions/:id — get version history for an evolved tool
pub(super) async fn handle_evolution_tool_versions(
    State(state): State<GatewayState>,
    AxumPath(capability_id): AxumPath<String>,
) -> impl IntoResponse {
    let safe_id = capability_id.replace('.', "_");
    let history_file = state
        .paths
        .workspace()
        .join("tool_versions")
        .join(format!("{}_history.json", safe_id));

    if !history_file.exists() {
        return Json(serde_json::json!({
            "capability_id": capability_id,
            "versions": [],
            "current_version": "v0",
        }));
    }

    match tokio::fs::read_to_string(&history_file).await {
        Ok(content) => match serde_json::from_str::<serde_json::Value>(&content) {
            Ok(history) => Json(history),
            Err(_) => Json(serde_json::json!({
                "capability_id": capability_id,
                "versions": [],
                "current_version": "v0",
            })),
        },
        Err(_) => Json(serde_json::json!({
            "capability_id": capability_id,
            "versions": [],
            "current_version": "v0",
        })),
    }
}

/// GET /v1/evolution/summary — unified evolution summary across both systems
pub(super) async fn handle_evolution_summary(
    State(state): State<GatewayState>,
) -> impl IntoResponse {
    // Skill evolution records
    let skill_records_dir = state.paths.workspace().join("evolution_records");
    let mut skill_total = 0usize;
    let mut skill_active = 0usize;
    let mut skill_completed = 0usize;
    let mut skill_failed = 0usize;

    if let Ok(entries) = std::fs::read_dir(&skill_records_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("json") {
                skill_total += 1;
                if let Ok(content) = tokio::fs::read_to_string(&path).await {
                    if let Ok(record) = serde_json::from_str::<serde_json::Value>(&content) {
                        let status = record.get("status").and_then(|s| s.as_str()).unwrap_or("");
                        match status {
                            "Completed" | "Observing" | "Deployed" => skill_completed += 1,
                            "Failed" | "RolledBack" | "AuditFailed" | "CompileFailed"
                            | "DryRunFailed" | "TestFailed" => skill_failed += 1,
                            _ => skill_active += 1,
                        }
                    }
                }
            }
        }
    }

    // Tool evolution records
    let cap_records_dir = state.paths.workspace().join("tool_evolution_records");
    let mut cap_total = 0usize;
    let mut cap_active = 0usize;
    let mut cap_completed = 0usize;
    let mut cap_failed = 0usize;

    if let Ok(entries) = std::fs::read_dir(&cap_records_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("json") {
                cap_total += 1;
                if let Ok(content) = tokio::fs::read_to_string(&path).await {
                    if let Ok(record) = serde_json::from_str::<serde_json::Value>(&content) {
                        let status = record.get("status").and_then(|s| s.as_str()).unwrap_or("");
                        match status {
                            "Active" => cap_completed += 1,
                            // ValidationFailed / CompileFailed 是终态失败：不归到这里就会被
                            // 算成「进行中」，桌面上的统计卡会显示「进行 1 · 失败 0」。
                            "Failed" | "Blocked" | "ValidationFailed" | "CompileFailed" => {
                                cap_failed += 1
                            }
                            _ => cap_active += 1,
                        }
                    }
                }
            }
        }
    }

    // Count registered tools from registry
    let registered_tools = state.tool_registry.tool_names().len();

    // Count user skills
    let mut user_skills = 0usize;
    let mut builtin_skills = 0usize;
    if let Ok(entries) = std::fs::read_dir(state.paths.skills_dir()) {
        for entry in entries.flatten() {
            if entry.path().is_dir() {
                user_skills += 1;
            }
        }
    }
    if let Ok(entries) = std::fs::read_dir(state.paths.builtin_skills_dir()) {
        for entry in entries.flatten() {
            if entry.path().is_dir() {
                builtin_skills += 1;
            }
        }
    }

    Json(serde_json::json!({
        "skill_evolution": {
            "total": skill_total,
            "active": skill_active,
            "completed": skill_completed,
            "failed": skill_failed,
        },
        "tool_evolution": {
            "total": cap_total,
            "active": cap_active,
            "completed": cap_completed,
            "failed": cap_failed,
        },
        "inventory": {
            "user_skills": user_skills,
            "builtin_skills": builtin_skills,
            "registered_tools": registered_tools,
        },
    }))
}

/// GET /v1/stats — runtime statistics
pub(super) async fn handle_stats(State(state): State<GatewayState>) -> impl IntoResponse {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    let start = START.get_or_init(std::time::Instant::now);

    let (queued, running, completed, failed) = state.task_manager.summary().await;

    // Memory items count
    let memory_items: i64 = state
        .memory_store
        .as_ref()
        .and_then(|s| s.stats_json().ok())
        .and_then(|v| v.get("total_active").and_then(|n| n.as_i64()))
        .unwrap_or(0);

    // Active tasks = queued + running
    let active_tasks = queued + running;
    let (active_model, _, _) = active_model_and_provider(&state.config);
    let ghost_metrics = blockcell_learning::ghost_metrics_summary(&state.paths);

    Json(serde_json::json!({
        "uptime_secs": start.elapsed().as_secs(),
        "model": active_model,
        "memory_items": memory_items,
        "active_tasks": active_tasks,
        "tasks": {
            "queued": queued,
            "running": running,
            "completed": completed,
            "failed": failed,
        },
        "tools_count": state.tool_registry.tool_names().len(),
        "ghost": ghost_metrics,
    }))
}
