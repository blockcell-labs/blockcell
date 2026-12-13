use super::*;
use blockcell_runtime_api::host_resources::{HostResourcesOps, PromptDocument};

struct SelectedResources;
#[async_trait::async_trait]
impl HostResourcesOps for SelectedResources {
    fn path_policy(&self) -> blockcell_core::path_policy::PathPolicy {
        blockcell_core::path_policy::PathPolicy::safe_default()
    }
    fn tool_policy(&self) -> blockcell_core::tool_policy::ToolPolicy {
        Default::default()
    }
    fn prompt_document(&self, document: PromptDocument) -> std::io::Result<Option<String>> {
        Ok(Some(
            match document {
                PromptDocument::Agents => "selected-agent-rules",
                PromptDocument::Soul => "selected-soul-rules",
            }
            .into(),
        ))
    }
    fn media_bytes(&self, _: &Path) -> std::io::Result<Vec<u8>> {
        Ok(b"selected-image-bytes".to_vec())
    }
    async fn select_image(&self, _: &[ChatMessage]) -> Option<String> {
        None
    }
}

#[test]
fn selected_resources_supply_prompt_documents_and_image_bytes_without_local_fallback() {
    let fixture = tempfile::tempdir().unwrap();
    let paths = Paths::with_base(fixture.path().to_path_buf());
    paths.ensure_dirs().unwrap();
    std::fs::write(paths.agents_md(), "local-agent-decoy").unwrap();
    std::fs::write(paths.soul_md(), "local-soul-decoy").unwrap();
    let builder = ContextBuilder::new(paths, Config::default())
        .with_host_resources(Arc::new(SelectedResources));
    let prompt = builder.build_system_prompt();
    assert!(prompt.contains("selected-agent-rules"));
    assert!(prompt.contains("selected-soul-rules"));
    assert!(!prompt.contains("local-agent-decoy"));
    assert!(!prompt.contains("local-soul-decoy"));
    let media = vec!["virtual-image.png".to_string()];
    let messages = history::build_turn_messages(
        "system",
        &[],
        "question",
        &media,
        false,
        Some(&SelectedResources),
        String::new,
    );
    use base64::Engine;
    let encoded = base64::engine::general_purpose::STANDARD.encode(b"selected-image-bytes");
    assert!(serde_json::to_string(&messages).unwrap().contains(&encoded));
}
