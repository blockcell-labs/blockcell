# 第19篇：MCP Server 集成 —— blockcell 的独立 MCP 子系统

[开发者目录](./00_index.md) · [English](./en/19_mcp_servers.md)

MCP 服务定义、Agent 工具授权和网页登录是三个独立步骤。WebUI V2 会话不能替代 Desktop 或 CLI 配置 MCP 服务。

## MCP 是什么

**MCP（Model Context Protocol）** 是让 AI 助手按统一协议发现并调用外部工具/数据源的标准接口。

在 blockcell 里，MCP 适合承载：

- GitHub / GitLab 等平台集成
- SQLite / PostgreSQL / MySQL 等数据库访问
- Filesystem、Puppeteer 等外部工具集
- 任何遵循 MCP 协议的自定义 server

## 当前架构

现在的 blockcell 不再把 MCP 配置塞进 `config.json5` 的 `mcpServers` 字段，而是改成**独立 MCP 配置层**：

- `~/.blockcell/mcp.json`：全局 MCP 根配置，包含 `defaults` 和 `servers`
- `~/.blockcell/mcp.d/*.json`：按 server 拆分的独立文件，使用严格 JSON

同时，MCP 与多 agent 的关系也更清晰：

- **MCP 独立**：server 定义属于基础设施层
- **agent 绑定权限视图**：agent 通过 `allowedMcpServers` / `allowedMcpTools` 声明允许访问哪些 MCP servers/tools
- **运行时共享**：同一进程内，MCP server 由共享管理器统一启动与复用

## 快速开始

### Desktop：技能与工具 → MCP 服务

在桌面主窗口打开「技能与工具 → MCP 服务」。选择「添加服务」创建本地 stdio 或 Streamable HTTP 服务，也可以点「导入 JSON」粘贴单个带 `name` 的服务，或使用下面的 `mcpServers` 格式：

```json
{
  "mcpServers": {
    "locknote": {
      "type": "streamable-http",
      "url": "http://127.0.0.1:7420/mcp",
      "headers": { "Authorization": "Bearer REPLACE_WITH_YOUR_TOKEN" }
    }
  }
}
```

先替换示例令牌，再点「检查配置 → 测试连接 → 保存配置」，最后在「访问权限」里授权目标智能体。检查配置本身不会连接服务。单个新增服务写入 `mcp.d`，多个服务先预览，再一次写入 `mcp.json` 的 `servers`，默认全部停用，不覆盖已有名称。`mcpServers` 是导入格式，不是磁盘根配置的字段名。编辑时写回原文件。

「测试连接」会立即运行本地命令或向指定地址发送请求头并发现工具，不会自动保存或授权。请先核对命令或服务地址。环境变量和请求头以明文写入本机 JSON，重新打开编辑器时不返回原值；修改 HTTP 地址后必须重新输入或删除原请求头。不要把令牌放进 URL。

Streamable HTTP 支持 JSON 和事件流响应，不支持旧版独立 SSE 传输。除回环 IP 和 localhost 外必须使用 HTTPS。地址不能包含账号、查询参数或片段；客户端不会跟随重定向。认证失败时检查 `Authorization` 值是否包含服务要求的 `Bearer ` 前缀。会话过期时请重新连接，失败的调用不会自动重放。

Desktop 在后台并发连接自动启动的服务，同时最多启动 4 个。关闭「随网关启动」后，请在服务列表点击「连接」，仅授权不会启动进程。连接失败可单独重连。配置异常的文件可以隔离，原文件会保留在原目录并加上 `.disabled` 后缀。修复后恢复文件名，再重启网关加载外部修改。

在「访问权限」中按智能体授权。Desktop 内保存服务配置只更新对应服务，授权变更直接作用于后续工具调用，不会撤回已经发出的请求。取消整项授权不会撤销已有单项工具授权。插件策略变更、外部修改配置仍需重启网关。普通浏览器和远程网关不提供这组桌面管理操作。

### Desktop：在会话中使用 MCP

连接并授权后，直接描述任务即可，例如「列出这个仓库最近的 5 个 Issue」。输入 `@` 搜索服务名或工具名，选中后会插入可编辑的优先使用提示，不会强制调用或绕过审批。

输入框下方的「工具」可查看当前智能体已获授权的工具。关闭某个 MCP 服务，只限制本会话之后发送的消息，不影响已发送或已排队的任务、其他会话和全局授权。开关保存在当前桌面窗口内，重新加载窗口后恢复默认。服务未连接或未授权时，从面板进入「管理 MCP 服务」处理。

### 方式一：CLI 快捷添加（推荐）

```bash
# 添加 GitHub MCP
blockcell mcp add github

# 添加 SQLite MCP
blockcell mcp add sqlite --db-path /tmp/test.db

# 查看当前 MCP 配置
blockcell mcp list
```

### 方式二：直接编辑文件

如果你使用 `blockcell mcp add github`，当前版本生成的模板里会写入 `${env:GITHUB_PERSONAL_ACCESS_TOKEN}` 这个**字面量占位符**。使用前请手动打开 `mcp.d/github.json`，把它替换成真实 token，或删除该键改为依赖父进程环境。

根配置 `~/.blockcell/mcp.json` 的结构如下：

