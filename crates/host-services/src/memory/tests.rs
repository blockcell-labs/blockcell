use super::*;

#[test]
fn vector_uri_resolves_only_relative_paths_under_memory_dir() {
    let paths = Paths::with_base("/tmp/blockcell-test".into());
    let mut config = Config::default();
    for (uri, expected) in [
        (None, "/tmp/blockcell-test/workspace/memory/vectors.rabitq"),
        (
            Some(" rabitq/index "),
            "/tmp/blockcell-test/workspace/memory/rabitq/index",
        ),
        (Some("/tmp/index"), "/tmp/index"),
        (Some("remote://index"), "remote://index"),
    ] {
        config.memory.vector.uri = uri.map(str::to_owned);
        assert_eq!(vector_target(&paths, &config).0, expected);
    }
}

fn unexpected_embedder(_: &Config) -> Result<Option<Arc<dyn Embedder>>> {
    panic!("embedder must not be initialized")
}

#[test]
fn named_vectors_preserve_relative_locations_and_default_shared_data() {
    let root = Paths::with_base("/tmp/agents/not-an-agent".into());
    let named = root.for_agent("ops");
    let mut config = Config::default();
    config.memory.vector.table = "  custom_table  ".into();
    for (uri, relative) in [(None, "vectors.rabitq"), (Some("nested/db"), "nested/db")] {
        config.memory.vector.uri = uri.map(str::to_owned);
        let (location, table) = vector_target(&named, &config);
        assert_eq!(Path::new(&location), named.memory_dir().join(relative));
        assert_eq!(table, "custom_table");
    }
    config.memory.vector.uri = Some("remote://host/vectors?mode=shared#db".into());
    config.memory.vector.index_backend = "remote".into();
    let legacy = vector_target(&root, &config);
    assert_eq!(legacy.0, "remote://host/vectors?mode=shared#db");
    assert_eq!(legacy.1, "custom_table");
    assert_eq!(vector_target(&root.for_agent("default"), &config), legacy);
    let mut tables = std::collections::HashSet::from([legacy.1]);
    for id in ["ops", "Ops", "op-s", "op.s", "../../ops", "运维"] {
        let (uri, table) = vector_target(&root.for_agent(id), &config);
        assert_eq!(uri, legacy.0);
        assert!(table
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_'));
        assert!(tables.insert(table.to_ascii_lowercase()));
        assert_eq!(vector_target(&root.for_agent(id), &config), (uri, table));
    }
    let first = vector_target(&named, &config);
    config.memory.vector.table = "other".into();
    assert_ne!(vector_target(&named, &config), first);
}

#[test]
fn builtin_file_backend_separates_scheme_uri_sidecars() {
    let root = Paths::with_base("/tmp/root".into());
    let mut config = Config::default();
    config.memory.vector.uri = Some("file:///tmp/index.rabitq".into());
    let (legacy, _) = vector_target(&root, &config);
    let (first, first_table) = vector_target(&root.for_agent("ops"), &config);
    let (second, second_table) = vector_target(&root.for_agent("sales"), &config);
    assert_eq!(legacy, "file:///tmp/index.rabitq");
    assert_ne!(first, legacy);
    assert_ne!(first, second);
    assert_ne!(first_table, second_table);
    assert_ne!(
        Path::new(&first).with_extension("sqlite"),
        Path::new(&second).with_extension("sqlite")
    );
}

#[test]
fn absolute_vector_files_and_directories_isolate_rows_and_index_after_reopen() -> Result<()> {
    use blockcell_storage::vector::VectorMeta;

    let directory = tempfile::tempdir()?;
    let root = Paths::with_base(directory.path().join("root"));
    let meta = VectorMeta {
        scope: "workspace".into(),
        item_type: "fact".into(),
        tags: Vec::new(),
        session_key: None,
    };
    let shared = directory.path().join("shared.dir");
    std::fs::create_dir(&shared)?;
    for target in [shared, directory.path().join("shared.rabitq")] {
        let mut config = Config::default();
        config.memory.vector.uri = Some(target.to_string_lossy().into_owned());
        config.memory.vector.table = " ".into();
        let open = |id: &str| -> Result<_> {
            let paths = root.for_agent(id);
            let runtime = build_vector_runtime(
                &paths,
                &config,
                |_| Ok(Some(Arc::new(TestEmbedder))),
                open_rabitq,
            )?;
            Ok(runtime.unwrap())
        };
        let legacy = RabitqIndex::open_or_create(target.to_str().unwrap(), "memory_vectors")?;
        legacy.upsert("legacy", &[1.0], &meta)?;
        drop(legacy);
        let default = open("default")?;
        let first = open("../../ops")?;
        let second = open("ops")?;
        let first_stats = first.index.stats()?;
        assert_eq!(first_stats["vectors"], 0);
        assert_ne!(
            first_stats["index_path"],
            default.index.stats()?["index_path"]
        );
        assert_ne!(
            first_stats["index_path"],
            second.index.stats()?["index_path"]
        );
        let path = Path::new(first_stats["index_path"].as_str().unwrap());
        assert!(path.starts_with(directory.path()));
        assert!(!path
            .components()
            .any(|part| part == std::path::Component::ParentDir));
        first.index.upsert("first", &[1.0], &meta)?;
        second.index.upsert("second", &[1.0], &meta)?;
        drop((first, second, default));
        let first = open("../../ops")?;
        assert_eq!(first.index.search(&[1.0], 5, None)?[0].id, "first");
        first.index.reset()?;
        for (agent, expected) in [("ops", "second"), ("default", "legacy")] {
            let hits = open(agent)?.index.search(&[1.0], 5, None)?;
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].id, expected);
        }
    }
    Ok(())
}

