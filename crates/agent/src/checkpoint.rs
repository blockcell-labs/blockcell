//! Runtime checkpoint values and injected persistence handle.
//! Physical persistence is supplied explicitly by AgentServices.
pub use blockcell_runtime_api::checkpoint::{
    CheckpointStoreFactory, CheckpointStoreHandle, CheckpointStoreOps, TaskCheckpoint,
};
#[cfg(test)]
pub use blockcell_storage::checkpoint::CheckpointManager;
