use super::*;
use crate::commands::plugin_plan::Selection;
use blockcell_core::types::{ChatMessage, LLMResponse, ToolCallRequest};
use blockcell_dream::DreamState;
use blockcell_providers::{Provider, ProviderPoolEntry};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

const ROOT_SIGNAL: &str = "ROOT_SESSION_SIGNAL_19";
const ROOT_MEMORY: &str = "ROOT_EXISTING_MEMORY_19";
const OUTPUT: &str = "# Consolidated\nROOT_SESSION_SIGNAL_19\nROOT_EXISTING_MEMORY_19\n";
const BOUND: Duration = Duration::from_secs(10);

struct DreamModel {
    calls: AtomicUsize,
    requests: mpsc::UnboundedSender<(String, Vec<ChatMessage>)>,
}

#[async_trait::async_trait]
impl Provider for DreamModel {
    async fn chat(
        &self,
        messages: &[ChatMessage],
        tools: &[Value],
    ) -> blockcell_core::Result<LLMResponse> {
        let turn = self.calls.fetch_add(1, Ordering::SeqCst);
        self.requests
            .send(("root-dream-provider".into(), messages.to_vec()))
            .expect("business test stopped receiving requests");
        for name in ["list_dir", "read_file", "write_file"] {
            assert!(tools.iter().any(|tool| tool["function"]["name"] == name));
        }
        let call = match turn {
            0 => Some(("list_dir", json!({"path": "."}))),
            1 => Some(("read_file", json!({"file_path": "reference.md"}))),
            2 => Some((
                "write_file",
                json!({"file_path": "consolidated.md", "content": OUTPUT}),
            )),
            3 => None,
            _ => panic!("unexpected additional consolidation request: {turn}"),
        };
        Ok(match call {
            Some((name, arguments)) => LLMResponse {
                tool_calls: vec![ToolCallRequest {
                    id: format!("dream-business-{turn}"),
                    name: name.into(),
                    arguments,
                    thought_signature: None,
                }],
                finish_reason: "tool_calls".into(),
                ..Default::default()
            },
            None => LLMResponse {
                content: Some("Consolidated root session knowledge.".into()),
                finish_reason: "stop".into(),
                ..Default::default()
            },
        })
    }
}

type Snapshot = BTreeMap<PathBuf, Option<Vec<u8>>>;

fn snapshot(root: &Path) -> std::io::Result<Snapshot> {
    fn visit(root: &Path, dir: &Path, tree: &mut Snapshot) -> std::io::Result<()> {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            let relative = path.strip_prefix(root).unwrap().to_owned();
            if entry.file_type()?.is_dir() {
                tree.insert(relative, None);
                visit(root, &path, tree)?;
            } else {
                tree.insert(relative, Some(fs::read(path)?));
            }
        }
        Ok(())
    }
    let mut tree = Snapshot::new();
    visit(root, root, &mut tree)?;
    Ok(tree)
}

fn write(path: &Path, content: &str) -> std::io::Result<()> {
    fs::create_dir_all(path.parent().unwrap())?;
    fs::write(path, content)
}

async fn fixtures(root: &Paths) -> anyhow::Result<()> {
    write(
        &root.base.join("sessions/root-session/memory.md"),
        &format!("# Current State\n{ROOT_SIGNAL}\n"),
    )?;
    write(&root.base.join("memory/reference.md"), ROOT_MEMORY)?;
    write(
        &root.workspace().join("scope-marker.md"),
        "WORKSPACE_OUTSIDE_DREAM",
    )?;
    for agent in ["support", "research"] {
        let paths = root.for_agent(agent);
        write(
            &paths.base.join("sessions/named-session/memory.md"),
            &format!("# Current State\nNAMED_{agent}_SESSION_19\n"),
        )?;
        write(&paths.base.join("memory/reference.md"), agent)?;
        write(&paths.workspace().join("scope-marker.md"), agent)?;
    }
    DreamState {
        current_session_count: 1,
        ..Default::default()
    }
    .save(&root.base)
    .await?;
    Ok(())
}

fn config() -> Config {
    let mut config = Config::default();
    let layer = &mut config.memory.memory_system.layer6;
    layer.enabled = true;
    layer.check_interval_secs = 1;
    layer.time_gate_threshold_hours = 0;
    layer.session_gate_threshold = 1;
    layer.timeout_secs = 5;
    config
}

fn model() -> (
    Arc<DreamModel>,
    Arc<ProviderPool>,
    mpsc::UnboundedReceiver<(String, Vec<ChatMessage>)>,
) {
    let (requests, receiver) = mpsc::unbounded_channel();
    let model = Arc::new(DreamModel {
        calls: AtomicUsize::new(0),
        requests,
    });
    let pool = ProviderPool::from_entries(vec![ProviderPoolEntry {
        model: "fixture/root-dream".into(),
        provider_name: "root-dream-provider".into(),
        weight: 1,
        priority: 1,
        provider: model.clone(),
    }]);
    (model, pool, receiver)
}

