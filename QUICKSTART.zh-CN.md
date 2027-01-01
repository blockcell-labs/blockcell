# 快速开始

**BlockCell v0.2.1** 可以从桌面、终端或浏览器使用。先选一个入口，不必同时安装所有客户端。已有用户请先看[升级说明](RELEASE_NOTES_v0.2.1.md)。

## 直接使用 Desktop

1. 在 [GitHub Releases](https://github.com/blockcell-labs/blockcell/releases) 选择 `blockcell-desktop-` 开头的安装包：macOS 用 `.dmg`，Linux x86_64 用 `.deb` 或 `.AppImage`，Windows x86_64 用 `.msi` 或 `.exe`。用同版本的 `checksums.txt` 核对 SHA-256。
2. 打开 Desktop，选择「配置模型」，测试连接、保存并重启网关。新建会话，发送「把 930 增长到 1185 的增长率算出来」，预期约为 **27.4%**。
3. 右侧「运行」查看请求和工具记录，「上下文」查看用量。需要手机访问时，在「设置 → Web 远程访问」开启，限可信网络使用。

Desktop 已内置网关，无需再运行 `blockcell gateway`。macOS 和 Windows 支持插件开发与本地 ZIP 安装，普通项目文件夹授权仍仅支持 macOS。详见 [Desktop 指南](desktop/README.md)。

## 1）安装 CLI

以下步骤介绍单 Agent 的 CLI 和独立网关。多渠道账号与多 Agent 路由见[多 Agent 指南](QUICKSTART.multi-agent.zh-CN.md)。

### 方式 A：下载或使用安装脚本

从 [GitHub Releases](https://github.com/blockcell-labs/blockcell/releases) 下载 `blockcell-v` 开头的压缩包并解压，将可执行文件所在目录加入 `PATH`。macOS 和 Linux 也可以使用安装脚本：

```bash
curl -fsSL https://raw.githubusercontent.com/blockcell-labs/blockcell/refs/heads/main/install.sh | sh
export PATH="$HOME/.local/bin:$PATH"
blockcell --version
```

脚本默认安装最新发布版到 `~/.local/bin`。v0.2.1 发布后，如需固定版本，将管道末尾的 `sh` 改为 `BLOCKCELL_VERSION=v0.2.1 sh`。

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
