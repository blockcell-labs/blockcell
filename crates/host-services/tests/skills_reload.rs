//! Real filesystem regressions for the owned skill views exposed by host ports.
use blockcell_agent::context::SkillInvocationSource;
use blockcell_core::{Config, Paths};
use blockcell_host_services::skills::{context_builder, load_skill_manager};
use blockcell_runtime_api::skills::SkillCatalogHandle;
use serde_json::Value;
use std::collections::HashSet;
use std::fs;
use std::path::Path;
use std::sync::Arc;

fn write_skill(directory: &Path, description: &str, body: &str, tool: &str) {
    fs::create_dir_all(directory).unwrap();
    fs::write(
        directory.join("meta.yaml"),
        format!("name: reload_demo\ndescription: {description}\ntools: [{tool}]\n"),
    )
    .unwrap();
    fs::write(directory.join("SKILL.md"), body).unwrap();
}

fn snapshot(paths: &Paths) -> Value {
    serde_json::from_slice(
        &fs::read(paths.skills_dir().join(".skills_prompt_snapshot.json")).unwrap(),
    )
    .unwrap()
}

fn fixture() -> (tempfile::TempDir, Paths, Config) {
    let temp = tempfile::tempdir().unwrap();
    let paths = Paths::with_base(temp.path().join("base"));
    // Both discovery roots are explicit fixtures; never consult installed skills.
    fs::create_dir_all(paths.managed_builtin_skills_dir()).unwrap();
    fs::create_dir_all(paths.skills_dir()).unwrap();
    let mut config = Config::default();
    config.agents.ghost.learning.recall_enabled = Some(false);
    (temp, paths, config)
}

#[test]
fn real_catalog_reload_updates_metadata_bundles_and_snapshot_then_removes_deleted_skill() {
    let (_temp, paths, config) = fixture();
    // The metadata identity intentionally differs from the directory basename.
    let directory = paths.skills_dir().join("directory_alias");
    write_skill(
        &directory,
        "description before reload",
        "# Skill\n\nORIGINAL BODY\n",
        "read_file",
    );
    let catalog: SkillCatalogHandle = load_skill_manager(&paths, &config).unwrap().into();
    let sibling = catalog.clone();
    let before = catalog.get("reload_demo").unwrap();
    assert_eq!(before.meta.description, "description before reload");
    assert_eq!(before.meta.effective_tools(), vec!["read_file"]);
    assert!(before
        .load_prompt_bundle()
        .unwrap()
        .contains("ORIGINAL BODY"));
    assert_eq!(before.path, directory);
    let original_snapshot = snapshot(&paths);
    assert_eq!(original_snapshot["skills"].as_array().unwrap().len(), 1);
    assert_eq!(original_snapshot["skills"][0]["name"], "reload_demo");
    assert!(original_snapshot["skills"][0]["promptBundle"]
        .as_str()
        .unwrap()
        .contains("ORIGINAL BODY"));

    write_skill(
        &directory,
        "description after reload",
        "# Skill\n\nREPLACEMENT BODY WITH NEW INSTRUCTIONS\n",
        "write_file",
    );
    // Existing owned views stay valid snapshots until the implementation reloads.
    assert_eq!(
        sibling.get("reload_demo").unwrap().meta.description,
        "description before reload"
    );
    assert!(
        catalog.reload_skills(&paths).unwrap().is_empty(),
        "edits are not newly discovered skills"
    );
    let updated = sibling.get("reload_demo").unwrap();
    assert_eq!(updated.meta.description, "description after reload");
    assert_eq!(updated.meta.effective_tools(), vec!["write_file"]);
    assert_eq!(updated.card.allowed_tools, vec!["write_file"]);
    assert!(updated
        .load_prompt_bundle()
        .unwrap()
        .contains("REPLACEMENT BODY"));
    assert!(!updated
        .load_prompt_bundle()
        .unwrap()
        .contains("ORIGINAL BODY"));
    assert!(updated
        .load_summary_bundle()
        .unwrap()
        .contains("REPLACEMENT BODY"));
    let replaced_snapshot = snapshot(&paths);
    assert_eq!(
        replaced_snapshot["skills"][0]["description"],
        "description after reload"
    );
    assert_eq!(
        replaced_snapshot["skills"][0]["tools"],
        serde_json::json!(["write_file"])
    );
    assert!(replaced_snapshot["skills"][0]["promptBundle"]
        .as_str()
        .unwrap()
        .contains("REPLACEMENT BODY"));
    assert!(!replaced_snapshot.to_string().contains("ORIGINAL BODY"));

    fs::remove_dir_all(&directory).unwrap();
    assert!(sibling.reload_skills(&paths).unwrap().is_empty());
    for handle in [&catalog, &sibling, &sibling.clone()] {
        assert!(handle.get("reload_demo").is_none());
        assert!(handle.list_available().is_empty());
        assert!(handle.list_enabled_skill_cards(&HashSet::new()).is_empty());
    }
    assert!(snapshot(&paths)["skills"].as_array().unwrap().is_empty());
    // Keeping an old owned DTO cannot resurrect it in the shared backend.
    assert_eq!(before.meta.description, "description before reload");
    assert!(before
        .load_prompt_bundle()
        .unwrap()
        .contains("ORIGINAL BODY"));
    assert!(catalog.get(&before.name).is_none());
}

