# BlockCell v0.2.0 | Desktop, WebUI V2 and a shared coding team

[Website](https://blockcell.dev) · [简体中文](https://github.com/blockcell-labs/blockcell/blob/v0.2.0/RELEASE_NOTES_v0.2.0.md) · [Compare with v0.1.8](https://github.com/blockcell-labs/blockcell/compare/v0.1.8...v0.2.0)

**Desktop, WebUI V2 and the CLI now share one Rust coding runtime.** Start a fix in Desktop, inspect the changes, find out why a request retried, and check its token usage. Enable Web Remote Access to follow tasks and handle approvals from your phone on the same gateway.

## Choose a download

Desktop includes a matching gateway. You do not need a separate CLI installation. For terminal use or a server hosting WebUI V2, download the CLI alone.

| System | Desktop (`blockcell-desktop-v0.2.0-…`) | CLI (`blockcell-v0.2.0-…`) |
| --- | --- | --- |
| macOS · Apple Silicon / Intel | `darwin-arm64.dmg` / `darwin-amd64.dmg` | `darwin-arm64.tar.gz` / `darwin-amd64.tar.gz` |
| Linux · x86_64 | `linux-amd64.deb` / `linux-amd64.AppImage` | `linux-amd64.tar.gz` |
| Windows · x86_64 | `windows-amd64.msi` / `windows-amd64.exe` | `windows-amd64.zip` |

Download from [GitHub Releases](https://github.com/blockcell-labs/blockcell/releases/tag/v0.2.0) and check the SHA-256 digest against `checksums.txt`. **Native project authorization and Desktop plugins are currently macOS-only.** On first launch, configure a model in Desktop or run `blockcell setup` in a terminal.

## Before upgrading

| If you use… | What changes in v0.2.0 |
| --- | --- |
| The original WebUI | `blockcell gateway` serves only WebUI V2 by default. Open `http://localhost:18791/v2/`; `/` redirects there. Use `--no-webui` for an API-only gateway. |
| A reverse proxy or custom login page | Keep the `/v2/` prefix and forward the required API and WebSocket requests. Replace `/v1/auth/login` with `/v1/auth/web-login` for web sign-in. |
| Generated web passwords | Passwords now contain 12 letters and digits, without the `bc_` prefix. A standalone gateway prints a new one at startup unless a password is configured. Existing fixed passwords and API tokens do not change. |
| Intent-based tool restrictions | `intentRouter.toolSelection` defaults to `rank`. Follow-ups such as “continue” keep the configured tool set. If you rely on per-turn filtering, set `gate` explicitly and review `denyTools` and directory permissions. |
| Ghost, automatic memory or automatic learning | All three are off in new configurations. Explicit settings are preserved. Change them in Desktop under Settings → Evolution & Memory, then restart the gateway and any running CLI sessions. |

After five consecutive failed passwords from an IP, the sixth attempt requires an image CAPTCHA. Web passwords and API tokens are not interchangeable. The legacy client requires a source build with `webui-legacy` and may be removed later. Do not expose it to the public internet.

## What's new

### Desktop: follow a task from request to result

- Chat separates progress updates, work steps and the final answer. Choose compact, standard or detailed steps, scroll up without losing your place, and edit or remove ordinary messages waiting in the queue.
- The **Run** panel groups model requests, tool calls, approvals, subtasks and compactions by turn. Filter for errors and retries to investigate delays.
- **Context** reports cumulative usage, cache hit rate, cache reads and writes, uncached input and output. Estimates for the most recent primary request break down the system prompt, tool definitions and messages. They are not billing figures. Unreported values appear as `—`.
- Explore interactive charts and preview files and images. Context menus, small-screen layout and startup theme handling have also been improved.

### macOS plugins: turn a conversation into a reusable tool

Try “Build a personal ledger plugin with monthly totals and a spending breakdown.” Review features, acceptance criteria and suggested permissions in the plan. Adjust or merge plugins before confirming project creation. Development access does not grant runtime permissions such as network access.

Desktop checks the manifest, script syntax and entry point. Preview the plugin in isolation and review the code before installing and enabling it. Preview entries do not carry over to the installed ledger. SDK v1 includes UI components, types and a [personal ledger template](https://github.com/blockcell-labs/blockcell/tree/v0.2.0/desktop/examples/templates/ledger).

### WebUI V2: follow work from your browser or phone

- Search sessions, review progress, handle approvals, inspect shared files and download results. Either Desktop or a standalone gateway can host WebUI V2.
- A standalone gateway shares no projects by default. Set `BLOCKCELL_WEB_PROJECTS` to opt in. In Desktop, choose shared projects under Settings → Web Remote Access and scan the QR code on a trusted LAN.
- Files stay on the gateway host. Signed-in users share one workspace without tenant isolation. Restrict access to trusted users and use HTTPS for remote deployments.

### Coding: delegate and verify against the original request

- Ordinary chat can load project rules and coding context for a source edit or verification step without forcing unrelated follow-ups into coding mode.
- The lead agent can handle small edits directly or delegate independent modules, integrate the changes and check the result against the request. `agents.defaults.codingWorkers` defaults to `3` and accepts `1` through `4`.
- Agents reuse workspace snapshots filtered by project grants. All three interfaces share Git inspection and LSP queries, with improved server reuse, timeouts and diagnostic refresh.
- File edits, patches and plan updates have been improved. Failed checks retain the command, working directory and workspace revision so you can distinguish a failed test from one that never ran.

## Runtime and diagnostics

- The gateway adds `GET /v1/session-stats` and `GET /v1/session-trajectory`. Use `blockcell session list` and `blockcell session replay <session-id>` to inspect sessions with event logs.
- Compaction keeps questions with their answers where possible and leaves the pending request outside the summary. Oversized messages retain their beginning and end within budget.
- Model requests distinguish response headers, first usable output and stream interruptions. The Responses client handles SSE and JSON and waits for complete arguments and a terminal event before handing off tool calls.
- `grep` accepts path and file-pattern filters and checks read access for each file in recursive searches.

## Build from source

Use Rust 1.96, Node.js 22.6+ and npm in the `v0.2.0` source tree. **Build WebUI V2 first** so the default CLI can embed it:

```bash
npm --prefix webui-v2 ci
npm --prefix webui-v2 run build
cargo build --locked --release -p blockcell
./target/release/blockcell --version
```

Expect `blockcell 0.2.0`. Run `./target/release/blockcell setup` for first-time setup. Desktop uses a separate Tauri project.

[Quick start](https://github.com/blockcell-labs/blockcell/blob/v0.2.0/QUICKSTART.md) · [Gateway and authentication](https://github.com/blockcell-labs/blockcell/blob/v0.2.0/docs/en/08_gateway_mode.md) · [Desktop guide](https://github.com/blockcell-labs/blockcell/blob/v0.2.0/desktop/README.md) · [Plugin SDK](https://github.com/blockcell-labs/blockcell/blob/v0.2.0/desktop/plugin-sdk/README.md) · [Changelog](https://github.com/blockcell-labs/blockcell/blob/v0.2.0/CHANGELOG.en.md)
