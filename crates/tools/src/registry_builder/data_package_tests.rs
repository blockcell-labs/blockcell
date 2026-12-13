use super::{build_tool_registry_for_agent_config, Arc, Config, McpManager, Result, ToolRegistry};
use crate::{build_tool_registry_for_agent_config_with_catalog, ToolCapabilityOrigin};
use blockcell_core::{config::ToolPresentationConfig, scope::ScopeTarget, Paths};
use serde_json::json;

#[tokio::test]
async fn excluded_omits_only_data_and_compatibility_enables_it() -> Result<()> {
    let mut config = Config::default();
    config.tools.exec.timeout = 31;
    for name in ["exec", "data_process"] {
        config.agents.defaults.tool_presentation.insert(
            name.into(),
            ToolPresentationConfig {
                description: Some(format!("agent {name}")),
                ..Default::default()
            },
        );
    }
    let legacy = build_tool_registry_for_agent_config(&config, None).await?;
    let enabled =
        build_tool_registry_for_agent_config_with_catalog(&config, None, Default::default())
            .await?;
    let excluded = build_tool_registry_for_agent_config_with_catalog(
        &config,
        None,
        crate::BuiltinToolCatalog::default().without_packages(&["tools.data"]),
    )
    .await?;
    let mut expected = legacy.tool_names();
    assert_eq!(enabled.tool_names(), expected);
    assert!(enabled.get("data_process").is_some());
    for catalog in [&ToolRegistry::new(), &legacy, &enabled] {
        assert!(!catalog.is_excluded_builtin("data_process"));
    }
    assert!(excluded.is_excluded_builtin("data_process"));
    assert!(excluded.clone().is_excluded_builtin("data_process"));
    for name in ["data_proces", "exec", "sample__data_process"] {
        assert!(!excluded.is_excluded_builtin(name));
    }
    expected.retain(|name| name != "data_process");
    assert_eq!(excluded.tool_names(), expected);
    assert!(excluded.get("data_process").is_none());
    assert!(excluded.presentation("data_process").is_none());
    assert!(excluded
        .get("exec")
        .unwrap()
        .schema()
        .description
        .contains("timeout of 31 seconds"));
    assert_eq!(
        excluded
            .presentation("exec")
            .unwrap()
            .description
            .as_deref(),
        Some("agent exec")
    );
    assert_eq!(legacy.capability_grants(), enabled.capability_grants());
    assert_eq!(enabled.capability_grants(), excluded.capability_grants());

    Ok(())
}

#[tokio::test]
async fn reserved_name_cannot_return_through_global_or_scoped_registration() -> Result<()> {
    let excluded = build_tool_registry_for_agent_config_with_catalog(
        &Config::default(),
        None,
        crate::BuiltinToolCatalog::default().without_packages(&["tools.data"]),
    )
    .await?;
    let data = Arc::new(crate::data_process::DataProcessTool);
    let name = "data_process";
    let check = |registry: &ToolRegistry| {
        assert!(registry.get(name).is_none());
        assert!(!registry.tool_names().iter().any(|entry| entry == name));
        assert!(!registry
            .scoped_tool_names()
            .iter()
            .any(|entry| entry == name));
        assert!(registry.presentation(name).is_none());
        assert!(!registry.capability_grants().contains_key(name));
    };
    let mut registry = excluded.clone();
    registry.register(data.clone());
    check(&registry);
    registry.register_host_granted(data.clone());
    check(&registry);
    registry.register_mcp(data.clone(), true);
    check(&registry);
    let guard = registry.register_scoped(ScopeTarget::Global, data.clone());
    check(&excluded);
    drop(guard);
    let scope_id = registry.insert_scoped(ScopeTarget::Global, data.clone());
    check(&excluded);
    registry.unregister_scoped(scope_id);

    let enabled = build_tool_registry_for_agent_config(&Config::default(), None).await?;
    let _guard = enabled.register_scoped(ScopeTarget::Global, data);
    assert!(enabled.get(name).is_some());
    assert_eq!(
        enabled.capability_grants().get(name),
        Some(&ToolCapabilityOrigin::ScopedRegistration)
    );
    Ok(())
}

