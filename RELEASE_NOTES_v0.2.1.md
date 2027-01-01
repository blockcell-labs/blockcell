# BlockCell v0.2.1｜Windows 单文件版与模型配置向导

[下载 v0.2.1](https://github.com/blockcell-labs/blockcell/releases/tag/v0.2.1) · [English](https://github.com/blockcell-labs/blockcell/blob/v0.2.1/RELEASE_NOTES_v0.2.1.en.md) · [对比 v0.2.0](https://github.com/blockcell-labs/blockcell/compare/v0.2.0...v0.2.1)

## Windows：一个 EXE，两种用法

下载 `blockcell-desktop-v0.2.1-windows-amd64.exe`。双击打开 Desktop，不再需要旁边放一个 `blockcell.exe`。也可以在 PowerShell 中直接使用内置 CLI：

```powershell
.\blockcell-desktop-v0.2.1-windows-amd64.exe --version
.\blockcell-desktop-v0.2.1-windows-amd64.exe status
```

- **升级 Desktop**：先退出应用。使用免安装版时换用新版 EXE，使用安装版时运行新版 MSI。配置和会话保存在 `%USERPROFILE%\.blockcell`，不在 EXE 内。桌面界面需要 WebView2，缺少运行时时建议使用 MSI。
- **后台工具**：执行 Shell、Git、MCP 和网络诊断等后台命令时减少 CMD 窗口闪现。修复非 UTF-8 输出可能混入 Shell 结束标记的问题。
- **插件**：Windows 现在支持在对话中开发、预览并安装插件。也可在「插件中心」选择「导入 ZIP」或拖入 ZIP，核对来源和权限后安装。Windows 在线市场尚未开放。

## 首次配置模型

未配置模型时，Desktop 会打开向导。选择预设或填写 OpenAI 兼容接口地址、API Key 和模型 ID。无法获取模型列表时也可以手动输入 ID。「测试连接并开始使用」会发出一次可能计费的短请求，成功后保存配置并重启本地网关。

## 其他下载与升级

macOS 桌面版使用 `.dmg`，Linux x86_64 使用 `.deb` 或 `.AppImage`。只需要独立 CLI 时，选择 `blockcell-v0.2.1-` 开头的压缩包。请用本次发布的 `checksums.txt` 核对 SHA-256。CLI 的 `upgrade` 命令不用于更新 Desktop。

[快速开始](https://github.com/blockcell-labs/blockcell/blob/v0.2.1/QUICKSTART.zh-CN.md) · [从 v0.1.x 升级时请先查看 v0.2.0 迁移说明](https://github.com/blockcell-labs/blockcell/blob/v0.2.0/RELEASE_NOTES_v0.2.0.md)
