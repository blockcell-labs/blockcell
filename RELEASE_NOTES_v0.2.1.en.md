# BlockCell v0.2.1 | Single-file Windows edition and model setup

[Download v0.2.1](https://github.com/blockcell-labs/blockcell/releases/tag/v0.2.1) · [简体中文](https://github.com/blockcell-labs/blockcell/blob/v0.2.1/RELEASE_NOTES_v0.2.1.md) · [Compare with v0.2.0](https://github.com/blockcell-labs/blockcell/compare/v0.2.0...v0.2.1)

## Windows: one executable, two ways to run

Download `blockcell-desktop-v0.2.1-windows-amd64.exe`. Double-click it to open Desktop. You no longer need a separate `blockcell.exe` alongside it. To use the built-in CLI, run these commands in PowerShell:

```powershell
.\blockcell-desktop-v0.2.1-windows-amd64.exe --version
.\blockcell-desktop-v0.2.1-windows-amd64.exe status
```

- **Upgrading Desktop:** Quit the app, then replace the portable EXE or run the new MSI if you used the installer. Settings and sessions stay in `%USERPROFILE%\.blockcell`, not in the EXE. The GUI requires WebView2. Use the MSI if that runtime is missing.
- **Background tools:** Shell, Git, MCP and network diagnostics now open fewer console windows. A fix prevents shell completion markers from appearing in non-UTF-8 output.
- **Plugins:** Windows now supports developing, previewing and installing plugins in chat. You can also choose **Import ZIP** in the Plugin Center or drop a ZIP onto the page. Review the source and permissions before installing. The online marketplace is not yet available on Windows.

## First-time model setup

Desktop opens the wizard if no model is configured. Choose a preset or enter an OpenAI-compatible endpoint, API key and model ID. You can enter the ID manually if the model list is unavailable. **Test connection and start** sends a short, potentially billable request. On success, Desktop saves your settings and restarts the local gateway.

## Other downloads and upgrades

For Desktop, choose `.dmg` on macOS or `.deb` or `.AppImage` on Linux x86_64. For the standalone CLI, choose an archive starting with `blockcell-v0.2.1-`. Verify the SHA-256 digest against `checksums.txt` from this release. The CLI's `upgrade` command does not update Desktop.

[Quick start](https://github.com/blockcell-labs/blockcell/blob/v0.2.1/QUICKSTART.md) · [Upgrading from v0.1.x? Read the v0.2.0 migration notes first.](https://github.com/blockcell-labs/blockcell/blob/v0.2.0/RELEASE_NOTES_v0.2.0.en.md)
