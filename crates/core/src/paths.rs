use std::path::PathBuf;

use crate::{legacy_session_file_stem, session_file_stem, stable_hash_session_key};

/// Default content written to `~/.blockcell/BLOCKCELL.md` on first run.
///
/// This file is the global project-rules memory for the self-evolution system —
/// equivalent to `CLAUDE.md` in claude-code. It is injected into every evolution
/// prompt as high-level context, so edits here affect all skill evolutions.
const DEFAULT_BLOCKCELL_MD: &str = r#"# BLOCKCELL.md — Global Agent Rules

> This file is auto-loaded by the self-evolution system as global context.
> Edit it to record stable rules, conventions, and lessons that apply to all skills.

## Skill Development Conventions

- All user skills live in `~/.blockcell/workspace/skills/<skill_name>/`
- Every skill must have `meta.yaml` + `SKILL.md` (the runtime contract)
- `meta.yaml` required fields: `name`, `description`
- `meta.yaml` optional fields: `tools`, `requires`, `permissions`, `fallback`
- **Do NOT** add legacy routing fields (`triggers`, `capabilities`, `always`, `output_format`)
- `SKILL.md` must contain `## Shared {#shared}` and `## Prompt {#prompt}` sections

## Skill Types

| Type | Primary file | When to use |
|------|-------------|-------------|
| Prompt Tool | `SKILL.md` only | Pure LLM + blockcell built-in tools |
| Local Script | `SKILL.py` or `scripts/` | Needs Python/Shell/Node local execution |
| Hybrid | `SKILL.md` + `SKILL.py` | Both tool calls AND local script |

## Self-Evolution Principles

1. **Minimum change** — only modify what is necessary to fix the reported issue
2. **Keep SKILL.md intact** — do not remove `## Shared` or `## Prompt` sections
3. **No dangerous operations** — avoid `os.remove`, `shutil.rmtree`, `subprocess` with unsanitized input
4. **Handle errors gracefully** — every external call should have a fallback
5. **Prefer `display_text`** — if the skill produces user-facing output, return it as `display_text`

## Tool Usage Rules

- Only list tools in `meta.yaml` that the skill actually uses
- `exec_local` is provided automatically; do NOT add it to `tools`
- When using `web_fetch` or `http_request`, always handle non-200 responses

## Error Handling Pattern (Python skills)

```python
import sys, json

try:
    result = do_work()
    print(json.dumps({"display_text": result}))
except Exception as e:
    print(json.dumps({"error": str(e)}), file=sys.stderr)
    sys.exit(1)
```

## Common Fix Patterns

- **Empty response from API**: add retry logic or degrade gracefully
- **Import error**: add the package to `requires.bins` or use stdlib only
- **JSON parse error**: validate `response.status == 200` before parsing

## Self-Evolution Pipeline

The self-evolution pipeline is fixed to the full validation flow:

1. Generate patch
2. Static audit
3. LLM audit
4. Compile check
5. Contract check
6. Deploy and observe
"#;

#[derive(Debug, Clone)]
pub struct Paths {
    pub base: PathBuf,
    activity_lock: PathBuf,
    agent_namespace: Option<String>,
    /// Override for workspace directory, sourced from config `agents.defaults.workspace`.
    /// When set, `workspace()` returns this path instead of `base/workspace`.
    workspace_override: Option<PathBuf>,
}

impl Paths {
    pub fn new() -> Self {
        let base = dirs::home_dir()
            .map(|h| h.join(".blockcell"))
            .unwrap_or_else(|| PathBuf::from(".blockcell"));
        Self {
            activity_lock: base.join(".host-activity.lock"),
            agent_namespace: None,
            base,
            workspace_override: None,
        }
    }

    pub fn with_base(base: PathBuf) -> Self {
        Self {
            activity_lock: base.join(".host-activity.lock"),
            agent_namespace: None,
            base,
            workspace_override: None,
        }
    }

    /// 从已知的 base 和 workspace 路径创建 Paths。
    /// 适用于工具执行上下文，其中 base 和 workspace 可能因配置而不同。
    pub fn with_base_and_workspace(base: PathBuf, workspace: PathBuf) -> Self {
        Self {
            activity_lock: base.join(".host-activity.lock"),
            agent_namespace: None,
            base,
            workspace_override: Some(workspace),
        }
    }

