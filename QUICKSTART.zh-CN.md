# 快速开始

本仓库包含 **blockcell**：一个 Rust 自进化智能体框架。

- 你可以用交互式 CLI 运行（`blockcell agent`），也可以用守护进程模式运行（`blockcell gateway`）。
- 支持 Tool Calling（工具调用）、内置工具注册表、子任务/子代理后台执行、以及 WebUI。

本指南是推荐的 **单 agent 最佳实践**。

如果你需要多 agent 路由和多渠道账号，请改看 `QUICKSTART.multi-agent.zh-CN.md`。

## 1）安装

### 方式 A：安装脚本（推荐）

```bash
curl -fsSL https://raw.githubusercontent.com/blockcell-labs/blockcell/refs/heads/main/install.sh | sh
```

默认安装到 `~/.local/bin`。

### 方式 B：源码编译

必需：Rust 1.96+、Node.js 22.6+ 和 npm

```bash
npm --prefix webui-v2 ci
npm --prefix webui-v2 run build
cargo build --locked -p blockcell --release
export PATH="$PWD/target/release:$PATH"
```

二进制在 `target/release/blockcell`。

## 2）生成配置

首次运行推荐直接使用配置向导：

```bash
blockcell setup
```

它会自动创建 `~/.blockcell/`、写入 provider 配置，也可以顺手帮你启用一个外部渠道。

最小示例（`~/.blockcell/config.json5`）：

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

单 agent 最佳实践：

- 先把所有能力都跑在隐式 `default` agent 上。
- 只有在确实需要独立路由或独立行为时，再增加 `agents.list`。
- 一开始不要同时接太多外部渠道，最多先启用一个渠道验证主流程。
- 如果要对外暴露 daemon，先把 `gateway.apiToken` 和 `gateway.webuiPass` 配好。

可选的单 Telegram 渠道示例：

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

## 3）交互模式运行

```bash
blockcell status
blockcell agent
```

小技巧：

- `blockcell agent` 进入隐式的 `default` agent。
- 输入 `/tasks` 查看后台任务。
- 输入 `/quit` 退出。

## 4）启动网关与 WebUI V2

```bash
blockcell gateway
```

打开 [WebUI V2](http://localhost:18791/v2/)。默认构建只提供 V2，旧书签 `/` 会跳转到 `/v2/`。只需 API 时运行 `blockcell gateway --no-webui`。

- 未设置 `gateway.webuiPass` 时，使用启动终端显示的 12 位随机字母数字密码，重启后更换。已有固定密码继续生效，不会打印。
- 同一来源连续输错 5 次后，第 6 次起须填写图形验证码。登录成功或 5 分钟没有新失败后恢复普通登录。
- 网页密码不是 `gateway.apiToken`。请勿把 API 令牌贴进登录页或 URL。

默认 API 地址为 `http://localhost:18790`。接入客户端或部署反向代理前，请先读 [Gateway 认证与部署](docs/08_gateway_mode.md)。
