use super::{current_grant, denied, Grant};
use blockcell_core::task_contract::{Deliverable, TaskContract};
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex},
    time::Duration,
};
use tokio::sync::{broadcast, oneshot};

type PendingChecks = HashMap<String, oneshot::Sender<Value>>;
static CHECKS: LazyLock<Mutex<PendingChecks>> = LazyLock::new(Mutex::default);

struct CheckRequest(String);

impl Drop for CheckRequest {
    fn drop(&mut self) {
        if let Ok(mut checks) = CHECKS.lock() {
            checks.remove(&self.0);
        }
    }
}

pub(super) fn receive(request: &str, value: &Value) -> blockcell_core::Result<()> {
    let sender = CHECKS
        .lock()
        .map_err(|_| denied())?
        .remove(request)
        .ok_or_else(denied)?;
    sender.send(value.clone()).map_err(|_| denied())
}

pub(crate) struct PluginDelivery {
    grant: Arc<Grant>,
    drafts: Vec<String>,
    pub contract: TaskContract,
}

impl PluginDelivery {
    pub fn current() -> Option<Self> {
        let grant = current_grant().filter(|grant| grant.plugin_delivery)?;
        let drafts = if grant.batch.is_empty() {
            vec![grant.plugin.clone()?]
        } else {
            grant
                .batch
                .iter()
                .map(|target| target.draft.clone())
                .collect()
        };
        let mut contract = TaskContract::default();
        for draft in &drafts {
            if uuid::Uuid::parse_str(draft).ok()?.to_string() != *draft {
                return None;
            }
            for name in super::PLUGIN_FILES {
                contract.deliverables.push(Deliverable {
                    path: if grant.batch.is_empty() {
                        name.into()
                    } else {
                        format!("plugin-{draft}/{name}")
                    },
                    required: true,
                    must_update: false,
                });
            }
        }
        Some(Self {
            grant,
            drafts,
            contract,
        })
    }

    pub fn missing(&self) -> Vec<&str> {
        if !self.grant.valid_root().unwrap_or(false) {
            return self
                .contract
                .deliverables
                .iter()
                .map(|file| file.path.as_str())
                .collect();
        }
        self.contract
            .deliverables
            .iter()
            .filter_map(|file| {
                let path = self.grant.root.join(&file.path);
                (self.grant.relative(&path).is_err() || !path.is_file())
                    .then_some(file.path.as_str())
            })
            .collect()
    }

    async fn inspect(
        &self,
        draft: &str,
        events: &broadcast::Sender<String>,
        connection: &str,
    ) -> Option<String> {
        let request = CheckRequest(uuid::Uuid::new_v4().to_string());
        let (sender, receiver) = oneshot::channel();
        CHECKS.lock().ok()?.insert(request.0.clone(), sender);
        events
            .send(
                json!({
                    "type":"plugin_check", "channel":"ws", "ws_connection_id":connection,
                    "agent_id":self.grant.agent, "chat_id":self.grant.chat, "draft":draft,
                    "turn":self.grant.review.as_ref()?.turn, "request_id":request.0,
                })
                .to_string(),
            )
            .ok()?;
        let reply = tokio::time::timeout(Duration::from_secs(10), receiver)
            .await
            .ok()?
            .ok()?;
        if reply["project"] != self.grant.id || reply["draft"] != draft {
            return None;
        }
        let issue = match reply["status"].as_str()? {
            "ok" => return Some(String::new()),
            "syntax" => format!(
                "检查 main.js:{}:{} 的模块语法、单文件依赖和 activate 入口",
                reply["line"].as_u64()?,
                reply["column"].as_u64()?
            ),
            "entry" => "清单和 workspace 视图入口不兼容".into(),
            "package" => "检查 manifest.json 的字段、标识、版本和引用文件".into(),
            _ => return None,
        };
        Some(format!("local.generated.{draft}：{issue}"))
    }

    pub async fn check(
        &self,
        events: Option<&broadcast::Sender<String>>,
        connection: Option<&str>,
    ) -> Option<Vec<String>> {
        if !self.grant.valid_root().ok()? {
            return None;
        }
        let missing = self.missing();
        if !missing.is_empty() {
            return Some(vec![format!("缺少文件：{}", missing.join("、"))]);
        }
        let events = events?;
        let connection = connection.filter(|id| !id.is_empty())?;
        let checks = self
            .drafts
            .iter()
            .map(|draft| self.inspect(draft, events, connection));
        let results: Option<Vec<_>> = futures::future::join_all(checks)
            .await
            .into_iter()
            .collect();
        Some(
            results?
                .into_iter()
                .filter(|issue| !issue.is_empty())
                .collect(),
        )
    }
}
