//! Adapters from the skill implementation to the runtime's explicit ports.
use crate::{EvolutionService, EvolutionServiceConfig, Skill, SkillManager};
use blockcell_core::{Config, Paths, Result};
use blockcell_runtime_api::skills::*;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};

pub fn load_skill_manager(paths: &Paths, config: &Config) -> Result<SkillManager> {
    let mut manager = SkillManager::new()
        .with_versioning(paths.skills_dir())
        .with_evolution(
            paths.skills_dir(),
            EvolutionServiceConfig::from(config.evolution.clone()),
        );
    manager.set_openclaw_skill_enabled(config.openclaw_skill_enabled);
    manager.load_from_paths(paths)?;
    Ok(manager)
}

fn metadata_view(skill: &Skill) -> SkillView {
    SkillView {
        name: skill.name.clone(),
        path: skill.path.clone(),
        available: skill.available,
        current_version: skill.current_version.clone(),
        meta: SkillViewMeta {
            implicit_standard_tools: skill.meta.implicit_standard_tools,
            coding_reference: skill.meta.coding_reference,
            description: skill.meta.description.clone(),
            tools: skill.meta.effective_tools(),
            always: skill.meta.always,
            user_invocable: skill.meta.user_invocable,
            disable_model_invocation: skill.meta.disable_model_invocation,
            learned: skill.meta.learned,
            source: skill.meta.source.clone(),
            fallback: skill
                .meta
                .fallback
                .as_ref()
                .map(|fallback| SkillFallbackView {
                    message: fallback.message.clone(),
                }),
        },
        // Full execution cards are built by get/list_enabled_skill_cards, not
        // by the metadata listing used for the ordinary index and path lookup.
        card: SkillCard {
            name: skill.name.clone(),
            description: skill.meta.description.clone(),
            allowed_tools: skill.meta.effective_tools(),
            ..Default::default()
        },
        prompt_bundle: None,
        summary_bundle: None,
    }
}

pub struct SkillCatalogAdapter {
    manager: RwLock<SkillManager>,
}

impl SkillCatalogAdapter {
    pub fn new(manager: SkillManager) -> Self {
        Self {
            manager: RwLock::new(manager),
        }
    }
}

impl From<SkillManager> for SkillCatalogHandle {
    fn from(manager: SkillManager) -> Self {
        Arc::new(SkillCatalogAdapter::new(manager))
    }
}

impl SkillCatalogOps for SkillCatalogAdapter {
    fn scan_index(&self, roots: &[PathBuf]) -> Result<Vec<SkillIndexEntry>> {
        crate::progressive_index::scan(roots)
    }

