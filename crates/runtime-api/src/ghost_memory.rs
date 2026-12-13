//! Host-provided Ghost memory lifecycle and tool contract.
//! Concrete providers and aggregation remain in implementation crates.
use blockcell_core::{Error, Result};
use serde_json::Value;

pub trait GhostMemoryProvider: Send + Sync {
    fn name(&self) -> &'static str;

    fn is_builtin(&self) -> bool {
        false
    }

    fn initialize(&self, _session_id: &str, _agent_context: &str) -> Result<()> {
        Ok(())
    }

    fn shutdown(&self) -> Result<()> {
        Ok(())
    }

    fn build_system_prompt(&self) -> Result<String> {
        Ok(String::new())
    }

    fn prefetch(&self, _query: &str, _session_id: &str, _max_items: usize) -> Result<String> {
        Ok(String::new())
    }

    fn queue_prefetch(&self, _query: &str, _session_id: &str) -> Result<()> {
        Ok(())
    }

    fn sync_all(
        &self,
        _user_content: &str,
        _assistant_content: &str,
        _session_id: &str,
    ) -> Result<()> {
        Ok(())
    }

    fn on_turn_start(&self, _turn_number: u32, _message: &str, _session_id: &str) -> Result<()> {
        Ok(())
    }

    fn on_delegation(&self, _task: &str, _result: &str, _child_session_id: &str) -> Result<()> {
        Ok(())
    }

    fn on_pre_compress(&self, _messages: &[String], _session_id: &str) -> Result<String> {
        Ok(String::new())
    }

    fn on_session_end(&self, _messages: &[String], _session_id: &str) -> Result<()> {
        Ok(())
    }

    fn on_session_boundary_context(
        &self,
        _messages: &[String],
        _session_id: &str,
    ) -> Result<String> {
        Ok(String::new())
    }

    fn on_memory_write(&self, _target: &str, _action: &str, _content: &str) -> Result<()> {
        Ok(())
    }

    fn get_tool_schemas(&self) -> Vec<Value> {
        Vec::new()
    }

    fn handle_tool_call(&self, tool_name: &str, _args: Value) -> Result<Value> {
        Err(Error::Tool(format!(
            "Ghost memory provider '{}' does not handle tool '{}'",
            self.name(),
            tool_name
        )))
    }
}
