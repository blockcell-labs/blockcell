use blockcell_core::{Config, Paths};
use blockcell_host_services::skills::load_skill_manager;
use blockcell_runtime_api::skills::SkillCatalogHandle;
use std::fs;

fn fixture() -> (tempfile::TempDir, Paths) {
    let temp = tempfile::tempdir().unwrap();
    let paths = Paths::with_base(temp.path().join("base"));
    fs::create_dir_all(paths.managed_builtin_skills_dir()).unwrap();
    let skill = paths.skills_dir().join("lazy_assets");
    fs::create_dir_all(&skill).unwrap();
    fs::write(
        skill.join("meta.yaml"),
        "name: lazy_assets\ndescription: metadata only\ntools: [read_file]\n",
    )
    .unwrap();
    fs::write(skill.join("SKILL.md"), "ORIGINAL DOCUMENT").unwrap();
    (temp, paths)
}

#[test]
fn list_available_returns_metadata_without_document_payloads() {
    let (_temp, paths) = fixture();
    let catalog: SkillCatalogHandle = load_skill_manager(&paths, &Config::default())
        .unwrap()
        .into();
    let views = catalog.list_available();
    assert_eq!(views.len(), 1);
    assert_eq!(views[0].name, "lazy_assets");
    assert_eq!(views[0].meta.description, "metadata only");
    assert_eq!(views[0].meta.effective_tools(), vec!["read_file"]);
    assert!(
        views[0].prompt_bundle.is_none(),
        "metadata listing must not materialize prompt documents"
    );
    assert!(
        views[0].summary_bundle.is_none(),
        "metadata listing must not materialize summary documents"
    );
    assert_eq!(
        catalog
            .get("lazy_assets")
            .unwrap()
            .load_prompt_bundle()
            .as_deref(),
        Some("ORIGINAL DOCUMENT")
    );
}

#[test]
fn explicit_rhai_reads_observe_edits_and_removal_without_catalog_reload() {
    let (_temp, paths) = fixture();
    let script = paths.skills_dir().join("lazy_assets/SKILL.rhai");
    fs::write(&script, "let value = 1;").unwrap();
    let catalog: SkillCatalogHandle = load_skill_manager(&paths, &Config::default())
        .unwrap()
        .into();
    let selected = catalog.get("lazy_assets").unwrap();
    assert_eq!(
        catalog.read_rhai(&selected).as_deref(),
        Some("let value = 1;")
    );
    fs::write(&script, "let value = 2;").unwrap();
    assert_eq!(
        catalog.read_rhai(&selected).as_deref(),
        Some("let value = 2;")
    );
    assert!(catalog.list_available()[0].prompt_bundle.is_none());
    fs::remove_file(script).unwrap();
    assert!(catalog.read_rhai(&selected).is_none());
    assert_eq!(
        catalog
            .get("lazy_assets")
            .unwrap()
            .load_prompt_bundle()
            .as_deref(),
        Some("ORIGINAL DOCUMENT")
    );
}

#[cfg(unix)]
#[test]
fn catalog_index_does_not_open_rhai_fifo() {
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};
    const PROBE_ROOT: &str = "BLOCKCELL_SKILL_FIFO_PROBE_ROOT";
    if let Some(base) = std::env::var_os(PROBE_ROOT) {
        let paths = Paths::with_base(base.into());
        let catalog: SkillCatalogHandle = load_skill_manager(&paths, &Config::default())
            .unwrap()
            .into();
        assert_eq!(catalog.list_available().len(), 1);
        assert!(catalog.get("lazy_assets").is_some());
        // Exercise the real metadata/index path as well, including host wiring.
        let builder =
            blockcell_host_services::skills::context_builder(&paths, &Config::default()).unwrap();
        builder.refresh_skill_index_summary();
        return;
    }
    let (_temp, paths) = fixture();
    let fifo = paths.skills_dir().join("lazy_assets/SKILL.rhai");
    assert!(Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .unwrap()
        .success());
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "catalog_index_does_not_open_rhai_fifo",
            "--nocapture",
        ])
        .env(PROBE_ROOT, &paths.base)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let timed_out = loop {
        if child.try_wait().unwrap().is_some() {
            break false;
        }
        if Instant::now() >= deadline {
            break true;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    if timed_out {
        child.kill().unwrap();
    }
    let output = child.wait_with_output().unwrap();
    assert!(
        !timed_out,
        "metadata/index opened a Rhai FIFO; subprocess was killed and reaped"
    );
    assert!(
        output.status.success(),
        "probe failed: {}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}
