//! Agent-owned combination and registration policy for host-loaded definitions.
use crate::agent_types::{built_in_agent_types, AgentTypeRegistry};
use blockcell_runtime_api::agent_definition::AgentDefinitionCatalogHandle;
pub use blockcell_runtime_api::agent_definition::AgentLoadError;

pub struct AgentDefinitionLoader {
    catalog: AgentDefinitionCatalogHandle,
}

#[cfg(test)]
mod tests {
    use super::*;
    use blockcell_runtime_api::agent_definition::{
        AgentDefinitionCatalogOps, AgentSource, AgentTypeDefinition,
    };
    use std::sync::{Arc, Mutex};

    struct Catalog(Mutex<Vec<&'static str>>);
    impl AgentDefinitionCatalogOps for Catalog {
        fn load_user_definitions(&self) -> Vec<AgentTypeDefinition> {
            self.0.lock().unwrap().push("user");
            vec![AgentTypeDefinition {
                agent_type: "explore".into(),
                when_to_use: "user selection".into(),
                source: AgentSource::UserLevel,
                ..Default::default()
            }]
        }
        fn load_project_definitions(&self) -> Vec<AgentTypeDefinition> {
            self.0.lock().unwrap().push("project");
            vec![AgentTypeDefinition {
                agent_type: "explore".into(),
                when_to_use: "project selection".into(),
                source: AgentSource::ProjectLevel,
                tools: Some(vec!["read_file".into(), "agent".into()]),
                ..Default::default()
            }]
        }
    }

    #[test]
    fn injected_catalog_preserves_precedence_and_agent_registration_policy() {
        let catalog = Arc::new(Catalog(Mutex::new(Vec::new())));
        let registry = AgentDefinitionLoader::new(catalog.clone()).load_all();
        assert_eq!(*catalog.0.lock().unwrap(), vec!["user", "project"]);
        let selected = registry.get("explore").unwrap();
        assert_eq!(selected.when_to_use, "project selection");
        assert_eq!(selected.source, AgentSource::ProjectLevel);
        assert_eq!(selected.tools, Some(vec!["read_file".to_string()]));
        assert!(selected.disallowed_tools.contains(&"agent".to_string()));
        assert!(selected.disallowed_tools.contains(&"spawn".to_string()));
        assert!(registry.get("plan").is_some());
    }
}

impl AgentDefinitionLoader {
    pub fn new(catalog: AgentDefinitionCatalogHandle) -> Self {
        Self { catalog }
    }

    /// Preserve built-in → user → project precedence and registry safety policy.
    pub fn load_all(&self) -> AgentTypeRegistry {
        let mut registry = AgentTypeRegistry::new_empty();
        for definition in built_in_agent_types() {
            registry.register(definition);
        }
        for definition in self.catalog.load_user_definitions() {
            registry.register(definition);
        }
        for definition in self.catalog.load_project_definitions() {
            registry.register(definition);
        }
        registry
    }
}
