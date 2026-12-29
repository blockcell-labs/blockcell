# Article 29: Lifecycle hooks

[Developer index](./00_index.md) · [中文](../29_hook_system.md)

Hooks run local commands for selected events. They are useful for notifications, formatting and auditing, not for granting or denying tool access. Put trusted configuration in `~/.blockcell/hooks.yaml`.

```yaml
version: 1
hooks:
  - event: session_start
    command: "printf 'session started\\n' >> ~/blockcell-events.log"
    timeout: 3
  - event: post_tool_use
    matcher: "write_file|edit_file|apply_patch"
    command: "printf 'edit tool returned\\n' >> ~/blockcell-events.log"
    timeout: 3
```

`event` and `command` are required. The optional `matcher` filters tool names with glob patterns separated by `|`. `timeout` is measured in seconds and defaults to 30. A missing or unreadable configuration does not block ordinary agent work.

| Event | When to expect it |
|---|---|
| `session_start` | The first message arrives for a session without persisted history. |
| `user_prompt` | A user message enters the main processing loop. |
| `pre_tool_use` | A tool enters the execution pipeline, before policy and path checks. A later denial may prevent a result event. |
| `post_tool_use` | The tool returns a result. Inspect the result before treating it as success. |
| `agent_stop` | Before the final response is persisted and delivered. |

Do not assume `session_end` or `compaction` has a universal trigger. Disabled tools do not enter the execution pipeline. Matching hooks run in order with separate timeouts. Failure or timeout is reported rather than blocking the agent.

## Safe operation

Inputs such as `{command}`, `{file_path}` and `{result}` may originate outside your trust boundary. Do not turn them into shell code or record secrets. Prefer a fixed command with minimal privileges. Check `hook_execution` audit events for outcome, timeout and duration. For enforcement use tool policies and [path access rules](./22_path_access_policy.md), not hook exit codes.
