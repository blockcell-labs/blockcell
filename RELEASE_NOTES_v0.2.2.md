# BlockCell v0.2.2｜编程任务续接与桌面对话修复

[下载 v0.2.2](https://github.com/blockcell-labs/blockcell/releases/tag/v0.2.2) · [English](RELEASE_NOTES_v0.2.2.en.md) · [对比 v0.2.1](https://github.com/blockcell-labs/blockcell/compare/v0.2.1...v0.2.2)

## 编程任务中断后，如何继续？

如果模型服务明确拒绝请求，BlockCell 会停止自动重试，不再切换模型。它会将这类拒绝与参数错误、上下文超限分开记录，并对诊断信息脱敏。

团队任务中断后，BlockCell 会记录已经交付的工作和仍待验收的文件。需要续接时，在同一项目中明确要求继续，例如：「继续上次任务，先检查已修改的文件，再完成剩余验证。」

## 其他改进

- `apply_patch` 可以直接接收文本补丁，已有结构化调用仍然可用。自动压缩上下文时，优先保留新建文件记录，并标明省略数量。
- Desktop 的阶段消息在回复完成后仍按 Markdown 显示。未通过验收的草稿不会保留为最终回复。
- Intel Mac 的 DMG 改用 `hdiutil` 打包，增加重试和签名校验。

## 下载与升级

Desktop 用户请先退出应用，再安装对应平台的新包。Windows 免安装版可直接替换 EXE。独立 CLI 请选择 `blockcell-v0.2.2-` 开头的压缩包。使用同一份发布中的 `checksums.txt` 核对 SHA-256。

[快速开始](QUICKSTART.zh-CN.md) · [更新日志](CHANGELOG.md)
