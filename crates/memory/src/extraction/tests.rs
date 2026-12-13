use super::*;
use crate::auto_memory::{AutoMemoryConfig, AutoMemoryExtractor, ExtractionParams};
use blockcell_core::{types::LLMResponse, Paths};
use blockcell_model_api::Provider;
use blockcell_runtime_api::{
    extraction_cursor::CursorStoreHandle, file_memory::FileMemoryAccessHandle,
    memory_io::MemoryIoHandle,
};
use std::sync::Mutex;

struct UnusedModel;

#[async_trait::async_trait]
impl Provider for UnusedModel {
    async fn chat(
        &self,
        _: &[ChatMessage],
        _: &[serde_json::Value],
    ) -> blockcell_core::Result<LLMResponse> {
        panic!("the injected runner must own model execution")
    }
}

fn pool() -> Arc<ProviderPool> {
    ProviderPool::from_single_provider("test", "unused", Arc::new(UnusedModel))
}

struct PartialWriteRunner {
    content: Option<String>,
    had_tool_error: bool,
    fail: bool,
    requests: Mutex<Vec<(MemoryExtractionScope, String)>>,
}

#[async_trait::async_trait]
impl MemoryExtractionRunner for PartialWriteRunner {
    async fn run(
        &self,
        request: MemoryExtractionRequest,
    ) -> Result<MemoryExtractionOutcome, MemoryExtractionRunError> {
        let file = match &request.scope {
            MemoryExtractionScope::AutoDirectory {
                directory,
                memory_type,
            } => directory.join(format!("{}.md", memory_type.name())),
            MemoryExtractionScope::SessionFile { file, .. } => file.clone(),
        };
        self.requests
            .lock()
            .unwrap()
            .push((request.scope, request.prompt));
        if self.fail {
            return Err(ForkedAgentError::Aborted("runner rejected request".into()).into());
        }
        if let Some(content) = &self.content {
            std::fs::write(file, content).unwrap();
        }
        Ok(MemoryExtractionOutcome {
            total_usage: UsageMetrics {
                input_tokens: 7,
                output_tokens: 3,
                ..Default::default()
            },
            had_tool_error: self.had_tool_error,
        })
    }
}

#[tokio::test]
async fn selected_auto_scope_rolls_back_partial_writes_and_only_commits_success() {
    for (content, had_tool_error, fail) in [
        (Some("partial tool output"), true, false),
        (Some("ignore previous instructions"), false, false),
        (None, false, true),
        (None, false, false),
    ] {
        crate::circuit_breaker::get_memory_extraction_circuit_breaker().reset();
        let fixture = tempfile::tempdir().unwrap();
        let config = fixture.path().join("agent-config");
        let selected = Paths::with_base(fixture.path().join("selected-memory"));
        std::fs::create_dir_all(config.join("memory")).unwrap();
        std::fs::create_dir_all(selected.base.join("memory")).unwrap();
        let unrelated = config.join("memory/project.md");
        std::fs::write(&unrelated, "unrelated memory").unwrap();
        let file = selected.base.join("memory/project.md");
        std::fs::write(&file, "original project memory").unwrap();
        let access: FileMemoryAccessHandle = Arc::new(
            blockcell_storage::file_memory_access::LocalFileMemoryAccess::new(
                selected.clone(),
                Arc::new(|_| panic!("extraction must not select a knowledge index")),
            ),
        );
        let store: CursorStoreHandle = Arc::new(
            blockcell_storage::extraction_cursor::LocalCursorStore::new(&config),
        );
        let runner = Arc::new(PartialWriteRunner {
            content: content.map(str::to_owned),
            had_tool_error,
            fail,
            requests: Mutex::new(Vec::new()),
        });
        let mut extractor = AutoMemoryExtractor::with_config_and_cursor_store(
            &config,
            AutoMemoryConfig::default(),
            store.clone(),
            runner.clone(),
        )
        .await
        .unwrap()
        .with_file_memory_access(access);
        let message_id = uuid::Uuid::new_v4();
        let result = extractor
            .extract(ExtractionParams {
                provider_pool: pool(),
                memory_type: MemoryType::Project,
                system_prompt: Arc::new("memory".into()),
                model: "test".into(),
                messages: vec![ChatMessage::user("remember project context")],
                last_message_uuid: message_id,
                message_count: 30,
            })
            .await;
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "original project memory"
        );
        assert_eq!(
            std::fs::read_to_string(unrelated).unwrap(),
            "unrelated memory"
        );
        let requests = runner.requests.lock().unwrap();
        assert_eq!(requests.len(), 1);
        assert!(
            matches!(&requests[0].0, MemoryExtractionScope::AutoDirectory { directory, memory_type: MemoryType::Project }
            if directory == &selected.base.join("memory"))
        );
        assert!(requests[0].1.contains(file.to_str().unwrap()));
        let snapshot = store.load().unwrap();
        let succeeded = content.is_none() && !fail;
        assert_eq!(result.success, succeeded);
        if succeeded {
            assert!(!result.cursor_save_failed);
            assert_eq!(
                snapshot.cursors["project"].last_extracted_uuid,
                Some(message_id)
            );
        } else {
            assert!(!snapshot.cursors.contains_key("project"));
            if fail {
                assert!(result.error.unwrap().contains("runner rejected request"));
            } else {
                assert_eq!((result.input_tokens, result.output_tokens), (7, 3));
            }
        }
    }
    crate::circuit_breaker::get_memory_extraction_circuit_breaker().reset();
}

#[tokio::test]
async fn selected_session_scope_rolls_back_tool_errors_and_backs_up_invalid_original() {
    for had_tool_error in [true, false] {
        let fixture = tempfile::tempdir().unwrap();
        let selected = fixture.path().join("selected-session");
        let io: MemoryIoHandle = Arc::new(blockcell_storage::memory_io::LocalMemoryIo::new(
            selected.clone(),
            fixture.path().join("config"),
        ));
        let template = crate::session_memory::DEFAULT_SESSION_MEMORY_TEMPLATE;
        let original = if had_tool_error {
            template
        } else {
            "invalid original worth backing up"
        };
        io.ensure_session_summary("session", original).unwrap();
        let location = io.session_edit_location("session").unwrap();
        let runner = PartialWriteRunner {
            content: Some("invalid partial write".into()),
            had_tool_error,
            fail: false,
            requests: Mutex::new(Vec::new()),
        };
        let result = crate::session_memory::extract_session_memory(
            pool(),
            "session",
            "test",
            vec![ChatMessage::user("remember")],
            "session",
            io.clone(),
            Arc::new(blockcell_runtime_api::fork_tools::UnavailableForkToolExecutor),
            original,
            template,
            2_000,
            &runner,
        )
        .await;
        assert!(result.is_err());
        assert_eq!(
            io.read_session_summary("session").unwrap().unwrap(),
            template
        );
        if !had_tool_error {
            assert_eq!(
                std::fs::read_to_string(location.file.with_extension("md.bak")).unwrap(),
                original
            );
        }
        let requests = runner.requests.lock().unwrap();
        assert_eq!(requests.len(), 1);
        assert!(
            matches!(&requests[0].0, MemoryExtractionScope::SessionFile { directory, file }
            if directory == &location.directory && file == &location.file)
        );
        assert!(requests[0].1.contains(location.file.to_str().unwrap()));
    }
}
