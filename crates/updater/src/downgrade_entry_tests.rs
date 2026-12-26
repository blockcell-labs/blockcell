use super::*;
use serde_json::json;
use tempfile::TempDir;

fn fixture(config: Config) -> (TempDir, UpdateManager) {
    let temp = TempDir::new().unwrap();
    let paths = Paths::with_base(temp.path().join("data"));
    paths.ensure_dirs().unwrap();
    let install = temp.path().join("install");
    std::fs::create_dir_all(install.join("backups")).unwrap();
    let mut manager = UpdateManager::new(config, paths);
    manager.switcher = AtomicSwitcher::for_binary(install.join("blockcell"));
    (temp, manager)
}

fn assert_unsafe(error: Error) {
    assert!(
        error.to_string().contains("Unsafe downgrade"),
        "expected the safety guard before binary/backup handling, got: {error}"
    );
}

#[tokio::test]
async fn apply_cannot_consume_metadata_while_another_download_is_publishing() {
    let (_temp, manager) = fixture(Config::default());
    let publishing = manager.lock_staging().unwrap();
    let path = manager.staging_dir().join(STAGING_METADATA_FILE);
    std::fs::write(&path, b"pending").unwrap();
    let error = manager.apply(&path, "2.0.0").await.unwrap_err();
    assert!(
        matches!(error, Error::Io(ref source) if source.kind() == std::io::ErrorKind::WouldBlock)
    );
    assert_eq!(std::fs::read(&path).unwrap(), b"pending");
    drop(publishing);
    assert!(manager.lock_staging().is_ok());
}

#[tokio::test]
async fn downgrade_preserves_cron_execution_controls() {
    for fields in [
        json!({"policy":{"timeoutMinutes":3,"maxRetries":0}}),
        json!({"state":{"lastStatus":"timedOut"}}),
        json!({"state":{"lastStatus":"cancelled"}}),
    ] {
        let (_temp, manager) = fixture(Config::default());
        let path = manager.paths.cron_jobs_file();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut job = json!({"id":"job","name":"job","enabled":true,"schedule":{"kind":"every","everyMs":60000},
            "payload":{"message":"hello"},"createdAtMs":1,"updatedAtMs":2});
        job.as_object_mut()
            .unwrap()
            .extend(fields.as_object().unwrap().clone());
        std::fs::write(
            path,
            serde_json::to_vec(&json!({"version":1,"jobs":[job]})).unwrap(),
        )
        .unwrap();
        assert_unsafe(manager.rollback(None).await.unwrap_err());
    }
}

#[tokio::test]
async fn downgrade_preserves_delivery_failure_records_in_all_agent_stores() {
    for relative in ["cron/jobs.json", "agents/unlisted/cron/jobs.json"] {
        let (_temp, manager) = fixture(Config::default());
        let path = manager.paths.base.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let bytes = serde_json::to_vec(&json!({"version":1,"jobs":[{
            "id":"completed", "name":"completed", "enabled":false,
            "schedule":{"kind":"at","atMs":1}, "payload":{"message":"done"},
            "createdAtMs":1,"updatedAtMs":2,"state":{"lastStatus":"deliveryFailed"}
        }]}))
        .unwrap();
        std::fs::write(&path, &bytes).unwrap();
        assert_unsafe(manager.rollback(None).await.unwrap_err());
        assert_eq!(std::fs::read(path).unwrap(), bytes);
    }
}

fn pending_recovery(manager: &UpdateManager) -> Recovery<'_> {
    let activity = manager.authorize_restore().unwrap();
    let current = manager.switcher.current_binary_path();
    std::fs::write(current, b"original").unwrap();
    let staged = current.with_extension("staged");
    let mut bytes = vec![0; 1024 * 1024];
    #[cfg(target_os = "linux")]
    bytes[..4].copy_from_slice(b"\x7fELF");
    #[cfg(target_os = "macos")]
    bytes[..4].copy_from_slice(&[0xcf, 0xfa, 0xed, 0xfe]);
    #[cfg(windows)]
    bytes[..2].copy_from_slice(b"MZ");
    std::fs::write(&staged, &bytes).unwrap();
    let switch = manager
        .switcher
        .begin_switch(&staged, "2.0.0", None)
        .unwrap();
    Recovery {
        manager,
        _activity: activity,
        pending: Some(switch),
    }
}

#[tokio::test]
async fn cancelled_healthcheck_restores_only_the_transaction_backup() {
    let (_temp, manager) = fixture(Config::default());
    let recovery = pending_recovery(&manager);
    let current = manager.switcher.current_binary_path();
    assert!(HostActivityGuard::shared(&manager.paths).is_err());
    let other = current
        .parent()
        .unwrap()
        .join("backups/blockcell-9.0.0-999");
    std::fs::write(other, b"other").unwrap();
    assert!(manager.switcher.rollback(None).await.is_err());
    drop(recovery);
    assert_eq!(std::fs::read(current).unwrap(), b"original");
    assert!(HostActivityGuard::shared(&manager.paths).is_ok());
}