    /// 创建 Paths 并从已存在的 config.json5 读取 workspace 配置。
    /// 仅读取已存在的配置文件，不会创建默认配置。
    /// 适用于 status, doctor, cron, logs, memory 等辅助命令。
    ///
    /// 前置条件：调用方应确保 .env 已加载（main.rs 会在命令分发前统一加载），
    /// 否则 config 中的 `${ENV_VAR}` 无法正确展开。
    pub fn new_configured() -> Self {
        let mut paths = Self::new();
        let config_path = paths.config_file();
        // 仅在配置文件已存在时读取，避免触发默认配置创建
        if config_path.exists() {
            if let Ok(config) = crate::Config::load(&config_path) {
                paths.apply_workspace_config(&config.agents.defaults.workspace);
            }
        }
        paths
    }

    /// Apply workspace override from config, expanding `~` to home directory.
    /// Call this after loading config at runtime entry points.
    pub fn apply_workspace_config(&mut self, workspace: &str) {
        let expanded = if workspace.starts_with('~') {
            if let Some(home) = dirs::home_dir() {
                workspace.replacen('~', home.to_str().unwrap_or(""), 1)
            } else {
                workspace.to_string()
            }
        } else {
            workspace.to_string()
        };
        self.workspace_override = Some(PathBuf::from(expanded));
    }

    pub fn config_file(&self) -> PathBuf {
        self.base.join("config.json5")
    }

    pub fn env_file(&self) -> PathBuf {
        self.base.join(".env")
    }

    pub fn mcp_config_file(&self) -> PathBuf {
        self.base.join("mcp.json")
    }

    pub fn mcp_dir(&self) -> PathBuf {
        self.base.join("mcp.d")
    }

    pub fn mcp_state_file(&self) -> PathBuf {
        self.base.join("mcp-state.json")
    }

    pub fn for_agent(&self, agent_id: &str) -> Self {
        let agent_id = agent_id.trim();
        if agent_id.is_empty() || agent_id == "default" {
            return self.clone();
        }
        // 命名 agent 使用独立的工作空间（base/agents/<id>/workspace），
        // 不继承根级别的 workspace_override。
        Self {
            base: self
                .base
                .join("agents")
                .join(agent_directory_name(agent_id)),
            activity_lock: self.activity_lock.clone(),
            agent_namespace: Some(stable_hash_session_key(agent_id)),
            workspace_override: None,
        }
    }

    pub fn agent_namespace(&self) -> Option<&str> {
        self.agent_namespace.as_deref()
    }

    /// Process activity and binary transitions share the root lock, including
    /// named agents whose data and workspace directories are separate.
    pub fn activity_lock_file(&self) -> PathBuf {
        self.activity_lock.clone()
    }

    pub fn workspace(&self) -> PathBuf {
        self.workspace_override
            .clone()
            .unwrap_or_else(|| self.base.join("workspace"))
    }

    /// Path to logs directory (under workspace)
    pub fn logs_dir(&self) -> PathBuf {
        self.workspace().join("logs")
    }

    pub fn sessions_dir(&self) -> PathBuf {
        self.base.join("sessions")
    }

    pub fn session_file(&self, session_key: &str) -> PathBuf {
        let safe_key = session_file_stem(session_key);
        self.sessions_dir().join(format!("{}.jsonl", safe_key))
    }

    pub fn legacy_session_file(&self, session_key: &str) -> PathBuf {
        self.sessions_dir()
            .join(format!("{}.jsonl", legacy_session_file_stem(session_key)))
    }

    /// Append-only session event logs. Kept outside `sessions/` so transcript
    /// listings that scan `sessions/*.jsonl` never pick them up.
    pub fn session_events_dir(&self) -> PathBuf {
        self.base.join("session_events")
    }

    pub fn session_events_file(&self, session_key: &str) -> PathBuf {
        self.session_events_dir()
            .join(format!("{}.jsonl", session_file_stem(session_key)))
    }

    pub fn audit_dir(&self) -> PathBuf {
        self.base.join("audit")
    }

    pub fn cron_dir(&self) -> PathBuf {
        self.base.join("cron")
    }

    pub fn cron_jobs_file(&self) -> PathBuf {
        self.cron_dir().join("jobs.json")
    }

