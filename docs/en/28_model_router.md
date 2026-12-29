# Article 28: ModelRouter and connection fallback

[Developer index](./00_index.md) · [中文](../28_model_router.md)

The [provider pool](./20_provider_pool.md) defines available models, credentials, priorities and weights. `routingStrategy` decides how to select from eligible entries. It does not create providers or supply missing credentials.

```json5
{
  agents: {
    defaults: {
      routingStrategy: "cost_optimized",
      modelPool: [
        { model: "small-model", provider: "local", priority: 5, weight: 3 },
        { model: "primary-model", provider: "remote", priority: 1, weight: 1 }
      ]
    }
  }
}
```

Replace both model IDs and provider names with entries from your [provider configuration](./18_proxy_and_provider_config.md). An agent can override the default strategy.

| Strategy | Behavior |
|---|---|
| `manual` | Default pool behavior: weighted selection within the highest-priority eligible group. |
| `cost_optimized` | Favor lower-priority entries for short contexts and higher-priority ones for longer contexts. Arrange priorities to match your cost assumptions. |
| `quality_first` | Prefer the highest-priority available model. |
| `latency_first` | Experimental: uses success history as a proxy, not a measured latency guarantee. |

A smaller `priority` number means higher priority. For `cost_optimized`, four messages or fewer select the group with the largest priority number. Ordinary selection skips dead and cooling entries and returns no candidate if none are healthy. The explicit probe path may try the earliest cooling entry.

## When fallback is safe

If the streaming call fails to establish a connection, an eligible connection error can mark that attempt and try another pool entry. Once a stream receiver exists, errors use normal stream recovery rather than silently splicing a second model into the same answer. Authentication errors, missing permissions or a malformed request are not reasons to assume failover will repair a configuration.

When investigating a surprising choice, check CLI `--model` / `--provider` overrides, per-agent settings, pool health, priorities and whether a stream had already opened. Retry, cooldown and model selection solve different problems.