```json
{
  "defaults": {
    "startupTimeoutSecs": 20,
    "callTimeoutSecs": 60,
    "autoStart": true
  },
  "servers": {
    "github": {
      "command": "npx",
      "args": ["-y", "@modelcontextprotocol/server-github"],
      "env": {
        "GITHUB_PERSONAL_ACCESS_TOKEN": "${env:GITHUB_PERSONAL_ACCESS_TOKEN}"
      }
    }
  }
}
```


例如创建 `~/.blockcell/mcp.d/github.json`：

> 注意：`mcp.json` / `mcp.d/*.json` 当前使用**严格 JSON**，不是 JSON5；`env` 中的值会被原样传给子进程，blockcell 当前不会展开 `${env:VAR}` 这种占位语法。

```json
{
  "name": "github",
  "command": "npx",
  "args": ["-y", "@modelcontextprotocol/server-github"],
  "env": {
    "GITHUB_PERSONAL_ACCESS_TOKEN": "YOUR_GITHUB_TOKEN"
  },
  "enabled": true,
  "autoStart": true
}
```

或者创建 `~/.blockcell/mcp.d/sqlite.json`：

```json
{
  "name": "sqlite",
  "command": "uvx",
  "args": ["mcp-server-sqlite", "--db-path", "/tmp/test.db"],
  "enabled": true,
  "autoStart": true
}
```

修改后重启：

```bash
blockcell agent
# 或
blockcell gateway
```

## 配置字段

每个 `mcp.d/<name>.json` 支持如下字段：

| 字段 | 类型 | 说明 |
|------|------|------|
| `name` | string | server 逻辑名称，也是工具名前缀 |
| `type` | string | `stdio` 或 `streamable-http`（兼容 `http`）；未填写时根据 `url` 判断 |
| `url` | string | Streamable HTTP 服务地址，与 stdio 启动配置互斥 |
| `headers` | object | HTTP 请求头，值为字符串；协议头和会话标识由客户端管理 |
| `command` | string | stdio 启动命令，如 `npx`、`uvx` |
| `args` | array | 启动参数 |
| `env` | object | 额外环境变量 |
| `cwd` | string/null | 工作目录 |
| `enabled` | bool | 是否启用 |
| `autoStart` | bool | 启动 blockcell 时是否自动启动 |
| `startupTimeoutSecs` | integer | 启动/握手超时 |
| `callTimeoutSecs` | integer | 工具调用超时 |

根配置 `mcp.json` 还支持：

| 字段 | 类型 | 说明 |
|------|------|------|
| `defaults` | object | 作用于所有 server 的默认超时与 autoStart 设置 |
| `servers` | object | 以 server 名称为 key 的 root-level server 定义 |

## 工具命名规则

MCP 工具在 blockcell 内统一命名为：

```text
<serverName>__<toolName>
```

例如：

- `github__list_issues`
- `sqlite__query`
- `filesystem__read_file`

## 与多 agent 的关系

这是这次重构里最重要的边界：

- **MCP 不是 agent 自有配置**
- **agent 只是绑定 MCP 权限视图**

这意味着：

- MCP server 定义是全局的
- agent 通过 `allowedMcpServers` / `allowedMcpTools` 控制可见性
- subagent 默认不自动继承 MCP

## CLI 管理命令

```bash
blockcell mcp list
blockcell mcp show github
blockcell mcp add github
blockcell mcp add sqlite --db-path /tmp/app.db
blockcell mcp add custom --raw --name custom --command uvx --arg my-mcp-server
blockcell mcp enable github
blockcell mcp disable github
blockcell mcp remove github
blockcell mcp edit github
```

## 工作原理

blockcell 内部通过共享 `McpManager` 管理 MCP：

1. 读取 `mcp.json` 与 `mcp.d/*.json`
2. 合并为运行时 `McpResolvedConfig`
3. 自动启动 `enabled && autoStart` 的 server
4. 获取 `tools/list`
5. 根据 agent 的 MCP 权限视图，将可见工具注入该 agent 的 `ToolRegistry`
6. 真正执行时，通过 `tools/call` 转发给目标 MCP server

## 故障排查

### 1. `blockcell mcp list` 看不到新 server

确认文件是否写到了：

- `~/.blockcell/mcp.json`
- `~/.blockcell/mcp.d/<name>.json`

并检查 JSON 是否合法。

注意：`mcp.json` 和 `mcp.d/*.json` 都是严格 JSON，不能使用 JSON5 注释语法。

### 2. 配置已写入但工具列表里没有 MCP 工具

MCP 变更默认需要重启后生效：

```bash
blockcell agent
# 或
blockcell gateway
```

### 3. server 启动失败

先单独手工验证命令：

```bash
uvx mcp-server-sqlite --db-path /tmp/test.db
npx -y @modelcontextprotocol/server-github
```

### 4. agent 看不到某个 MCP 工具

检查该 agent 的：

- `allowedMcpServers`
- `allowedMcpTools`

若未授权，工具不会进入该 agent 的可见 registry。

## 建议

- 高频、底层、平台无关能力继续做成内置工具
- 第三方平台/数据库/专业系统接入优先走 MCP
- 新手优先用 `blockcell mcp add <template>`
- 复杂场景再直接编辑 `mcp.d/*.json`