#[tokio::test]
async fn downgrade_guard_real_rollback_rejects_all_three_plugin_layers_before_missing_backup() {
    for config in [
        json!({"plugins":{"exclude":["tools.data"]}}),
        json!({"agents":{"defaults":{"plugins":{"only":[]}}}}),
        json!({"agents":{"list":[{"id":"disabled", "enabled":false, "plugins":{"exclude":["tools.data"]}}]}}),
    ] {
        let (_temp, manager) = fixture(serde_json::from_value(config).unwrap());
        assert_unsafe(manager.rollback(None).await.unwrap_err());
    }
}

#[tokio::test]
async fn downgrade_guard_real_rollback_preserves_default_no_backup_error() {
    let (_temp, manager) = fixture(Config::default());
    let error = manager.rollback(None).await.unwrap_err();
    assert!(
        error.to_string().contains("No backup found for rollback"),
        "{error}"
    );
}

#[tokio::test]
async fn downgrade_guard_real_rollback_refuses_root_or_unlisted_agent_cron_unknown_state() {
    for relative in [
        "cron/executions.json",
        "agents/unlisted/cron/executions.json",
    ] {
        for bytes in [
            br#"{"unknown":{"owner":"old-process", "job":{}}}"#.as_slice(),
            b"broken-json".as_slice(),
            b"[]".as_slice(),
        ] {
            let (_temp, manager) = fixture(Config::default());
            let path = manager.paths.base.join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, bytes).unwrap();
            assert_unsafe(manager.rollback(None).await.unwrap_err());
            assert_eq!(std::fs::read(path).unwrap(), bytes);
        }
    }
}

#[tokio::test]
async fn downgrade_guard_default_empty_cron_sidecars_preserve_original_rollback_handling() {
    let (_temp, manager) = fixture(Config::default());
    for relative in [
        "cron/executions.json",
        "agents/unlisted/cron/executions.json",
    ] {
        let path = manager.paths.base.join(relative);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, b"{}").unwrap();
    }
    let error = manager.rollback(None).await.unwrap_err();
    assert!(
        error.to_string().contains("No backup found for rollback"),
        "{error}"
    );
}

#[tokio::test]
async fn downgrade_guard_unreadable_sidecar_is_a_safety_error_not_an_allowed_restore() {
    let (_temp, manager) = fixture(Config::default());
    let path = manager.paths.cron_dir().join("executions.json");
    std::fs::create_dir_all(&path).unwrap(); // read(directory) deterministically fails, including privileged users.
    assert_unsafe(manager.rollback(None).await.unwrap_err());
    assert!(path.is_dir());
}

fn stage(manager: &UpdateManager, version: &str) -> PathBuf {
    let name = UpdateManager::version_file_name(version).unwrap();
    std::fs::create_dir_all(manager.staging_dir()).unwrap();
    let path = manager.staging_dir().join(&name);
    let bytes = b"verified fixture bytes that must never execute under unsafe config";
    std::fs::write(&path, bytes).unwrap();
    manager
        .persist_staged_update(&StagedUpdateMetadata {
            version: version.into(),
            file_name: name,
            channel: "stable".into(),
            os: get_current_platform().0,
            arch: get_current_platform().1,
            url: "https://example.invalid/artifact".into(),
            sha256: format!("{:x}", Sha256::digest(bytes)),
            sig: None,
            min_host_version: None,
        })
        .unwrap();
    path
}

#[tokio::test]
async fn downgrade_guard_forced_downgrade_and_reinstall_cannot_bypass_plugin_policy() {
    for version in ["0.0.1", env!("CARGO_PKG_VERSION")] {
        let mut config: Config = serde_json::from_value(json!({"plugins":{"only":[]}})).unwrap();
        config.auto_upgrade.require_signature = false;
        let (_temp, manager) = fixture(config);
        let path = stage(&manager, version);
        assert_unsafe(
            manager
                .apply_with_options(&path, version, true)
                .await
                .unwrap_err(),
        );
        assert!(path.exists());
        assert!(!manager.switcher.current_binary_path().exists());
    }
}

