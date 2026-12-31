<p align="center">
  <img src="desktop/src-tauri/icons/icon.png" width="88" height="88" alt="BlockCell">
</p>

<h1 align="center">BlockCell</h1>

<p align="center"><strong>Run a team of AI agents on your own computer or server.</strong></p>

<p align="center">
  <a href="README.md">简体中文</a> ·
  Website: <a href="https://blockcell.dev">https://blockcell.dev</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="#desktop-plugin-development">Plugins</a> ·
  <a href="docs/en/00_index.md">Developer docs</a> ·
  <a href="https://github.com/blockcell-labs/blockcell/releases/latest">Download</a>
</p>

<p align="center">
  <a href="RELEASE_NOTES_v0.2.0.en.md">v0.2.0 release notes and upgrade guide</a> · Rust · <a href="LICENSE">MIT</a>
</p>

BlockCell can edit code and run tests in projects you authorize. It can also analyze spreadsheets, operate a browser, and send scheduled reports to a team chat. You choose the model, the working directory, and which actions need approval.

**Desktop, WebUI V2, and the CLI share one Rust runtime.** Review file changes on your desktop, script a task in the terminal, or follow a job on a remote machine from your browser.

![BlockCell Desktop in dark mode with an interactive chart comparing daily orders across two weeks](screenshot/desktop-en.png)

*Desktop · Compare two weeks of sample orders. Select “This week” or “Last week” to switch series, then open the detail view to check individual days.*

## Quick start

### 1. Choose Desktop or the CLI

