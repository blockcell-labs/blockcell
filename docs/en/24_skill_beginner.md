# Article 24: Write your first Skill

[Developer index](./00_index.md) · [中文](../24_skill_beginner.md)

Start with a task whose result you can judge without a script. For example, turn meeting notes into decisions, owners and open questions. A prompt-only Skill is enough. Create `skills/notes_helper/` in your workspace and add two files.

## `meta.yaml`: describe the capability

```yaml
name: notes_helper
description: "Organize supplied meeting notes into a concise handoff"
tools: []
fallback:
  strategy: degrade
  message: "Please provide the notes you want me to organize."
```

This example works on text supplied by the user. It does not need shell access or file writes. Declaring a tool does not override the agent’s policy.

## `SKILL.md`: define the outcome

```markdown
# Notes Helper

Use for meeting notes. If no notes are supplied, ask for them.

1. Separate decisions from proposals.
2. Capture each action with its owner and due date when stated.
3. Mark missing owners and dates as unknown. Do not invent them.

Return three sections: Decisions, Actions, Open questions.
```

## Validate and try it

From the workspace, run:

```bash
blockcell skills test ./skills/notes_helper -i "Sam will draft the outline. The launch date is undecided."
blockcell skills reload
blockcell skills list
blockcell skills show notes_helper
```

`skills test` checks the package and supported entry files. It does not replay a full model conversation. In a new session, ask the agent to organize the example. Sam should own the outline, no due date should be invented, and the launch date should stay open. Try empty input as well.

If the Skill is missing, verify the workspace, folder, name and enabled state. If it is found but produces inconsistent results, tighten the instructions and examples before adding code. Continue with [hybrid Skills](./25_skill_intermediate.md).