#[tokio::test]
async fn forward_upgrade_requires_inactive_hosts_and_safe_recovery_before_healthcheck() {
    let mut config = Config::default();
    config.auto_upgrade.require_signature = false;
    let (_temp, manager) = fixture(config);
    let staged = stage(&manager, "9.9.9");
    let current = manager.switcher.current_binary_path();
    std::fs::write(current, b"original").unwrap();
    let host = HostActivityGuard::shared(&manager.paths).unwrap();
    let error = manager.apply(&staged, "9.9.9").await.unwrap_err();
    assert!(error.to_string().contains("host activity"), "{error}");
    drop(host);
    std::fs::write(manager.paths.config_file(), br#"{"plugins":{"only":[]}}"#).unwrap();
    assert_unsafe(manager.apply(&staged, "9.9.9").await.unwrap_err());
    assert_eq!(std::fs::read(current).unwrap(), b"original");
    assert!(manager.staged_update().unwrap().is_some());
}

#[test]
fn downgrade_guard_post_healthcheck_restore_retains_current_binary_and_backup_on_rejection() {
    let (_temp, manager) = fixture(Config::default());
    let mut recovery = pending_recovery(&manager);
    let current = manager.switcher.current_binary_path();
    let installed = std::fs::read(current).unwrap();
    std::fs::write(
        manager.paths.config_file(),
        br#"{"agents":{"defaults":{"plugins":{"exclude":["tools.data"]}}}}"#,
    )
    .unwrap();
    assert_unsafe(recovery.restore().unwrap_err());
    drop(recovery);
    assert_eq!(std::fs::read(current).unwrap(), installed);
    let mut backups = std::fs::read_dir(current.parent().unwrap().join("backups")).unwrap();
    let backup = backups.next().unwrap().unwrap().path();
    assert_eq!(std::fs::read(backup).unwrap(), b"original");
}

#[tokio::test]
async fn downgrade_guard_default_restore_uses_existing_atomic_switcher() {
    let (_temp, manager) = fixture(Config::default());
    let current = manager.switcher.current_binary_path();
    let backup = current
        .parent()
        .unwrap()
        .join("backups/blockcell-0.0.1-100");
    std::fs::write(current, b"current-default").unwrap();
    std::fs::write(&backup, b"restored-default").unwrap();
    manager.rollback(None).await.unwrap();
    assert_eq!(std::fs::read(current).unwrap(), b"restored-default");
    assert_eq!(std::fs::read(backup).unwrap(), b"restored-default");
}

#[test]
fn downgrade_guard_pure_gate_covers_config_and_empty_or_unknown_journal() {
    let config: Config =
        serde_json::from_value(json!({"plugins":{"exclude":["job.dream"]}})).unwrap();
    let (_temp, manager) = fixture(config);
    assert_unsafe(downgrade_guard::check(&manager.config, &manager.paths).unwrap_err());
}

#[tokio::test]
async fn downgrade_guard_latest_disk_config_cannot_be_bypassed_by_old_default_snapshot() {
    let (_temp, manager) = fixture(Config::default());
    let bytes = br#"{"plugins":{"exclude":["tools.data"]}}"#;
    std::fs::write(manager.paths.config_file(), bytes).unwrap();
    assert_unsafe(manager.rollback(None).await.unwrap_err());
    assert_eq!(std::fs::read(manager.paths.config_file()).unwrap(), bytes);
}

#[tokio::test]
async fn downgrade_guard_disk_default_cannot_erase_captured_restrictions() {
    let config: Config = serde_json::from_value(json!({"plugins":{"only":[]}})).unwrap();
    let (_temp, manager) = fixture(config);
    std::fs::write(manager.paths.config_file(), b"{}").unwrap();
    assert_unsafe(manager.rollback(None).await.unwrap_err());
}

#[tokio::test]
async fn downgrade_guard_corrupt_or_unvalidated_latest_config_never_falls_back_to_snapshot() {
    for bytes in [
        b"broken-json5".as_slice(),
        br#"{"plugins":{"exclude":["unknown.plugin"]}}"#.as_slice(),
    ] {
        let (_temp, manager) = fixture(Config::default());
        std::fs::write(manager.paths.config_file(), bytes).unwrap();
        assert_unsafe(manager.rollback(None).await.unwrap_err());
        assert_eq!(std::fs::read(manager.paths.config_file()).unwrap(), bytes);
    }
}

#[tokio::test]
async fn downgrade_guard_real_rollback_refuses_active_shared_host_before_backup_handling() {
    let (_temp, manager) = fixture(Config::default());
    let lease = blockcell_core::host_activity::HostActivityGuard::shared(&manager.paths).unwrap();
    let error = manager.rollback(None).await.unwrap_err();
    assert!(error.to_string().contains("host activity"), "{error}");
    drop(lease);
    let error = manager.rollback(None).await.unwrap_err();
    assert!(
        error.to_string().contains("No backup found for rollback"),
        "{error}"
    );
}

#[tokio::test]
async fn downgrade_guard_force_entry_refuses_another_exclusive_update_and_blocks_new_host() {
    let mut config = Config::default();
    config.auto_upgrade.require_signature = false;
    let (_temp, manager) = fixture(config);
    let path = stage(&manager, "0.0.1");
    let exclusive =
        blockcell_core::host_activity::HostActivityGuard::exclusive(&manager.paths).unwrap();
    let error = manager
        .apply_with_options(&path, "0.0.1", true)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("host activity"), "{error}");
    assert!(blockcell_core::host_activity::HostActivityGuard::shared(&manager.paths).is_err());
    assert!(!manager.switcher.current_binary_path().exists());
    assert!(path.exists());
    drop(exclusive);
    let _next_host =
        blockcell_core::host_activity::HostActivityGuard::shared(&manager.paths).unwrap();
}
