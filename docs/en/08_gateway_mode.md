# Article 08: Gateway Mode — Turning AI into a Service

[Developer index](./00_index.md) · [中文](../08_gateway_mode.md)

---

## Two runtime modes

blockcell has two ways to run:

**`blockcell agent`** — interactive mode
- Chat with the AI in your terminal
- Best for personal use and development/debugging
- The AI works while you’re there

**`blockcell gateway`** — daemon mode
- Runs continuously in the background
- Provides HTTP API, WebSocket, and a WebUI
- Maintains a runtime pool segmented by agent
- Listens on external channels (Telegram/Slack/Discord/etc.)
- Runs scheduled tasks (Cron)
- The AI keeps working even when you’re not present

This article introduces Gateway mode.

---

## Starting the Gateway

```bash
blockcell gateway
```

The only browser client in a default build is [WebUI V2](http://localhost:18791/v2/). A request to `/` receives a 307 redirect to `/v2/`. The old page, root-level `/env.js` and legacy login route are absent.

| Service | Default address | Settings |
|---|---|---|
| HTTP API / WebSocket | `http://localhost:18790` | `gateway.host`, `gateway.port` |
| WebUI V2 assets | `http://localhost:18791/v2/` | `gateway.webuiHost`, `gateway.webuiPort` |

`--host` and `--port` change only the API. `blockcell gateway --no-webui` skips the web listener without disabling APIs. Interactive `blockcell agent` does not start Gateway. Check readiness from a second terminal with `curl -fsS http://localhost:18790/v1/health`.

Default routing rules:
- Internal requests from CLI / WebSocket / WebUI go to the `default` agent
- External channel traffic first checks `channelAccountOwners.<channel>.<accountId>` and falls back to `channelOwners.<channel>`
- Any enabled external channel without an owner makes Gateway fail fast at startup

For example, a **2-bot / 2-agent Telegram** setup can be routed like this:

```json
{
  "channelAccountOwners": {
    "telegram": {
      "bot1": "default",
      "bot2": "ops"
    }
  }
}
```

In that case, Gateway dispatches messages from `bot1` to the `default` runtime and messages from `bot2` to the `ops` runtime, even though both belong to the same `telegram` channel.

---

## Slash Commands in Gateway and Channels

Since v0.1.6, Gateway/WebSocket and external channels share the same slash-command handler as the CLI. When a user sends `/help`, `/tasks`, `/skills`, `/tools`, `/clear`, and similar commands from Telegram, Slack, Discord, Feishu, DingTalk, or another channel, Gateway handles the command locally first and replies back to the original channel.

This has two practical effects:

- Common status/query commands do not enter the LLM, so they are faster and token-free.
- CLI, WebUI/WebSocket, and external channels keep the same command behavior.

Built-in commands include:

| Command | Description |
|------|------|
| `/help` | Show command list |
| `/tasks [status]` | List background tasks |
| `/skills` | List loaded skills |
| `/tools` | List loaded tools |
| `/learn <description>` | Ask the Agent to learn a skill; uses the LLM |
| `/clear` | Clear current session history |
| `/compact` | Manually trigger history compression |
| `/session-metrics` | Show 7-layer memory-system metrics |
| `/log ...` | Control logging output at runtime |

`/quit` and `/exit` are CLI-only. Command names must match exactly; a no-argument command with extra text is treated as a normal message.

---

## HTTP API

The examples assume the client environment provides `BLOCKCELL_API_TOKEN` matching the administrative credential configured on the gateway.

Gateway provides a concise REST API:

### `POST /v1/chat` — send a message

```bash
curl -X POST http://localhost:18790/v1/chat \
  -H "Content-Type: application/json" \
  -H "Authorization: Bearer $BLOCKCELL_API_TOKEN" \
  -d '{
    "content": "Check Moutai’s stock price today",
    "chat_id": "finance-demo"
  }'
```

Gateway queues the message asynchronously, so a successful request returns `202 Accepted`:

```json
{
  "status": "accepted",
  "message": "Message queued for processing",
  "session_id": "finance-demo"
}
```

The final reply is delivered asynchronously through WebSocket or the originating message channel; it is not returned in this HTTP response.

### `GET /v1/health` — health check

```bash
curl http://localhost:18790/v1/health
```

```json
{
  "status": "ok",
  "model": "deepseek-v4-pro",
  "uptime_secs": 3600,
  "version": "X.Y.Z"
}
```

`version` is the running gateway's version without the `v` prefix. This endpoint does not require auth and is meant for Kubernetes/load balancer health probes.

### `GET /v1/tasks` — list tasks

```bash
curl http://localhost:18790/v1/tasks \
  -H "Authorization: Bearer $BLOCKCELL_API_TOKEN"
```

```json
{
  "queued": 0,
  "running": 1,
  "completed": 42,
  "failed": 0,
  "tasks": []
}
```

### Session statistics and run history

Use the administrative API token. Set `SESSION_ID` to the `id` returned by `GET /v1/sessions?agent=default` (starting with `sid~`), not a name supplied when sending a message. For a live WebSocket conversation, you can pass `chat_id` instead. Supply exactly one of these identifiers.

```bash
curl -fsSG http://localhost:18790/v1/session-stats \
  -H "Authorization: Bearer $BLOCKCELL_API_TOKEN" \
  --data-urlencode 'agent=default' --data-urlencode "session_id=$SESSION_ID"
```

- `GET /v1/session-stats` returns session activity, cumulative usage and estimated context for the latest primary request. Missing metrics may be null; do not treat them as zero.
- `GET /v1/session-trajectory` takes the same session parameters and returns `events` and `more`, up to 160 events per page. Use `before` for older events, `after` for newer events or `detail` for one event. These parameters are mutually exclusive and take an event `seq`. To inspect a subtask, also pass `child` with the `seq` of its spawn event in the parent session.

Event details redact common credentials but may still contain messages, paths, tool arguments and results. Do not publish or log full responses.

### WebSocket authentication

Non-browser clients can send a Bearer header during the handshake. Browser clients use the `blockcell-auth.` subprotocol followed by the hexadecimal UTF-8 bytes of the token. Pass the session token obtained at login to this local example, never a hard-coded administrative credential. Wait for the open event before sending messages.

```javascript
function connect(token) {
  const hex = Array.from(new TextEncoder().encode(token), byte =>
    byte.toString(16).padStart(2, '0')
  ).join('');
  const socket = new WebSocket('ws://localhost:18790/v1/ws', ['blockcell-auth.' + hex]);
  socket.onmessage = event => console.log(JSON.parse(event.data).type);
  socket.onclose = event => console.log('close', event.code);
  return socket;
}
```

Invalid credentials close the connection with code `4401`. Hex encoding is not encryption. Use `wss://` remotely and do not log the protocol header.

Gateway also exposes:

- `GET /v1/channels/status` — current channel connection status
- `GET /v1/channel-owners` — inspect channel and account-level owner bindings
- `PUT /v1/channel-owners/:channel` — change a channel fallback owner
- `DELETE /v1/channel-owners/:channel` — remove a channel fallback owner
- `PUT /v1/channel-owners/:channel/accounts/:account_id` — set an account-level owner
- `DELETE /v1/channel-owners/:channel/accounts/:account_id` — clear an account-level owner

---

## WebUI V2 login and API permissions

Use the browser for conversations, tasks, approvals and authorized projects. A web session cannot read the full configuration, but users of the same workspace can operate its agents and see sessions. This is not tenant isolation. Share access only with trusted users.

| Credential | Source | Use |
|---|---|---|
| Web password | A non-empty `gateway.webuiPass`, otherwise a new random 12-character mix of letters and digits printed at startup, without a prefix | Browser login only; not a Bearer token |
| Web session | A `web2_` token issued at login | Scoped workbench APIs, up to 7 days, at most 64 in memory; lost on restart |
| Administrative token | `gateway.apiToken`, then `BLOCKCELL_API_TOKEN` if empty; otherwise Gateway generates a `bc_` token and attempts to persist it | Protected HTTP APIs require `Authorization: Bearer <token>`, not a URL parameter |

### Implementing browser login

1. Call `GET /v1/auth/web-login` on the **API port**. If `captcha` is `null`, ask only for a password. Otherwise display `captcha.image` (a PNG data URL) and retain `captcha.id`.
2. Send `POST /v1/auth/web-login` with JSON `{"password":"…","device":"browser"}`. Success returns `{"token":"web2_…"}`. Failure returns `401`; the fifth consecutive wrong password also returns a challenge.
3. Starting with attempt six, send `{"password":"…","captcha_id":"…","captcha":"01234"}`. Keep the code as a **five-digit string** to preserve leading zeroes. It expires after two minutes and is single-use. Use the replacement image after each failure. To switch images call `GET /v1/auth/web-login?refresh=<current-id>` at least one second apart.
4. Counters track the TCP peer IP and survive page reloads. Success or five minutes without a new failure resets them. Five further failures within 60 seconds during the challenge stage return `429`; wait five minutes. Users behind a proxy may share a counter. Apply additional limits at the proxy.

Desktop can also host V2 under Settings → Web remote access. It is off by default, serves the page and API on one origin and stores the initial password after confirmation. Avoid port collisions with a standalone Gateway.

**Migration**: Only if you need the old console, follow the [source build prerequisites](./02_quickstart.md) and build with `cargo build -p blockcell --features webui-legacy`. This restores the old root page and `/v1/auth/login`, which can return a long-lived token. Do not expose them publicly. This compatibility option may be removed.

---

## Scheduled tasks (Cron)

In Gateway mode, scheduled tasks run automatically.

### Create a scheduled task

```
You: Create a cron job that generates the daily finance report at 8am
    and sends it to me via Telegram
```

The AI will create a cron entry like:

```json
{
  "schedule": "0 8 * * *",
  "task": "Generate today’s finance report (indexes, hot sectors, watchlist) and send via Telegram",
  "enabled": true
}
```

### Manage cron jobs

```bash
# List all cron jobs
blockcell cron list

# Example output:
# ID          SCHEDULE        LAST_RUN              STATUS
# daily_report 0 8 * * *      2025-02-18 08:00:00   ✓ success
# price_check  */10 * * * *   2025-02-18 08:50:00   ✓ success
```

---

## Deploying to a server

### With systemd (Linux)

Create `/etc/systemd/system/blockcell.service`:

```ini
[Unit]
Description=blockcell AI Gateway
After=network.target

[Service]
Type=simple
User=YOUR_USER
ExecStart=/home/YOUR_USER/.local/bin/blockcell gateway
Restart=always
RestartSec=10
Environment=HOME=/home/YOUR_USER

[Install]
WantedBy=multi-user.target
```

Start the service:

```bash
sudo systemctl enable blockcell
sudo systemctl start blockcell
sudo systemctl status blockcell
```

### Docker

Build at the repository root. Prepare a dedicated `blockcell-data/config.json5` and give the container user `blockcell` read/write access to the data directory. Bind to all interfaces **inside** the container but publish only on the host loopback address. Do not reuse these bindings on a bare host.

```json5
{
  gateway: { host: "0.0.0.0", port: 18790, webuiHost: "0.0.0.0", webuiPort: 18791 }
}
```

```bash
docker build -t blockcell .
docker run --rm -it \
  -p 127.0.0.1:18790:18790 -p 127.0.0.1:18791:18791 \
  -v "$PWD/blockcell-data:/home/blockcell/.blockcell" \
  blockcell gateway
```

### HTTPS reverse proxy

Place this example in a TLS-enabled Nginx `server` on a trusted network. It assumes both upstreams are reachable over IPv4 loopback. Preserve the `/v2/` prefix and forward only workbench routes, not the whole management API.

```nginx
location = / { return 307 /v2/; }
location /v2/ { proxy_pass http://127.0.0.1:18791; }
location = /v1/ws {
    proxy_pass http://127.0.0.1:18790;
    proxy_http_version 1.1;
    proxy_set_header Upgrade $http_upgrade;
    proxy_set_header Connection "upgrade";
    proxy_set_header Sec-WebSocket-Protocol $http_sec_websocket_protocol;
}
location ~ ^/v1/(auth/web-login|health|web-access|web-agents|pool/status|sessions|web-sessions/(search|remove)|web-projects|web-runs|web-push|tasks|files/upload|files/download)(/|$) {
    proxy_pass http://127.0.0.1:18790;
}
location /v1/ { return 404; }
```

Under HTTPS the embedded page uses the same origin. Under HTTP it uses the browser hostname and actual API port. An explicit `gateway.publicApiBase` overrides both; use a browser-reachable URL without `/v1`. Exclude credentials and request bodies from proxy logs.

---

## Integrating with other apps

Gateway mode turns blockcell into a standard HTTP service, making integration straightforward.

### Call from Python

```python
import os
import requests

def enqueue_ai(question: str, session_id: str) -> dict:
    response = requests.post(
        "http://localhost:18790/v1/chat",
        headers={"Authorization": "Bearer " + os.environ["BLOCKCELL_API_TOKEN"]},
        json={"content": question, "chat_id": session_id}
    )
    response.raise_for_status()
    return response.json()

# This returns queue status; receive the final reply over WebSocket or a message channel
accepted = enqueue_ai("Check Moutai’s stock price today", "finance-demo")
print(accepted["session_id"])
```

### Call from Node.js

```javascript
async function enqueueAI(question, sessionId) {
  const response = await fetch('http://localhost:18790/v1/chat', {
    method: 'POST',
    headers: {
      'Content-Type': 'application/json',
      'Authorization': 'Bearer ' + process.env.BLOCKCELL_API_TOKEN
    },
    body: JSON.stringify({ content: question, chat_id: sessionId })
  });
  if (!response.ok) throw new Error(`HTTP ${response.status}`);
  return response.json();
}
```

The HTTP endpoint only confirms that the message was queued. Use the WebSocket protocol above to receive the final reply.

---

## Gateway vs Agent mode

| Feature | Agent mode | Gateway mode |
|------|-----------|-------------|
| Start command | `blockcell agent` | `blockcell gateway` |
| Interaction | CLI | HTTP API / WebSocket / message channels |
| Scheduled tasks | ❌ | ✅ |
| Message channels | ❌ | ✅ |
| Path safety | prompts for confirmation | subject to project grants and path policy |
| Best for | development/debugging | production deployment |
| WebUI | ❌ | ✅ |

---

## Summary

Gateway mode turns blockcell from a CLI tool into a complete AI service:

- **HTTP API**: standard REST interfaces
- **WebSocket**: real-time streaming output
- **WebUI V2**: browser workbench
- **Scheduled tasks**: Cron scheduling for automation
- **Message channels**: Telegram/Slack/Discord
- **Security**: token auth + path isolation

Next, we’ll look at blockcell’s most unique feature: the self-evolution system — how the AI writes code to upgrade itself.

---

*Previous: [Browser automation — let AI control the web for you](./07_browser_automation.md)*
*Next: [Self-evolution — how AI writes code to upgrade itself](./09_self_evolution.md)*

*Repo: https://github.com/blockcell-labs/blockcell*
*Website: https://blockcell.dev*
