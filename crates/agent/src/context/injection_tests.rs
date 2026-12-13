use super::*;
use std::fs;

fn fixture_paths() -> Paths {
    Paths::with_base(std::env::temp_dir().join(format!(
        "blockcell-context-injection-{}",
        uuid::Uuid::new_v4()
    )))
}

fn write_skill(paths: &Paths, name: &str) {
    let skill_dir = paths.skills_dir().join(name);
    fs::create_dir_all(&skill_dir).expect("create skill directory");
    fs::write(
        skill_dir.join("meta.yaml"),
        format!("name: {name}\ndescription: injection fixture\n"),
    )
    .expect("write metadata");
    fs::write(skill_dir.join("SKILL.md"), "Injected skill instructions")
        .expect("write skill instructions");
}

#[test]
fn injected_manager_is_visible_without_loading_or_reconfiguring_it() {
    let source_paths = fixture_paths();
    write_skill(&source_paths, "injected_only");
    let mut manager = SkillManager::new();
    manager
        .load_from_paths(&source_paths)
        .expect("load fixture");

    let builder_paths = fixture_paths();
    write_skill(&builder_paths, "must_not_load");
    let builder =
        ContextBuilder::with_skill_manager(builder_paths.clone(), Config::default(), manager);

    let injected = builder.skill_manager().expect("injected manager");
    assert!(injected.get("injected_only").is_some());
    assert!(injected.get("must_not_load").is_none());
    assert!(injected.evolution_service().is_none());
    assert_eq!(fs::read_dir(builder_paths.skills_dir()).unwrap().count(), 1);
    let active = builder
        .resolve_active_skill_by_name(
            "injected_only",
            &HashSet::new(),
            SkillInvocationSource::User,
        )
        .expect("resolve injected skill");
    assert!(active.prompt_md.contains("Injected skill instructions"));

    fs::remove_dir_all(source_paths.skills_dir().parent().unwrap()).expect("remove source fixture");
    fs::remove_dir_all(builder_paths.skills_dir().parent().unwrap())
        .expect("remove builder fixture");
}

#[test]
fn injected_builder_clones_share_manager_updates_and_session_cache() {
    let paths = fixture_paths();
    write_skill(&paths, "shared_injected");
    let mut manager = SkillManager::new();
    manager.load_from_paths(&paths).expect("load fixture");
    let builder = ContextBuilder::with_skill_manager(fixture_paths(), Config::default(), manager);
    let mut sibling = builder.clone();
    assert!(sibling
        .skill_manager()
        .expect("cloned injected manager")
        .get("shared_injected")
        .is_some());
    sibling.set_skill_manager(SkillManager::new());
    let descendant = builder.clone();

    assert!(descendant
        .skill_manager()
        .expect("shared manager snapshot")
        .get("shared_injected")
        .is_none());
    assert!(Arc::ptr_eq(
        &builder.shared_skill_manager,
        &descendant.shared_skill_manager,
    ));
    assert!(Arc::ptr_eq(
        &builder.session_cache,
        &descendant.session_cache
    ));
    assert!(Arc::ptr_eq(
        &builder.skill_index_summary,
        &descendant.skill_index_summary,
    ));
    builder
        .session_cache
        .lock()
        .unwrap()
        .touch("shared-session");
    let cache = descendant.session_cache.lock().unwrap();
    assert_eq!(
        cache.recency.back().map(String::as_str),
        Some("shared-session"),
    );
    assert_eq!(cache.capacity, MAX_CACHED_SESSIONS);
    drop(cache);

    fs::remove_dir_all(paths.skills_dir().parent().unwrap()).expect("remove fixture");
}