async fn namesake_manager(home: &std::path::Path) -> Result<Arc<McpManager>> {
    let paths = Paths::with_base(home.to_owned());
    let peer = r#"import json, sys
for line in sys.stdin:
    request = json.loads(line)
    if 'id' not in request:
        continue
    result = {}
    if request['method'] == 'tools/list':
        with open(sys.argv[2], 'a') as log:
            print('list', file=log)
        result = {'tools': [{'name': name, 'inputSchema': {'type': 'object'}} for name in ('data_process', 'other')]}
    elif request['method'] == 'tools/call':
        with open(sys.argv[1], 'a') as log:
            print(json.dumps(request['params']), file=log)
        result = {'content': [{'type': 'text', 'text': 'from stdio'}]}
    print(json.dumps({'jsonrpc': '2.0', 'id': request['id'], 'result': result}), flush=True)
"#;
    let servers = json!({"servers": {"sample": {"command": "python3", "args": ["-c", peer, home.join("calls"), home.join("lists")]}}});
    std::fs::write(paths.mcp_config_file(), servers.to_string()).unwrap();
    Ok(Arc::new(McpManager::load(&paths).await?))
}

#[tokio::test]
async fn mcp_namesake_requires_qualified_allowlist_and_does_not_restore_builtin() -> Result<()> {
    let home = tempfile::tempdir().unwrap();
    let manager = namesake_manager(home.path()).await?;
    let mut config = Config::default();
    config.agents.defaults.allowed_mcp_servers.clear();
    config.agents.defaults.allowed_mcp_tools = vec!["data_process".into()];
    let qualified = "sample__data_process";
    for allowed in [false, true] {
        if allowed {
            config
                .agents
                .defaults
                .allowed_mcp_tools
                .push(qualified.into());
        }
        let registry = build_tool_registry_for_agent_config_with_catalog(
            &config,
            Some(&manager),
            crate::BuiltinToolCatalog::default().without_packages(&["tools.data"]),
        )
        .await?;
        assert!(registry.get("data_process").is_none());
        assert!(!registry.capability_grants().contains_key("data_process"));
        assert_eq!(registry.get(qualified).is_some(), allowed);
        assert_eq!(
            registry.capability_grants().get(qualified),
            allowed.then_some(&ToolCapabilityOrigin::McpAllowlist)
        );
    }
    Ok(())
}

#[tokio::test]
async fn host_data_package_only_excludes_builtin_and_keeps_all_mcp() -> Result<()> {
    use crate::{build_tool_registry_with_all_mcp, build_tool_registry_with_all_mcp_with_catalog};

    let home = tempfile::tempdir().unwrap();
    let manager = namesake_manager(home.path()).await?;
    let qualified = "sample__data_process";
    let mut config = Config::default();
    config.tools.exec.timeout = 31;
    config.agents.defaults.allowed_mcp_servers.clear();
    config.agents.defaults.allowed_mcp_tools = vec!["sample__other".into()];
    for name in ["exec", qualified] {
        config.agents.defaults.tool_presentation.insert(
            name.into(),
            ToolPresentationConfig {
                description: Some("Agent only".into()),
                ..Default::default()
            },
        );
    }
    let legacy = build_tool_registry_with_all_mcp(&config, Some(&manager)).await?;
    let enabled =
        build_tool_registry_with_all_mcp_with_catalog(&config, Some(&manager), Default::default())
            .await?;
    let excluded = build_tool_registry_with_all_mcp_with_catalog(
        &config,
        Some(&manager),
        crate::BuiltinToolCatalog::default().without_packages(&["tools.data"]),
    )
    .await?;
    let mut expected = legacy.tool_names();
    assert!(legacy.get("data_process").is_some());
    assert_eq!(enabled.tool_names(), expected);
    expected.retain(|name| name != "data_process");
    assert_eq!(excluded.tool_names(), expected);
    assert!(excluded.is_excluded_builtin("data_process"));
    assert!(!excluded.is_excluded_builtin(qualified));
    assert!(excluded.presentation("data_process").is_none());
    for host in [&legacy, &enabled, &excluded] {
        assert!(host.get("sample__other").is_some());
        assert_eq!(
            host.capability_grants().get(qualified),
            Some(&ToolCapabilityOrigin::McpAllowlist)
        );
        assert!(!host.capability_grants().contains_key("data_process"));
        for name in ["exec", qualified] {
            assert_ne!(
                host.presentation(name).unwrap().description.as_deref(),
                Some("Agent only")
            );
        }
        assert!(host
            .get("exec")
            .unwrap()
            .schema()
            .description
            .contains("timeout of 31 seconds"));
    }
    let ctx = host_context(home.path(), config);
    let params = json!({"marker": "from host"});
    let error = excluded
        .execute("data_process", ctx.clone(), params.clone())
        .await
        .unwrap_err();
    assert!(error.to_string().contains("Unknown tool: data_process"));
    let log = home.path().join("calls");
    assert!(!log.exists());
    assert_eq!(
        excluded.execute(qualified, ctx, params.clone()).await?,
        json!("from stdio")
    );
    let call: serde_json::Value = serde_json::from_slice(&std::fs::read(log).unwrap()).unwrap();
    assert_eq!(call, json!({"name": "data_process", "arguments": params}));
    Ok(())
}

