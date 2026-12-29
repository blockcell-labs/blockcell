# 旧版 WebUI 浏览器回归

默认网页已切换为 [WebUI V2](../webui-v2/README.md)。此目录仅维护旧版兼容功能，后续版本可能移除。以下步骤不适用于 V2。

在 `webui/` 下执行。需要已安装前端依赖、本机 Python Playwright（支持 `route_web_socket`）及配套 Chromium。无需启动 Gateway、运行 Cargo 或构建 `dist`。

终端一：

```sh
CHOKIDAR_USEPOLLING=true node node_modules/vite/bin/vite.js --host 127.0.0.1 --port 3217 --strictPort
```

终端二：

```sh
python3 tests/browser.py
```

脚本使用临时 Chromium 上下文和模拟登录态。API 与 WebSocket 指向 `gateway.invalid`，由 Playwright 拦截；不使用真实凭据、模型或配置文件。为适配受限 macOS 环境，浏览器按单进程启动，只用于本地测试。结束后用 Ctrl+C 停止 Vite。

- 逐一点击 16 个导航入口，等待页面实际标题或聊天欢迎语，不以加载占位符作为成功条件。
- 检查聊天发送、会话绑定、跨 Agent 消息过滤，定时任务和告警表单校验，记忆写入与删除失败、切换 Agent 后的草稿隔离，以及主题和语言切换。
- 模拟模型、插件、原始配置的并发修改，检查冲突保稿、刷新后重新编辑、版本和请求体、插件 `only` 缺省与空列表、重启提示。

脚本遇到页面异常、未模拟的 API 请求或断言失败会以非零状态退出。仅验证浏览器行为与模拟协议，不覆盖真实网关持久化、模型调用、定时任务执行或渠道投递。

## 双端真实网关联测

在 `webui` 和 `desktop` 各执行 `npm run build`，再从仓库根执行 `cargo build -p blockcell` 和 `python3 -B tests/browser_gateway.py`。受限 macOS 环境可以设置 `BROWSER_SINGLE_PROCESS=1`。脚本使用临时 HOME、两个生产构建、真实本地网关和本地模型桩，验证登录、WebSocket 回复以及两端的会话落盘。不会使用日常网关或调用外部模型。
