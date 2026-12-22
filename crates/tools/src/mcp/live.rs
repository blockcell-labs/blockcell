use super::{
    client::{McpClient, McpTool},
    manager::{mcp_access_allows, McpManager, McpToolTarget},
    provider::McpToolWrapper,
    search::McpSearchTool,
};
use crate::{BuiltinToolCatalog, ToolRegistry};
use blockcell_core::mcp_config::McpServerConfig;
use std::{
    collections::{BTreeMap, HashMap},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::{watch, Semaphore};

struct View {
    catalog: BuiltinToolCatalog,
    sender: watch::Sender<Arc<ToolRegistry>>,
    selected: bool,
    servers: Vec<String>,
    tools: Vec<String>,
    permits: HashMap<String, (u64, Arc<()>)>,
}

struct Service {
    definition: McpServerConfig,
    worker: Option<tokio::task::AbortHandle>,
    client: Option<Arc<McpClient>>,
    tools: Vec<McpTool>,
    state: &'static str,
    failure: Option<&'static str>,
    generation: u64,
}

impl Drop for Service {
    fn drop(&mut self) {
        if let Some(worker) = self.worker.take() {
            worker.abort();
        }
    }
}

#[derive(Default)]
struct State {
    policy_epoch: u64,
    session_permit: Arc<()>,
    services: BTreeMap<String, Service>,
    views: HashMap<String, View>,
    generation: u64,
}

impl State {
    fn publish(&mut self) {
        self.policy_epoch += 1;
        self.session_permit = Arc::new(());
        for (id, view) in &mut self.views {
            if !view.selected {
                continue;
            }
            let mut registry = view.catalog.empty();
            let mut index = Vec::new();
            let mut wrappers = Vec::new();
            let mut permits = HashMap::new();
            for (name, service) in &self.services {
                let Some(client) = &service.client else {
                    continue;
                };
                for tool in &service.tools {
                    let qualified = format!("{name}__{}", tool.name);
                    if McpToolTarget::parse(&qualified).is_none()
                        || (!id.is_empty()
                            && !mcp_access_allows(&view.servers, &view.tools, &qualified))
                    {
                        continue;
                    }
                    let permit = view
                        .permits
                        .remove(&qualified)
                        .unwrap_or_else(|| (self.policy_epoch, Arc::new(())));
                    wrappers.push(McpToolWrapper::live(name, tool.clone(), client, &permit.1));
                    permits.insert(qualified, permit);
                    index.push((name.clone(), tool.clone()));
                }
            }
            let progressive = wrappers.len() > McpManager::PROGRESSIVE_DISCOVERY_THRESHOLD;
            if progressive {
                registry.register(Arc::new(McpSearchTool::new(index)));
            }
            for wrapper in wrappers {
                registry.register_mcp(Arc::new(wrapper), progressive);
            }
            view.permits = permits;
            view.sender.send_replace(Arc::new(registry));
        }
    }
}

pub struct ReadonlyCall(McpToolWrapper);

impl ReadonlyCall {
    pub async fn invoke(
        &self,
        args: serde_json::Value,
    ) -> blockcell_core::Result<serde_json::Value> {
        self.0.invoke(args).await
    }
}

pub struct LiveMcp {
    state: Arc<Mutex<State>>,
    slots: Arc<Semaphore>,
}

impl Default for LiveMcp {
    fn default() -> Self {
        Self {
            state: Default::default(),
            slots: Arc::new(Semaphore::new(4)),
        }
    }
}

impl LiveMcp {
    pub fn readonly_binding(
        &self,
        agent: &str,
        server: &str,
        method: &str,
        expected: &McpServerConfig,
    ) -> Option<(u64, ReadonlyCall)> {
        self.bind_readonly(agent, server, method, expected, false)
    }

    pub fn session_readonly_binding(
        &self,
        agent: &str,
        server: &str,
        method: &str,
        expected: &McpServerConfig,
    ) -> Option<(u64, ReadonlyCall)> {
        self.bind_readonly(agent, server, method, expected, true)
    }

    fn bind_readonly(
        &self,
        agent: &str,
        server: &str,
        method: &str,
        expected: &McpServerConfig,
        session: bool,
    ) -> Option<(u64, ReadonlyCall)> {
        let state = self.state.lock().ok()?;
        let view = state.views.get(agent)?;
        let service = state.services.get(server)?;
        let name = format!("{server}__{method}");
        let tool = service.tools.iter().find(|item| item.name == method)?;
        let client = service.client.as_ref()?;
        McpToolTarget::parse(&name)?;
        let (epoch, permit) = if session {
            (&state.policy_epoch, &state.session_permit)
        } else {
            let (epoch, permit) = view.permits.get(&name)?;
            (epoch, permit)
        };
        if agent.is_empty()
            || !view.selected
            || !expected.enabled
            || &service.definition != expected
            || !client.is_connected()
            || tool.annotations["readOnlyHint"] != true
            || tool.annotations["destructiveHint"] == true
        {
            return None;
        }
        Some((
            *epoch,
            ReadonlyCall(McpToolWrapper::live(server, tool.clone(), client, permit)),
        ))
    }

    pub fn bind(
        &self,
        registry: &mut ToolRegistry,
        id: &str,
        selected: bool,
        servers: Vec<String>,
        tools: Vec<String>,
    ) {
        let catalog = registry.builtin_catalog();
        let (sender, receiver) = watch::channel(Arc::new(catalog.empty()));
        registry.live_mcp = Some(receiver);
        let mut state = self.state.lock().unwrap();
        state.views.insert(
            id.into(),
            View {
                catalog,
                sender,
                selected,
                servers,
                tools,
                permits: HashMap::new(),
            },
        );
        state.publish();
    }

    pub fn grants(&self, id: &str) -> Option<(bool, Vec<String>, Vec<String>)> {
        self.state
            .lock()
            .unwrap()
            .views
            .get(id)
            .map(|view| (view.selected, view.servers.clone(), view.tools.clone()))
    }

    pub fn grant(&self, id: &str, servers: Vec<String>, tools: Vec<String>) {
        let mut state = self.state.lock().unwrap();
        if let Some(view) = state.views.get_mut(id) {
            view.servers = servers;
            view.tools = tools;
            state.publish();
        }
    }

    pub fn assembled(&self) -> bool {
        self.state
            .lock()
            .unwrap()
            .views
            .iter()
            .any(|(id, view)| !id.is_empty() && view.selected)
    }

    pub fn remove_grants(&self, name: &str) {
        let mut state = self.state.lock().unwrap();
        let prefix = format!("{name}__");
        for view in state.views.values_mut() {
            view.servers.retain(|entry| entry != name);
            view.tools.retain(|entry| !entry.starts_with(&prefix));
        }
        state.publish();
    }

    pub fn definitions(&self) -> HashMap<String, McpServerConfig> {
        self.state
            .lock()
            .unwrap()
            .services
            .iter()
            .map(|(name, service)| (name.clone(), service.definition.clone()))
            .collect()
    }

    pub fn status(&self, name: &str) -> (&'static str, Vec<String>) {
        let state = self.state.lock().unwrap();
        let Some(service) = state.services.get(name) else {
            return ("pending", vec![]);
        };
        (
            service.state,
            service.tools.iter().map(|tool| tool.name.clone()).collect(),
        )
    }

    pub fn failure(&self, name: &str) -> Option<&'static str> {
        self.state.lock().unwrap().services.get(name)?.failure
    }

    pub fn replace(&self, name: &str, definition: Option<McpServerConfig>, connect: bool) {
        let mut state = self.state.lock().unwrap();
        if let Some(previous) = state.services.remove(name) {
            if let Some(worker) = &previous.worker {
                worker.abort();
            }
            state.publish();
            tokio::task::spawn_blocking(move || drop(previous));
        }
        let Some(definition) = definition else { return };
        state.generation += 1;
        let generation = state.generation;
        let status = if !definition.enabled {
            "off"
        } else if !state
            .views
            .iter()
            .any(|(id, view)| !id.is_empty() && view.selected)
        {
            "blocked"
        } else if connect || definition.auto_start {
            "connecting"
        } else {
            "idle"
        };
        let service = Service {
            definition: definition.clone(),
            worker: None,
            client: None,
            tools: vec![],
            state: status,
            generation,
            failure: None,
        };
        state.services.insert(name.into(), service);
        if status != "connecting" {
            return;
        }
        let weak = Arc::downgrade(&self.state);
        let slots = self.slots.clone();
        let id = name.to_owned();
        let worker = tokio::spawn(async move {
            let Ok(slot) = slots.acquire().await else {
                return;
            };
            let result = McpClient::connect(&id, &definition).await;
            drop(slot);
            let failure = result.as_ref().err().map(|error| {
                let message = error.to_string();
                if message.contains("failed to spawn") {
                    "spawn"
                } else if message.contains("HTTP 401") || message.contains("HTTP 403") {
                    "auth"
                } else if message.contains("timed out") {
                    "timeout"
                } else {
                    "handshake"
                }
            });
            let client = result.ok().map(Arc::new);
            let tools = match &client {
                Some(client) => client.list_tools().await,
                None => vec![],
            };
            {
                let Some(shared) = weak.upgrade() else { return };
                let mut state = shared.lock().unwrap();
                let Some(service) = state
                    .services
                    .get_mut(&id)
                    .filter(|entry| entry.generation == generation)
                else {
                    return;
                };
                service.state = if client.is_some() {
                    "connected"
                } else {
                    "error"
                };
                service.failure = failure;
                service.client = client.clone();
                service.tools = tools;
                state.publish();
            }
            let Some(client) = client else { return };
            while client.is_connected() {
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
            if let Some(shared) = weak.upgrade() {
                let mut state = shared.lock().unwrap();
                if let Some(service) = state
                    .services
                    .get_mut(&id)
                    .filter(|entry| entry.generation == generation)
                {
                    service.state = "error";
                    service.failure = Some("exit");
                    service.client = None;
                    service.tools.clear();
                    state.publish();
                }
            }
        });
        state.services.get_mut(name).unwrap().worker = Some(worker.abort_handle());
    }
}