    pub fn cron_jobs_lock_file(&self) -> PathBuf {
        self.cron_dir().join("jobs.json.lock")
    }

    pub fn media_dir(&self) -> PathBuf {
        self.workspace().join("media")
    }

    pub fn update_dir(&self) -> PathBuf {
        self.base.join("update")
    }

    pub fn bridge_dir(&self) -> PathBuf {
        self.base.join("bridge")
    }

    pub fn whatsapp_auth_dir(&self) -> PathBuf {
        self.base.join("whatsapp-auth")
    }

    // Workspace files
    pub fn agents_md(&self) -> PathBuf {
        self.workspace().join("AGENTS.md")
    }

    pub fn soul_md(&self) -> PathBuf {
        self.workspace().join("SOUL.md")
    }

    pub fn user_md(&self) -> PathBuf {
        self.workspace().join("USER.md")
    }

    pub fn heartbeat_md(&self) -> PathBuf {
        self.workspace().join("HEARTBEAT.md")
    }

    pub fn memory_dir(&self) -> PathBuf {
        self.workspace().join("memory")
    }

    pub fn memory_md(&self) -> PathBuf {
        self.memory_dir().join("MEMORY.md")
    }

    pub fn knowledge_index_db(&self) -> PathBuf {
        self.memory_dir().join("knowledge_index.db")
    }

    pub fn daily_memory(&self, date: &str) -> PathBuf {
        self.memory_dir().join(format!("{}.md", date))
    }

    pub fn skills_dir(&self) -> PathBuf {
        self.workspace().join("skills")
    }

    /// Path to `BLOCKCELL.md` — the project-level global rules file.
    /// Used by the self-evolution system to inject project-wide context into prompts.
    pub fn blockcell_md(&self) -> PathBuf {
        self.base.join("BLOCKCELL.md")
    }

    pub fn import_staging_skills_dir(&self) -> PathBuf {
        self.workspace().join("import_staging").join("skills")
    }

    pub fn evolved_tools_dir(&self) -> PathBuf {
        self.workspace().join("evolved_tools")
    }

    pub fn channel_contacts_file(&self) -> PathBuf {
        self.base.join("channel_contacts.json")
    }

    pub fn path_access_file(&self) -> PathBuf {
        self.base.join("path_access.json5")
    }

    pub fn toggles_file(&self) -> PathBuf {
        self.workspace().join("toggles.json")
    }

    pub fn tool_artifacts_dir(&self) -> PathBuf {
        self.workspace().join("tool_artifacts")
    }

    pub fn tool_evolution_records_dir(&self) -> PathBuf {
        self.workspace().join("tool_evolution_records")
    }

    pub fn ghost_dir(&self) -> PathBuf {
        self.workspace().join("ghost")
    }

    pub fn ghost_ledger_db(&self) -> PathBuf {
        self.ghost_dir().join("ghost_ledger.db")
    }

    pub fn ghost_reports_dir(&self) -> PathBuf {
        self.ghost_dir().join("reports")
    }

    /// Managed embedded assets live outside the user's project tree.
    pub fn managed_builtin_skills_dir(&self) -> PathBuf {
        self.base.join("builtin_skills")
    }

    pub fn builtin_skills_dir(&self) -> PathBuf {
        let managed = self.managed_builtin_skills_dir();
        if managed.is_dir() {
            return managed;
        }
        // Try multiple candidate paths, return the first that exists on disk.
        // 1. exe/../skills  (installed layout: bin/blockcell + skills/)
        // 2. exe/../../skills (cargo layout: target/debug/blockcell + skills/)
        // 3. ./skills (CWD-relative, for running from project root)
        if let Ok(exe) = std::env::current_exe() {
            if let Some(exe_dir) = exe.parent() {
                for relative in &["../skills", "../../skills"] {
                    let candidate = exe_dir.join(relative);
                    if candidate.is_dir() {
                        return candidate;
                    }
                }
            }
        }
        PathBuf::from("./skills")
    }

    fn workspace_ownership_file(&self) -> PathBuf {
        let workspace = self.workspace();
        let identity = workspace.canonicalize().unwrap_or(workspace);
        self.base.join(format!(
            "workspace-owned-{}.json",
            stable_hash_session_key(&identity.to_string_lossy())
        ))
    }

