# blockcell Technical Article Series: “A Self-Evolving AI Agent Framework”

Choose an entry point: `blockcell agent` runs in the terminal; `blockcell gateway` serves [WebUI V2](./08_gateway_mode.md). Desktop can host remote access separately. All three share the coding runtime. Ghost, automatic memory and automatic learning default to off.

> [中文](../00_index.md) · [Single-agent quick start](../../QUICKSTART.md) · [Multi-agent quick start](../../QUICKSTART.multi-agent.md) · [Changelog](../../CHANGELOG.en.md)

---

## Series overview

blockcell is an open-source AI agent framework written in **Rust**. It is not just a chat interface — it is an AI workbench that can execute tasks, keep memory, integrate tools, run channels, and evolve itself over time.

This series covers the product from first use to advanced architecture topics, including:

- what blockcell is and how to get started
- tools, skills, memory, channels, browser automation, and gateway mode
- self-evolution, subagents, Ghost, and the Hub community
- production-facing topics such as the CLI, provider config, MCP, provider pools, multi-profile intent routing, and multi-agent configuration

For the naming story, see:

*Appendix: [Name origin](./14_name_origin.md)*

---

## Table of contents

| # | Title | Key topics | Best for |
|----|------|-----------|---------|
| 01 | [What is blockcell?](./01_what_is_blockcell.md) | project positioning, core capabilities, and how it differs from a simple chatbot | Everyone |
| 02 | [5-minute quickstart](./02_quickstart.md) | installation, initialization, first chat, and gateway startup | Beginners |
| 03 | [Tool system](./03_tools_system.md) | built-in tools, invocation model, and tool execution flow | Beginners |
| 04 | [Skill system](./04_skill_system.md) | Rhai, `SKILL.md`, custom skills, and hot reload | Beginners |
| 05 | [Memory system](./05_memory_system.md) | SQLite + FTS5, persistent memory, and automatic injection | Intermediate |
| 06 | [Multi-channel access](./06_channels.md) | Telegram, Slack, Discord, Feishu, DingTalk, and WeCom | Intermediate |
| 07 | [Browser automation](./07_browser_automation.md) | CDP, accessibility tree, and web automation workflows | Intermediate |
| 08 | [Gateway mode](./08_gateway_mode.md) | WebUI V2, authentication, HTTP, WebSocket and reverse proxy | Intermediate |
| 09 | [Self-evolution](./09_self_evolution.md) | error-triggered upgrades, repair loops, and rollout ideas | Advanced |
| 10 | [Finance in practice](./10_finance_use_case.md) | stock and crypto monitoring, alerts, and report workflows | Hands-on |
| 11 | [Subagents and task concurrency](./11_subagents.md) | AgentTeam, integration review and standalone background tasks | Advanced |
| 12 | [Architecture deep dive](./12_architecture.md) | Rust crate layout, system boundaries, and core modules | Advanced |
| 13 | [Message processing & evolution lifecycle](./13_message_processing_and_evolution.md) | the full path from input message to tools, memory, and evolution | Advanced |
| 14 | [Name origin](./14_name_origin.md) | why the project is called blockcell | Appendix |
| 15 | [Ghost Agent](./15_ghost_agent.md) | background maintenance, memory gardening, and community sync | Advanced |
| 16 | [Agent2Agent Community (Blockcell Hub)](./16_hub_community.md) | node discovery, skill distribution, and the autonomous-network direction | Advanced |
| 17 | [CLI Reference](./17_cli_reference.md) | current command surface, options, shortcuts, and operator workflows | Intermediate |
| 18 | [Proxy and Provider Configuration](./18_proxy_and_provider_config.md) | `config.json5`, provider resolution, proxy precedence, and administrative configuration revisions | Intermediate |
| 18 supplement | [Static plugins](./18_static_plugins.md) | selection, host wiring, extension points and checks | Advanced |
| 19 | [MCP Server Integration](./19_mcp_servers.md) | standalone `mcp.json` / `mcp.d`, template-based setup, and agent visibility binding | Intermediate |
| 20 | [Provider Pool — Multi-Model High Availability](./20_provider_pool.md) | `modelPool`, priority, weight, failover, and CLI overrides | Advanced |
| 21 | [intentRouter Multi-Agent Configuration Guide](./21_intent_router_profiles.md) | agent profile binding, intentRouter profiles, tool composition, and examples | Advanced |
| 22 | [Path Access Policy](./22_path_access_policy.md) | `path_access.json5`, allow/confirm/deny rules, built-in sensitive path protection | Intermediate |
| 23 | [Weixin Integration Guide](./23_weixin_integration.md) | Weixin QR-code login, owner binding, and multi-account routing | Intermediate |
| 24 | [Your first Skill](./24_skill_beginner.md) | metadata, instructions and validation | Beginner |
| 25 | [Hybrid Skills](./25_skill_intermediate.md) | local assets and execution contracts | Intermediate |
| 26 | [Testing and releasing Skills](./26_skill_advanced.md) | fixtures, compatibility and rollout | Advanced |
| 27 | [Ghost Native learning](./27_ghost_learning_design.md) | capture, write, recall and review boundaries | Advanced |
| 28 | [ModelRouter](./28_model_router.md) | routing strategies and connection fallback | Advanced |
| 29 | [Lifecycle hooks](./29_hook_system.md) | events, matchers, timeouts and audit | Advanced |

---

## Suggested reading paths

**Brand new to blockcell:** 01 → 02 → 03 → 04

**Want to deploy quickly:** 01 → 02 → 06 → 08 → 17

**Need production configuration guidance:** 02 → 08 → 17 → 18 → 19 → 20 → 21

**Want the internal architecture:** 11 → 12 → 13 → 15 → 16

**Building Skills:** 04 → 24 → 25 → 26

**Working on the coding runtime:** 03 → 11 → 12 → 21 → 22 → 29

---

## Project info

- **GitHub**: https://github.com/blockcell-labs/blockcell
- **Website**: https://blockcell.dev
- **License**: MIT

---

*This series is maintained against the current blockcell codebase, and behavior descriptions are written to match the implementation as it exists today.*
