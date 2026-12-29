# Article 25: Turn a prompt into a hybrid Skill

[Developer index](./00_index.md) · [中文](../25_skill_intermediate.md)

Keep judgment in `SKILL.md` and move repeatable work into a local asset when the same inputs must give identical results. A report generator is a good boundary: the model chooses the outline, but a script renders the file and checks that it can be opened.

```text
report_builder/
├── meta.yaml
├── SKILL.md
├── scripts/render.py
└── templates/report.html
```

## Define a small command contract

Design the script so a developer can reproduce a failure without a model. An example interface, not a built-in BlockCell command:

```bash
python3 scripts/render.py --input report.json --output report.html
```

Specify accepted input fields, encoding, allowed output locations, overwrite policy and exit codes. A successful run might return `{"ok":true,"path":"report.html","sections":3}`. Reject malformed input before writing. A nonzero exit must not be reported as a successful export.

## Choose an execution path

| Tool | Purpose |
|---|---|
| `exec_local` | Run an allowed local executable or interpreter in the active Skill directory. |
| `exec_skill_script` | Run a packaged asset. Rhai runs in process; other supported assets use a process. |

Declare the minimum required capabilities in `meta.yaml`. Tell the model when to use the Skill, how to locate its assets, which inputs are required and what success looks like. The host still checks permissions. Do not construct shell commands by concatenating untrusted text or rely on the caller’s working directory.

## Verify the handoff

Run the script directly on a fixture, then exercise the Skill in an authorized workspace. Check the actual file, not just the script’s message. Repeat with missing input, missing dependencies and an existing destination. Use `blockcell skills show ppt-generator` to inspect a packaged example when installed. Continue with [testing and release](./26_skill_advanced.md).