struct Worker(JoinHandle<()>);

impl Drop for Worker {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[tokio::test]
async fn real_dream_commits_root_knowledge_without_scanning_named_agent_histories(
) -> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    let root = Paths::with_base(directory.path().to_owned());
    fixtures(&root).await?;
    let named_before = snapshot(&root.base.join("agents"))?;
    let workspace_before = snapshot(&root.workspace())?;
    let sessions_before = snapshot(&root.base.join("sessions"))?;
    let (model, pool, mut requests) = model();
    let plan = HostPluginPlan::compile(Selection::default(), Selection::default())?;
    let (shutdown, _) = broadcast::channel(1);
    let JobStart::Started(task) =
        start_dream(&plan, &config(), root.clone(), Some(pool), &shutdown)
    else {
        panic!("selected Dream must return a worker");
    };
    let mut worker = Worker(task);

    for turn in 0..4 {
        let (provider, messages) = tokio::time::timeout(BOUND, requests.recv())
            .await?
            .expect("Dream request event channel closed");
        assert_eq!(provider, "root-dream-provider");
        let prompt = messages
            .iter()
            .filter(|message| message.role == "user")
            .map(|message| message.content.to_string())
            .collect::<String>();
        assert!(
            prompt.contains(ROOT_SIGNAL),
            "missing root signal: {prompt}"
        );
        for agent in ["support", "research"] {
            assert!(!prompt.contains(&format!("NAMED_{agent}_SESSION_19")));
        }
        if turn > 0 {
            let reply = messages
                .iter()
                .find(|message| {
                    message.role == "tool"
                        && message.tool_call_id.as_deref()
                            == Some(format!("dream-business-{}", turn - 1).as_str())
                })
                .expect("missing real file-tool reply");
            let body = reply.content.to_string();
            assert!(
                body.contains(match turn {
                    1 => "reference.md",
                    2 => ROOT_MEMORY,
                    3 => "Successfully wrote consolidated.md",
                    _ => unreachable!(),
                }),
                "unexpected tool reply: {body}"
            );
        }
    }

    let state = tokio::time::timeout(BOUND, async {
        let mut poll = tokio::time::interval(Duration::from_millis(10));
        loop {
            poll.tick().await;
            let state = DreamState::load(&root.base).await?;
            if state.consolidation_count == 1 && !state.is_consolidating {
                return Ok::<_, std::io::Error>(state);
            }
        }
    })
    .await??;
    shutdown.send(())?;
    tokio::time::timeout(BOUND, &mut worker.0).await??;

    assert_eq!(state.current_session_count, 1);
    assert_eq!(state.last_session_count, 1);
    assert!(state.last_consolidation_time.is_some());
    assert_eq!(state.consolidating_started_at, None);
    assert_eq!(model.calls.load(Ordering::SeqCst), 4);
    assert!(requests.try_recv().is_err());
    assert_eq!(shutdown.receiver_count(), 0);
    assert_eq!(
        fs::read_to_string(root.base.join("memory/consolidated.md"))?,
        OUTPUT
    );
    assert_eq!(
        fs::read_to_string(root.base.join("memory/reference.md"))?,
        ROOT_MEMORY
    );
    assert_eq!(snapshot(&root.base.join("memory"))?.len(), 2);
    assert_eq!(snapshot(&root.base.join("agents"))?, named_before);
    assert_eq!(snapshot(&root.workspace())?, workspace_before);
    assert_eq!(snapshot(&root.base.join("sessions"))?, sessions_before);
    let mut lock =
        blockcell_core::file_store::ExclusiveFileLock::try_acquire(&root.base.join(".dream_lock"))?;
    lock.release()?;
    assert!(!snapshot(&root.base.join(".dream_staging"))?
        .keys()
        .any(|path| path.ends_with("consolidated.md")));
    Ok(())
}

#[tokio::test]
async fn excluded_real_dream_returns_no_worker_request_or_filesystem_side_effect(
) -> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    let root = Paths::with_base(directory.path().to_owned());
    fixtures(&root).await?;
    let before = snapshot(&root.base)?;
    let (model, pool, mut requests) = model();
    let plan = HostPluginPlan::compile(
        Selection {
            exclude: &["job.dream"],
            ..Selection::default()
        },
        Selection::default(),
    )?;
    let (shutdown, _) = broadcast::channel(1);
    assert!(matches!(
        start_dream(&plan, &config(), root.clone(), Some(pool), &shutdown),
        JobStart::Excluded
    ));
    assert_eq!(shutdown.receiver_count(), 0);
    assert!(shutdown.send(()).is_err());
    assert_eq!(model.calls.load(Ordering::SeqCst), 0);
    assert!(matches!(
        requests.try_recv(),
        Err(mpsc::error::TryRecvError::Empty)
    ));
    assert_eq!(snapshot(&root.base)?, before);
    Ok(())
}
