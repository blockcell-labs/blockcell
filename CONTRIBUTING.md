# Contributing to BlockCell / 参与 BlockCell 贡献

感谢你帮助改进 BlockCell。本文说明提交问题、修改代码和准备 Pull Request 时应遵循的基本约定。

Thank you for helping improve BlockCell. This guide describes the basic expectations for issues, code changes, and pull requests.

## 开始之前 / Before You Start

- 对缺陷修复，请描述复现步骤、预期行为、实际行为以及运行环境。
- 对较大的功能或架构变更，建议先创建 issue，确认范围和兼容性要求。
- 不要在公开 issue、日志、测试数据或提交中包含 API Key、Token、密码及个人数据。

- For bug fixes, include reproduction steps, expected behavior, actual behavior, and environment details.
- For substantial features or architectural changes, open an issue first to align on scope and compatibility.
- Never include API keys, tokens, passwords, or personal data in public issues, logs, fixtures, or commits.

## 开发环境 / Development Environment

BlockCell 是 Rust 2021 workspace，最低支持 Rust 1.96（工具链版本固定在 `rust-toolchain.toml`，与 `Cargo.toml` 的 `rust-version` 保持一致）。克隆仓库后可运行：

BlockCell is a Rust 2021 workspace with a minimum supported Rust version of 1.96 (the toolchain is pinned in `rust-toolchain.toml` and kept in sync with `rust-version` in `Cargo.toml`). After cloning the repository, run:

默认构建嵌入 WebUI V2，需要 Node.js 22.6+ 与 npm。Default builds embed WebUI V2; use Node.js 22.6+ and npm.

```bash
npm --prefix webui-v2 ci
npm --prefix webui-v2 run build
cargo build --locked --workspace
cargo test --workspace
```

修改单个 crate 时，优先运行对应测试以缩短反馈时间，例如：

When changing one crate, prefer its focused tests for faster feedback, for example:

```bash
cargo test -p blockcell-core
cargo test -p blockcell-skills
```

### 本地测试门禁 / Local test gate

CI 在获得 GitHub Actions 预算前保持禁用，因此本地门禁是唯一的自动化防线：

CI stays disabled until the project has GitHub Actions budget, so the local gate is the only automated line of defence:

```bash
make test        # cargo test --workspace + harness 自测 + 3 个基础设施脚本
make test-webui  # WebUI V2 单测 / WebUI V2 unit tests
make hooks       # 安装 .githooks/pre-push：推送前自动运行 make test
```

`make test` 会先构建 `webui-v2/dist`。直接运行 Cargo 时，修改前端后请先运行 `make webui-dist`。
单次推送可用 `BLOCKCELL_SKIP_HOOKS=1 git push` 跳过钩子。

`make test` builds `webui-v2/dist` first. If invoking Cargo directly, run `make webui-dist` after frontend changes. Skip the hook for a single push with `BLOCKCELL_SKIP_HOOKS=1 git push`.

### tests/ 目录 / The tests/ directory

`tests/` 存放两类资产，都不是产品行为的 e2e 测试：

`tests/` holds two kinds of assets; neither is a product-behaviour e2e suite:

- `tests/coding_eval/` — agent 编码能力评测 harness（20 个隔离任务，`runner.py` 驱动）。自测用 `make test-python`。验收脚本在运行测试前会从原始 fixture 恢复 `test_*.py`，并要求至少跑过 1 个测试，因此删改验收测试无法伪造通过。
- `tests/*.sh` — 安装 / 发布 / 供应链基础设施测试，用 `make test-infra` 运行。

- `tests/coding_eval/` — the coding-ability benchmark harness (20 isolated tasks, driven by `runner.py`); self-tested by `make test-python`. The acceptance step restores the fixture's `test_*.py` before running and refuses a run that discovered no test, so deleting or weakening the acceptance tests cannot fake a pass.
- `tests/*.sh` — install / release / supply-chain infrastructure tests, run by `make test-infra`.

## 修改原则 / Change Guidelines

- 每个提交只处理一个清晰问题，避免混入无关格式化、生成文件或本地系统文件。
- 缺陷修复应先增加能复现问题的测试，再进行最小实现修复。
- 保持公开配置、CLI 参数、文档和实际运行行为一致。
- Skill 修改必须遵循 [`rules/README.md`](rules/README.md) 中的当前执行规范。
- 不要提交 `.DS_Store`、密钥、本地配置、构建产物或无关的工作区改动。

- Keep each commit focused on one clear concern; avoid unrelated formatting, generated files, or local system files.
- For bug fixes, add a test that reproduces the problem before implementing the minimal fix.
- Keep public configuration, CLI options, documentation, and runtime behavior consistent.
- Skill changes must follow the current execution contract in [`rules/README.md`](rules/README.md).
- Do not commit `.DS_Store`, secrets, local configuration, build artifacts, or unrelated workspace changes.

## 提交前检查 / Pre-Submission Checks

至少运行与改动直接相关的测试，并执行格式检查：

Run at least the tests directly related to the change and check formatting:

```bash
cargo fmt --all -- --check
cargo test -p <affected-package>
```

如果改动跨越多个 crate、共享配置或公共接口，请运行完整 workspace 测试（等价于 `make test-rust`）：

For changes spanning multiple crates, shared configuration, or public interfaces, run the full workspace tests (equivalent to `make test-rust`):

```bash
cargo test --workspace
```

