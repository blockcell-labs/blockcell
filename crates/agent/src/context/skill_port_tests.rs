use super::*;
use blockcell_runtime_api::skills::*;
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Default)]
struct Catalog {
    reloads: AtomicUsize,
    fingerprints: AtomicUsize,
    directories: AtomicUsize,
}

#[test]
fn selected_toggle_settings_override_local_files_and_are_shared_by_context_clones() {
    use blockcell_runtime_api::toggle_settings::{DisabledToggles, ToggleSettingsOps};
    struct Settings(std::sync::atomic::AtomicBool);
    impl ToggleSettingsOps for Settings {
        fn disabled(&self) -> DisabledToggles {
            let mut result = DisabledToggles::default();
            if self.0.load(Ordering::SeqCst) {
                result.skills.insert("injected".into());
            }
            result.tools.insert("exec".into());
            result
        }
        fn disable_skill(&self, _: &str) -> blockcell_core::Result<()> {
            Err(blockcell_core::Error::Skill(
                "selected settings are read-only".into(),
            ))
        }
    }
    let temp = tempfile::tempdir().unwrap();
    let paths = Paths::with_base(temp.path().to_path_buf());
    std::fs::create_dir_all(paths.toggles_file().parent().unwrap()).unwrap();
    std::fs::write(paths.toggles_file(), r#"{"skills":{"injected":false}}"#).unwrap();
    let selected = Arc::new(Settings(std::sync::atomic::AtomicBool::new(true)));
    let catalog = Arc::new(Catalog::default());
    let builder = ContextBuilder::with_skill_catalog(paths, Config::default(), Some(catalog))
        .with_toggle_settings(selected.clone());
    let cloned = builder.clone();
    builder.refresh_skill_index_summary();
    assert!(builder.skill_index_summary.read().unwrap().is_none());
    selected.0.store(false, Ordering::SeqCst);
    cloned.refresh_skill_index_summary();
    assert!(builder
        .skill_index_summary
        .read()
        .unwrap()
        .as_deref()
        .is_some_and(|summary| summary.contains("injected")));
    assert!(selected.disabled().tools.contains("exec"));
    assert!(selected
        .disable_skill("injected")
        .unwrap_err()
        .to_string()
        .contains("read-only"));
}

impl SkillCatalogOps for Catalog {
    fn get(&self, name: &str) -> Option<SkillView> {
        (name == "injected").then(|| SkillView {
            name: name.into(),
            path: std::env::temp_dir(),
            available: true,
            current_version: Some("injected-v1".into()),
            meta: SkillViewMeta {
                user_invocable: true,
                description: "host injected".into(),
                ..Default::default()
            },
            card: SkillCard {
                name: name.into(),
                description: "host injected".into(),
                ..Default::default()
            },
            prompt_bundle: Some("ONLY HOST INSTRUCTIONS".into()),
            summary_bundle: None,
        })
    }
    fn list_available(&self) -> Vec<SkillView> {
        let mut view = self.get("injected").unwrap();
        view.prompt_bundle = None;
        view.summary_bundle = None;
        vec![view]
    }
    fn read_rhai(&self, _: &SkillView) -> Option<String> {
        None
    }
    fn skills_tree_fingerprint(&self, _: &Paths) -> u64 {
        self.fingerprints.fetch_add(1, Ordering::SeqCst);
        42
    }
    fn canonical_skill_dir(
        &self,
        selected: &SkillView,
    ) -> blockcell_core::Result<std::path::PathBuf> {
        self.directories.fetch_add(1, Ordering::SeqCst);
        if selected.name != "injected" {
            return Err(blockcell_core::Error::Skill("not in host catalog".into()));
        }
        Ok(std::path::PathBuf::from(
            "host-resolved-directory-without-local-loader",
        ))
    }
    fn reload_skills(&self, _: &Paths) -> blockcell_core::Result<Vec<String>> {
        self.reloads.fetch_add(1, Ordering::SeqCst);
        Ok(vec![])
    }
    fn sync_skill_tools(&self, _: blockcell_runtime_api::skills::SkillToolSnapshot) -> bool {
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
    fn invalidate_prompt_snapshot(&self, _: &Paths) -> blockcell_core::Result<()> {
        Ok(())
    }
    fn read_skill_identity(&self, _: &Path) -> Option<String> {
        None
    }
}

#[test]
fn host_catalog_drives_real_resolution_without_loading_local_skill_files() {
    let temp = tempfile::tempdir().unwrap();
    let paths = Paths::with_base(temp.path().to_path_buf());
    let local = paths.skills_dir().join("must_not_load");
    std::fs::create_dir_all(&local).unwrap();
    std::fs::write(
        local.join("meta.yaml"),
        "name: must_not_load\ndescription: forbidden fallback\n",
    )
    .unwrap();
    std::fs::write(local.join("SKILL.md"), "LOCAL FALLBACK MUST NOT APPEAR").unwrap();
    let catalog = Arc::new(Catalog::default());
    let mut builder =
        ContextBuilder::with_skill_catalog(paths.clone(), Config::default(), Some(catalog.clone()));
    assert_eq!(catalog.reloads.load(Ordering::SeqCst), 0);
    let skill = builder
        .resolve_active_skill_by_name("injected", &HashSet::new(), SkillInvocationSource::User)
        .unwrap();
    assert_eq!(skill.prompt_md, "ONLY HOST INSTRUCTIONS");
    assert_eq!(
        skill.skill_dir,
        std::path::PathBuf::from("host-resolved-directory-without-local-loader")
    );
    assert_eq!(catalog.directories.load(Ordering::SeqCst), 1);
    assert!(builder
        .resolve_active_skill_by_name(
            "must_not_load",
            &HashSet::new(),
            SkillInvocationSource::User
        )
        .is_err());
    builder.reload_skills();
    assert_eq!(catalog.reloads.load(Ordering::SeqCst), 1);
    builder.reload_skills();
    assert_eq!(catalog.fingerprints.load(Ordering::SeqCst), 2);
    assert_eq!(catalog.reloads.load(Ordering::SeqCst), 1);
    assert!(!paths
        .skills_dir()
        .join(".skills_prompt_snapshot.json")
        .exists());
    let fork = builder.clone();
    assert!(Arc::ptr_eq(
        builder.skill_manager().unwrap(),
        fork.skill_manager().unwrap()
    ));
}

#[test]
fn explicitly_absent_catalog_stays_absent_through_reload_and_clone() {
    let temp = tempfile::tempdir().unwrap();
    let paths = Paths::with_base(temp.path().join("uncreated"));
    let mut builder = ContextBuilder::with_skill_catalog(paths.clone(), Config::default(), None);
    assert!(builder.skill_manager().is_none());
    assert!(builder.reload_skills().is_empty());
    assert!(builder.clone().skill_manager().is_none());
    assert!(builder
        .resolve_active_skill_by_name("anything", &HashSet::new(), SkillInvocationSource::User)
        .is_err());
    assert!(
        !paths.base.exists(),
        "disabled catalog must not create discovery or evolution state"
    );
}
