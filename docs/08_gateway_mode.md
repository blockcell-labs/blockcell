# 第08篇：Gateway 模式 —— 把 AI 变成一个服务

[开发者目录](./00_index.md) · [English](./en/08_gateway_mode.md)

---

## 两种运行模式

blockcell 有两种运行模式：

**`blockcell agent`** — 交互模式
- 在终端里和 AI 对话
- 适合个人使用、开发调试
- 你在，AI 才工作

**`blockcell gateway`** — 守护进程模式
- 在后台持续运行
- 提供 HTTP API、WebSocket 和 WebUI
- 维护一个按 agent 划分的运行时池
- 监听消息渠道（Telegram/Slack/Discord 等）
- 执行定时任务（Cron）
- 你不在，AI 也在工作

本篇介绍 Gateway 模式。

---

## Gateway 启动

```bash
blockcell gateway
```

默认构建只有一个网页入口：[WebUI V2](http://localhost:18791/v2/)。访问 `/` 会返回 307 并跳转到 `/v2/`。旧页面、根路径下的 `/env.js` 和旧登录接口不再提供。

| 服务 | 默认地址 | 配置项 |
|---|---|---|
| HTTP API / WebSocket | `http://localhost:18790` | `gateway.host`、`gateway.port` |
| WebUI V2 静态资源 | `http://localhost:18791/v2/` | `gateway.webuiHost`、`gateway.webuiPort` |

`--host`、`--port` 只覆盖 API。`blockcell gateway --no-webui` 跳过网页监听，不关闭 API。`blockcell agent` 是交互式终端，不启动 Gateway。首次启动后可在另一个终端运行 `curl -fsS http://localhost:18790/v1/health` 检查服务。

默认路由规则：
- CLI / WebSocket / WebUI 内部请求默认进入 `default` agent
- 外部渠道消息优先按 `channelAccountOwners.<channel>.<accountId>` 路由到目标 agent，未命中时回退到 `channelOwners.<channel>`
- 已启用的外部渠道如果没有 owner，Gateway 会在启动时直接报错

例如，**2 个 Telegram bot / 2 个 agent** 可以这样路由：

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

这样同一个 `telegram` 渠道下，Gateway 会把 `bot1` 的消息分发到 `default` runtime，把 `bot2` 的消息分发到 `ops` runtime。

---

## Gateway 与外部渠道里的斜杠命令

从 v0.1.6 开始，Gateway/WebSocket 和外部 Channel 与 CLI 共用统一斜杠命令处理器。用户在 Telegram、Slack、Discord、飞书、钉钉等渠道里发送 `/help`、`/tasks`、`/skills`、`/tools`、`/clear` 等命令时，Gateway 会优先本地处理，再把结果回发到原渠道。

这带来两个效果：

- 常见查询命令不需要进入 LLM，因此响应更快，也不会消耗 token。
- CLI、WebUI/WebSocket 和外部渠道看到的命令行为保持一致。

当前内置命令包括：

| 命令 | 说明 |
|------|------|
| `/help` | 显示命令列表 |
| `/tasks [status]` | 查看后台任务 |
| `/skills` | 查看已加载技能 |
| `/tools` | 查看已加载工具 |
| `/learn <描述>` | 让 Agent 学习新技能，会调用 LLM |
| `/clear` | 清空当前会话历史 |
| `/compact` | 手动触发会话历史压缩 |
| `/session-metrics` | 查看 7 层记忆系统指标 |
| `/log ...` | 动态控制日志输出 |

`/quit` 和 `/exit` 仅在 CLI 模式可用。命令名必须完整匹配，带多余参数的无参命令会被当作普通消息处理。

---

## HTTP API

以下示例假定你已在客户端安全设置 `BLOCKCELL_API_TOKEN`，其值与网关使用的管理令牌一致。

Gateway 提供了一个简洁的 REST API：

### `POST /v1/chat` — 发送消息

```bash
curl -X POST http://localhost:18790/v1/chat \
  -H "Content-Type: application/json" \
  -H "Authorization: Bearer $BLOCKCELL_API_TOKEN" \
  -d '{
    "content": "帮我查一下茅台今天的股价",
    "chat_id": "finance-demo"
  }'
```

Gateway 会异步排队处理消息，因此成功响应状态码是 `202 Accepted`：
```json
{
  "status": "accepted",
  "message": "Message queued for processing",
  "session_id": "finance-demo"
}
```

最终回复通过 WebSocket 或原始消息渠道异步返回，不会直接出现在这个 HTTP 响应中。

### `GET /v1/health` — 健康检查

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

`version` 返回当前网关的实际版本号，不带 `v` 前缀。这个接口不需要认证，专门给 Kubernetes/负载均衡器的健康探针用。

### `GET /v1/tasks` — 查看任务列表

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

### 会话统计与运行轨迹

使用管理 API 令牌查询。将 `SESSION_ID` 设为 `GET /v1/sessions?agent=default` 返回的 `id`（以 `sid~` 开头），而不是提交消息时自定义的名称。查询当前 WebSocket 会话时，也可改传 `chat_id`。两个参数必须且只能提供一个。

```bash
curl -fsSG http://localhost:18790/v1/session-stats \
  -H "Authorization: Bearer $BLOCKCELL_API_TOKEN" \
  --data-urlencode 'agent=default' --data-urlencode "session_id=$SESSION_ID"
```

- `GET /v1/session-stats` 返回会话活动、累计用量和最近一次主请求的上下文估算。未记录的指标可能为空，不要按零处理。
- `GET /v1/session-trajectory` 使用同一会话参数，按页返回 `events` 和 `more`，每页最多 160 条。`before` 查更早事件，`after` 查后续事件，`detail` 查一条事件的详情，三者互斥，值为事件 `seq`。查看子任务时，另传 `child`，值为父会话派工事件的 `seq`。

轨迹详情会遮蔽常见凭据，但仍可能包含消息、路径、工具参数和结果。请勿公开转发或记录完整响应。

### WebSocket 认证

非浏览器客户端可在握手中使用 Bearer 头。浏览器使用 `Sec-WebSocket-Protocol`，值为 `blockcell-auth.` 加令牌 UTF-8 字节的十六进制编码。示例仅演示本机连接，传入登录后取得的短期令牌，不要硬编码长期密钥。连接建立后才能发送消息。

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

认证失败时连接会以 `4401` 关闭。十六进制不是加密；远程访问使用 `wss://`，不要记录协议头。

另外，Gateway 还提供：

- `GET /v1/channels/status`：返回当前各渠道连接状态
- `GET /v1/channel-owners`：查看渠道级与账号级 owner 绑定
- `PUT /v1/channel-owners/:channel`：修改渠道 fallback owner
- `DELETE /v1/channel-owners/:channel`：删除渠道 fallback owner
- `PUT /v1/channel-owners/:channel/accounts/:account_id`：设置账号级 owner
- `DELETE /v1/channel-owners/:channel/accounts/:account_id`：删除账号级 owner

---

## WebUI V2 登录与 API 权限

网页用于对话、查看任务、审批和访问已授权的项目。浏览器凭据不允许读取完整配置，但登录者可操作同一工作台的智能体和会话。只向可信人员开放，它不是多用户隔离系统。

| 凭据 | 取得方式 | 用途 |
|---|---|---|
| Web 登录密码 | 优先使用非空 `gateway.webuiPass`；未设置则在终端显示 12 位随机字母数字组合，不带前缀，每次重启更换 | 登录网页，不可用作 Bearer 令牌 |
| Web 会话 | 登录成功签发 `web2_` 令牌 | 有限的工作台 API，最长 7 天，服务端内存最多保留 64 条，重启失效 |
| 管理 API 令牌 | `gateway.apiToken`，为空时先读 `BLOCKCELL_API_TOKEN`，否则生成 `bc_` 令牌并尝试保存至配置 | 受保护的 HTTP API 使用 `Authorization: Bearer <token>`，不接受 URL 参数 |

### 对接网页登录接口

1. 在 **API 端口** 请求 `GET /v1/auth/web-login`。`captcha` 为 `null` 时只需要密码，否则显示 `captcha.image`（PNG 数据 URL）并保存本次 `captcha.id`。
2. 发送 `POST /v1/auth/web-login`，JSON 请求体为 `{"password":"…","device":"browser"}`。成功返回 `{"token":"web2_…"}`。失败返回 `401`；连续第 5 次密码错误的响应会附带验证码。
3. 从第 6 次起提交 `{"password":"…","captcha_id":"…","captcha":"01234"}`。验证码是 **5 位字符串**，保留前导零，2 分钟有效，提交后作废。失败后使用响应里的新图。换图请求为 `GET /v1/auth/web-login?refresh=<当前ID>`，间隔至少 1 秒。
4. 计数按 TCP 来源 IP 维护，刷新页面不能清除。成功或 5 分钟没有新失败会清零。验证码阶段 60 秒内再失败 5 次会收到 `429`，等待 5 分钟再试。反向代理后的用户可能共用来源 IP，建议在代理层另做限流。

Desktop 的「设置 → Web 远程访问」是另一种托管方式：默认关闭，打开后页面与 API 同源，首次确认后才保存密码。不要让它与独立 Gateway 争用同一端口。

**迁移**：仅确需旧控制台时，在完成[默认构建准备](./02_quickstart.md)后用 `cargo build -p blockcell --features webui-legacy` 编译。该构建会恢复根路径旧页和可返回长期令牌的 `/v1/auth/login`，不要对外暴露。此兼容入口后续可能移除。

---

## 定时任务（Cron）

Gateway 模式下，定时任务会自动运行。

### 创建定时任务

```
你: 帮我创建一个定时任务，每天早上 8 点生成金融日报，
    通过 Telegram 发给我
```

AI 会创建一个 Cron 任务：

```json
{
  "schedule": "0 8 * * *",
  "task": "生成今日金融日报，包含大盘走势、热点板块、自选股情况，通过 Telegram 发送",
  "enabled": true
}
```

### 管理定时任务

```bash
# 列出所有定时任务
blockcell cron list

# 输出：
# ID          SCHEDULE    LAST_RUN              STATUS
# daily_report 0 8 * * *  2025-02-18 08:00:00   ✓ success
# price_check  */10 * * * * 2025-02-18 08:50:00  ✓ success
```

---

## 部署到服务器

### 使用 systemd（Linux）

创建服务文件 `/etc/systemd/system/blockcell.service`：

```ini
[Unit]
Description=blockcell AI Gateway
After=network.target

[Service]
Type=simple
User=你的用户名
ExecStart=/home/你的用户名/.local/bin/blockcell gateway
Restart=always
RestartSec=10
Environment=HOME=/home/你的用户名

[Install]
WantedBy=multi-user.target
```

启动服务：

```bash
sudo systemctl enable blockcell
sudo systemctl start blockcell
sudo systemctl status blockcell
```

### Docker

在仓库根目录构建。先准备专用的 `blockcell-data/config.json5`，确保容器内的 `blockcell` 用户可读写数据目录。在容器内监听全部网卡，但只向宿主机回环地址发布端口。不要把此配置用于直接在宿主机运行的进程。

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

### HTTPS 反向代理

以下片段放在可信网络内已配置 TLS 的 Nginx `server` 中，假设两个上游均可通过 IPv4 回环访问。保留 `/v2/` 前缀，只转发工作台需要的 API，不要直接代理整个管理面。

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

HTTPS 下内嵌页默认访问同源 API；HTTP 下使用浏览器主机名和实际 API 端口。显式配置 `gateway.publicApiBase` 时填写浏览器可达的地址，不带 `/v1`，它优先于自动选择。请勿在代理日志中保存凭据或请求体。

---

## 与其他应用集成

Gateway 模式让 blockcell 成为一个标准的 HTTP 服务，可以很方便地与其他应用集成：

### 在 Python 中调用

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

# 返回排队状态；最终回复通过 WebSocket 或消息渠道接收
accepted = enqueue_ai("帮我查一下茅台今天的股价", "finance-demo")
print(accepted["session_id"])
```

### 在 Node.js 中调用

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

HTTP 接口只确认消息已进入队列；需要结合上文的 WebSocket 协议接收最终回复。

---

## Gateway vs Agent 模式对比

| 特性 | Agent 模式 | Gateway 模式 |
|------|-----------|-------------|
| 启动方式 | `blockcell agent` | `blockcell gateway` |
| 交互方式 | 命令行 | HTTP API / WebSocket / 消息渠道 |
| 定时任务 | ❌ | ✅ |
| 消息渠道 | ❌ | ✅ |
| 路径安全 | 需要确认 | 受项目授权和路径策略限制 |
| 适合场景 | 开发调试 | 生产部署 |
| WebUI | ❌ | ✅ |

---

## 小结

Gateway 模式让 blockcell 从一个命令行工具变成了一个完整的 AI 服务：

- **HTTP API**：标准 REST 接口，任何语言都能调用
- **WebSocket**：实时流式输出
- **WebUI V2**：浏览器工作台
- **定时任务**：Cron 调度，AI 自动工作
- **消息渠道**：按配置启用 Telegram、Slack、Discord 等渠道
- **安全**：Token 认证 + 路径隔离

下一篇，我们来看 blockcell 最独特的特性：自我进化系统——AI 如何自动写代码升级自己。
---

*上一篇：[浏览器自动化 —— 让 AI 帮你操控网页](./07_browser_automation.md)*
*下一篇：[自我进化 —— AI 如何自动写代码升级自己](./09_self_evolution.md)*

*项目地址：https://github.com/blockcell-labs/blockcell*
*官网：https://blockcell.dev*

## 长回答的上下文压缩不改变会话记录

模型答出长列表（≥5 项且超过阈值）时，响应缓存会把**发给模型的那份历史**压缩成
`[已缓存N条结果，ID: ref:…]` 引用，供后续轮次用 `session_recall` 取回原文。

压缩只作用于"构造模型请求"这一步：**持久化的会话记录保留完整答复**，
`GET /v1/sessions/:id` 和 WebUI 重新打开对话看到的仍是模型实际输出的内容。
