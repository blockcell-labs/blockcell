use async_trait::async_trait;
use blockcell_core::{Error, Result};
use blockcell_storage::knowledge_graph::{self, validate_graph_name};
use serde_json::{json, Value};

use crate::{Tool, ToolContext, ToolSchema};

/// Lightweight knowledge graph tool backed by SQLite.
///
/// Stores entities (nodes) and relations (edges) in a local SQLite database.
/// Supports:
/// - Entity CRUD with types, properties, and tags
/// - Relation CRUD with types and properties
/// - Path queries (shortest path between entities)
/// - Subgraph extraction (neighborhood of an entity)
/// - Full-text search across entities
/// - Graph statistics
/// - Export to JSON/DOT/Mermaid formats
pub struct KnowledgeGraphTool;

#[async_trait]
impl Tool for KnowledgeGraphTool {
    fn schema(&self) -> ToolSchema {
        let mut props = serde_json::Map::new();
        props.insert("action".into(), json!({"type": "string", "description": "Action: add_entity|get_entity|update_entity|delete_entity|search_entities|add_relation|get_relations|delete_relation|find_path|subgraph|stats|export|query|merge_entity"}));
        props.insert("entity_id".into(), json!({"type": "string", "description": "(most actions) Entity identifier. Auto-generated if not provided for add_entity."}));
        props.insert("entity_type".into(), json!({"type": "string", "description": "(add_entity/search_entities) Entity type (e.g. 'person', 'concept', 'project', 'skill', 'book')"}));
        props.insert("name".into(), json!({"type": "string", "description": "(add_entity/update_entity) Entity display name"}));
        props.insert("properties".into(), json!({"type": "object", "description": "(add_entity/update_entity/add_relation) Key-value properties"}));
        props.insert("tags".into(), json!({"type": "array", "items": {"type": "string"}, "description": "(add_entity/update_entity) Tags for categorization"}));
        props.insert("source_id".into(), json!({"type": "string", "description": "(add_relation/get_relations) Source entity ID"}));
        props.insert("target_id".into(), json!({"type": "string", "description": "(add_relation/get_relations) Target entity ID"}));
        props.insert("relation_type".into(), json!({"type": "string", "description": "(add_relation/get_relations) Relation type (e.g. 'knows', 'depends_on', 'part_of', 'related_to')"}));
        props.insert(
            "relation_id".into(),
            json!({"type": "string", "description": "(delete_relation) Relation ID to delete"}),
        );
        props.insert("query".into(), json!({"type": "string", "description": "(search_entities/query) Search query or Cypher-like pattern"}));
        props.insert("depth".into(), json!({"type": "integer", "description": "(subgraph/find_path) Max traversal depth. Default: 2"}));
        props.insert("max_results".into(), json!({"type": "integer", "description": "(search_entities/query) Max results. Default: 50"}));
        props.insert("format".into(), json!({"type": "string", "enum": ["json", "dot", "mermaid"], "description": "(export/subgraph) Output format. Default: json"}));
        props.insert(
            "output_path".into(),
            json!({"type": "string", "description": "(export) Output file path"}),
        );
        props.insert("graph_name".into(), json!({"type": "string", "description": "Graph database name. Default: 'default'. Allows multiple separate graphs."}));
        props.insert("direction".into(), json!({"type": "string", "enum": ["outgoing", "incoming", "both"], "description": "(get_relations/subgraph) Relation direction filter. Default: both"}));
        props.insert("bidirectional".into(), json!({"type": "boolean", "description": "(add_relation) If true, creates relation in both directions. Default: false"}));

        ToolSchema {
            name: "knowledge_graph".to_string(),
            description: "SQLite-backed knowledge graph. You MUST provide `action`. entity actions: `add_entity` requires `entity_type` and `name`; `get_entity`|`delete_entity` require `entity_id`; `update_entity` requires `entity_id` plus fields to change; `search_entities`/`query` usually require `query`; `merge_entity` requires identifying entity fields. relation actions: `add_relation` requires `source_id`, `target_id`, and `relation_type`; `get_relations` usually requires `entity_id`; `delete_relation` requires `relation_id`. graph actions: `find_path` requires `source_id` and `target_id`; `subgraph` requires `entity_id`; `stats` needs no extra params; `export` optional `format`. Optional `graph_name` selects the graph database.".to_string(),
            parameters: json!({
                "type": "object",
                "properties": Value::Object(props),
                "required": ["action"]
            }),
        }
    }