#[test]
fn legacy_config_selects_builtin_backends() -> Result<()> {
    let mut config = Config::default();
    config.memory = serde_json::from_str(r#"{"vector":{"provider":"custom"}}"#)?;
    assert_eq!(config.memory.store_backend, "sqlite");
    assert_eq!(config.memory.vector.index_backend, "rabitq");
    assert_eq!(config.memory.vector.embedding_backend, "openai-compatible");
    validate_memory_backends(&config)
}

#[test]
fn unknown_ids_fail_before_initialization_even_when_disabled() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let paths = Paths::with_base(directory.path().to_owned());
    for (field, json) in [
        ("memory.storeBackend", r#"{"storeBackend":"missing"}"#),
        (
            "memory.vector.indexBackend",
            r#"{"vector":{"enabled":true,"indexBackend":"missing"}}"#,
        ),
        (
            "memory.vector.embeddingBackend",
            r#"{"vector":{"embeddingBackend":"missing"}}"#,
        ),
    ] {
        let mut config = Config::default();
        config.memory = serde_json::from_str(json)?;
        let error = validate_memory_backends(&config).unwrap_err().to_string();
        assert!(error.contains(field) && error.contains("missing"));
        assert!(MemoryBackendRegistry::default()
            .open(&paths, &config, unexpected_embedder)
            .is_err());
    }
    assert!(!paths.memory_dir().join("memory.db").exists());
    Ok(())
}

#[test]
fn disabled_vectors_skip_factories_and_plain_open_skips_migration() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let paths = Paths::with_base(directory.path().to_owned());
    std::fs::create_dir_all(paths.memory_dir())?;
    std::fs::write(paths.memory_dir().join("2026-07-23.md"), "not migrated")?;
    let mut registry = MemoryBackendRegistry::default();
    registry.register_index("unused", |_, _| panic!("index must not be opened"))?;
    let mut config = Config::default();
    config.memory.vector.index_backend = "unused".into();
    let store = registry.open(&paths, &config, unexpected_embedder)?;
    assert_eq!(store.stats()?["total_active"], 0);
    Ok(())
}

struct TestEmbedder;

impl Embedder for TestEmbedder {
    fn model_id(&self) -> &str {
        "test"
    }
    fn dimensions(&self) -> usize {
        1
    }
    fn embed_query(&self, _: &str) -> blockcell_core::Result<Vec<f32>> {
        Ok(vec![1.0])
    }
    fn embed_document(&self, _: &str) -> blockcell_core::Result<Vec<f32>> {
        Ok(vec![1.0])
    }
}

#[test]
fn builtin_index_uses_host_embedder_and_skips_absent_embedding() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let paths = Paths::with_base(directory.path().to_owned());
    let registry = MemoryBackendRegistry::default();
    let mut config = Config::default();
    config.memory.vector.enabled = true;
    let store = registry.open(&paths, &config, |_| Ok(Some(Arc::new(TestEmbedder))))?;
    assert_eq!(store.stats()?["vector"]["enabled"], true);
    drop(store);

    let mut registry = registry;
    registry.register_index("unused", |_, _| panic!("index must not be opened"))?;
    config.memory.vector.index_backend = "unused".into();
    let store = registry.open(&paths, &config, |_| Ok(None))?;
    assert_eq!(store.stats()?["vector"]["enabled"], false);
    Ok(())
}

#[test]
fn injected_factories_receive_resolved_options_and_fallback_only_on_vector_errors() -> Result<()> {
    let directory = tempfile::tempdir()?;
    let paths = Paths::with_base(directory.path().to_owned());
    let mut registry = MemoryBackendRegistry::default();
    registry.register_store("alternate", |paths, _, options| {
        assert_eq!(options.vector.unwrap().embedder.model_id(), "test");
        Ok(MemoryStore::open(&paths.memory_dir().join("alternate.db"))?)
    })?;
    registry.register_embedding("test", |_| Ok(Some(Arc::new(TestEmbedder))))?;
    registry.register_index("test", |uri, table| {
        assert!(Path::new(uri).ends_with("memory/relative"));
        assert_eq!(table, "memory_vectors");
        Ok(Arc::new(RabitqIndex::open_or_create(uri, table)?))
    })?;
    let mut config = Config::default();
    config.memory = serde_json::from_str(
        r#"{
        "storeBackend":"alternate",
        "vector":{"enabled":true,"embeddingBackend":"test","indexBackend":"test",
                  "uri":"relative","table":"  "}
    }"#,
    )?;
    assert!(validate_memory_backends(&config).is_err());
    registry.validate(&config)?;
    registry.open(&paths, &config, unexpected_embedder)?;
    assert!(paths.memory_dir().join("alternate.db").exists());

    registry.register_index("offline", |_, _| anyhow::bail!("offline"))?;
    registry.register_embedding("offline", |_| anyhow::bail!("offline"))?;
    config.memory.store_backend = "sqlite".into();
    config.memory.vector.index_backend = "offline".into();
    for id in ["test", "offline"] {
        config.memory.vector.embedding_backend = id.into();
        let store = registry.open(&paths, &config, unexpected_embedder)?;
        assert_eq!(store.stats()?["vector"]["enabled"], false);
    }
    registry.register_store("broken", |_, _, _| anyhow::bail!("broken"))?;
    config.memory.store_backend = "broken".into();
    assert!(registry.open(&paths, &config, unexpected_embedder).is_err());
    Ok(())
}

#[test]
fn registrations_cannot_shadow_existing_ids() -> Result<()> {
    let mut registry = MemoryBackendRegistry::default();
    registry.register_embedding("test", unexpected_embedder)?;
    for id in ["test", "openai-compatible", " "] {
        assert!(registry
            .register_embedding(id, unexpected_embedder)
            .is_err());
    }
    Ok(())
}