    fn runtime_workspace_directories(&self) -> Vec<PathBuf> {
        vec![
            self.logs_dir(),
            self.workspace().join("downloads"),
            self.memory_dir(),
            self.skills_dir(),
            self.evolved_tools_dir(),
            self.tool_artifacts_dir(),
            self.tool_evolution_records_dir(),
            self.ghost_dir(),
        ]
    }

    /// Actual runtime roots, not a fingerprint inferred from project filenames.
    /// Pre-existing directories in a configured project are not claimed as ours.
    pub fn runtime_owned_paths(&self) -> Vec<PathBuf> {
        let mut owned: Vec<PathBuf> = std::fs::read(self.workspace_ownership_file())
            .ok()
            .filter(|bytes| bytes.len() <= 65_536)
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        let workspace = self.workspace();
        // The default workspace is dedicated to BlockCell; custom workspaces may
        // contain user-owned directories with the very same names.
        if workspace == self.base.join("workspace") {
            owned.extend(self.runtime_workspace_directories());
            owned.push(workspace.join("agents"));
            owned.push(
                self.import_staging_skills_dir()
                    .parent()
                    .unwrap()
                    .to_path_buf(),
            );
        }
        if self.base != workspace && self.base.starts_with(&workspace) {
            owned.push(self.base.clone());
        }
        owned.push(self.toggles_file());
        owned.push(workspace.join(".skills_prompt_snapshot.json"));
        for database in [
            self.evolution_workflow_db(),
            self.skill_evolution_workflow_db(),
        ] {
            for suffix in ["", "-wal", "-shm", "-journal"] {
                let mut filename = database.as_os_str().to_os_string();
                filename.push(suffix);
                owned.push(PathBuf::from(filename));
            }
        }
        owned.retain(|path| path != &workspace && path.starts_with(&workspace));
        owned.sort();
        owned.dedup();
        owned
    }

    pub fn evolution_workflow_db(&self) -> PathBuf {
        self.workspace().join("evo_workflow.db")
    }
    pub fn skill_evolution_workflow_db(&self) -> PathBuf {
        self.workspace().join("skill_evolution_workflow.db")
    }

    pub fn ensure_dirs(&self) -> std::io::Result<()> {
        let newly_owned: Vec<_> = self
            .runtime_workspace_directories()
            .into_iter()
            .filter(|path| !path.exists())
            .collect();
        std::fs::create_dir_all(&self.base)?;
        std::fs::create_dir_all(self.workspace())?;
        std::fs::create_dir_all(self.sessions_dir())?;
        std::fs::create_dir_all(self.audit_dir())?;
        std::fs::create_dir_all(self.cron_dir())?;
        std::fs::create_dir_all(self.workspace().join("downloads"))?;
        std::fs::create_dir_all(self.update_dir())?;
        std::fs::create_dir_all(self.bridge_dir())?;
        std::fs::create_dir_all(self.whatsapp_auth_dir())?;
        std::fs::create_dir_all(self.mcp_dir())?;
        std::fs::create_dir_all(self.memory_dir())?;
        std::fs::create_dir_all(self.skills_dir())?;
        std::fs::create_dir_all(self.evolved_tools_dir())?;
        std::fs::create_dir_all(self.tool_artifacts_dir())?;
        std::fs::create_dir_all(self.tool_evolution_records_dir())?;
        std::fs::create_dir_all(self.ghost_dir())?;
        std::fs::create_dir_all(self.ghost_reports_dir())?;
        std::fs::create_dir_all(self.logs_dir())?;
        let mut owned = self.runtime_owned_paths();
        owned.extend(newly_owned);
        owned.sort();
        owned.dedup();
        let ownership_file = self.workspace_ownership_file();
        if let Ok(bytes) = serde_json::to_vec(&owned) {
            // The ownership record is advisory for snapshots, never authorization.
            if let Err(error) = std::fs::write(&ownership_file, bytes) {
                tracing::warn!(%error, "Unable to persist workspace ownership metadata");
            }
        }
        // Bootstrap BLOCKCELL.md with default template if it does not exist
        let blockcell_md = self.blockcell_md();
        if !blockcell_md.exists() {
            if let Err(e) = std::fs::write(&blockcell_md, DEFAULT_BLOCKCELL_MD) {
                tracing::warn!(
                    path = %blockcell_md.display(),
                    error = %e,
                    "Failed to bootstrap BLOCKCELL.md default template"
                );
            }
        }
        Ok(())
    }
}

