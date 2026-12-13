use std::{collections::BTreeMap, path::Path, sync::Arc};

use anyhow::{ensure, Context, Result};
use blockcell_core::{
    config::{
        DEFAULT_MEMORY_EMBEDDING_BACKEND, DEFAULT_MEMORY_INDEX_BACKEND,
        DEFAULT_MEMORY_STORE_BACKEND,
    },
    stable_hash_session_key, Config, Paths,
};
use blockcell_storage::{
    rabitq_index::RabitqIndex,
    vector::{Embedder, VectorIndex, VectorRuntime},
    MemoryStore, MemoryStoreOptions,
};
use tracing::warn;

pub type StoreFactory = fn(&Paths, &Config, MemoryStoreOptions) -> Result<MemoryStore>;
pub type IndexFactory = fn(&str, &str) -> Result<Arc<dyn VectorIndex>>;
pub type EmbeddingFactory = fn(&Config) -> Result<Option<Arc<dyn Embedder>>>;

struct Backends<Factory> {
    field: &'static str,
    builtin: &'static str,
    extensions: BTreeMap<&'static str, Factory>,
}

impl<Factory: Copy> Backends<Factory> {
    fn new(field: &'static str, builtin: &'static str) -> Self {
        Self {
            field,
            builtin,
            extensions: BTreeMap::new(),
        }
    }

    fn register(&mut self, id: &'static str, factory: Factory) -> Result<()> {
        let id = id.trim();
        ensure!(!id.is_empty(), "Empty {} ID", self.field);
        ensure!(
            id != self.builtin && !self.extensions.contains_key(id),
            "Duplicate {} ID '{id}'",
            self.field
        );
        self.extensions.insert(id, factory);
        Ok(())
    }

    fn select(&self, id: &str) -> Result<Option<Factory>> {
        let id = id.trim();
        if id == self.builtin {
            return Ok(None);
        }
        self.extensions
            .get(id)
            .copied()
            .map(Some)
            .with_context(|| format!("Unknown {} ID '{id}'", self.field))
    }
}

pub struct MemoryBackendRegistry {
    stores: Backends<StoreFactory>,
    indexes: Backends<IndexFactory>,
    embeddings: Backends<EmbeddingFactory>,
}

impl Default for MemoryBackendRegistry {
    fn default() -> Self {
        Self {
            stores: Backends::new("memory.storeBackend", DEFAULT_MEMORY_STORE_BACKEND),
            indexes: Backends::new("memory.vector.indexBackend", DEFAULT_MEMORY_INDEX_BACKEND),
            embeddings: Backends::new(
                "memory.vector.embeddingBackend",
                DEFAULT_MEMORY_EMBEDDING_BACKEND,
            ),
        }
    }
}

pub fn validate_memory_backends(config: &Config) -> Result<()> {
    MemoryBackendRegistry::default().validate(config)
}

struct Selection {
    store: StoreFactory,
    index: IndexFactory,
    embedding: Option<EmbeddingFactory>,
}

impl MemoryBackendRegistry {
    pub fn register_store(&mut self, id: &'static str, factory: StoreFactory) -> Result<()> {
        self.stores.register(id, factory)
    }

    pub fn register_index(&mut self, id: &'static str, factory: IndexFactory) -> Result<()> {
        self.indexes.register(id, factory)
    }

    pub fn register_embedding(
        &mut self,
        id: &'static str,
        factory: EmbeddingFactory,
    ) -> Result<()> {
        self.embeddings.register(id, factory)
    }

    fn select(&self, config: &Config) -> Result<Selection> {
        let memory = &config.memory;
        Ok(Selection {
            store: self
                .stores
                .select(&memory.store_backend)?
                .unwrap_or(open_sqlite),
            index: self
                .indexes
                .select(&memory.vector.index_backend)?
                .unwrap_or(open_rabitq),
            embedding: self.embeddings.select(&memory.vector.embedding_backend)?,
        })
    }

    pub fn validate(&self, config: &Config) -> Result<()> {
        self.select(config).map(|_| ())
    }

    pub fn open(
        &self,
        paths: &Paths,
        config: &Config,
        default_embedding: EmbeddingFactory,
    ) -> Result<MemoryStore> {
        let selection = self.select(config)?;
        let vector = if config.memory.vector.enabled {
            let embedding = selection.embedding.unwrap_or(default_embedding);
            build_vector_runtime(paths, config, embedding, selection.index).unwrap_or_else(
                |error| {
                    warn!(
                        agent_base = %paths.base.display(),
                        error = %error,
                        "Vector memory initialization failed, continuing without vectors"
                    );
                    None
                },
            )
        } else {
            None
        };
        (selection.store)(paths, config, MemoryStoreOptions { vector })
    }
}

fn open_sqlite(paths: &Paths, _: &Config, options: MemoryStoreOptions) -> Result<MemoryStore> {
    MemoryStore::open_with_options(&paths.memory_dir().join("memory.db"), options)
        .context("Failed to open memory db")
}

fn open_rabitq(uri: &str, table: &str) -> Result<Arc<dyn VectorIndex>> {
    Ok(Arc::new(RabitqIndex::open_or_create(uri, table)?))
}

fn build_vector_runtime(
    paths: &Paths,
    config: &Config,
    embedding: EmbeddingFactory,
    index: IndexFactory,
) -> Result<Option<Arc<VectorRuntime>>> {
    let Some(embedder) = embedding(config)? else {
        return Ok(None);
    };
    let (uri, table) = vector_target(paths, config);
    let index = index(&uri, &table).context("Failed to open vector index")?;
    Ok(Some(Arc::new(VectorRuntime { embedder, index })))
}

fn vector_target(paths: &Paths, config: &Config) -> (String, String) {
    let vector = &config.memory.vector;
    let uri = vector.uri.as_deref().unwrap_or_default().trim();
    let table = vector.table.trim();
    let table = if table.is_empty() {
        "memory_vectors"
    } else {
        table
    };
    let scheme = uri.contains("://");
    let path = Path::new(uri);
    if !scheme && !path.is_absolute() {
        let relative = if uri.is_empty() {
            "vectors.rabitq"
        } else {
            uri
        };
        let local = paths.memory_dir().join(relative);
        return (local.to_string_lossy().into_owned(), table.to_owned());
    }
    let Some(namespace) = paths.agent_namespace() else {
        return (uri.to_owned(), table.to_owned());
    };
    let table = format!("bc_agent_{namespace}_{}", stable_hash_session_key(table));
    if scheme && vector.index_backend.trim() != DEFAULT_MEMORY_INDEX_BACKEND {
        return (uri.to_owned(), table);
    }
    let scoped = match (path.parent(), path.file_name()) {
        (Some(parent), Some(file)) if path.extension().is_some() && !path.is_dir() => {
            parent.join(".blockcell-agents").join(namespace).join(file)
        }
        _ => path.join(".blockcell-agents").join(namespace),
    };
    (scoped.to_string_lossy().into_owned(), table)
}

#[cfg(test)]
mod tests;
