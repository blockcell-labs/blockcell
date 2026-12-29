# blockcell-memory

Memory state and policy, independent of the Agent runtime.

## Responsibilities and APIs

- `MemorySystem` manages session lifecycle, extraction markers and journals, cursors, background tasks, and compact recovery state.
- `auto_memory` and `session_memory` own extraction triggers, prompts, validation, scanning, backup, rollback, no-op handling, and cursor commits. `auto_memory::MemoryInjector` selects and budgets memory for prompt injection.
- `prompt` owns `PromptBudgetAllocator` and token truncation. [blockcell-knowledge](../knowledge/README.md) selects and merges sources. `ghost_recall` and `ghost_memory_provider` retain Ghost-specific policies.
- `engine::MemoryEngine` supplies session initialization and post-turn decisions. The default `LayeredMemoryEngine` initializes cursors, marks active sessions and cleans stale journals. Engines share the typed `MemorySystem` state; the Agent owns execution of returned actions.
- `compact` owns summary models, prompt construction, parsing, extractive summaries, hooks, trackers, and recovery budgets.
- `response_cache` owns answer caching, tool-result persistence policy, budgeting, and frozen content replacements.
- `token`, `metrics`, and `circuit_breaker` provide shared token estimation/cache, memory metrics, and circuit breakers.

Storage and tool execution are supplied through typed `blockcell-runtime-api` handles. Backend-selected locations remain authoritative for reads, edits, scanning, rollback, and recovery.

## Extraction runner

Domain extraction requires an injected `MemoryExtractionRunner`. A `MemoryExtractionRequest` carries the model pool, tool executor, system prompt, model, conversation context, domain-generated prompt, and a restricted scope:

- `AutoDirectory`: the selected memory directory and memory type.
- `SessionFile`: the selected session directory and exact file.

The runner must preserve that scope. The Agent implementation constructs `ForkedAgentParams`, tool schemas, cache parameters, and permission gates, then invokes the existing forked runtime with one turn and transcript writing disabled. It leaves validation, scanning, rollback, and cursor decisions to this crate.

`MemoryExtractionOutcome` exposes only `UsageMetrics` and `had_tool_error`; build and execution errors remain distinguishable through `MemoryExtractionRunError`. Domain tests can inject a runner without loading Agent or concrete tools.

## Contracts and boundaries

Import domain policies and `memory_event!` directly from `blockcell_memory`. The runtime API owns `knowledge_index::KnowledgeIndexFactory` and the canonical and review file-store factories in `file_memory`. The host selects the index factory once per runtime family. Foreground and review Ghost managers remain separate and open the selected index only on demand.

Prompt budgets and recall policy live under `memory.knowledgeSystem`. Fork settings live under `memory.contextManagement.forkedAgent`; the Layer 7 metrics label is not a configuration key. See the [migration guide](../../docs/en/05_memory_system.md).

Normal local dependencies are `blockcell-core`, `blockcell-runtime-api`, `blockcell-model-api`, and `blockcell-security`. Normal utility dependencies are `async-trait`, `tokio`, `serde`, `serde_json`, `tracing`, `uuid`, `tiktoken-rs`, `thiserror`, `dirs`, and `chrono`. Cache and recovery code use `chrono` in production. Development dependencies are `blockcell-storage` and `tempfile`.

This crate has no Agent or host-services dependency, including through development dependencies. Concrete tools and the forked execution loop remain outside the domain. Agent processing, routing, and metrics presentation remain in Agent.

## Tests

Run the domain suite serially because some tests exercise shared metrics and circuit breakers:

```sh
cargo test -p blockcell-memory --lib -- --test-threads=1
```

Focused runner regressions cover selected scopes, partial-write rollback, scan rejection, error propagation, cursor commit behavior, and session backup/reset:

```sh
cargo test -p blockcell-memory --lib extraction::tests:: -- --test-threads=1
```

Check Agent execution compatibility and dependency boundaries:

```sh
cargo test -p blockcell-agent --lib auto_memory::extractor:: -- --test-threads=1
cargo test -p blockcell-agent --lib session_metrics::tests:: -- --test-threads=1
cargo test -p blockcell-agent --test memory_integration_test -- --test-threads=1
cargo test -p blockcell-agent --test acceptance_memory_learning -- --test-threads=1
python3 tests/test_domain_dependency_boundary.py
cargo check --workspace
```