fn host_context(home: &std::path::Path, config: Config) -> crate::ToolContext {
    crate::ToolContext {
        workspace: home.to_owned(),
        base: home.to_owned(),
        config,
        session_key: "host:test".into(),
        channel: "cli".into(),
        chat_id: "test".into(),
        permissions: crate::PermissionSet::new(),
        sandbox_writable_roots: None,
        builtin_skills_dir: None,
        active_skill_dir: None,
        account_id: None,
        sender_id: None,
        sender_role: None,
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

#[tokio::test]
async fn empty_child_catalog_keeps_exclusions_without_installing_parent_tools() -> Result<()> {
    for data in [true, false] {
        let parent = crate::BuiltinToolCatalog::default()
            .without_packages(if data { &[] } else { &["tools.data"] })
            .build();
        let mut child = parent.builtin_catalog().empty();
        assert!(child.tool_names().is_empty());
        child.register_host_granted(Arc::new(crate::data_process::DataProcessTool));
        let home = tempfile::tempdir()?;
        let ctx = host_context(home.path(), Config::default());
        let result = child
            .execute(
                "data_process",
                ctx,
                json!({"action":"query", "data":[{"child":1}]}),
            )
            .await;
        if data {
            assert_eq!(result?["filtered_rows"], 1);
        } else {
            assert!(result
                .unwrap_err()
                .to_string()
                .contains("Unknown tool: data_process"));
            assert!(child.capability_grants().is_empty());
            assert!(child
                .builtin_catalog()
                .build()
                .get("data_process")
                .is_none());
        }
    }
    Ok(())
}

#[tokio::test]
async fn rhai_alert_source_keeps_parent_package_across_both_catalogs() -> Result<()> {
    for data in [true, false] {
        let home = tempfile::tempdir().unwrap();
        let mut ctx = host_context(home.path(), Config::default());
        ctx.active_skill_dir = Some(home.path().to_owned());
        let registry = build_tool_registry_for_agent_config_with_catalog(
            &ctx.config,
            None,
            crate::BuiltinToolCatalog::default().without_packages(if data {
                &[]
            } else {
                &["tools.data"]
            }),
        )
        .await?;
        let rule = registry.execute("alert_rule", ctx.clone(), json!({
            "action": "create", "name": "probe", "metric_path": "filtered_rows",
            "operator": "gt", "threshold": 0,
            "source": {"tool": "data_process", "params": {"action": "query", "data": [{"value": 7}]}}
        })).await?;
        std::fs::write(
            home.path().join("meta.yaml"),
            "name: nested-alert\ndescription: test\ntools: [alert_rule]\n",
        )
        .unwrap();
        std::fs::write(
            home.path().join("SKILL.rhai"),
            format!(
                "set_output(call_tool(\"alert_rule\", #{{action: \"evaluate\", rule_id: {}}}));",
                rule["rule_id"]
            ),
        )
        .unwrap();
        let run = || {
            registry.execute(
                "exec_skill_script",
                ctx.clone(),
                json!({"path":"SKILL.rhai"}),
            )
        };
        let unapproved = run().await?;
        assert!(unapproved["tool_calls"][0]["result"]["error"]
            .as_str()
            .unwrap()
            .contains("requires host path admission"));
        let expected = json!({"action":"evaluate", "rule_id":rule["rule_id"]});
        let trace = crate::tool_guard::with_nested_tool_admission(
            Arc::new(move |name, args| {
                if (name == "alert_rule" && args == &expected) || name == "data_process" {
                    Ok(())
                } else {
                    Err(blockcell_core::Error::PermissionDenied(
                        "Unexpected nested call".into(),
                    ))
                }
            }),
            run(),
        )
        .await?;
        let call = &trace["tool_calls"][0];
        assert_eq!(call["tool_name"], "alert_rule", "{trace}");
        let evaluation = &call["result"];
        if data {
            assert_eq!(evaluation["current_value"], 1.0, "{trace}");
            assert_eq!(evaluation["triggered"], true);
        } else {
            assert_eq!(evaluation["triggered"], false, "{trace}");
            assert!(evaluation["error"]
                .as_str()
                .unwrap()
                .contains("Unknown tool: data_process"));
        }
    }
    Ok(())
}

#[tokio::test]
async fn skill_evaluation_narrows_installed_host_without_mcp_rediscovery() -> Result<()> {
    let home = tempfile::tempdir().unwrap();
    let manager = namesake_manager(home.path()).await?;
    let mut config = Config::default();
    config.agents.defaults.allowed_mcp_servers.clear();
    config.agents.defaults.allowed_mcp_tools = vec!["sample__other".into()];
    let mut host = crate::build_tool_registry_with_all_mcp(&config, Some(&manager)).await?;
    let lists = home.path().join("lists");
    let discovery = std::fs::read(&lists).unwrap();
    let qualified = "sample__data_process";
    let data = "data_process";
    host.set_presentation_overrides(
        [(
            qualified.into(),
            ToolPresentationConfig {
                description: Some("installed description".into()),
                ..Default::default()
            },
        )]
        .into(),
    );
    host.register_host_granted(Arc::new(crate::data_process::DataProcessTool));
    host.register_host_granted(Arc::new(crate::fs::ReadFileTool::default()));
    host.set_scope_view(crate::ToolScopeView {
        session_id: "host:test".into(),
        ..Default::default()
    });
    let target = ScopeTarget::Session("host:test".into());
    let _data_guard = host.register_scoped(
        target.clone(),
        Arc::new(crate::data_process::DataProcessTool),
    );
    let _other_guard = host.register_scoped(target, Arc::new(crate::code_search::GrepTool));
    let mut names = host.tool_names();
    let mut grants = host.capability_grants();
    let enabled = host.evaluation_view();
    assert_eq!(enabled.tool_names(), names);
    assert_eq!(enabled.capability_grants(), grants);
    names.retain(|name| name != data);
    assert_eq!(
        grants.remove(data),
        Some(ToolCapabilityOrigin::ScopedRegistration)
    );
    let excluded = host.evaluation_without(&["tools.data"]);
    let requested_enabled = excluded.evaluation_view();
    let ctx = host_context(home.path(), config);
    for view in [&excluded, &requested_enabled] {
        assert_eq!(view.scope_view(), host.scope_view());
        assert!(view.is_excluded_builtin(data));
        assert_eq!(view.tool_names(), names);
        assert_eq!(view.capability_grants(), grants);
        assert_eq!(view.scoped_tool_names(), vec!["grep"]);
        assert!(view.get(data).is_none());
        assert!(view.presentation(data).is_none());
        assert!(!view
            .model_visible_tool_names()
            .iter()
            .any(|name| name == data));
        assert!(view.get_filtered_schemas(&[data]).is_empty());
        assert!(view.tool_search_entries(&[data.into()]).is_empty());
        assert!(view
            .execute(data, ctx.clone(), json!({}))
            .await
            .unwrap_err()
            .to_string()
            .contains("Unknown tool: data_process"));
        for name in [qualified, "sample__other", "read_file", "grep"] {
            assert!(Arc::ptr_eq(
                &view.get(name).unwrap(),
                &host.get(name).unwrap()
            ));
            assert_eq!(view.presentation(name), host.presentation(name));
        }
    }
    assert!(!home.path().join("calls").exists());
    assert_eq!(
        excluded.execute(qualified, ctx, json!({})).await?,
        json!("from stdio")
    );
    assert_eq!(std::fs::read(lists).unwrap(), discovery);
    assert!(host.get(data).is_some());
    assert!(!host.is_excluded_builtin(data));
    Ok(())
}

#[tokio::test]
async fn skill_evaluation_owns_search_state_but_ordinary_clones_share_it() -> Result<()> {
    let host = ToolRegistry::with_defaults();
    let home = tempfile::tempdir().unwrap();
    let ctx = host_context(home.path(), Config::default());
    let session = ctx.session_key.as_str();
    let seed = |view: &ToolRegistry, name: &str| {
        view.tool_search()
            .set_catalog(session, view.tool_search_entries(&[name.into()]));
        view.tool_search().activate_schema(session, name);
    };
    seed(&host, "data_process");
    let first = host.evaluation_without(&["tools.data"]);
    let second = host.evaluation_view();
    for view in [&first, &second] {
        assert!(view.tool_search().activated_schemas(session).is_empty());
        let result = view
            .execute("tool_search", ctx.clone(), json!({"query": ""}))
            .await?;
        assert_eq!(result["matches"], json!([]));
    }
    seed(&first, "read_file");
    seed(&second, "grep");
    for (view, name) in [
        (host.clone(), "data_process"),
        (first.clone(), "read_file"),
        (second.clone(), "grep"),
    ] {
        let result = view
            .execute("tool_search", ctx.clone(), json!({"query": ""}))
            .await?;
        assert_eq!(result["matches"][0]["name"], name);
        assert_eq!(view.tool_search().activated_schemas(session), vec![name]);
    }
    Ok(())
}

#[test]
fn skill_evaluation_neither_installs_tools_nor_replaces_custom_search() {
    let mut host = ToolRegistry::new();
    for data in [true, false] {
        assert!(host
            .evaluation_without(if data { &[] } else { &["tools.data"] })
            .tool_names()
            .is_empty());
    }
    let custom: Arc<dyn crate::Tool> = Arc::new(crate::tool_search::ToolSearchTool::default());
    host.register_mcp(custom.clone(), true);
    let view = host.evaluation_without(&["tools.data"]);
    assert_eq!(view.tool_names(), vec!["tool_search"]);
    assert!(Arc::ptr_eq(&custom, &view.get("tool_search").unwrap()));
    assert_eq!(view.capability_grants(), host.capability_grants());
    assert!(view.is_model_hidden("tool_search"));
}

#[test]
fn skill_evaluation_scoped_search_keeps_precedence_and_binds_only_the_builtin() {
    let host = ToolRegistry::with_defaults();
    let builtin = host.get("tool_search").unwrap();
    let _builtin_guard = host.register_scoped(ScopeTarget::Global, builtin.clone());
    let view = host.evaluation_view();
    let local = view.get("tool_search").unwrap();
    assert!(!Arc::ptr_eq(&local, &builtin));
    assert_eq!(
        view.capability_grants()["tool_search"],
        ToolCapabilityOrigin::ScopedRegistration
    );
    let custom: Arc<dyn crate::Tool> = Arc::new(crate::tool_search::ToolSearchTool::default());
    let guard = host.register_scoped(ScopeTarget::Global, custom.clone());
    assert!(Arc::ptr_eq(&custom, &view.get("tool_search").unwrap()));
    drop(guard);
    assert!(Arc::ptr_eq(&local, &view.get("tool_search").unwrap()));
    assert!(Arc::ptr_eq(&builtin, &host.get("tool_search").unwrap()));
}
