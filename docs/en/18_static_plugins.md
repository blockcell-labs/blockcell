# Static plugins: selection, host wiring and checks

[Developer index](./00_index.md) · [中文](../18_static_plugins.md)

Static plugins are Rust components compiled into the host. A configuration chooses from that catalog; it does not download libraries, install a frontend extension or grant a tool permission. For external processes see [MCP](./19_mcp_servers.md). For task instructions see [Skills](./04_skill_system.md).

## From catalog to running instance

1. The host collects descriptors available in this build. A process-scoped plugin can provide a channel or background job; an agent-scoped plugin can contribute a tool package.
2. The host resolves a `HostPluginPlan` from the configuration. It checks IDs, dependencies, scopes and enabled agents before constructing services.
3. Factories register the selected services and tools. The runtime still applies per-agent capabilities, execution policy, path controls and approvals. A selected channel also needs credentials and an owner.

## Selecting components

Merge a fragment like this into `~/.blockcell/config.json5`, preserving the other fields of the `support` agent:

```json5
{
  plugins: { exclude: ["job.dream"] },
  agents: {
    list: [{ id: "support", plugins: { exclude: ["tools.data"] } }]
  }
}
```

The root applies process-wide. `agents.defaults.plugins` and `agents.list[].plugins` further narrow agent-level choices. Omit a selection to inherit. Use `exclude` to remove one component. `only` is an exhaustive allowlist: at the root, `only: []` selects no plugins, including channels and jobs. Children cannot restore a parent exclusion. Reject unknown, uncompiled, duplicated or wrong-scope IDs rather than silently ignoring them.

## Change and verify

Use administrative credentials, not a WebUI V2 session. `GET /v1/config/plugins` reports selection, scope, dependencies and the deciding configuration path. `PUT /v1/config/plugins` accepts the current `previous` selection and the desired `selection`. Re-read on conflict. `restartRequired` compares selections; it is not a service health probe. `POST /v1/config/reload` validates the file but does not replace running factories.

For a new plugin, define its descriptor and factory in the owning domain, register them in the host, then verify both a selected and an excluded configuration. Test restricted agents separately. When changing a process service, check startup failure, rollback and shutdown as well as successful registration.

```bash
make webui-dist
cargo build --locked -p blockcell
cargo test --locked -p blockcell plugin_plan
```

See [host configuration validation](../../bin/blockcell/src/commands/host_config.rs) and [tool profiles](./21_intent_router_profiles.md).
