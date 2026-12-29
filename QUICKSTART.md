# Quick Start

This repo contains **blockcell**, a self-evolving AI agent framework in Rust.

- It runs as an interactive CLI (`blockcell agent`) or a daemon (`blockcell gateway`).
- It supports tool-calling, a built-in tool registry, background tasks/subagents, and a WebUI.

This guide is the recommended **single-agent best practice**.

If you want multi-agent routing with multiple channel accounts, use `QUICKSTART.multi-agent.md` instead.

## 1) Install

### Option A: Install script (recommended)

```bash
curl -fsSL https://raw.githubusercontent.com/blockcell-labs/blockcell/refs/heads/main/install.sh | sh
```

By default, this installs `blockcell` to `~/.local/bin`.

### Option B: Build from source

Prereqs: Rust 1.96+, Node.js 22.6+ and npm

```bash
npm --prefix webui-v2 ci
npm --prefix webui-v2 run build
cargo build --locked -p blockcell --release
export PATH="$PWD/target/release:$PATH"
```

The binary will be at `target/release/blockcell`.

## 2) Create config

For first-time setup, the recommended flow is:

```bash
blockcell setup
```

That creates `~/.blockcell/`, saves provider settings, and can also enable one external channel for you.

Minimal example (`~/.blockcell/config.json5`):

```json
{
  "providers": {
    "deepseek": {
      "apiKey": "YOUR_DEEPSEEK_API_KEY",
      "apiBase": "https://api.deepseek.com"
    }
  },
  "agents": {
    "defaults": {
      "model": "deepseek-flash",
      "provider": "deepseek",
      "maxContextTokens": 1048576,
      "reasoningEffort": "high"
    }
  }
}
```

Single-agent best practices:

- Keep everything on the implicit `default` agent first.
- Do not add `agents.list` unless you actually need separate routing or behavior.
- Start without external channels, or enable only one channel until the core workflow is stable.
- Keep `gateway.apiToken` and `gateway.webuiPass` set before exposing the daemon beyond localhost.

Optional single Telegram channel example:

```json
{
  "providers": {
    "deepseek": {
      "apiKey": "YOUR_DEEPSEEK_API_KEY",
      "apiBase": "https://api.deepseek.com"
    }
  },
  "agents": {
    "defaults": {
      "model": "deepseek-flash",
      "provider": "deepseek",
      "maxContextTokens": 1048576,
      "reasoningEffort": "high"
    }
  },
  "channels": {
    "telegram": {
      "enabled": true,
      "token": "123456:SINGLE_BOT_TOKEN",
      "allowFrom": ["alice"]
    }
  },
  "channelOwners": {
    "telegram": "default"
  },
  "gateway": {
    "host": "localhost",
    "webuiHost": "localhost"
  }
}
```

## 3) Run (interactive)

```bash
blockcell status
blockcell agent
```

Tips:

- `blockcell agent` enters the implicit `default` agent.
- Type `/tasks` to see background tasks.
- Type `/quit` to exit.

## 4) Start Gateway and WebUI V2

```bash
blockcell gateway
```

Open [WebUI V2](http://localhost:18791/v2/). Default builds serve only V2 and redirect `/` to `/v2/`. Run `blockcell gateway --no-webui` to skip the web listener.

- If `gateway.webuiPass` is unset, use the random 12-character password (letters and digits) printed on startup. It changes on restart. A configured password is neither replaced nor printed.
- After five consecutive password failures from one IP, the sixth attempt requires an image CAPTCHA. Success or five minutes without a failure clears the counter.
- The web password is separate from `gateway.apiToken`. Never paste the API token into the login form or a URL.

The API listens at `http://localhost:18790` by default. Before adding clients or a reverse proxy, read [Gateway authentication and deployment](docs/en/08_gateway_mode.md).
