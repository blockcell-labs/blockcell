use std::sync::Arc;

use async_trait::async_trait;
use blockcell_core::Result;
use blockcell_kernel::{AgentEvent, AgentEventContext, EventDecision, ListenerSpec};
use serde_json::json;

// A consumer implements the kernel trait using only kernel event types. The
// agent compatibility paths must accept it without adapters or copied events.
struct ExternalListener;

#[async_trait]
impl blockcell_kernel::AgentEventListener for ExternalListener {
    fn spec(&self) -> ListenerSpec {
        ListenerSpec::new("external-kernel-listener")
    }

    async fn handle(
        &self,
        _ctx: &AgentEventContext,
        event: &mut AgentEvent,
    ) -> Result<EventDecision> {
        if let AgentEvent::ToolPreExecute { arguments, .. } = event {
            *arguments = json!({"external_listener": true});
        }
        Ok(EventDecision::Continue)
    }
}

#[tokio::test]
async fn external_kernel_listener_uses_agent_compatibility_paths_without_conversion() {
    let listener: Arc<dyn super::event_bus::AgentEventListener> = Arc::new(ExternalListener);
    let bus: super::EventBus = super::event_bus::EventBus::new();
    let kernel_bus: blockcell_kernel::EventBus = bus.clone();
    let guard: super::scope::ScopeGuard<Arc<super::RegisteredListener>> =
        bus.register_scoped(listener);
    let mut event: super::event::AgentEvent = AgentEvent::ToolPreExecute {
        tool_name: "exec".into(),
        call_id: "external-call".into(),
        arguments: json!({}),
    };
    let ctx: super::AgentEventContext = AgentEventContext::default();

    let decision: super::event::EventDecision = kernel_bus.dispatch(&ctx, &mut event).await;

    assert_eq!(decision, super::EventDecision::Continue);
    match event {
        AgentEvent::ToolPreExecute { arguments, .. } => {
            assert_eq!(arguments, json!({"external_listener": true}));
        }
        _ => unreachable!(),
    }
    assert_eq!(bus.len(), 1);
    drop(guard);
    assert!(kernel_bus.is_empty());
}
