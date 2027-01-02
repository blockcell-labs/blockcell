# Quick Start

**BlockCell** runs on the desktop, in a terminal or in a browser. Pick one way to start. Existing users should read the [upgrade notes for their release](CHANGELOG.en.md).

## Start with Desktop

1. Choose a `blockcell-desktop-` package from [GitHub Releases](https://github.com/blockcell-labs/blockcell/releases): `.dmg` for macOS, `.deb` or `.AppImage` for Linux x86_64, or `.msi` or `.exe` for Windows x86_64. Verify the SHA-256 digest against `checksums.txt` from the same release.
2. Open Desktop, choose **Configure model**, test the connection, save and restart the gateway. Start a conversation and ask “What is the percentage increase from 930 to 1,185?” Expect about **27.4%**.
3. Inspect requests and tools in **Run** and token usage in **Context**. For phone access on a trusted network, enable **Settings → Web Remote Access**.

Desktop bundles its own gateway, so do not start a second `blockcell gateway`. Plugin development and local ZIP installation work on macOS and Windows. Opening arbitrary project folders still requires macOS. See the [Desktop guide](desktop/README.md).

## 1) Install the CLI

The remaining steps cover a single agent on the CLI and standalone gateway. For multiple channel accounts and agent routing, see the [multi-agent guide](QUICKSTART.multi-agent.md).

### Option A: Download or use the install script

Download a `blockcell-v` archive from [GitHub Releases](https://github.com/blockcell-labs/blockcell/releases), extract it and add the executable's directory to `PATH`. On macOS and Linux, you can also use the install script:

```bash
curl -fsSL https://raw.githubusercontent.com/blockcell-labs/blockcell/refs/heads/main/install.sh | sh
export PATH="$HOME/.local/bin:$PATH"
blockcell --version
```

The script installs the latest release to `~/.local/bin` by default. To pin a release, replace the final `sh` in the pipeline with `BLOCKCELL_VERSION=vX.Y.Z sh`, substituting the actual release tag for `vX.Y.Z`.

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