    fn validate(&self, params: &Value) -> Result<()> {
        let action = params.get("action").and_then(|v| v.as_str()).unwrap_or("");
        let valid = [
            "add_entity",
            "get_entity",
            "update_entity",
            "delete_entity",
            "search_entities",
            "add_relation",
            "get_relations",
            "delete_relation",
            "find_path",
            "subgraph",
            "stats",
            "export",
            "query",
            "merge_entity",
        ];
        if !valid.contains(&action) {
            return Err(Error::Tool(format!(
                "Invalid action '{}'. Valid: {}",
                action,
                valid.join(", ")
            )));
        }
        if let Some(graph_name) = params.get("graph_name").and_then(|value| value.as_str()) {
            validate_graph_name(graph_name)?;
        }
        Ok(())
    }

    async fn execute(&self, ctx: ToolContext, params: Value) -> Result<Value> {
        blockcell_core::blocking::spawn_blocking(move || {
            let mut result = knowledge_graph::execute(&ctx.workspace, &params)?;
            if params["action"] == "export" {
                if let Some(path) = params["output_path"].as_str() {
                    let resolved = crate::expand_path(path, &ctx.workspace);
                    let content = result["content"]
                        .as_str()
                        .ok_or_else(|| Error::Tool("Missing graph export content".into()))?;
                    std::fs::write(&resolved, content)
                        .map_err(|err| Error::Tool(format!("Failed to write export: {err}")))?;
                    if let Some(fields) = result.as_object_mut() {
                        fields.remove("content");
                        fields.insert("status".into(), json!("exported"));
                        fields.insert("path".into(), json!(resolved));
                    }
                }
            }
            Ok(result)
        })
        .await
        .map_err(|e| Error::Tool(format!("knowledge_graph worker failed: {e}")))?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn make_tool() -> KnowledgeGraphTool {
        KnowledgeGraphTool
    }

    #[test]
    fn test_schema() {
        let tool = make_tool();
        let schema = tool.schema();
        assert_eq!(schema.name, "knowledge_graph");
        assert!(schema.parameters["properties"]["action"].is_object());
    }

    #[test]
    fn test_validate_valid() {
        let tool = make_tool();
        assert!(tool.validate(&json!({"action": "add_entity"})).is_ok());
        assert!(tool.validate(&json!({"action": "find_path"})).is_ok());
        assert!(tool.validate(&json!({"action": "export"})).is_ok());
    }

    #[test]
    fn test_validate_invalid() {
        let tool = make_tool();
        assert!(tool.validate(&json!({"action": "destroy"})).is_err());
    }

    #[test]
    fn test_validate_rejects_graph_name_path_traversal() {
        let tool = make_tool();
        let result = tool.validate(&json!({
            "action": "stats",
            "graph_name": "../../etc/x"
        }));

        assert!(result.is_err());
        assert!(result
            .unwrap_err()
            .to_string()
            .contains("invalid graph_name"));
    }

    #[test]
    fn test_validate_accepts_default_graph_name() {
        let tool = make_tool();
        assert!(tool
            .validate(&json!({"action": "stats", "graph_name": "default"}))
            .is_ok());
    }

    #[test]
    fn test_validate_all_actions() {
        let tool = make_tool();
        for action in &[
            "add_entity",
            "get_entity",
            "update_entity",
            "delete_entity",
            "search_entities",
            "add_relation",
            "get_relations",
            "delete_relation",
            "find_path",
            "subgraph",
            "stats",
            "export",
            "query",
            "merge_entity",
        ] {
            assert!(tool.validate(&json!({"action": action})).is_ok());
        }
    }
}