Download a package from [GitHub Releases](https://github.com/blockcell-labs/blockcell/releases) and verify its SHA-256 digest against `checksums.txt` from the same release. Desktop includes its own gateway. **No separate CLI installation is required.**

| Platform | Desktop · `blockcell-desktop-…` | CLI · `blockcell-v…` |
| --- | --- | --- |
| macOS · Apple Silicon (`arm64`) / Intel (`amd64`) | `.dmg` | `.tar.gz` |
| Linux · x86_64 | `.deb` / `.AppImage` | `.tar.gz` |
| Windows · x86_64 | Portable `.exe` / `.msi` installer | `.zip` |

**Single-file Windows edition** (releases after v0.2.0): download `blockcell-desktop-…-windows-amd64.exe` and optionally rename it to `BlockCell.exe`. Double-click to open Desktop or run `.\BlockCell.exe status` or `.\BlockCell.exe agent` in PowerShell. No separate `blockcell.exe` is needed. The GUI requires WebView2; use the MSI if the runtime is missing. Settings and sessions stay in `%USERPROFILE%\.blockcell`, not in the EXE. To update, quit the app and replace the Desktop EXE or install the new MSI instead of using the CLI's `upgrade` command.

**Desktop:** If no model is configured, the setup wizard opens on first launch. Enter the API base URL, API key and model ID for an OpenAI-compatible endpoint, or choose a provider preset or local model. **Test connection and start** sends a short, potentially billable request. On success, Desktop saves the settings and restarts its local gateway. If you skip setup, choose **Configure model** on the new chat screen to reopen it. Desktop supports plugin development on macOS and Windows. Opening arbitrary project folders still requires macOS.

**CLI:** Extract the archive and run `blockcell setup`. On macOS or Linux, you can also review the [install script](install.sh) and run the commands below. For development, [build from source](#build-from-source).

```bash
curl -fsSL https://raw.githubusercontent.com/blockcell-labs/blockcell/main/install.sh | sh
export PATH="$HOME/.local/bin:$PATH"
blockcell --version
blockcell setup
```

The wizard initializes a workspace under `~/.blockcell/` and saves your model settings in `config.json5`. Start with one model and skip messaging channels for now. Options include DeepSeek, Anthropic, OpenAI-compatible endpoints, and local Ollama. See [providers and proxies](docs/en/18_proxy_and_provider_config.md).

### 2. Check the model connection

Send the order question below in a new Desktop conversation, or run this in a terminal:

```bash
blockcell agent -m "We had 930 orders last week and 1,185 this week. Calculate the increase in orders and the growth rate. Show your work."
```

Expect **255 more orders** and about **27.4% growth**. Run `blockcell agent` without `-m` for an interactive session. If the connection fails, start with `blockcell doctor`.

### 3. Pick an interface

| Interface | How to start | Best for |
| --- | --- | --- |
| [Desktop](desktop/README.md) | Open the BlockCell app | Tracing runs, checking usage, previewing files and managing models |
| [WebUI V2](webui-v2/README.md) | Run `blockcell gateway` or enable **Settings → Web remote access** in Desktop | Finding conversations, handling approvals, and reviewing outputs from a browser or phone |
| [CLI](docs/en/17_cli_reference.md) | Run `blockcell agent` in a terminal | Interactive coding, one-shot tasks, scripts, and session replay |

## Inspect progress and usage in Desktop

Scroll back through a long conversation without losing your place, or queue another ordinary message for the next turn. **Settings → Appearance → Work steps** lets you choose compact, standard or detailed steps without changing the final answer.

| Question | Where to look in the conversation sidebar |
| --- | --- |
| What took so long? | **Run** groups requests, tools, approvals and subtasks by turn. Filter for errors and retries. |
| How many tokens did this conversation use? | **Context** reports cumulative input, cache reads and writes, uncached input, output and cache hit rate. Missing values appear as `—`. |
| What is filling the context window? | **Context usage** estimates the system prompt, tool definitions, tool results and messages for the **latest primary request**, not the entire session. |

## Follow work from a browser

Run `blockcell gateway`, then open [http://localhost:18791/v2/](http://localhost:18791/v2/). The default build serves only WebUI V2. Unless you set a fixed password, the terminal shows a **12-character temporary password** for this run. The web password is separate from the API token.

![BlockCell WebUI V2 showing a CSV export release checklist with three of five checks still open](screenshot/webui-v2-en.png)

*WebUI V2 · Turn sample release notes into a filterable checklist. Ticking a box only changes the card. It does not run a test or schedule a job.*

Projects live on **the machine running the gateway**, not the device running the browser. A standalone gateway shares no projects by default. Set `BLOCKCELL_WEB_PROJECTS` to allow specific directories. If Desktop hosts WebUI V2, select projects in its remote access settings instead. You only need one host.

> Everyone who signs in shares the same workspace. There is no per-user isolation. Share the password only with people you trust, use a trusted network and HTTPS for remote access, and keep gateway ports off the public internet. See [gateway deployment and authentication](docs/en/08_gateway_mode.md).

## Give the team a coding task

Suppose a line break in an order note splits a single order into two rows during CSV export. From the project directory, describe the failure and what a fix must preserve:

```bash
blockcell agent --mode coding -m "Fix CSV export so a note containing line breaks, commas, or double quotes reads back as one intact record. Reproduce the bug with the existing test framework, fix it, and run the relevant tests. Report the changes, commands you ran, and anything you could not verify."
```

- **Understand the project.** The agent can inspect a workspace snapshot, Git changes, and symbol references. LSP queries require the appropriate language server on the host.
- **Delegate when useful.** The lead agent can handle a small fix directly. For work spanning multiple modules, it can assign independent parts to subagents, integrate their changes, and check the result against the original request.
- **Inspect the evidence.** Review the patch with `git diff`. Run `blockcell session list` to find sessions with event logs, then `blockcell session replay <session-id>` to inspect model requests, tool calls, and results.

You can also ask for a change in ordinary chat. The agent can load coding context for the current turn when editing source files or running checks. The lead and subagents share project rules and tool instructions. Access policies still determine which files and tools they can use. See [subagent collaboration](docs/en/11_subagents.md) and [path access policies](docs/en/22_path_access_policy.md).

## Desktop plugin development

**A Skill gives an agent a repeatable workflow. A Desktop plugin gives you an interactive tool you can reopen.** A personal ledger, for example, lets you record daily expenses without sending each transaction to a model.

### Build a personal ledger in chat

Start a new conversation in Desktop on macOS or Windows and try this prompt:

> Build a personal ledger plugin. Put a form for the date, category, amount, and note on the left. On the right, show monthly income, expenses, and balance, with a donut chart of spending by category. Let me edit or delete any entry. Track amounts to two decimal places. Keep the ledger on this computer so I can close it and pick up where I left off.

1. Review the features, acceptance criteria and suggested permissions in the plugin plan. The form, totals and chart belong in one ledger. If you see multiple plugins, choose **Adjust plan → Merge into one plugin**.
2. Confirm creation and project trust to link the conversation to the source project. Development access does not grant runtime permissions.
3. After the source checks pass, choose **Preview plugin** and verify the totals with sample data. Review the code and permissions before installing and enabling the plugin. **Preview data is temporary.** Close and reopen the installed plugin to verify that your entries persist.

![Personal ledger plugin preview with an entry form, monthly totals, a spending breakdown, and editable transactions](screenshot/desktop-ledger.png)

*Bundled ledger template · With ¥3,000 in income, ¥59 for shopping, ¥6 for transit, and ¥32.50 for lunch, expenses total ¥97.50 and the balance is ¥2,902.50. Change lunch to ¥30 and the balance should update to ¥2,905.*

### Try the ledger template from source

You can also adapt the [personal ledger template](desktop/examples/templates/ledger). Its [`manifest.json`](desktop/examples/templates/ledger/manifest.json) requests only a workspace view and private plugin storage. [`main.js`](desktop/examples/templates/ledger/main.js) stores amounts as integer hundredths of a yuan and calculates monthly totals. [`styles.css`](desktop/examples/templates/ledger/styles.css) controls the layout and styling. The template runs without a network connection or model calls.

Run this command from the repository root to create `desktop/examples/templates/ledger.zip`. In the Plugin Center, choose **Import ZIP** or drag the archive onto the page. Review the source and permissions before confirming installation. The online marketplace is not yet available on Windows.

```bash
(cd desktop/examples/templates/ledger && zip -X ../ledger.zip manifest.json main.js styles.css)
```

[Plugin guide](desktop/plugin-sdk/README.md) · [SDK v1 types](desktop/plugin-sdk/index.d.ts) · [All templates](desktop/examples/templates)

## Automate recurring work

| Goal | How to do it |
| --- | --- |
| Generate a weekly order report | Write a [Skill](docs/en/24_skill_beginner.md) that reads the data, checks totals, and produces the report. Schedule it in Desktop and view the schedule with `blockcell cron list`. |
| Send reports to a team chat | Keep the gateway running, connect [Slack, Telegram, Discord, Feishu, or another channel](docs/en/06_channels.md), and route accounts to [different agents](QUICKSTART.multi-agent.md). |
| Work with existing systems | Connect external tools through [MCP](docs/en/19_mcp_servers.md) or use [browser automation](docs/en/07_browser_automation.md) for web workflows. |
| Choose models for different jobs | Configure candidates and failover in a [model pool](docs/en/20_provider_pool.md), then use [model routing](docs/en/28_model_router.md) to select a model by task. |

**Skills can evolve.** Suppose a new column in the orders file breaks your `weekly_orders` skill. Use [skill evolution](docs/en/09_self_evolution.md) to update the parsing rules, then inspect the history with `blockcell evolve show weekly_orders`. If the change makes things worse, you can roll back to a saved version.

## Memory, learning, and data access

**Ghost, automatic memory, and automatic learning** are off in new configurations. Enable them individually in Desktop under **Settings → Evolution & Memory**, then restart the gateway and any running CLI sessions. Turning off automatic memory does not disable manual memory management or conversation compaction.

A local runtime does not necessarily mean a local model. A remote provider receives the context needed for each request, which may include source code and tool output. Before using BlockCell on sensitive projects, review your provider, directory access, and tool policies. Protect the credentials in `~/.blockcell/config.json5`.

## Build from source

Use Rust 1.96, Node.js 22.6+, and npm. The default CLI embeds WebUI V2 at compile time, so build the frontend first:

```bash
git clone https://github.com/blockcell-labs/blockcell.git
cd blockcell
npm --prefix webui-v2 ci
npm --prefix webui-v2 run build
cargo build --locked --release -p blockcell
export PATH="$PWD/target/release:$PATH"
blockcell --version
```

Run `blockcell setup` on first use. If you only need the API and messaging channels, `blockcell gateway --no-webui` skips the web listener. Desktop is a separate Tauri project. See the [Desktop development guide](desktop/README.md#开发).

## The story behind BlockCell

> Simple parts, complex wholes.

BlockCell takes its name from the **Replicators** in *Stargate*. A single mechanical block can do very little on its own. Yet the same blocks that form a mechanical spider can also come together to build a starship.

We brought that idea to software. **Block** stands for the stable Rust runtime and the tools you can piece together. **Cell** stands for skills that can learn from failures, adapt, and evolve. Together, they let an agent learn new ways to work while keeping its foundations intact.

[Read the full naming story →](docs/en/14_name_origin.md)

## Documentation and community

- **Start here:** [Quick start](QUICKSTART.md) · [Documentation index](docs/en/00_index.md) · [CLI reference](docs/en/17_cli_reference.md) · [Changelog](CHANGELOG.en.md)
- **Develop:** [Architecture](docs/en/12_architecture.md) · [Tools](docs/en/03_tools_system.md) · [Memory](docs/en/05_memory_system.md) · [Skill evolution](docs/en/09_self_evolution.md) · [Hooks](docs/en/29_hook_system.md)
- **Get involved:** [Contributing](CONTRIBUTING.md) · [Report an issue](https://github.com/blockcell-labs/blockcell/issues) · [Discord](https://discord.gg/E8TXuHk9QZ) · [X](https://x.com/blockcell_ai)

BlockCell is licensed under the [MIT License](LICENSE). Thanks to the Rust, Tokio, SQLite, Rhai, OpenClaw, and NanoClaw communities.