    fn read_indexed_skill(&self, selected: &SkillIndexEntry) -> Result<Option<String>> {
        Ok(crate::progressive_index::read_selected(selected))
    }
    /// 计算技能目录树指纹（相对路径 + mtime + 长度），覆盖 reload 实际扫描的
    /// builtin 与 workspace 两个根目录。目录遍历远比全量解析 + SkillIndex
    /// 重建便宜，用于 reload_skills 快速跳过无变化的重扫。
    /// 排除 `.skills_prompt_snapshot.json`：该文件由 reload 自身写入，
    /// 计入指纹会导致每次 reload 后指纹必然变化、门控永远失效。
    fn skills_tree_fingerprint(&self, paths: &Paths) -> u64 {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};
        const PROMPT_SNAPSHOT_FILE: &str = ".skills_prompt_snapshot.json";
        let mut entries = Vec::new();
        for root in [paths.builtin_skills_dir(), paths.skills_dir()] {
            let mut stack = vec![root.clone()];
            while let Some(dir) = stack.pop() {
                if let Ok(read_dir) = std::fs::read_dir(&dir) {
                    for entry in read_dir.flatten() {
                        let path = entry.path();
                        if entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false) {
                            stack.push(path);
                            continue;
                        }
                        if !path.is_file() {
                            continue;
                        }
                        let rel = path.strip_prefix(&root).unwrap_or(&path).to_path_buf();
                        if rel == std::path::Path::new(PROMPT_SNAPSHOT_FILE) {
                            continue;
                        }
                        let (mtime_ns, len) = entry
                            .metadata()
                            .map(|m| {
                                (
                                    m.modified()
                                        .ok()
                                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                                        .map(|d| d.as_nanos())
                                        .unwrap_or(0),
                                    m.len(),
                                )
                            })
                            .unwrap_or((0, 0));
                        // Content catches same-length edits with preserved/coarse mtimes.
                        // Do not descend directory symlinks, which can form cycles.
                        let content = std::fs::File::open(&path).ok().and_then(|mut file| {
                            use std::io::Read;
                            let mut digest = DefaultHasher::new();
                            let mut buffer = [0u8; 8192];
                            loop {
                                let size = file.read(&mut buffer).ok()?;
                                if size == 0 {
                                    break;
                                }
                                digest.write(&buffer[..size]);
                            }
                            Some(digest.finish())
                        });
                        entries.push((root.clone(), rel, mtime_ns, len, content));
                    }
                }
            }
        }
        entries.sort();
        let mut hasher = DefaultHasher::new();
        for (root, rel, mtime_ns, len, content) in &entries {
            root.hash(&mut hasher);
            rel.hash(&mut hasher);
            mtime_ns.hash(&mut hasher);
            len.hash(&mut hasher);
            content.hash(&mut hasher);
        }
        hasher.finish()
    }

    fn canonical_skill_dir(&self, selected: &SkillView) -> Result<PathBuf> {
        Ok(std::fs::canonicalize(&selected.path)?)
    }

    fn get(&self, name: &str) -> Option<SkillView> {
        self.manager
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(name)
            .map(|skill| {
                let mut view = metadata_view(skill);
                view.card = SkillManager::build_skill_card(skill);
                view.prompt_bundle = skill.load_prompt_bundle();
                view.summary_bundle = skill.load_summary_bundle();
                view
            })
    }
    fn list_available(&self) -> Vec<SkillView> {
        self.manager
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .list_available()
            .into_iter()
            .map(metadata_view)
            .collect()
    }
    fn read_rhai(&self, selected: &SkillView) -> Option<String> {
        let script = selected.path.join("SKILL.rhai");
        if selected.path.is_symlink() || script.is_symlink() {
            return None;
        }
        std::fs::read_to_string(script).ok()
    }
    fn list_enabled_skill_cards(&self, disabled: &HashSet<String>) -> Vec<SkillCard> {
        self.manager
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .list_enabled_skill_cards(disabled)
    }
    fn is_tool_from_openclaw(&self, name: &str) -> bool {
        self.manager
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .is_tool_from_openclaw(name)
    }
    fn reload_skills(&self, paths: &Paths) -> Result<Vec<String>> {
        self.manager
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .reload_skills(paths)
    }
    fn sync_skill_tools(&self, snapshot: SkillToolSnapshot) -> bool {
        self.manager
            .write()
            .unwrap_or_else(|error| error.into_inner())
            .sync_skill_tools(snapshot)
    }
    fn sync_capabilities(&self, ids: Vec<String>) -> bool {
        self.manager
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .sync_capabilities(ids)
    }
    fn get_missing_capabilities(&self) -> Vec<(String, String)> {
        self.manager
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get_missing_capabilities()
    }
    fn evolution_service(&self) -> Option<SkillEvolutionHandle> {
        self.manager
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .evolution_service()
            .cloned()
            .map(|service| Arc::new(SkillEvolutionAdapter(service)) as SkillEvolutionHandle)
    }
    fn set_evolution_llm_provider(&self, provider: Arc<dyn LLMProvider>) {
        if let Some(service) = self
            .manager
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .evolution_service_mut()
        {
            service.set_llm_provider(provider);
        }
    }
    fn set_evolution_deploy_callback(&self, callback: SkillDeployCallback) {
        if let Some(service) = self
            .manager
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .evolution_service_mut()
        {
            service.set_deploy_callback(callback);
        }
    }
    fn invalidate_prompt_snapshot(&self, paths: &Paths) -> Result<()> {
        SkillManager::invalidate_prompt_snapshot(paths)
    }
    fn read_skill_identity(&self, directory: &Path) -> Option<String> {
        crate::SkillResource::read(directory.parent()?, directory)
            .ok()
            .map(|resource| resource.name)
    }
}

struct SkillEvolutionAdapter(EvolutionService);

#[async_trait::async_trait]
impl SkillEvolutionOps for SkillEvolutionAdapter {
    async fn report_error(
        &self,
        name: &str,
        error: &str,
        source: Option<String>,
        context: Vec<serde_json::Value>,
    ) -> Result<SkillErrorReport> {
        let report = self.0.report_error(name, error, source, context).await?;
        Ok(SkillErrorReport {
            error_count: report.error_count,
            is_first_error: report.is_first_error,
            evolution_in_progress: report.evolution_in_progress,
            evolution_triggered: report.evolution_triggered,
        })
    }
    async fn report_skill_call(&self, name: &str, is_error: bool) {
        self.0.report_skill_call(name, is_error).await;
    }
}
