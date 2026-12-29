# Article 27: Ghost Native learning boundaries

[Developer index](./00_index.md) · [中文](../27_ghost_learning_design.md)

Ghost, automatic memory and automatic learning are off in new configurations across CLI, Desktop and WebUI V2. Desktop settings manage them. Existing explicit settings matter; check the effective configuration rather than assuming an upgrade changed it.

## Which switch does what?

| Setting | Meaning |
|---|---|
| `agents.ghost.enabled` | Scheduled [Ghost maintenance](./15_ghost_agent.md) in Gateway, not the capture policy itself |
| `agents.ghost.learning.captureEnabled` | Capture eligible learning events; the Desktop Ghost switch also manages this setting |
| `agents.ghost.learning.writeEnabled` | Permit formal knowledge writes rather than shadow output |
| `agents.ghost.learning.recallEnabled` | Permit learned information to be recalled into a later context |
| `memory.memorySystem.autoMemoryEnabled` | Automatic memory, separate from manual file edits |
| `memory.learningSystem.enabled` | Learning service gate; explicit `false` can suppress Ghost learning as well |

The Desktop automatic learning switch also manages `selfImprove.nudge.enabled` and `selfImprove.review.enabled`. An omitted learning gate is not equivalent to an explicit veto. Older configurations can fall back to `agents.ghost.learning.enabled` and `shadowMode`; use explicit capture, write and recall settings for new configuration.

## From a task to reusable knowledge

When enabled, the agent can capture useful evidence at turn end or before compaction, session rotation, session end or completion of a delegation. Boundary jobs use a frozen history snapshot. Background review should retain a stable preference or verified project fact, not a transient TODO, raw tool log or credential.

Durable preferences belong in `USER.md`; project knowledge belongs in `memory/MEMORY.md`. The index supports retrieval, not ownership of the source text. Creating a reusable Skill is a separate workflow. Scheduled maintenance and low-frequency review are not prerequisites for every chat request.

## Diagnosing a missing memory

Check capture first, then whether output was shadow-only, then the active agent, workspace, recall policy, source list and prompt budget. A successful background job does not guarantee injection into every turn. Disabling automation does not erase existing knowledge or sessions. See [memory and retrieval](./05_memory_system.md).
