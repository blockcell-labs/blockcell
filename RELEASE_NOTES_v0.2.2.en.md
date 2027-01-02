# BlockCell v0.2.2 | Resuming coding tasks and Desktop chat fixes

[Download v0.2.2](https://github.com/blockcell-labs/blockcell/releases/tag/v0.2.2) · [简体中文](RELEASE_NOTES_v0.2.2.md) · [Compare with v0.2.1](https://github.com/blockcell-labs/blockcell/compare/v0.2.1...v0.2.2)

## Resuming an interrupted coding task

When a provider explicitly refuses a request, BlockCell stops automatic retries and does not switch models. It distinguishes refusals from invalid parameters and context limits, and redacts sensitive details from diagnostics.

If a team task is interrupted, BlockCell records completed work and files awaiting review. To resume, ask explicitly in the same project. For example: “Continue the previous task. Check the modified files first, then finish the remaining verification.”

## Other improvements

- `apply_patch` accepts text patches as well as existing structured calls. Automatic context compaction prioritizes newly created files and reports how many records it omitted.
- Desktop keeps Markdown formatting in progress messages after the reply finishes. Drafts that fail review are discarded rather than shown as the final answer.
- Intel Mac DMG packaging now uses `hdiutil` with retries and signature checks.

## Downloads and upgrades

Quit Desktop before installing the new package for your platform. On portable Windows installations, replace the EXE. For the standalone CLI, choose an archive starting with `blockcell-v0.2.2-`. Verify its SHA-256 digest against `checksums.txt` from the same release.

[Quick start](QUICKSTART.md) · [Changelog](CHANGELOG.en.md)