pub(crate) fn agent_directory_name(agent_id: &str) -> String {
    if is_safe_agent_directory_name(agent_id) {
        agent_id.to_string()
    } else {
        format!("agent-{}", stable_hash_session_key(agent_id))
    }
}

fn is_safe_agent_directory_name(agent_id: &str) -> bool {
    agent_id != "."
        && agent_id != ".."
        && agent_id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.'))
}

impl Default for Paths {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_for_agent_reuses_root_layout_for_default() {
        let paths = Paths::with_base(PathBuf::from("/tmp/blockcell"));
        let default_paths = paths.for_agent("default");

        assert_eq!(default_paths.base, PathBuf::from("/tmp/blockcell"));
        assert_eq!(
            default_paths.workspace(),
            PathBuf::from("/tmp/blockcell/workspace")
        );
        assert_eq!(
            default_paths.sessions_dir(),
            PathBuf::from("/tmp/blockcell/sessions")
        );
        assert_eq!(
            default_paths.audit_dir(),
            PathBuf::from("/tmp/blockcell/audit")
        );
    }

    #[test]
    fn test_config_file_uses_json5_extension() {
        let paths = Paths::with_base(PathBuf::from("/tmp/blockcell"));
        assert_eq!(
            paths.config_file(),
            PathBuf::from("/tmp/blockcell/config.json5")
        );
    }

    #[test]
    fn test_for_agent_scopes_non_default_under_agents_dir() {
        let paths = Paths::with_base(PathBuf::from("/tmp/blockcell"));
        let ops_paths = paths.for_agent("ops");

        assert_eq!(ops_paths.base, PathBuf::from("/tmp/blockcell/agents/ops"));
        assert_eq!(
            ops_paths.workspace(),
            PathBuf::from("/tmp/blockcell/agents/ops/workspace")
        );
        assert_eq!(
            ops_paths.sessions_dir(),
            PathBuf::from("/tmp/blockcell/agents/ops/sessions")
        );
        assert_eq!(
            ops_paths.audit_dir(),
            PathBuf::from("/tmp/blockcell/agents/ops/audit")
        );
    }

    #[test]
    fn test_for_agent_keeps_unsafe_id_under_agents_dir() {
        use std::path::Component;

        let paths = Paths::with_base(PathBuf::from("/tmp/blockcell"));
        let escaped = paths.for_agent("../../outside");

        assert!(escaped.base.starts_with("/tmp/blockcell/agents"));
        assert!(!escaped
            .base
            .components()
            .any(|component| component == Component::ParentDir));
    }

    #[test]
    fn test_logs_dir_returns_expected_path() {
        let paths = Paths::with_base(PathBuf::from("/tmp/blockcell"));
        assert_eq!(
            paths.logs_dir(),
            PathBuf::from("/tmp/blockcell/workspace/logs")
        );
    }

    #[test]
    fn test_ensure_dirs_does_not_create_lazy_workspace_directories() {
        let base = std::env::temp_dir().join(format!("blockcell-paths-{}", uuid::Uuid::new_v4()));
        let paths = Paths::with_base(base.clone());

        paths.ensure_dirs().expect("ensure dirs");

        let media_exists = paths.media_dir().exists();
        let downloads_exists = paths.workspace().join("downloads").is_dir();
        let import_staging_exists = paths.import_staging_skills_dir().exists();

        std::fs::remove_dir_all(base).expect("remove temp dirs");

        assert!(!media_exists);
        assert!(!import_staging_exists);
        assert!(downloads_exists);
    }

    #[test]
    fn test_ghost_learning_paths_live_under_workspace_ghost() {
        let paths = Paths::with_base(PathBuf::from("/tmp/blockcell-test"));
        assert_eq!(
            paths.ghost_dir(),
            PathBuf::from("/tmp/blockcell-test/workspace/ghost")
        );
        assert_eq!(
            paths.ghost_ledger_db(),
            PathBuf::from("/tmp/blockcell-test/workspace/ghost/ghost_ledger.db")
        );
    }
}
