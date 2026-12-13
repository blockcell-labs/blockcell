//! Typed persistence for the Agent's summary queue; no queue policy or file IO.
use blockcell_core::system_event::SummaryItem;
use std::io;
use std::sync::Arc;

pub trait SummaryQueuePersistenceOps: Send + Sync {
    fn load(&self) -> io::Result<Vec<SummaryItem>>;
    fn save(&self, items: &[SummaryItem]) -> io::Result<()>;
}

pub type SummaryQueuePersistenceHandle = Arc<dyn SummaryQueuePersistenceOps>;
