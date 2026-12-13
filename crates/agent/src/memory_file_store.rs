//! File-memory value types. Persistence is supplied by AgentServices.
pub use blockcell_runtime_api::file_memory::{
    MemoryFileMutation, MemoryFileSnapshot, MemoryFileTarget,
};
#[cfg(test)]
pub use blockcell_storage::memory_file_store::{MemoryFileStore, MemoryFileStoreRouter};