#[test]
fn canonical_directory_stays_bound_to_selected_view_across_same_name_reload() {
    let (_temp, paths, config) = fixture();
    let original = paths.skills_dir().join("original_directory");
    write_skill(
        &original,
        "original",
        "ORIGINAL SELECTED PROMPT",
        "read_file",
    );
    fs::write(original.join("SKILL.rhai"), "let selected = 1;").unwrap();
    let catalog: SkillCatalogHandle = load_skill_manager(&paths, &config).unwrap().into();
    let selected = catalog.get("reload_demo").unwrap();
    assert_eq!(
        catalog.read_rhai(&selected).as_deref(),
        Some("let selected = 1;")
    );

    // Deterministically interleave a reload between selection and path resolution.
    fs::rename(&original, paths.base.join("retired_directory")).unwrap();
    let replacement = paths.skills_dir().join("replacement_directory");
    write_skill(
        &replacement,
        "replacement",
        "REPLACEMENT PROMPT",
        "write_file",
    );
    fs::write(replacement.join("SKILL.rhai"), "let replacement = 2;").unwrap();
    catalog.reload_skills(&paths).unwrap();
    let current = catalog.get("reload_demo").unwrap();
    assert_eq!(current.path, replacement);
    assert_eq!(
        current.load_prompt_bundle().as_deref(),
        Some("REPLACEMENT PROMPT")
    );
    assert_eq!(
        selected.load_prompt_bundle().as_deref(),
        Some("ORIGINAL SELECTED PROMPT")
    );

    // An absent selected directory must fail, never silently retarget by name.
    assert!(catalog.canonical_skill_dir(&selected).is_err());
    assert!(catalog.read_rhai(&selected).is_none());
    assert_eq!(
        catalog.read_rhai(&current).as_deref(),
        Some("let replacement = 2;")
    );
    assert_eq!(
        catalog.canonical_skill_dir(&current).unwrap(),
        replacement.canonicalize().unwrap()
    );

    // Canonicalization uses the selected path alone and loads no skill assets.
    fs::create_dir(&original).unwrap();
    assert!(catalog.read_rhai(&selected).is_none());
    fs::write(original.join("SKILL.rhai"), "let selected = 3;").unwrap();
    assert_eq!(
        catalog.read_rhai(&selected).as_deref(),
        Some("let selected = 3;")
    );
    assert_eq!(
        catalog.read_rhai(&current).as_deref(),
        Some("let replacement = 2;")
    );
    assert_eq!(
        catalog.canonical_skill_dir(&selected).unwrap(),
        original.canonicalize().unwrap()
    );
    assert_eq!(catalog.get("reload_demo").unwrap().path, replacement);
}

#[test]
fn host_context_clone_resolves_reloaded_prompt_and_never_resurrects_deleted_view() {
    let (_temp, paths, config) = fixture();
    let directory = paths.skills_dir().join("context_directory");
    write_skill(
        &directory,
        "first metadata",
        "FIRST CONTEXT INSTRUCTIONS",
        "read_file",
    );
    let parent = context_builder(&paths, &config).unwrap();
    let mut sibling = parent.clone();
    let initial = parent
        .resolve_active_skill_by_name("reload_demo", &HashSet::new(), SkillInvocationSource::User)
        .unwrap();
    assert_eq!(initial.prompt_md, "FIRST CONTEXT INSTRUCTIONS");
    assert!(Arc::ptr_eq(
        parent.skill_manager().unwrap(),
        sibling.skill_manager().unwrap()
    ));
    sibling.reload_skills(); // Establish the original directory fingerprint.

    write_skill(
        &directory,
        "changed metadata",
        "UPDATED CONTEXT INSTRUCTIONS",
        "write_file",
    );
    assert!(sibling.reload_skills().is_empty());
    let descendant = parent.clone();
    for builder in [&parent, &sibling, &descendant] {
        let current = builder
            .resolve_active_skill_by_name(
                "reload_demo",
                &HashSet::new(),
                SkillInvocationSource::User,
            )
            .unwrap();
        assert_eq!(current.prompt_md, "UPDATED CONTEXT INSTRUCTIONS");
        assert_eq!(current.tools, vec!["write_file"]);
        assert_eq!(
            builder
                .skill_manager()
                .unwrap()
                .get("reload_demo")
                .unwrap()
                .meta
                .description,
            "changed metadata"
        );
    }
    assert!(snapshot(&paths)["skills"][0]["promptBundle"]
        .as_str()
        .unwrap()
        .contains("UPDATED CONTEXT"));

    fs::remove_dir_all(&directory).unwrap();
    assert!(sibling.reload_skills().is_empty());
    let after_deletion = descendant.clone();
    for builder in [&parent, &sibling, &descendant, &after_deletion] {
        assert!(builder
            .resolve_active_skill_by_name(
                "reload_demo",
                &HashSet::new(),
                SkillInvocationSource::User
            )
            .is_err());
        assert!(builder
            .skill_manager()
            .unwrap()
            .get("reload_demo")
            .is_none());
    }
    assert!(snapshot(&paths)["skills"].as_array().unwrap().is_empty());
    assert_eq!(initial.prompt_md, "FIRST CONTEXT INSTRUCTIONS");
    assert!(parent.skill_manager().unwrap().get(&initial.name).is_none());
}
