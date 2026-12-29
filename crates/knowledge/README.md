# blockcell-knowledge

`SourceRegistry::select` resolves a list of static source IDs into a `RetrievalOrchestrator`. Hosts can register a `KnowledgeSource` with a unique ID and pass the registry to `AgentServices::with_knowledge_sources`. Registering a source does not enable it. Plugins run in process and must be trusted.

Each `KnowledgeRequest` belongs to one turn and one workspace. Canonical sources share a lazy lookup, including failures, unless the caller supplied a snapshot. Missing session identity prevents unscoped session and short-term reads. The host supplies graph access only when allowed. A source must return rows in relevance order. Stable priority sorting precedes whitespace/case deduplication and the global limit. The Agent applies incremental session filtering and prompt budgets afterwards.

This crate does not link SQLite, provider implementations, tools, or Agent. It uses `blockcell-runtime-api` handles for I/O and `blockcell-memory` for token budgeting.
