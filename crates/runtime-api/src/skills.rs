//! Host-selected skill catalog and evolution contracts. No filesystem discovery.
use async_trait::async_trait;
use blockcell_core::{Paths, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct SkillFileMutation {
    pub skill_name: String,
    pub action: String,
    pub path: PathBuf,
    pub snapshot_ref: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum SkillSource {
    #[default]
    BlockCell,
    OpenClaw,
    Standard,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Default)]
pub struct SkillCard {
    pub name: String,
    pub description: String,
    pub execution_layout: String,
    pub when_to_use: String,
    pub outputs: String,
    pub allowed_tools: Vec<String>,
    pub local_exec_entrypoints: Vec<String>,
    pub supports_local_exec: bool,
}

#[derive(Debug, Clone)]
pub struct SkillView {
    pub name: String,
    pub path: PathBuf,
    pub available: bool,
    pub current_version: Option<String>,
    pub meta: SkillViewMeta,
    pub card: SkillCard,
    pub prompt_bundle: Option<String>,
    pub summary_bundle: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct SkillViewMeta {
    pub description: String,
    pub tools: Vec<String>,
    pub implicit_standard_tools: bool,
    pub coding_reference: bool,
    pub always: bool,
    pub user_invocable: bool,
    pub disable_model_invocation: bool,
    pub learned: bool,
    pub source: SkillSource,
    pub fallback: Option<SkillFallbackView>,
}

#[derive(Debug, Clone)]
pub struct SkillFallbackView {
    pub message: Option<String>,
}

impl SkillViewMeta {
    pub fn effective_tools(&self) -> Vec<String> {
        self.tools.clone()
    }
}

impl SkillView {
    pub fn load_prompt_bundle(&self) -> Option<String> {
        self.prompt_bundle.clone()
    }
    pub fn load_summary_bundle(&self) -> Option<String> {
        self.summary_bundle.clone()
    }
}

#[async_trait]
pub trait LLMProvider: Send + Sync {
    async fn generate(&self, prompt: &str) -> Result<String>;
}

#[derive(Debug, Clone)]
pub struct SkillErrorReport {
    pub error_count: u32,
    pub is_first_error: bool,
    pub evolution_in_progress: bool,
    pub evolution_triggered: Option<String>,
}

#[async_trait]
pub trait SkillEvolutionOps: Send + Sync {
    async fn report_error(
        &self,
        name: &str,
        error: &str,
        source: Option<String>,
        context: Vec<serde_json::Value>,
    ) -> Result<SkillErrorReport>;
    async fn report_skill_call(&self, name: &str, is_error: bool);
}

pub type SkillEvolutionHandle = Arc<dyn SkillEvolutionOps>;
pub type SkillCatalogHandle = Arc<dyn SkillCatalogOps>;
pub type SkillDeployCallback = Arc<dyn Fn(&str) + Send + Sync>;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SkillToolSnapshot {
    pub known: HashSet<String>,
    pub available: HashSet<String>,
    pub disabled: HashSet<String>,
}

/// Skill 索引条目 (轻量, 仅 meta)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillIndexEntry {
    /// Skill 名称
    pub name: String,
    /// 分类
    pub category: String,
    /// 描述 (从 meta.yaml 或 SKILL.md frontmatter 提取)
    pub description: String,
    /// 需要的工具列表
    pub tools: Vec<String>,
    /// 是否始终加载 (always: true)
    pub always: bool,
    /// Skill 目录路径
    pub path: PathBuf,
    /// 版本号 (从 meta.json 读取, 默认 "1.0.0")
    #[serde(default = "skill_index_default_version")]
    pub version: String,
    /// 最后更新时间 (ISO 8601 格式)
    #[serde(default)]
    pub updated_at: Option<String>,
}

fn skill_index_default_version() -> String {
    "1.0.0".to_string()
}

pub trait SkillCatalogOps: Send + Sync {
    fn scan_index(&self, _roots: &[PathBuf]) -> Result<Vec<SkillIndexEntry>> {
        Err(blockcell_core::Error::Skill(
            "Selected catalog does not support progressive index discovery".into(),
        ))
    }
    /// Read the selected entry's exact path, never resolve its name again.
    fn read_indexed_skill(&self, _selected: &SkillIndexEntry) -> Result<Option<String>> {
        Err(blockcell_core::Error::Skill(
            "Selected catalog does not support indexed assets".into(),
        ))
    }

    /// Resolve one skill with its prompt, summary, and execution card as needed.
    /// Script content is deliberately excluded; use `read_rhai` explicitly.
    fn get(&self, name: &str) -> Option<SkillView>;
    /// Metadata-only views: no document bundles or script contents are loaded.
    /// Use `get` or `list_enabled_skill_cards` when full documents/cards are needed.
    fn list_available(&self) -> Vec<SkillView>;
    /// Read the current script at the selected view's path on demand.
    /// Do not cache contents or resolve its name again after a catalog reload.
    fn read_rhai(&self, selected: &SkillView) -> Option<String>;
    /// Fingerprint the implementation's discovery roots for reload gating.
    fn skills_tree_fingerprint(&self, paths: &Paths) -> u64;
    /// Canonicalize this selected view's path without resolving its name again.
    /// A concurrent catalog reload must not retarget an owned selection.
    fn canonical_skill_dir(&self, selected: &SkillView) -> Result<PathBuf>;
    fn reload_skills(&self, paths: &Paths) -> Result<Vec<String>>;
    fn list_enabled_skills(&self, disabled: &HashSet<String>) -> Vec<SkillView> {
        self.list_available()
            .into_iter()
            .filter(|skill| skill.available && !disabled.contains(&skill.name))
            .collect()
    }
    fn list_enabled_skill_cards(&self, disabled: &HashSet<String>) -> Vec<SkillCard> {
        self.list_enabled_skills(disabled)
            .into_iter()
            .filter(|skill| !skill.meta.disable_model_invocation)
            .filter_map(|selected| {
                // Hydration may race a catalog reload. Recheck the returned
                // view rather than trusting metadata from the old selection,
                // and never retarget an owned selection to another resource.
                self.get(&selected.name).filter(|hydrated| {
                    hydrated.available
                        && hydrated.name == selected.name
                        && hydrated.path == selected.path
                        && !hydrated.meta.disable_model_invocation
                        && !disabled.contains(&hydrated.name)
                })
            })
            .map(|skill| skill.card)
            .collect()
    }
    fn is_tool_from_openclaw(&self, name: &str) -> bool {
        self.get(name)
            .is_some_and(|skill| skill.meta.source == SkillSource::OpenClaw)
    }
    fn sync_skill_tools(&self, snapshot: SkillToolSnapshot) -> bool;
    fn sync_capabilities(&self, ids: Vec<String>) -> bool;
    fn get_missing_capabilities(&self) -> Vec<(String, String)>;
    fn evolution_service(&self) -> Option<SkillEvolutionHandle>;
    fn set_evolution_llm_provider(&self, provider: Arc<dyn LLMProvider>);
    fn set_evolution_deploy_callback(&self, callback: SkillDeployCallback);
    fn invalidate_prompt_snapshot(&self, paths: &Paths) -> Result<()>;
    /// Resolve on-disk identity with the implementation's existing metadata parser.
    fn read_skill_identity(&self, directory: &Path) -> Option<String>;
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Mutex,
    };

    /// Deterministically reload between returning the metadata selection and
    /// the default method's subsequent full get. No copied production algorithm.
    struct ReloadingCatalog {
        selected: SkillView,
        replacement: SkillView,
        current: Mutex<SkillView>,
        gets: AtomicUsize,
    }

    fn view() -> SkillView {
        SkillView {
            name: "selected".into(),
            path: PathBuf::from("selected-root/skill"),
            available: true,
            current_version: Some("1".into()),
            meta: SkillViewMeta::default(),
            card: SkillCard::default(), // metadata listing deliberately has no hydrated card
            prompt_bundle: None,
            summary_bundle: None,
        }
    }

    impl ReloadingCatalog {
        fn new(replacement: SkillView) -> Self {
            let selected = view();
            Self {
                current: Mutex::new(selected.clone()),
                selected,
                replacement,
                gets: AtomicUsize::new(0),
            }
        }
    }

    impl SkillCatalogOps for ReloadingCatalog {
        fn get(&self, name: &str) -> Option<SkillView> {
            assert_eq!(name, self.selected.name);
            self.gets.fetch_add(1, Ordering::SeqCst);
            Some(self.current.lock().unwrap().clone())
        }
        fn list_available(&self) -> Vec<SkillView> {
            *self.current.lock().unwrap() = self.replacement.clone();
            vec![self.selected.clone()]
        }
        fn read_rhai(&self, _: &SkillView) -> Option<String> {
            None
        }
        fn skills_tree_fingerprint(&self, _: &Paths) -> u64 {
            0
        }
        fn canonical_skill_dir(&self, selected: &SkillView) -> Result<PathBuf> {
            Ok(selected.path.clone())
        }
        fn reload_skills(&self, _: &Paths) -> Result<Vec<String>> {
            Ok(vec![])
        }
        fn sync_skill_tools(&self, _: SkillToolSnapshot) -> bool {
            false
        }
        fn sync_capabilities(&self, _: Vec<String>) -> bool {
            false
        }
        fn get_missing_capabilities(&self) -> Vec<(String, String)> {
            vec![]
        }
        fn evolution_service(&self) -> Option<SkillEvolutionHandle> {
            None
        }
        fn set_evolution_llm_provider(&self, _: Arc<dyn LLMProvider>) {}
        fn set_evolution_deploy_callback(&self, _: SkillDeployCallback) {}
        fn invalidate_prompt_snapshot(&self, _: &Paths) -> Result<()> {
            Ok(())
        }
        fn read_skill_identity(&self, _: &Path) -> Option<String> {
            None
        }
    }

    #[test]
    fn enabled_skill_cards_reject_reloaded_disabled_unavailable_or_retargeted_views() {
        for case in [
            "model-disabled",
            "unavailable",
            "different-path",
            "disabled-name",
        ] {
            let mut replacement = view();
            replacement.card.name = "replacement must not be exposed".into();
            let mut disabled = HashSet::new();
            match case {
                "model-disabled" => replacement.meta.disable_model_invocation = true,
                "unavailable" => replacement.available = false,
                "different-path" => replacement.path = PathBuf::from("other-root/same-name"),
                "disabled-name" => {
                    replacement.name = "newly-disabled".into();
                    disabled.insert(replacement.name.clone());
                }
                _ => unreachable!(),
            }
            let catalog = ReloadingCatalog::new(replacement);
            let cards = catalog.list_enabled_skill_cards(&disabled);
            assert!(
                cards.is_empty(),
                "replacement {case} bypassed selection checks: {cards:?}"
            );
            assert_eq!(catalog.gets.load(Ordering::SeqCst), 1);
        }
    }

    #[test]
    fn enabled_skill_cards_stable_selection_returns_full_hydrated_card() {
        let mut hydrated = view();
        hydrated.card = SkillCard {
            name: hydrated.name.clone(),
            description: "full document description".into(),
            when_to_use: "document-derived trigger".into(),
            outputs: "document-derived output contract".into(),
            execution_layout: "scripts".into(),
            allowed_tools: vec!["read_file".into()],
            local_exec_entrypoints: vec!["scripts/run.py".into()],
            supports_local_exec: true,
        };
        let expected = hydrated.card.clone();
        let catalog = ReloadingCatalog::new(hydrated);
        assert_eq!(
            catalog.list_enabled_skill_cards(&HashSet::new()),
            vec![expected]
        );
        assert_eq!(
            catalog.gets.load(Ordering::SeqCst),
            1,
            "metadata-only placeholders must still be hydrated"
        );
    }
}
