//! Runtime-facing event persistence contracts and shared event DTOs.
pub use blockcell_core::system_event::{DeliveryPolicy, EventPriority, EventScope, SystemEvent};
use blockcell_core::{Paths, Result};
use std::sync::Arc;

pub trait SystemEventStoreOps: Send + Sync {
    fn emit(&self, event: SystemEvent);
    fn list_pending(&self, limit: usize) -> Vec<SystemEvent>;
    fn list_recent(&self, scope: &EventScope, limit: usize) -> Vec<SystemEvent>;
    fn mark_delivered(&self, event_ids: &[String]);
    fn mark_acked(&self, event_ids: &[String]);
    fn count_pending(&self) -> usize;
    fn cleanup_expired(&self, max_age_secs: u64) -> usize;
}

pub type SystemEventStoreHandle = Arc<dyn SystemEventStoreOps>;
pub type SystemEventStoreFactory =
    Arc<dyn Fn(&Paths) -> Result<SystemEventStoreHandle> + Send + Sync>;
