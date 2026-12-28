use blockcell_agent::AgentDefinitionLoader;
use blockcell_runtime_api::agent_definition::{AgentDefinitionCatalogHandle, AgentSource};
use blockcell_skills::agent_catalog::LocalAgentDefinitionCatalog;
use std::{fs, path::Path, sync::Arc};

fn definition(directory: &Path, file: &str, name: &str, description: &str) {
    fs::create_dir_all(directory).unwrap();
    fs::write(directory.join(file), format!("---\nname: {name}\ndescription: {description}\ntools: Read, Bash, agent\n---\nSELECTED BODY\n")).unwrap();
}

#[test]
fn selected_roots_preserve_real_user_project_priority_and_partial_success() {
    let temp = tempfile::tempdir().unwrap();
    let workspace = temp.path().join("selected-workspace");
    let project = temp.path().join("selected-project");
    let users = workspace.join("agents");
    let projects = project.join(".blockcell/agents");
    definition(&users, "explore.md", "explore", "user override");
    definition(&users, "user.md", "user-agent", "user only");
    fs::write(users.join("invalid.md"), "not frontmatter").unwrap();
    definition(&users, "ignored.txt", "ignored-agent", "not markdown");
    definition(&projects, "explore.md", "explore", "project override");
    let catalog: AgentDefinitionCatalogHandle = Arc::new(LocalAgentDefinitionCatalog::new(
        temp.path(),
        Some(&workspace),
        Some(&project),
    ));
    let registry = AgentDefinitionLoader::new(catalog).load_all();
    let selected = registry.get("explore").unwrap();
    assert_eq!(selected.when_to_use, "project override");
    assert_eq!(selected.source, AgentSource::ProjectLevel);
    assert_eq!(selected.base_dir.as_ref(), Some(&projects));
    assert_eq!(
        selected.tools.as_ref().unwrap(),
        &vec!["read_file".to_string(), "exec".to_string()]
    );
    assert!(selected.disallowed_tools.contains(&"agent".to_string()));
    assert!(selected.disallowed_tools.contains(&"spawn".to_string()));
    assert_eq!(
        registry.get("user-agent").unwrap().source,
        AgentSource::UserLevel
    );
    assert!(registry.get("plan").is_some());
    assert!(registry.get("ignored-agent").is_none());
    assert!(!temp.path().join("workspace/agents").exists());
}

#[test]
fn first_load_seeds_defaults_but_existing_directory_keeps_edits_and_deletions() {
    let temp = tempfile::tempdir().unwrap();
    let workspace = temp.path().join("selected-workspace");
    let catalog: AgentDefinitionCatalogHandle = Arc::new(LocalAgentDefinitionCatalog::new(
        temp.path(),
        Some(&workspace),
        None,
    ));
    let initial = AgentDefinitionLoader::new(catalog.clone()).load_all();
    assert!(initial.get("code-reviewer").is_some());
    assert!(initial.get("doc-writer").is_some());
    assert!(initial.get("test-runner").is_some());
    let users = workspace.join("agents");
    definition(
        &users,
        "code-reviewer.md",
        "code-reviewer",
        "user changed default",
    );
    fs::remove_file(users.join("doc-writer.md")).unwrap();
    let reloaded = AgentDefinitionLoader::new(catalog).load_all();
    assert_eq!(
        reloaded.get("code-reviewer").unwrap().when_to_use,
        "user changed default"
    );
    assert!(reloaded.get("doc-writer").is_none());
    assert!(!users.join("doc-writer.md").exists());
}
