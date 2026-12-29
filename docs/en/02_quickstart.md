# Article 02: Get Started with blockcell in 5 Minutes — From Installation to Your First Chat

[Developer index](./00_index.md) · [中文](../02_quickstart.md)

---

## Preface

In the previous article, we introduced what blockcell is. In this one, we’ll get hands-on and have it running within 5 minutes.

**What you need:**
- A macOS or Linux computer (Windows is also supported; this article uses macOS as the example)
- An LLM API key (OpenAI, DeepSeek, Kimi are all fine — we’ll cover how to choose)

---

## The fastest 5-minute path (follow these steps)

If you only want the quickest successful run, do these 4 steps:

1. Install: run the installer script
2. Configure: `blockcell setup` (interactive wizard; creates config and validates it)
3. Start: `blockcell agent` and send a test message
4. Start: `blockcell gateway`

Open [WebUI V2](http://localhost:18791/v2/). Default builds serve only V2 and redirect `/` to `/v2/`. Run `blockcell gateway --no-webui` to skip the web listener.

- If `gateway.webuiPass` is unset, use the random 12-character password (letters and digits) printed on startup. It changes on restart. A configured password is neither replaced nor printed.
- After five consecutive password failures from one IP, the sixth attempt requires an image CAPTCHA. Success or five minutes without a failure clears the counter.
- The web password is separate from `gateway.apiToken`. Never paste the API token into the login form or a URL.

The rest of this article goes deeper (provider choices, multi-agent layout, common commands, FAQ, deployment suggestions).

---

## Step 1: Install

### Option A: One-line install script (recommended)

```bash
curl -fsSL https://raw.githubusercontent.com/blockcell-labs/blockcell/refs/heads/main/install.sh | sh
```

After installation, the `blockcell` command will be available under `~/.local/bin/`. If your shell can’t find it, add that path to your `PATH`:

```bash
echo 'export PATH="$HOME/.local/bin:$PATH"' >> ~/.zshrc
source ~/.zshrc
```

### Option B: Build from source

If you want to compile it yourself (requires Rust 1.96+, Node.js 22.6+ and npm):

```bash
git clone https://github.com/blockcell-labs/blockcell.git
cd blockcell
npm --prefix webui-v2 ci
npm --prefix webui-v2 run build
cargo build --locked -p blockcell --release
mkdir -p ~/.local/bin
cp target/release/blockcell ~/.local/bin/
```

### Verify installation

```bash
blockcell --version
# blockcell 0.x.x
```

---

## Step 2: Configure (the `setup` wizard is recommended)

```bash
blockcell setup
```

This command will:
1. Create the `~/.blockcell/` directory structure
2. Let you choose an LLM provider
3. Save the API key and model
4. Optionally configure one external channel
5. Validate the saved provider configuration
6. Auto-bind a newly configured external channel to the `default` agent when no owner is set yet
7. If you later want one account / bot on the same channel to use a different agent, add `channelAccountOwners.<channel>.<accountId>`

The directory structure looks like this:

```
~/.blockcell/
├── config.json5          # Main config
├── sessions/            # Session history for the default agent
├── audit/               # Audit logs for the default agent
├── workspace/           # Default agent workspace
│   ├── memory/          # Memory database
│   ├── skills/          # User-installed skills
│   ├── media/           # Screenshots, audio, etc.
└── agents/              # Non-default agents (created on demand)
    └── ops/
        ├── sessions/
        ├── audit/
        └── workspace/
```

`default` keeps using the root `~/.blockcell/` layout. Additional agents live under `~/.blockcell/agents/<ID>/`.

If you prefer the older manual flow, you can still run:

```bash
blockcell onboard
```

---

## Step 3: Configure your API key

If you already completed `blockcell setup`, you can skip this step. Otherwise, open the config file:

```bash
# macOS
open ~/.blockcell/config.json5

# Or use a terminal editor
nano ~/.blockcell/config.json5
```

Find the `providers` section and fill in your API key.

### Option A: DeepSeek (recommended for beginners)

`blockcell setup --provider deepseek` currently defaults to `deepseek-flash` (DeepSeek-V4.1-Flash-1017) and configures a 1M-token `maxContextTokens` value. Pass `--model deepseek-v4-pro` if you need stronger reasoning (roughly 4x the price).

```json
{
  "providers": {
    "deepseek": {
      "apiKey": "sk-your-deepseek-key",
      "apiBase": "https://api.deepseek.com/v1"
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

### Option B: Kimi/Moonshot (stable access in China)

```json
{
  "providers": {
    "kimi": {
      "apiKey": "sk-your-kimi-key",
      "apiBase": "https://api.moonshot.cn/v1"
    }
  },
  "agents": {
    "defaults": {
      "model": "kimi-k3.1-pro"
    }
  }
}
```

### Option C: OpenRouter (one key for many models)

```json
{
  "providers": {
    "openrouter": {
      "apiKey": "sk-or-your-openrouter-key",
      "apiBase": "https://openrouter.ai/api/v1"
    }
  },
  "agents": {
    "defaults": {
      "model": "anthropic/claude-opus-5-5"
    }
  }
}
```

### Option D: Ollama (fully local, free)

If you already have Ollama installed and pulled a model:

```json
{
  "providers": {
    "ollama": {
      "apiBase": "http://localhost:11434"
    }
  },
  "agents": {
    "defaults": {
      "model": "ollama/qwen3.8"
    }
  }
}
```

---

## Step 4: Check status

```bash
blockcell status
```

Example output:

```
✓ Config loaded
✓ Provider: deepseek (deepseek-flash)
✓ Workspace: ~/.blockcell/workspace
✓ Memory: SQLite (0 items)
✓ Skills: 0 user skills, 44 builtin skills
✓ Channels: none configured
```

If you see a red ✗, the configuration has an issue — adjust it according to the hints.

---

## Step 5: Start chatting

```bash
blockcell agent
```

You’ll see a welcome screen:

```
╔══════════════════════════════════════╗
║         blockcell agent              ║
║  Type /tasks to see background tasks ║
║  Type /quit to exit                  ║
╚══════════════════════════════════════╝

You:
```

Now you can start chatting.

---

## Try these commands

### Basic chat

```
You: Hi, introduce yourself
```

### Ask the AI to search the web

```
You: Search for today’s AI-related news
```

The AI will call `web_search` and then use `web_fetch` to retrieve content.

### Read local files

```
You: Read ~/Desktop/report.txt and summarize the key points
```

> ⚠️ Note: when reading files outside the working directory (`~/.blockcell/workspace`), blockcell will prompt for confirmation and you must type `y`. This is a safety mechanism.

### Run commands

```
You: Show me the files in the current directory
```

The AI will call the `exec` tool to run `ls`.

### Write a file

```
You: Create hello.txt in the working directory with content "Hello from blockcell"
```

---

## Common CLI commands

Besides interactive `agent` mode, blockcell provides many useful commands:

```bash
# List all available tools
blockcell tools

# View/manage memory
blockcell memory list
blockcell memory search "stock"

# View/manage skills
blockcell skills list

# List scheduled tasks
blockcell cron list

# Check channel status
blockcell channels status

# View evolution records
blockcell evolve list

# View alert rules
blockcell alerts list

# View real-time streams
blockcell streams list

# View knowledge graph
blockcell knowledge stats

# View logs
blockcell logs

# Self diagnostics
blockcell doctor
```

---

## Full config field overview

Key fields in `~/.blockcell/config.json5`:

```json
{
  "providers": {
    "openai": {
      "apiKey": "sk-...",
      "apiBase": "https://api.openai.com/v1"
    }
  },
  "agents": {
    "defaults": {
      "model": "gpt-6.1-sol",
      "maxTokens": 4096,
      "temperature": 0.7
    }
  },
  "tools": {
    "tickIntervalSecs": 30
  },
  "gateway": {
    "host": "localhost",
    "port": 18790,
    "webuiHost": "localhost",
    "webuiPort": 18791
  },
  "channelOwners": {
    "telegram": "default"
  },
  "channelAccountOwners": {
    "telegram": {
      "bot2": "ops"
    }
  },
  "channels": {
    "telegram": {
      "enabled": true,
      "token": "your bot token",
      "allowFrom": ["your user id"]
    }
  }
}
```

---

## Running into issues?

### Issue 1: Command not found

```bash
which blockcell
# If there’s no output, your PATH is not configured correctly
echo 'export PATH="$HOME/.local/bin:$PATH"' >> ~/.zshrc && source ~/.zshrc
```

### Issue 2: API calls fail

```bash
blockcell doctor
# Checks network connectivity and API configuration
```

### Issue 3: Want to switch models

Edit `agents.defaults.model` in `config.json5`, then restart `blockcell agent`.

### Issue 4: Want to see which tools the AI used

In the chat, blockcell shows the tool name and parameters for each tool call. For more detailed logs:

```bash
blockcell logs show --lines 50
```

---

## Summary

At this point you have:
- ✅ Installed blockcell
- ✅ Configured an API key
- ✅ Started your first chat
- ✅ Learned the basic commands

Next, we’ll dive into blockcell’s tool system — the heart of making AI actually “do work” with 50+ built-in tools.

---

*Previous: [What is blockcell? A self-evolving AI agent framework](./01_what_is_blockcell.md)*
*Next: [blockcell’s tool system — enabling AI to really execute tasks](./03_tools_system.md)*

*Repo: https://github.com/blockcell-labs/blockcell*
*Website: https://blockcell.dev*