提交前建议直接运行 `make test`（见上文「本地测试门禁」）。执行过 `make hooks` 的克隆会在 `git push` 时自动运行它。

Before pushing, prefer running `make test` (see "Local test gate" above). Clones that ran `make hooks` run it automatically on `git push`.

文档修改还应确认相对链接存在，命令示例与当前 CLI 帮助一致。

For documentation changes, also verify that relative links resolve and command examples match the current CLI help.

## Commit 与 Pull Request

- 使用简洁、可读的提交说明，明确修改目的。
- Pull Request 描述应包括：问题背景、解决方案、验证方式和可能的兼容性影响。
- 保持提交历史可审查；根据维护者反馈补充修复时，避免顺手修改无关文件。

- Use concise, readable commit messages that state the purpose of the change.
- Pull request descriptions should include context, solution, verification, and possible compatibility impact.
- Keep history reviewable and avoid modifying unrelated files while addressing review feedback.

## GitHub 打包与发布 / Packaging and releases

版本号以根目录 `Cargo.toml` 的 `[workspace.package].version` 为准。在仓库根目录执行以下命令（Python 3.11+，将 `X.Y.Z` 换成目标版本号）：

The root `Cargo.toml` field `[workspace.package].version` is the source of truth. Run these commands from the repository root with Python 3.11+, replacing `X.Y.Z` with the target version:

```sh
make version VERSION=X.Y.Z
make check-version
```

如果已手改根版本号，直接执行 `make version` 同步即可。没有 Make 时运行 `python3 scripts/release_version.py X.Y.Z` 和 `python3 scripts/release_version.py --check`。脚本同步 Desktop、Tauri、两版 WebUI、锁文件、更新清单和本地 `website/`（若存在），不提交、不打标签。检查差异后提交；独立官网仓库需要单独同步。

If you edited the root version directly, run `make version` without arguments. Without Make, use `python3 scripts/release_version.py X.Y.Z` and `python3 scripts/release_version.py --check`. This syncs Desktop, Tauri, both WebUIs, lockfiles, the updater manifest and the local `website/` if present. Review and commit the changes yourself. The script does not tag or update a separate website repository.

在 **Actions → Build & Release CLI + Desktop → Run workflow** 选择 `main`，版本号留空即可。手填版本或推送 `v*` 标签时必须与根版本一致。默认只生成 **Artifacts**，不创建标签；勾选 `publish` 或推送匹配标签才会发布 CLI、Desktop、`checksums.txt` 和 CLI 的 `manifest.json`。

In **Actions → Build & Release CLI + Desktop → Run workflow**, select `main` and leave the version blank. Explicit versions and pushed `v*` tags must match the workspace. By default the workflow creates **Artifacts** without a tag. Enable `publish` or push a matching tag to publish CLI, Desktop, `checksums.txt` and the CLI-only `manifest.json`.

**发布正文 / Release body**：为本次发布编写 `RELEASE_NOTES_vX.Y.Z.md` 和 `RELEASE_NOTES_vX.Y.Z.en.md`，在中英文 `CHANGELOG` 新条目中链接它们。工作流仅自动生成变更列表；在 **Edit release** 中补充发布说明并核对附件。

Write `RELEASE_NOTES_vX.Y.Z.md` and `RELEASE_NOTES_vX.Y.Z.en.md` for the release and link them from the new entries in both changelogs. The workflow only generates a change list. Add the release notes via **Edit release** and verify the assets.

| 平台 / Platform | CLI | Desktop |
| --- | --- | --- |
| macOS arm64 / x86_64 | `.tar.gz` | `.dmg` |
| Linux x86_64 | `.tar.gz` | `.deb`, `.AppImage` |
| Windows x86_64 | `.zip` | `.msi`, `.exe` |

Desktop 内置同版本 CLI 网关。macOS 和 Windows 支持插件开发与本地 ZIP 安装，普通项目文件夹授权仍仅支持 macOS。正式发布可在仓库 **Settings → Secrets and variables → Actions** 配置以下凭据：

Desktop bundles the matching CLI gateway. Plugin development and local ZIP installation work on macOS and Windows. Opening arbitrary project folders still requires macOS. For releases, configure these optional credentials under **Settings → Secrets and variables → Actions**:

- **CLI**：变量 / variable `BLOCKCELL_UPDATER_PUBLIC_KEY` (32-byte Ed25519 public key, hex) + secret `BLOCKCELL_UPDATER_PRIVATE_KEY` (PEM). 缺少密钥时仍可手动安装，但默认自动更新策略不接受未签名版本。 / Manual installation works without keys; the default updater policy rejects unsigned updates.
- **macOS**：签名 / signing secrets `APPLE_CERTIFICATE` (base64 Developer ID Application `.p12`), `APPLE_CERTIFICATE_PASSWORD`. 公证另需 / notarization also requires `APPLE_ID`, `APPLE_APP_PASSWORD`, `APPLE_TEAM_ID`. 从证书自动识别签名身份，无需设置 `APPLE_SIGNING_IDENTITY`。仅打包或未配置 Apple 凭据时使用临时签名，不公证。 / The signing identity is detected from the certificate. Build-only runs and releases without Apple credentials use ad-hoc signing without notarization.

## License

提交贡献即表示你同意所提交内容按照本仓库的 [MIT License](LICENSE) 发布。

By contributing, you agree that your contribution is licensed under this repository's [MIT License](LICENSE).
