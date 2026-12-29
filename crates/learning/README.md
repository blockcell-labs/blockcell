# blockcell-learning

Learning owns learning decisions and review orchestration: Ghost boundary policy,
memory/skill nudges, deduplication, throttling, review reservation/completion guards,
boundary-job coalescing, and Ghost metrics.

Ghost background review also lives here, including its restricted tool roster,
two-round policy, prompts, action/output aggregation, completion and failure
classification, lease claiming, heartbeat, and conditional review recording.
Retryable/permanent outcomes use the existing ledger contract. Persistence and
lease transactions remain backend responsibilities.

## Host boundary

`ReviewServices` supplies typed resources: the ledger, an independently owned
Ghost provider manager, tool executor/runtime, skill catalog, review memory store,
skill file store, and tool-result store. The Agent adapter forwards its selected
resources through this trait. Learning does not construct local backend fallbacks
or depend on Agent's context builder. Each review shuts down its own provider
manager; it does not own the main runtime's manager.

`LearningCoordinator::for_config` assembles policies using the existing independent
Ghost-capture and self-improve-review gates. The host retains message execution,
the forked-agent main loop, backend selection, and concrete model/tool execution.
The extraction preserves existing permissions and cancellation behavior.

Hosts can supply a `LearningPolicy` through `AgentServices::with_learning_policy`
or `LearningCoordinator::with_policy`. It selects the nudge configuration and
decides Ghost boundaries using the current thresholds. Capture gates and session
isolation run before custom decisions. Reloading thresholds keeps the strategy.
`TurnReview` owns one reservation through a memory-to-combined upgrade; dropping
it before dispatch cancels the reservation without starting completion cooldown.

## Compatibility and shared state

The original `blockcell_agent` module paths remain available through reexports;
background-review functions retain their old signatures through thin wrappers.
Reexported types have the same identity as the Learning types. Runtime consumers
share the same coordinator instance and its boundary-job queue, throttle, and
dedup state. The coordinator is scoped to its runtime, not a process singleton.
Ghost metrics use one Learning-owned registry keyed by `Paths::base`; compatibility
imports access that same registry rather than creating another singleton.

## Dependencies

Local dependencies are `blockcell-core`, `blockcell-runtime-api`, `blockcell-memory`,
`blockcell-model-api`, and `blockcell-tool-api`. Neither normal nor development
dependency closures may lead back to `blockcell-agent` or `blockcell-host-services`.
Memory must not depend back on Learning. Cross-domain persistence and execution
access use the existing typed API contracts.
