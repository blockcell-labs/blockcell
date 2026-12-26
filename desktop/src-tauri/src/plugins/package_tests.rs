use super::{package::Package, registry::Registry};
use std::io::{Cursor, Write};
use zip::{write::SimpleFileOptions, ZipWriter};

const MANIFEST: &str = include_str!("../../../examples/plugins/stock-board/manifest.json");
const ID: &str = "local.demo.stock-board";

#[test]
fn reference_templates_round_trip_as_runnable_unsigned_packages() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../examples/templates");
    for name in ["weather", "stocks", "notes", "translate", "ledger", "tools"] {
        let files = ["manifest.json", "main.js", "styles.css"]
            .into_iter()
            .map(|file| {
                (
                    file.to_string(),
                    std::fs::read(root.join(name).join(file)).unwrap(),
                )
            })
            .collect();
        let package = Package::from_files(files, None).unwrap();
        let copy = Package::read(&package.archive().unwrap()).unwrap();
        assert_eq!(copy.manifest.id, format!("local.template.{name}"));
        assert!(copy.runnable && copy.signer.is_none(), "{name}");
    }
}

#[test]
fn preview_data_and_grants_never_cross_sessions() {
    let mut manifest: super::package::Manifest = serde_json::from_str(MANIFEST).unwrap();
    let site = "http.request:api.open-meteo.com";
    manifest.capabilities.extend([
        "storage.private".into(),
        site.into(),
        "llm.chat".into(),
        "mcp.call:notes:find".into(),
    ]);
    let (registry, first) = Registry::preview(&manifest, "digest", "alpha", true).unwrap();
    assert!(first.temporary);
    assert!(registry.0.path().is_none_or(str::is_empty));
    for key in manifest.external() {
        assert!(registry.granted(&first.revision, "alpha", key).unwrap());
        assert!(!registry.granted(&first.revision, "beta", key).unwrap());
    }
    registry
        .storage_with_commit(
            &first,
            "alpha",
            r#"{"op":"set","key":"city","value":"杭州"}"#,
            |tx| tx.commit().map_err(|error| error.to_string()),
        )
        .unwrap();
    let (offline, second) = Registry::preview(&manifest, "digest", "alpha", false).unwrap();
    let tool = "mcp.call:notes:find";
    assert!(offline
        .allow_session_tool(&second, "alpha", tool, "gateway", "v1")
        .is_err());
    assert!(registry
        .allow_session_tool(&first, "alpha", site, "gateway", "v1")
        .is_err());
    registry
        .allow_session_tool(&first, "alpha", tool, "gateway", "v1")
        .unwrap();
    let lookup = |scope, instance| {
        registry
            .session_tool(&first, scope, tool, instance)
            .unwrap()
    };
    assert_eq!(lookup("alpha", "gateway").as_deref(), Some("v1"));
    assert_eq!(lookup("beta", "gateway"), None);
    assert_eq!(lookup("alpha", "restarted"), None);
    assert_eq!(
        offline
            .session_tool(&second, "alpha", tool, "gateway")
            .unwrap(),
        None
    );
    assert!(!offline.granted(&second.revision, "alpha", site).unwrap());
    assert!(offline.check_snapshot(&first).is_err());
    assert_eq!(
        offline
            .storage_with_commit(&second, "alpha", r#"{"op":"get","key":"city"}"#, |tx| tx
                .commit()
                .map_err(|error| error.to_string()))
            .unwrap(),
        None
    );
}

#[test]
fn scoped_install_preserves_revocations_and_filters_removed_permissions() {
    let root = tempfile::tempdir().unwrap();
    let mut registry = Registry::open(root.path()).unwrap();
    let id = "local.generated.testpermissions";
    let link = super::registry::ProjectLink {
        agent: "agent".into(),
        chat: "chat".into(),
        recent: "project".into(),
    };
    let make = |version: &str, domain: &str| {
        let mut manifest: serde_json::Value = serde_json::from_str(MANIFEST).unwrap();
        manifest["id"] = id.into();
        manifest["version"] = version.into();
        manifest["capabilities"] =
            serde_json::json!(["ui.workspace", "llm.chat", domain, "mcp.call:notes:find"]);
        Package::read(&archive(&manifest.to_string(), None)).unwrap()
    };
    let first = make("1.0.0", "http.request:old.example.com");
    let updated = make("1.1.0", "http.request:new.example.com");
    registry
        .install_scoped(
            &first,
            None,
            None,
            Some(&link),
            true,
            Some(("alpha".into(), first.manifest.capabilities.clone())),
        )
        .unwrap();
    let item = registry.scoped_list(Some("alpha")).unwrap().remove(0);
    assert!(item.reviewed && item.grants.len() == 3);
    assert!(registry.scoped_list(Some("beta")).unwrap()[0]
        .grants
        .is_empty());
    assert!(registry
        .change_grants(
            id,
            &item.revision,
            "alpha",
            &["http.request:other.example.com".into()],
            true,
            None
        )
        .is_err());
    registry
        .change_grants(
            id,
            &item.revision,
            "alpha",
            &["llm.chat".into()],
            false,
            None,
        )
        .unwrap();
    registry
        .install_scoped(
            &updated,
            Some(&item.revision),
            None,
            Some(&link),
            true,
            Some(("alpha".into(), vec!["http.request:new.example.com".into()])),
        )
        .unwrap();
    let next = registry.scoped_list(Some("alpha")).unwrap().remove(0);
    assert_eq!(
        next.grants,
        ["http.request:new.example.com", "mcp.call:notes:find"]
    );
    assert!(!registry
        .granted(&next.revision, "alpha", "http.request:old.example.com")
        .unwrap());
    assert!(!registry
        .granted(&item.revision, "alpha", "mcp.call:notes:find")
        .unwrap());
    assert!(!registry.scoped_list(Some("beta")).unwrap()[0].reviewed);
    registry.uninstall(id, &next.revision, false).unwrap();
    assert!(!registry
        .granted(&next.revision, "alpha", "mcp.call:notes:find")
        .unwrap());
    registry
        .install_scoped(
            &first,
            None,
            None,
            None,
            false,
            Some(("alpha".into(), first.manifest.capabilities.clone())),
        )
        .unwrap();
    let zip = registry.scoped_list(Some("alpha")).unwrap().remove(0);
    registry
        .install_scoped(&updated, Some(&zip.revision), None, None, false, None)
        .unwrap();
    let zip = registry.scoped_list(Some("alpha")).unwrap().remove(0);
    assert!(!zip.reviewed && zip.grants.is_empty());
}

#[test]
fn sdk_grants_survive_disable_but_not_explicit_revocation() {
    let root = tempfile::tempdir().unwrap();
    let mut registry = Registry::open(root.path()).unwrap();
    registry
        .install(&Package::bundled(false).unwrap(), None)
        .unwrap();
    let revision = registry.list().unwrap().remove(0).revision;
    registry.set_enabled(ID, &revision, true).unwrap();
    for disable in [true, false] {
        let snapshot = registry.runtime_snapshot(ID, &revision).unwrap();
        registry
            .0
            .execute(
                "INSERT OR IGNORE INTO sdk_grants VALUES(?, 'alpha', 'llm.chat')",
                [&revision],
            )
            .unwrap();
        if disable {
            registry.set_enabled(ID, &revision, false).unwrap();
        } else {
            registry
                .change_grants(ID, &revision, "alpha", &[], false, None)
                .unwrap();
        }
        assert!(registry.check_snapshot(&snapshot).is_err());
        assert_eq!(
            registry
                .0
                .query_row(
                    "SELECT count(*) FROM sdk_grants WHERE capability='llm.chat'",
                    [],
                    |row| row.get::<_, usize>(0)
                )
                .unwrap(),
            usize::from(disable)
        );
        if disable {
            registry.set_enabled(ID, &revision, true).unwrap();
        }
    }
}

#[test]
fn sdk_capabilities_are_scoped() {
    let mut manifest = Package::bundled(false).unwrap().manifest;
    for capability in [
        "db.sqlite",
        "fs.private",
        "http.request:api.example.com",
        "llm.chat",
        "mcp.call:notes:find",
    ] {
        manifest.capabilities.push(capability.into());
        manifest.check_metadata().unwrap();
    }
    for invalid in [
        "http.request:*",
        "http.request:localhost",
        "http.request:127.0.0.1",
        "http.request:api.example.com/path",
        "mcp.call:locknote:write",
        "mcp.call:notes:*",
        "shell",
    ] {
        manifest.capabilities.push(invalid.into());
        assert!(manifest.check_metadata().is_err(), "{invalid}");
        manifest.capabilities.pop();
    }
}

fn installed_dir(root: &std::path::Path, id: &str) -> std::path::PathBuf {
    let db = rusqlite::Connection::open(root.join("registry.sqlite")).unwrap();
    let folder: String = db
        .query_row("SELECT folder FROM packages WHERE id=?1", [id], |row| {
            row.get(0)
        })
        .unwrap();
    root.join("installed").join(id).join(folder)
}

#[test]
fn installation_uses_source_files_and_uninstall_leaves_projects_alone() {
    let root = tempfile::tempdir().unwrap();
    let mut registry = Registry::open(root.path()).unwrap();
    let sample = Package::bundled(false).unwrap();
    registry.install(&sample, None).unwrap();
    let folder = installed_dir(root.path(), ID);
    assert_eq!(
        std::fs::read(folder.join("main.js")).unwrap(),
        sample.resources().unwrap().0
    );
    assert!(registry.0.prepare("SELECT archive FROM packages").is_err());
    let revision = registry.list().unwrap().remove(0).revision;
    let project = root.path().join("projects").join("board");
    std::fs::create_dir_all(&project).unwrap();
    let script = project.join("main.js");
    std::fs::write(&script, b"draft").unwrap();
    std::fs::remove_file(folder.join("main.js")).unwrap();
    std::os::unix::fs::symlink(&script, folder.join("main.js")).unwrap();
    assert!(registry.export(ID, &revision).is_err());
    registry.remove(ID, &revision).unwrap();
    assert!(!folder.exists());
    assert_eq!(std::fs::read(script).unwrap(), b"draft");
}

#[test]
fn workspace_contributions_reject_markup_and_ambiguous_commands() {
    use serde_json::json;
    let mut value: serde_json::Value = serde_json::from_str(MANIFEST).unwrap();
    let valid = |value: &serde_json::Value| {
        serde_json::from_value::<super::package::Manifest>(value.clone())
            .is_ok_and(|manifest| manifest.check_metadata().is_ok())
    };
    value["iconPath"] = json!("M3 3h18v18H3z");
    value["commands"] = json!([{"id":"settings","title":"设置"}]);
    assert!(valid(&value));
    for path in ["<svg/>", "https://example.org", "M3 4\" onclick=\"", ""] {
        value["iconPath"] = json!(path);
        assert!(!valid(&value));
    }
    value["iconPath"] = json!("M1 2L5 6");
    value["icon"] = json!("chart-line");
    value["iconColor"] = json!("blue");
    assert!(valid(&value));
    value["iconColor"] = json!("url(https://example.org)");
    assert!(!valid(&value));
    value["iconColor"] = json!("blue");
    value["icon"] = json!("unknown");
    assert!(!valid(&value));
    value["icon"] = json!("puzzle");
    for commands in [
        json!([{"id":"a","title":"A"},{"id":"a","title":"B"}]),
        json!([{"id":"../bad","title":"A"}]),
        json!([{"id":"a","title":"\n"}]),
    ] {
        value["commands"] = commands;
        assert!(!valid(&value));
    }
}

#[test]
fn installed_sample_becomes_an_independent_editable_project() {
    let root = tempfile::tempdir().unwrap();
    let mut registry = Registry::open(root.path()).unwrap();
    let sample = Package::bundled(false).unwrap();
    registry.install(&sample, None).unwrap();
    let item = registry.list().unwrap().remove(0);
    let draft = uuid::Uuid::new_v4().to_string();
    let copy = super::commands::fork_files(root.path(), ID, &item.revision, &draft).unwrap();
    assert_eq!(copy.len(), 3);
    let project = Package::from_files(copy, None).unwrap();
    assert!(project.runnable);
    assert_eq!(project.manifest.id, format!("local.generated.{draft}"));
    assert!(registry.adapted(&project.manifest.id).unwrap());
    assert!(!registry.adapted(ID).unwrap());
    assert_eq!(project.resources().unwrap(), sample.resources().unwrap());
    assert!(super::commands::fork_files(root.path(), ID, "stale", &draft).is_err());
    assert_eq!(registry.list().unwrap()[0].digest, sample.digest);
}

#[test]
fn reviewed_install_activates_only_the_reviewed_revision_or_rolls_back() {
    let root = tempfile::tempdir().unwrap();
    let mut registry = Registry::open(root.path()).unwrap();
    let mut package = Package::bundled(false).unwrap();
    package.runnable = false;
    assert!(registry
        .install_reviewed(&package, None, None, None, true)
        .is_err());
    assert!(registry.list().unwrap().is_empty());
    let package = Package::bundled(false).unwrap();
    registry
        .install_reviewed(&package, None, None, None, true)
        .unwrap();
    let item = registry.list().unwrap().remove(0);
    assert!(item.enabled);
    assert_eq!(
        registry
            .authorized_package(ID, &item.revision)
            .unwrap()
            .digest,
        package.digest
    );
    assert!(registry
        .install_reviewed(&package, None, None, None, true)
        .is_err());
    registry.set_enabled(ID, &item.revision, false).unwrap();
    registry
        .install_reviewed(&package, Some(&item.revision), None, None, true)
        .unwrap();
    assert!(!registry.list().unwrap()[0].enabled);
}

#[test]
fn enable_requires_the_reviewed_digest() {
    let mut action = serde_json::json!({"kind":"enable", "id":ID, "revision":"rev"});
    assert!(serde_json::from_value::<super::commands::Action>(action.clone()).is_err());
    action["digest"] = "reviewed".into();
    assert!(serde_json::from_value::<super::commands::Action>(action).is_ok());
}

#[test]
fn project_preview_uses_session_bridge_without_unlocking_installed_code() {
    let mut manifest: super::package::Manifest = serde_json::from_str(MANIFEST).unwrap();
    manifest.id = format!("local.generated.{}", uuid::Uuid::new_v4());
    manifest.capabilities.extend([
        "storage.private".into(),
        "mcp.call:locknote:search_notes".into(),
    ]);
    let html = super::runtime::project_document(
        &manifest,
        b"</script><script>unexpected()",
        b"</style><script>unexpected()",
    )
    .unwrap();
    assert!(html.contains("const preview = 'project'"));
    assert!(html.contains("function createPluginUI("));
    assert!(html.contains("--bc-surface-raised"));
    assert!(html.contains("refresh-cw"));
    assert!(!html.contains("__UI_"));
    assert!(!html.contains("unexpected()"));
    assert!(super::runtime::source_for(&manifest).is_none());
    manifest.capabilities.remove(0);
    assert!(super::runtime::project_document(&manifest, b"", b"").is_err());
}

#[test]
fn runtime_source_is_not_selected_by_capabilities_alone() {
    let mut manifest: super::package::Manifest = serde_json::from_str(MANIFEST).unwrap();
    assert!(super::runtime::source_for(&manifest).is_some());
    manifest.id = "local.generated.unreviewed".into();
    assert!(super::runtime::source_for(&manifest).is_none());
}

#[test]
fn runtime_entry_comes_from_one_declared_workspace_view() {
    use super::package::Manifest;
    let view = |events: &str| {
        let manifest: Manifest =
            serde_json::from_str(&MANIFEST.replace("onView:board", events)).unwrap();
        manifest.workspace_view().map(str::to_owned)
    };
    assert_eq!(view("onView:custom_42").unwrap(), "custom_42");
    assert!(view("onView:board\",\"onView:other").is_err());
    assert!(view("onView:bad'input").is_err());
    assert!(view("onView:").is_err());
}

#[test]
fn preview_only_accepts_current_bundled_samples() {
    use super::{market::preview, runtime::Preview};
    assert_eq!(preview(ID, "1.2.0").unwrap().0, Preview::Board);
    assert_eq!(
        preview("local.demo.locknote-search", "1.2.0").unwrap().0,
        Preview::Search
    );
    assert!(preview(ID, "1.0.0").is_err());
    assert!(preview("local.generated.example", "1.2.0").is_err());
    assert!(serde_json::from_str::<super::commands::Action>(r#"{"kind":"previewSample","id":"local.demo.stock-board","version":"1.2.0","source":"extra"}"#).is_err());
}

#[test]
fn project_link_follows_rollback_but_not_zip_reinstall() {
    use super::registry::ProjectLink;
    let root = tempfile::tempdir().unwrap();
    let mut registry = Registry::open(root.path()).unwrap();
    let id = "local.generated.history";
    let manifest = MANIFEST.replace(ID, id);
    let first = Package::read(&archive(&manifest, None)).unwrap();
    let second = Package::read(&archive(&manifest.replace("1.0.0", "1.2.0"), None)).unwrap();
    let link = ProjectLink {
        agent: "default".into(),
        chat: "private-chat".into(),
        recent: "work".into(),
    };
    registry
        .install_checked(&first, None, None, Some(&link))
        .unwrap();
    let current = || {
        Registry::open(root.path())
            .unwrap()
            .list()
            .unwrap()
            .remove(0)
    };
    assert_eq!(current().origin.unwrap().chat, "private-chat");
    assert!(matches!(
        current().source,
        super::registry::PackageSource::Project
    ));
    assert!(registry.install(&first, Some(&current().revision)).is_err());
    assert_eq!(
        registry.export(id, &current().revision).unwrap(),
        first.archive().unwrap()
    );
    registry
        .install_checked(&second, Some(&current().revision), None, Some(&link))
        .unwrap();
    assert_eq!(current().origin.unwrap().chat, "private-chat");
    registry.rollback(id, &current().revision).unwrap();
    assert_eq!(current().origin.unwrap().recent, "work");
    registry.remove(id, &current().revision).unwrap();
    registry.install(&first, None).unwrap();
    assert!(current().origin.is_none());
    assert!(matches!(
        current().source,
        super::registry::PackageSource::Zip
    ));
    assert!(registry
        .install_checked(&first, Some(&current().revision), None, Some(&link))
        .is_err());
    assert!(registry
        .install_checked(&second, Some(&current().revision), None, Some(&link))
        .is_err());
}

#[test]
fn market_only_updates_reviewed_samples_and_rejects_stale_requests() {
    use super::market::{catalog, resolve, Status};
    let root = tempfile::tempdir().unwrap();
    let mut registry = Registry::open(root.path()).unwrap();
    let entries = catalog(&[]).unwrap();
    assert_eq!(entries.len(), 2);
    assert!(entries.iter().all(|entry| entry.status == Status::Install));
    assert!(resolve(&[], ID, "1.0.0").is_err());
    assert!(resolve(&[], "unknown", "1.2.0").is_err());
    registry
        .install(&Package::read(&archive(MANIFEST, None)).unwrap(), None)
        .unwrap();
    let installed = registry.list().unwrap();
    assert_eq!(catalog(&installed).unwrap()[0].status, Status::Update);
    let update = resolve(&installed, ID, "1.2.0").unwrap();
    registry
        .install(&update, Some(&installed[0].revision))
        .unwrap();
    let installed = registry.list().unwrap();
    assert!(!installed[0].enabled);
    assert_eq!(catalog(&installed).unwrap()[0].status, Status::Installed);
    assert!(resolve(&installed, ID, "1.2.0").is_err());
    registry.remove(ID, &installed[0].revision).unwrap();
    let other = Package::read(&archive(MANIFEST, Some(("README.md", b"extra")))).unwrap();
    registry.install(&other, None).unwrap();
    assert!(resolve(&registry.list().unwrap(), ID, "1.2.0").is_err());
}

pub(super) fn signed_archive(
    manifest: &str,
    key: &ed25519_dalek::SigningKey,
) -> (Vec<u8>, Vec<u8>) {
    use base64::{engine::general_purpose::STANDARD, Engine};
    use ed25519_dalek::Signer;
    use sha2::{Digest, Sha256};
    let bytes = archive(manifest, None);
    let mut zip = zip::ZipArchive::new(Cursor::new(&bytes)).unwrap();
    let mut files = Vec::new();
    for path in ["main.js", "manifest.json", "styles.css"] {
        let data = std::io::read_to_string(zip.by_name(path).unwrap()).unwrap();
        files.push(serde_json::json!({"path":path,"sha256":format!("{:x}",Sha256::digest(&data)),"size":data.len()}));
    }
    let payload = format!(
        "blockcell.package.v1\0test\0{}",
        serde_json::to_string(&files).unwrap()
    );
    let envelope = serde_json::to_vec(&serde_json::json!({"files":files,"keyId":"test","signature":STANDARD.encode(key.sign(payload.as_bytes()).to_bytes())})).unwrap();
    (
        archive(manifest, Some(("signature.json", &envelope))),
        envelope,
    )
}

#[test]
fn official_packages_require_exact_signed_files_and_pinned_key() {
    use base64::{engine::general_purpose::STANDARD, Engine};
    use ed25519_dalek::SigningKey;
    let key = SigningKey::from_bytes(&[37; 32]);
    let manifest = MANIFEST.replace(ID, "blockcell.market.board");
    let bytes = archive(&manifest, None);
    let (signed, envelope) = signed_archive(&manifest, &key);
    let public = STANDARD.encode(key.verifying_key().as_bytes());
    use super::signature::Keyring;
    let keys = Keyring::new("test", &public, None).unwrap();
    let read = |data: &[u8]| Package::read_with_key(data, Some(&keys));
    assert!(read(&bytes).is_err());
    assert!(Package::read_with_key(&signed, None).is_err());
    let other = Keyring::new("other", &public, None).unwrap();
    assert!(Package::read_with_key(&signed, Some(&other)).is_err());
    let wrong = STANDARD.encode(SigningKey::from_bytes(&[38; 32]).verifying_key().as_bytes());
    let wrong_key = Keyring::new("test", &wrong, None).unwrap();
    assert!(Package::read_with_key(&signed, Some(&wrong_key)).is_err());
    for role in ["overlap", "packageOnly", "retired"] {
        let extra = serde_json::json!([{"id":"test","publicKey":public,"role":role}]);
        let rotated = Keyring::new("next", &wrong, Some(&extra.to_string())).unwrap();
        let result = Package::read_with_key(&signed, Some(&rotated));
        if role == "retired" {
            assert!(result.is_err());
        } else {
            assert_eq!(result.unwrap().signer.as_deref(), Some("test"));
        }
    }
    assert!(read(&archive_with_override(
        &manifest,
        Some(("signature.json", &envelope)),
        Some("main.js")
    ))
    .is_err());
    let package = read(&signed).unwrap();
    assert!(package.runnable);
    assert_eq!(
        read(&package.archive().unwrap()).unwrap().digest,
        package.digest
    );
}

#[test]
fn search_demo_requires_exact_source_and_single_readonly_permission() {
    let manifest = include_str!("../../../examples/plugins/locknote-search/manifest.json");
    let package = Package::read(&archive(manifest, None)).unwrap();
    assert!(package.runnable && !package.manifest.private_storage());
    assert!(
        !Package::read(&archive_with_override(manifest, None, Some("main.js")))
            .unwrap()
            .runnable
    );
    for tool in ["delete_note", "append_to_note", "*"] {
        assert!(Package::read(&archive(&manifest.replace("search_notes", tool), None)).is_err());
    }
    let root = tempfile::tempdir().unwrap();
    let mut registry = Registry::open(root.path()).unwrap();
    registry.install(&package, None).unwrap();
    let item = registry.list().unwrap().remove(0);
    assert!(item.runnable && !item.enabled);
    registry
        .set_enabled(&item.manifest.id, &item.revision, true)
        .unwrap();
    assert!(registry
        .storage(
            &item.revision,
            "workspace",
            r#"{"op":"get","key":"symbols"}"#
        )
        .is_err());
}

#[test]
fn diagnostics_are_bounded_private_and_cannot_reset_failure_protection() {
    use super::runtime::Launch;
    let root = tempfile::tempdir().unwrap();
    let mut registry = Registry::open(root.path()).unwrap();
    let package = Package::read(&archive(MANIFEST, None)).unwrap();
    registry.install(&package, None).unwrap();
    let revision = registry.list().unwrap().remove(0).revision;
    registry.set_enabled(ID, &revision, true).unwrap();
    let epoch = registry.activation_epoch(&revision).unwrap();
    registry
        .record_preparation_error(
            &revision,
            &epoch,
            super::registry::EventKind::SearchUnavailable,
        )
        .unwrap();
    let prepared = registry.list().unwrap().remove(0);
    assert_eq!(prepared.failures, 0);
    assert_eq!(
        serde_json::to_value(&prepared.events).unwrap()[0]["kind"],
        "searchUnavailable"
    );
    for _ in 0..22 {
        registry
            .record_launch(&revision, &epoch, Launch::Ready)
            .unwrap();
    }
    registry
        .record_launch(&revision, &epoch, Launch::Unavailable)
        .unwrap();
    registry
        .record_launch(&revision, &epoch, Launch::Cancelled)
        .unwrap();
    assert!(registry
        .record_launch(&revision, "stale", Launch::Unavailable)
        .is_err());
    assert_eq!(
        registry
            .0
            .query_row("SELECT count(*) FROM plugin_events", [], |row| row
                .get::<_, usize>(0))
            .unwrap(),
        20
    );
    for outcome in [Launch::Failed, Launch::TimedOut, Launch::TimedOut] {
        registry.record_launch(&revision, &epoch, outcome).unwrap();
    }
    let item = Registry::open(root.path())
        .unwrap()
        .list()
        .unwrap()
        .remove(0);
    let report: serde_json::Value =
        serde_json::from_slice(&item.diagnostic_report().unwrap()).unwrap();
    assert_eq!(report["events"].as_array().unwrap().len(), 20);
    assert_eq!(report["events"][0]["kind"], "timedOut");
    assert_eq!(report["events"][0]["stopped"], true);
    assert_eq!(report["events"][3]["kind"], "unavailable");
    assert_eq!(report["failures"], 3);
    for private in [
        &revision,
        &epoch,
        &item.digest,
        &item.manifest.name,
        &item.manifest.author,
    ] {
        assert!(!report.to_string().contains(private.as_str()));
    }
    assert!(registry.clear_diagnostics(ID, "stale").is_err());
    registry.clear_diagnostics(ID, &revision).unwrap();
    let cleared = registry.list().unwrap().remove(0);
    assert!(cleared.events.is_empty());
    assert_eq!(cleared.failures, 3);
    assert!(!cleared.enabled);
    registry.set_enabled(ID, &revision, true).unwrap();
    let epoch = registry.activation_epoch(&revision).unwrap();
    registry.record_exit(&revision, &epoch).unwrap();
    let item = registry.list().unwrap().remove(0);
    assert_eq!(
        serde_json::to_value(&item.events).unwrap()[0]["kind"],
        "exited"
    );
    registry
        .install(&Package::bundled(false).unwrap(), Some(&revision))
        .unwrap();
    assert_eq!(
        registry
            .0
            .query_row("SELECT count(*) FROM plugin_events", [], |row| row
                .get::<_, usize>(0))
            .unwrap(),
        0
    );
    let next = registry.list().unwrap().remove(0).revision;
    registry.set_enabled(ID, &next, true).unwrap();
    registry.uninstall(ID, &next, true).unwrap();
    assert_eq!(
        registry
            .0
            .query_row("SELECT count(*) FROM plugin_events", [], |row| row
                .get::<_, usize>(0))
            .unwrap(),
        0
    );
}

#[test]
fn runtime_exits_are_bound_to_the_current_activation() {
    let root = tempfile::tempdir().unwrap();
    let mut registry = Registry::open(root.path()).unwrap();
    registry
        .install(&Package::read(&archive(MANIFEST, None)).unwrap(), None)
        .unwrap();
    let revision = registry.list().unwrap().remove(0).revision;
    registry.set_enabled(ID, &revision, true).unwrap();
    let epoch = registry.activation_epoch(&revision).unwrap();
    for count in 1..=3 {
        registry
            .record_launch(&revision, &epoch, super::runtime::Launch::Ready)
            .unwrap();
        assert_eq!(registry.record_exit(&revision, &epoch).unwrap(), count);
        let item = registry.list().unwrap().remove(0);
        assert_eq!(item.exits, count);
        assert_eq!(item.failures, 0);
        assert_eq!(item.enabled, count < 3);
    }
    assert!(registry.record_exit(&revision, &epoch).is_err());
    registry.set_enabled(ID, &revision, true).unwrap();
    assert_ne!(registry.activation_epoch(&revision).unwrap(), epoch);
    assert!(registry.record_exit(&revision, &epoch).is_err());
    assert_eq!(registry.list().unwrap()[0].exits, 0);
}

#[test]
fn activation_health_is_revision_bound_and_only_counts_plugin_failures() {
    use super::runtime::Launch;
    let root = tempfile::tempdir().unwrap();
    let mut registry = Registry::open(root.path()).unwrap();
    let package = Package::read(&archive(MANIFEST, None)).unwrap();
    registry.install(&package, None).unwrap();
    let revision = registry.list().unwrap().remove(0).revision;
    registry.set_enabled(ID, &revision, true).unwrap();
    let epoch = registry.activation_epoch(&revision).unwrap();
    for outcome in [Launch::Unavailable, Launch::Cancelled, Launch::Unavailable] {
        registry.record_launch(&revision, &epoch, outcome).unwrap();
    }
    assert_eq!(registry.list().unwrap()[0].failures, 0);
    registry
        .record_launch(&revision, &epoch, Launch::Failed)
        .unwrap();
    registry
        .record_launch(&revision, &epoch, Launch::Ready)
        .unwrap();
    assert_eq!(registry.list().unwrap()[0].failures, 0);
    for outcome in [Launch::Failed, Launch::TimedOut, Launch::Failed] {
        registry.record_launch(&revision, &epoch, outcome).unwrap();
    }
    let saved = Registry::open(root.path())
        .unwrap()
        .list()
        .unwrap()
        .remove(0);
    assert!(!saved.enabled);
    assert_eq!(saved.failures, 3);
    assert!(registry.authorize_open(ID, &revision).is_err());
    registry.set_enabled(ID, &revision, true).unwrap();
    assert_eq!(registry.list().unwrap()[0].failures, 0);
    let fresh = registry.activation_epoch(&revision).unwrap();
    registry
        .record_launch(&revision, &fresh, Launch::Failed)
        .unwrap();
    for late in [Launch::Ready, Launch::Failed, Launch::TimedOut] {
        assert!(registry.record_launch(&revision, &epoch, late).is_err());
    }
    assert_eq!(registry.list().unwrap()[0].failures, 1);
    registry
        .install(&Package::bundled(false).unwrap(), Some(&revision))
        .unwrap();
    assert!(registry
        .record_launch(&revision, &fresh, Launch::Failed)
        .is_err());
    assert_eq!(registry.list().unwrap()[0].failures, 0);
}

#[test]
fn native_storage_roundtrip_rejects_expired_endpoints_and_excludes_data_from_zip() {
    use super::broker;
    use std::ffi::{CStr, CString};
    let root = tempfile::tempdir().unwrap();
    let mut registry = Registry::open(root.path()).unwrap();
    let manifest = include_str!("../../../examples/plugins/stock-board-private/manifest.json");
    let package = Package::read(&archive(manifest, None)).unwrap();
    registry.install(&package, None).unwrap();
    let revision = registry.list().unwrap().remove(0).revision;
    registry.set_enabled(ID, &revision, true).unwrap();
    broker::sync(Some("agent".into())).unwrap();
    let ticket = uuid::Uuid::new_v4();
    let _opening = broker::Opening::reserve("agent", ticket).unwrap();
    let (token, outcome) = broker::begin(
        "agent",
        broker::Session {
            ticket,
            snapshot: registry.runtime_snapshot(ID, &revision).unwrap(),
            owner: None,
            search: None,
            root: root.path().to_owned(),
            scope: Some("workspace".into()),
        },
    )
    .unwrap();
    broker::blockcell_launch_result(token + 1, 3);
    assert!(outcome.try_recv().is_err());
    broker::blockcell_launch_result(token, 1);
    assert_eq!(outcome.try_recv().unwrap(), super::runtime::Launch::Ready);
    let send = |request: &str| {
        let body = CString::new(request).unwrap();
        let reply = unsafe { broker::blockcell_plugin_request(token, body.as_ptr(), false, 0) };
        if reply.is_null() {
            return None;
        }
        let result: serde_json::Value =
            serde_json::from_slice(unsafe { CStr::from_ptr(reply) }.to_bytes()).unwrap();
        unsafe { broker::blockcell_plugin_request_free(reply) };
        Some(result)
    };
    let get = r#"{"op":"get","key":"symbols"}"#;
    let reads = super::registry::ARCHIVE_READS.get();
    assert_eq!(
        send(r#"{"op":"set","key":"symbols","value":"苹果🍎"}"#).unwrap(),
        serde_json::json!({"value":null})
    );
    for _ in 0..32 {
        assert_eq!(send(get).unwrap()["value"], "苹果🍎");
    }
    assert_eq!(
        send(r#"{"op":"delete","key":"symbols"}"#).unwrap()["value"],
        serde_json::Value::Null
    );
    assert_eq!(send(get).unwrap()["value"], serde_json::Value::Null);
    assert_eq!(super::registry::ARCHIVE_READS.get(), reads);
    assert_eq!(
        registry.export(ID, &revision).unwrap(),
        package.archive().unwrap()
    );
    registry.set_enabled(ID, &revision, false).unwrap();
    registry.set_enabled(ID, &revision, true).unwrap();
    assert!(send(get).unwrap()["error"].is_string());
    broker::blockcell_revoke(token);
    assert!(!broker::blockcell_plugin_current(token));
    assert!(send(get).is_none());
    drop(_opening);
    preview_bridge_roundtrip(root.path());
    broker::sync(None).unwrap();
}

fn preview_bridge_roundtrip(root: &std::path::Path) {
    use super::{broker, runtime::Launch};
    use serde_json::json;
    use std::sync::{Arc, Mutex};
    let mut manifest: super::package::Manifest = serde_json::from_str(MANIFEST).unwrap();
    let site = "http.request:api.open-meteo.com";
    manifest.capabilities.extend([
        "storage.private".into(),
        "fs.private".into(),
        "db.sqlite".into(),
        "mcp.call:locknote:search_notes".into(),
        site.into(),
    ]);
    for allow in [true, false] {
        let (registry, snapshot) =
            Registry::preview(&manifest, "digest", "workspace", allow).unwrap();
        let data = Arc::new(Mutex::new(registry));
        let weak = Arc::downgrade(&data);
        let ticket = uuid::Uuid::new_v4();
        let session = broker::Session {
            ticket,
            snapshot,
            owner: None,
            search: None,
            root: root.to_owned(),
            scope: Some("workspace".into()),
        };
        let (token, outcome) =
            broker::begin("agent", broker::Target::Trial(session, data, None)).unwrap();
        broker::blockcell_launch_result(token, 1);
        assert_eq!(outcome.try_recv().unwrap(), Launch::Ready);
        assert_eq!(broker::workspace(ticket), None);
        for operation in ["openSettings", "reconnect", "requestAccess"] {
            let request = json!({"server":"locknote", "op":operation}).to_string();
            assert_eq!(
                broker::dispatch(token, &request, true, 0).unwrap_err(),
                "请点击按钮管理笔记服务"
            );
            if allow {
                assert_eq!(
                    broker::dispatch(token, &request, true, 1).unwrap_err(),
                    "插件会话已结束"
                );
            }
        }
        if !allow {
            assert_eq!(
                broker::dispatch(token, r#"{"server":"locknote","op":"status"}"#, true, 0)
                    .unwrap()
                    .as_deref(),
                Some("accessRequired")
            );
        }
        let sdk = |method: &str, args: serde_json::Value| {
            let request = json!({"op":"sdk", "method":method, "args":args}).to_string();
            broker::dispatch(token, &request, false, 0)
                .map(|value| serde_json::from_str::<serde_json::Value>(&value.unwrap()).unwrap())
        };
        assert_eq!(
            sdk("permissions.has", json!({"capability":site})).unwrap(),
            allow
        );
        assert_eq!(
            sdk("secrets.has", json!({"domain":"api.open-meteo.com"})).unwrap(),
            false
        );
        assert!(sdk("permissions.request", json!({"capability":"llm.chat"})).is_err());
        assert_eq!(
            sdk("fs.readText", json!({"path":"city.txt"})).unwrap(),
            json!(null)
        );
        sdk("fs.writeText", json!({"path":"city.txt","text":"杭州"})).unwrap();
        assert_eq!(
            sdk("fs.readText", json!({"path":"city.txt"})).unwrap(),
            "杭州"
        );
        sdk(
            "db.execute",
            json!({"name":"local.db","sql":"CREATE TABLE cities (name TEXT)"}),
        )
        .unwrap();
        sdk(
            "db.execute",
            json!({"name":"local.db","sql":"INSERT INTO cities VALUES (?)","params":["深圳"]}),
        )
        .unwrap();
        assert_eq!(
            sdk(
                "db.query",
                json!({"name":"local.db","sql":"SELECT * FROM cities"})
            )
            .unwrap(),
            json!([{"name":"深圳"}])
        );
        broker::blockcell_revoke(token);
        assert!(weak.upgrade().is_none());
        assert!(sdk("permissions.has", json!({"capability":site})).is_err());
    }
}

#[test]
fn runtime_connection_never_creates_or_repairs_missing_authority() {
    let root = tempfile::tempdir().unwrap();
    assert!(Registry::connect_runtime(root.path()).is_err());
    assert!(!root.path().join("registry.sqlite").exists());
    let mut registry = Registry::open(root.path()).unwrap();
    registry
        .install(&Package::bundled(false).unwrap(), None)
        .unwrap();
    let revision = registry.list().unwrap().remove(0).revision;
    registry.set_enabled(ID, &revision, true).unwrap();
    let snapshot = registry.runtime_snapshot(ID, &revision).unwrap();
    registry
        .0
        .execute("DELETE FROM plugin_runtime", [])
        .unwrap();
    let runtime = Registry::connect_runtime(root.path()).unwrap();
    assert!(runtime.check_snapshot(&snapshot).is_err());
    assert!(runtime.activation_epoch(&revision).is_err());
}

#[test]
fn running_snapshot_requires_matching_activation_digest_and_epoch() {
    let root = tempfile::tempdir().unwrap();
    let mut registry = Registry::open(root.path()).unwrap();
    registry
        .install(&Package::bundled(false).unwrap(), None)
        .unwrap();
    let revision = registry.list().unwrap().remove(0).revision;
    registry.set_enabled(ID, &revision, true).unwrap();
    let snapshot = registry.runtime_snapshot(ID, &revision).unwrap();
    let runtime = Registry::connect_runtime(root.path()).unwrap();
    let reads = super::registry::ARCHIVE_READS.get();
    runtime.check_snapshot(&snapshot).unwrap();
    registry
        .0
        .execute("UPDATE plugin_activation SET digest='different'", [])
        .unwrap();
    assert!(runtime.check_snapshot(&snapshot).is_err());
    assert_eq!(super::registry::ARCHIVE_READS.get(), reads);
    registry.set_enabled(ID, &revision, true).unwrap();
    assert!(runtime.check_snapshot(&snapshot).is_err());
    let fresh = registry.runtime_snapshot(ID, &revision).unwrap();
    registry
        .0
        .execute("UPDATE packages SET folder='invalid'", [])
        .unwrap();
    assert!(runtime.check_snapshot(&fresh).is_err());
}

#[test]
fn private_storage_checks_scope_grant_quota_and_reinstallation() {
    let root = tempfile::tempdir().unwrap();
    let mut registry = Registry::open(root.path()).unwrap();
    let legacy = Package::read(&archive(MANIFEST, None)).unwrap();
    registry.install(&legacy, None).unwrap();
    let first = registry.list().unwrap().remove(0);
    registry.set_enabled(ID, &first.revision, true).unwrap();
    let get = r#"{"op":"get","key":"symbols"}"#;
    let set = r#"{"op":"set","key":"symbols","value":"AAPL"}"#;
    assert!(registry.storage(&first.revision, "alpha", set).is_err());
    let current = Package::read(&archive(
        include_str!("../../../examples/plugins/stock-board-private/manifest.json"),
        None,
    ))
    .unwrap();
    registry.install(&current, Some(&first.revision)).unwrap();
    let revision = registry.list().unwrap().remove(0).revision;
    assert!(registry.storage(&revision, "alpha", set).is_err());
    registry.set_enabled(ID, &revision, true).unwrap();
    registry.storage(&revision, "alpha", set).unwrap();
    assert_eq!(
        registry
            .storage(&revision, "alpha", get)
            .unwrap()
            .as_deref(),
        Some("AAPL")
    );
    assert_eq!(registry.storage(&revision, "beta", get).unwrap(), None);
    let snapshot = registry.runtime_snapshot(ID, &revision).unwrap();
    assert!(registry
        .storage_with_commit(&snapshot, "beta", set, |_tx| Err("会话已结束".into()))
        .is_err());
    assert_eq!(registry.storage(&revision, "beta", get).unwrap(), None);
    assert!(registry
        .storage(
            &revision,
            "alpha",
            r#"{"op":"get","key":"symbols","scope":"beta"}"#
        )
        .is_err());
    assert!(registry
        .storage(&revision, "alpha", r#"{"op":"get","key":""}"#)
        .is_err());
    assert!(registry
        .storage(&revision, "alpha", r#"{"op":"shell","key":"foo"}"#)
        .is_err());
    for index in 0..80 {
        let request =
            serde_json::json!({"op":"set","key":index.to_string(),"value":"a".repeat(65536)})
                .to_string();
        assert_eq!(
            registry.storage(&revision, "alpha", &request).is_ok(),
            index < 79
        );
    }
    registry
        .storage(&revision, "alpha", r#"{"op":"delete","key":"symbols"}"#)
        .unwrap();
    assert_eq!(registry.storage(&revision, "alpha", get).unwrap(), None);
    registry.storage(&revision, "alpha", set).unwrap();
    registry.set_enabled(ID, &revision, false).unwrap();
    assert!(registry.storage(&revision, "alpha", get).is_err());
    registry.remove(ID, &revision).unwrap();
    registry.install(&current, None).unwrap();
    let fresh = registry.list().unwrap().remove(0).revision;
    registry.set_enabled(ID, &fresh, true).unwrap();
    assert_eq!(registry.storage(&fresh, "alpha", get).unwrap(), None);
    assert!(registry.storage(&revision, "alpha", get).is_err());
}

#[test]
fn retained_storage_requires_explicit_restore_and_never_overwrites_new_data() {
    let root = tempfile::tempdir().unwrap();
    let mut registry = Registry::open(root.path()).unwrap();
    let package = Package::bundled(false).unwrap();
    let write = r#"{"op":"set","key":"x","value":"苹果"}"#;
    let read = r#"{"op":"get","key":"x"}"#;
    registry.install(&package, None).unwrap();
    let first = registry.list().unwrap().remove(0).revision;
    registry.set_enabled(ID, &first, true).unwrap();
    for scope in ["alpha", "beta"] {
        registry.storage(&first, scope, write).unwrap();
    }
    assert_eq!(registry.list().unwrap()[0].bytes, 14);
    registry.remove(ID, &first).unwrap();
    let saved = registry.retained().unwrap().remove(0);
    assert_eq!(saved.bytes, 14);
    registry.install(&package, None).unwrap();
    let next = registry.list().unwrap().remove(0).revision;
    registry.set_enabled(ID, &next, true).unwrap();
    assert_eq!(registry.storage(&next, "alpha", read).unwrap(), None);
    registry.storage(&next, "beta", write).unwrap();
    assert!(registry.retained().unwrap()[0].occupied);
    assert!(registry.restore_data(ID, &next, &saved.token).is_err());
    let snapshot = registry.runtime_snapshot(ID, &next).unwrap();
    registry.clear_data(ID, &next).unwrap();
    assert!(!registry.retained().unwrap()[0].occupied);
    assert!(registry.check_snapshot(&snapshot).is_err());
    assert!(registry.restore_data(ID, &first, &saved.token).is_err());
    registry.restore_data(ID, &next, &saved.token).unwrap();
    assert!(registry.retained().unwrap().is_empty());
    assert!(registry.activation_epoch(&next).is_err());
    registry.set_enabled(ID, &next, true).unwrap();
    assert_eq!(
        registry.storage(&next, "alpha", read).unwrap().as_deref(),
        Some("苹果")
    );
    registry.uninstall(ID, &next, false).unwrap();
    assert!(registry.retained().unwrap().is_empty());
    assert_eq!(registry.legacy_bytes().unwrap(), 0);
}

#[test]
fn retained_project_data_requires_the_original_link_and_hides_internal_keys() {
    let root = tempfile::tempdir().unwrap();
    let mut registry = Registry::open(root.path()).unwrap();
    let id = "local.generated.restore";
    let link = super::registry::ProjectLink {
        agent: "agent".into(),
        chat: "private-chat".into(),
        recent: "work".into(),
    };
    let json = MANIFEST
        .replace(ID, id)
        .replace("\"ui.workspace\"", "\"ui.workspace\",\"storage.private\"");
    let package = Package::read(&archive(&json, None)).unwrap();
    registry
        .install_checked(&package, None, None, Some(&link))
        .unwrap();
    let first = registry.list().unwrap().remove(0).revision;
    registry.set_enabled(id, &first, true).unwrap();
    registry
        .storage(
            &first,
            "alpha",
            r#"{"op":"set","key":"secret-key","value":"personal"}"#,
        )
        .unwrap();
    registry.remove(id, &first).unwrap();
    let mut saved = registry.retained().unwrap().remove(0);
    let public = serde_json::to_string(&saved).unwrap();
    for private in ["private-chat", "secret-key", "personal", "partition"] {
        assert!(!public.contains(private));
    }
    for other in [
        None,
        Some(super::registry::ProjectLink {
            chat: "different".into(),
            ..link.clone()
        }),
    ] {
        registry
            .install_checked(&package, None, None, other.as_ref())
            .unwrap();
        let installed = registry.list().unwrap();
        saved.bind(&installed);
        assert!(saved.revision.is_none());
        let revision = &installed[0].revision;
        assert!(registry.restore_data(id, revision, &saved.token).is_err());
        registry.uninstall(id, revision, false).unwrap();
    }
    let upgrade = Package::read(&archive(&json.replace("1.0.0", "1.1.0"), None)).unwrap();
    registry
        .install_checked(&upgrade, None, None, Some(&link))
        .unwrap();
    saved.bind(&registry.list().unwrap());
    let revision = saved.revision.unwrap();
    registry.restore_data(id, &revision, &saved.token).unwrap();
    assert_eq!(registry.list().unwrap()[0].bytes, 18);
    assert!(registry.discard_data(&saved.token).is_err());
}

#[test]
fn zip_partitions_and_legacy_cleanup_do_not_cross_installations() {
    let root = tempfile::tempdir().unwrap();
    let mut registry = Registry::open(root.path()).unwrap();
    let id = "community.retained";
    let json = MANIFEST
        .replace(ID, id)
        .replace("\"ui.workspace\"", "\"ui.workspace\",\"storage.private\"");
    let first = Package::read(&archive(&json, None)).unwrap();
    let second = Package::read(&archive(&json.replace("1.0.0", "1.1.0"), None)).unwrap();
    let mut previous = None;
    for package in [&first, &second] {
        registry.install(package, previous.as_deref()).unwrap();
        let revision = registry.list().unwrap().remove(0).revision;
        registry.set_enabled(id, &revision, true).unwrap();
        registry
            .storage(
                &revision,
                "alpha",
                r#"{"op":"set","key":"key","value":"test"}"#,
            )
            .unwrap();
        previous = Some(revision);
    }
    assert_eq!(registry.list().unwrap()[0].bytes, 14);
    registry.remove(id, &previous.unwrap()).unwrap();
    registry.install(&first, None).unwrap();
    let revision = registry.list().unwrap().remove(0).revision;
    let records = registry.retained().unwrap();
    assert_eq!(records.len(), 2);
    let token = |package: &Package| {
        records
            .iter()
            .find(|item| item.digest.as_ref() == Some(&package.digest))
            .unwrap()
            .token
            .clone()
    };
    assert!(registry
        .restore_data(id, &revision, &token(&second))
        .is_err());
    registry
        .restore_data(id, &revision, &token(&first))
        .unwrap();
    registry
        .0
        .execute(
            "INSERT INTO plugin_data VALUES ('orphan','alpha','key','old')",
            [],
        )
        .unwrap();
    assert_eq!(registry.legacy_bytes().unwrap(), 6);
    registry.clean_legacy().unwrap();
    assert_eq!(registry.legacy_bytes().unwrap(), 0);
    assert_eq!(registry.retained().unwrap()[0].bytes, 7);
    registry.discard_data(&token(&second)).unwrap();
    assert_eq!(registry.legacy_bytes().unwrap(), 0);
    assert_eq!(registry.list().unwrap()[0].bytes, 7);
    assert!(registry.retained().unwrap().is_empty());
}

#[test]
fn runtime_requires_reviewed_content_and_current_opt_in() {
    let root = tempfile::tempdir().unwrap();
    let mut registry = Registry::open(root.path()).unwrap();
    let package = Package::read(&archive(MANIFEST, None)).unwrap();
    registry.install(&package, None).unwrap();
    let first = registry.list().unwrap().remove(0);
    assert!(first.runnable && !first.enabled);
    assert!(registry.authorize_open(ID, &first.revision).is_err());
    registry.set_enabled(ID, &first.revision, true).unwrap();
    Registry::open(root.path())
        .unwrap()
        .authorize_open(ID, &first.revision)
        .unwrap();
    registry.set_enabled(ID, &first.revision, false).unwrap();
    assert!(registry.authorize_open(ID, &first.revision).is_err());
    registry.set_enabled(ID, &first.revision, true).unwrap();
    let upgrade = Package::read(&archive(&MANIFEST.replace("1.0.0", "1.1.0"), None)).unwrap();
    assert!(registry.install(&upgrade, Some(&first.revision)).is_err());
    assert!(registry.authorize_open(ID, &first.revision).is_ok());
    registry
        .install(&Package::bundled(false).unwrap(), Some(&first.revision))
        .unwrap();
    let next = registry.list().unwrap().remove(0);
    assert!(!next.enabled && next.runnable);
    assert!(registry.authorize_open(ID, &next.revision).is_err());
    assert!(registry.authorize_open(ID, &first.revision).is_err());
    registry.rollback(ID, &next.revision).unwrap();
    let restored = registry.list().unwrap().remove(0);
    assert!(restored.runnable && !restored.enabled);
    assert!(registry.set_enabled(ID, &first.revision, true).is_err());
}

#[test]
fn matching_identity_does_not_authorize_modified_code_or_styles() {
    for path in ["main.js", "styles.css"] {
        let bytes = archive_with_override(MANIFEST, None, Some(path));
        assert!(!Package::read(&bytes).unwrap().runnable);
    }
    assert!(
        !Package::read(&archive(MANIFEST, Some(("assets/image.png", b"extra"))))
            .unwrap()
            .runnable
    );
}

#[test]
fn schema_upgrade_is_atomic_scoped_and_reversible() {
    let root = tempfile::tempdir().unwrap();
    let mut registry = Registry::open(root.path()).unwrap();
    let id = "local.generated.schema";
    let link = super::registry::ProjectLink {
        agent: "agent".into(),
        chat: "chat".into(),
        recent: "project".into(),
    };
    let build = |version: &str, schema: u32, rules: serde_json::Value| {
        let mut manifest: serde_json::Value = serde_json::from_str(MANIFEST).unwrap();
        manifest["id"] = id.into();
        manifest["version"] = version.into();
        manifest["capabilities"] = serde_json::json!(["ui.workspace", "storage.private"]);
        if schema != 1 {
            manifest["storageVersion"] = schema.into();
        }
        manifest["storageMigrations"] = rules;
        Package::read(&archive(&manifest.to_string(), None))
    };
    let empty = serde_json::json!([]);
    assert!(build("2.0.0", 0, empty.clone()).is_err());
    assert!(build(
        "2.0.0",
        2,
        serde_json::json!([{"from":1,"rename":[{"from":"a","to":"b"},{"from":"b","to":"c"}]}])
    )
    .is_err());
    let original = build("1.0.0", 1, empty.clone()).unwrap();
    let next = build(
        "2.0.0",
        2,
        serde_json::json!([{"from":1,"rename":[{"from":"theme","to":"color"}]}]),
    )
    .unwrap();
    let enable = || {
        let current = Registry::open(root.path()).unwrap();
        let revision = current.list().unwrap().remove(0).revision;
        current.set_enabled(id, &revision, true).unwrap();
        revision
    };
    registry
        .install_checked(&original, None, None, Some(&link))
        .unwrap();
    let first = enable();
    let old = r#"{"op":"get","key":"theme"}"#;
    let new = r#"{"op":"get","key":"color"}"#;
    let write = r#"{"op":"set","key":"color","value":"blue"}"#;
    for scope in ["alpha", "beta"] {
        registry
            .storage(
                &first,
                scope,
                &serde_json::json!({"op":"set","key":"theme","value":scope}).to_string(),
            )
            .unwrap();
    }
    registry.storage(&first, "beta", write).unwrap();
    let epoch = registry.activation_epoch(&first).unwrap();
    assert!(registry
        .install_checked(
            &build("2.0.0", 2, empty.clone()).unwrap(),
            Some(&first),
            None,
            Some(&link)
        )
        .is_err());
    assert!(registry
        .install_checked(&next, Some(&first), None, Some(&link))
        .is_err());
    assert_eq!(registry.activation_epoch(&first).unwrap(), epoch);
    registry
        .storage(&first, "beta", r#"{"op":"delete","key":"color"}"#)
        .unwrap();
    registry
        .install_checked(&next, Some(&first), None, Some(&link))
        .unwrap();
    assert!(registry.storage(&first, "alpha", old).is_err());
    let second = enable();
    for scope in ["alpha", "beta"] {
        assert_eq!(
            registry.storage(&second, scope, new).unwrap().as_deref(),
            Some(scope)
        );
        assert_eq!(registry.storage(&second, scope, old).unwrap(), None);
    }
    registry.storage(&second, "alpha", write).unwrap();
    assert!(registry
        .install_checked(
            &build("3.0.0", 1, empty).unwrap(),
            Some(&second),
            None,
            Some(&link)
        )
        .is_err());
    registry.rollback(id, &second).unwrap();
    let back = enable();
    assert_eq!(
        registry.storage(&back, "alpha", old).unwrap().as_deref(),
        Some("alpha")
    );
    assert_eq!(registry.storage(&back, "alpha", new).unwrap(), None);
    assert!(registry
        .install_checked(&next, Some(&back), None, Some(&link))
        .is_err());
    registry.rollback(id, &back).unwrap();
    let forward = enable();
    assert_eq!(
        registry.storage(&forward, "alpha", new).unwrap().as_deref(),
        Some("blue")
    );
    registry.uninstall(id, &forward, true).unwrap();
    registry
        .install_checked(&next, None, None, Some(&link))
        .unwrap();
    let revision = enable();
    let retained = registry.retained().unwrap();
    assert_eq!(retained.len(), 2);
    for record in retained {
        assert_eq!(
            registry.restore_data(id, &revision, &record.token).is_ok(),
            record.storage_version == 2
        );
    }
    assert_eq!(
        registry
            .storage(&enable(), "alpha", new)
            .unwrap()
            .as_deref(),
        Some("blue")
    );
}

#[test]
fn linked_project_upgrade_retains_data_but_zip_cannot_inherit_it() {
    let root = tempfile::tempdir().unwrap();
    let mut registry = Registry::open(root.path()).unwrap();
    let id = "local.generated.preferences";
    let link = super::registry::ProjectLink {
        agent: "agent".into(),
        chat: "chat".into(),
        recent: "project".into(),
    };
    let build = |version: &str| {
        Package::read(&archive(
            &MANIFEST
                .replace(ID, id)
                .replace("1.0.0", version)
                .replace("\"ui.workspace\"", "\"ui.workspace\",\"storage.private\""),
            None,
        ))
        .unwrap()
    };
    registry
        .install_checked(&build("1.0.0"), None, None, Some(&link))
        .unwrap();
    let enable = || {
        let current = Registry::open(root.path()).unwrap();
        let revision = current.list().unwrap().remove(0).revision;
        current.set_enabled(id, &revision, true).unwrap();
        revision
    };
    let first = enable();
    let get = r#"{"op":"get","key":"theme"}"#;
    registry
        .storage(
            &first,
            "scope",
            r#"{"op":"set","key":"theme","value":"dark"}"#,
        )
        .unwrap();
    assert!(registry
        .install_checked(&build("0.9.0"), Some(&first), None, Some(&link))
        .is_err());
    registry
        .install_checked(&build("1.1.0"), Some(&first), None, Some(&link))
        .unwrap();
    let second = enable();
    assert_eq!(
        registry.storage(&second, "scope", get).unwrap().as_deref(),
        Some("dark")
    );
    let update = build("1.2.0");
    let epoch = registry.activation_epoch(&second).unwrap();
    assert!(registry.install(&update, Some(&second)).is_err());
    for other in [
        super::registry::ProjectLink {
            agent: "other".into(),
            ..link.clone()
        },
        super::registry::ProjectLink {
            recent: "other".into(),
            ..link.clone()
        },
        super::registry::ProjectLink {
            chat: "other".into(),
            ..link.clone()
        },
    ] {
        assert!(registry
            .install_checked(&update, Some(&second), None, Some(&other))
            .is_err());
    }
    assert_eq!(registry.activation_epoch(&second).unwrap(), epoch);
    assert_eq!(
        registry.storage(&second, "scope", get).unwrap().as_deref(),
        Some("dark")
    );
    registry.rollback(id, &second).unwrap();
    assert_eq!(
        registry
            .storage(&enable(), "scope", get)
            .unwrap()
            .as_deref(),
        Some("dark")
    );
}

#[test]
fn dynamic_packages_use_their_own_snapshot_and_storage() {
    let root = tempfile::tempdir().unwrap();
    let mut registry = Registry::open(root.path()).unwrap();
    let read = r#"{"op":"get","key":"x"}"#;
    let write = r#"{"op":"set","key":"x","value":"one"}"#;
    for id in ["local.generated.custom", "community.board"] {
        let json = MANIFEST
            .replace(ID, id)
            .replace("\"ui.workspace\"", "\"ui.workspace\",\"storage.private\"");
        let package = Package::read(&archive(&json, None)).unwrap();
        assert!(package.runnable);
        registry.install(&package, None).unwrap();
        let current = || {
            Registry::open(root.path())
                .unwrap()
                .list()
                .unwrap()
                .into_iter()
                .find(|item| item.manifest.id == id)
                .unwrap()
        };
        let revision = current().revision;
        assert!(registry.authorized_package(id, &revision).is_err());
        registry.set_enabled(id, &revision, true).unwrap();
        assert_eq!(
            registry.authorized_package(id, &revision).unwrap().digest,
            package.digest
        );
        assert_eq!(
            registry.storage(&revision, "workspace", read).unwrap(),
            None
        );
        registry.storage(&revision, "workspace", write).unwrap();
        let live = registry.runtime_snapshot(id, &revision).unwrap();
        let runtime = Registry::connect_runtime(root.path()).unwrap();
        let stale_write = |snapshot: &super::registry::RuntimeSnapshot| {
            runtime
                .storage_with_commit(snapshot, "workspace", write, |_| panic!("过期窗口不能提交"))
        };
        let updated = json
            .replace("1.0.0", "1.1.0")
            .replace("\"apiVersion\"", "\"storageVersion\":2,\"apiVersion\"");
        let update = Package::read(&archive(&updated, None)).unwrap();
        assert_eq!(update.manifest.storage_version(), 2);
        registry.install(&update, Some(&revision)).unwrap();
        assert!(stale_write(&live).is_err());
        assert!(registry.storage(&revision, "workspace", read).is_err());
        let next = current();
        assert!(!next.enabled);
        registry.set_enabled(id, &next.revision, true).unwrap();
        assert_eq!(
            registry.storage(&next.revision, "workspace", read).unwrap(),
            None
        );
        let upgraded = registry.runtime_snapshot(id, &next.revision).unwrap();
        registry.rollback(id, &next.revision).unwrap();
        let restored = current();
        assert!(!restored.enabled);
        registry.set_enabled(id, &restored.revision, true).unwrap();
        assert!(stale_write(&live).is_err());
        assert!(stale_write(&upgraded).is_err());
        assert_eq!(
            registry
                .storage(&restored.revision, "workspace", read)
                .unwrap()
                .as_deref(),
            Some("one")
        );
        assert!(
            !Package::read(&archive_with_override(&json, None, Some("main.js")))
                .unwrap()
                .runnable
        );
        let last = registry.runtime_snapshot(id, &restored.revision).unwrap();
        registry.remove(id, &restored.revision).unwrap();
        assert!(stale_write(&last).is_err());
    }
}

fn archive(manifest: &str, extra: Option<(&str, &[u8])>) -> Vec<u8> {
    archive_with_override(manifest, extra, None)
}

fn archive_with_override(
    manifest: &str,
    extra: Option<(&str, &[u8])>,
    modified: Option<&str>,
) -> Vec<u8> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    let private =
        manifest == include_str!("../../../examples/plugins/stock-board-private/manifest.json");
    let search =
        manifest == include_str!("../../../examples/plugins/locknote-search/manifest.json");
    for (name, data) in [
        ("manifest.json", manifest.as_bytes()),
        (
            "main.js",
            if search {
                include_bytes!("../../../examples/plugins/locknote-search/main.js").as_slice()
            } else if private {
                include_bytes!("../../../examples/plugins/stock-board-private/main.js").as_slice()
            } else {
                include_bytes!("../../../examples/plugins/stock-board/main.js").as_slice()
            },
        ),
        (
            "styles.css",
            if search {
                include_bytes!("../../../examples/plugins/locknote-search/styles.css").as_slice()
            } else if private {
                include_bytes!("../../../examples/plugins/stock-board-private/styles.css")
                    .as_slice()
            } else {
                include_bytes!("../../../examples/plugins/stock-board/styles.css").as_slice()
            },
        ),
    ]
    .into_iter()
    .chain(extra)
    {
        writer
            .start_file(name, SimpleFileOptions::default())
            .unwrap();
        writer
            .write_all(if modified == Some(name) {
                b"modified"
            } else {
                data
            })
            .unwrap();
    }
    writer.finish().unwrap().into_inner()
}

#[test]
fn package_rejects_unexpected_files_and_bad_metadata() {
    for name in [
        "../main.js",
        "assets/../bad.png",
        "assets/ICON.png/../image.png",
        ".env",
        "signature.json",
        "lib.dll",
        "assets/nested.zip",
    ] {
        assert!(
            Package::read(&archive(MANIFEST, Some((name, b"bad")))).is_err(),
            "{name}"
        );
    }
    for invalid in [
        MANIFEST.replace(ID, "blockcell.evolution"),
        MANIFEST.replace("0.1.0", "99.0.0"),
        MANIFEST.replace("main.js", "../main.js"),
        MANIFEST.replace("ui.workspace", "shell"),
        MANIFEST.replace("\"apiVersion\": 1", "\"apiVersion\": 1, \"apiVersion\": 1"),
        MANIFEST.replace(
            "\"apiVersion\": 1",
            "\"apiVersion\": 1, \"showInSidebar\": null",
        ),
    ] {
        assert!(Package::read(&archive(&invalid, None)).is_err());
    }
    assert!(Package::read(&archive(
        MANIFEST,
        Some(("README.md", &vec![0; 8 * 1024 * 1024 + 1]))
    ))
    .is_err());
    let hidden = MANIFEST.replace(
        "\"apiVersion\": 1",
        "\"apiVersion\": 1, \"showInSidebar\": false",
    );
    assert!(
        !Package::read(&archive(&hidden, None))
            .unwrap()
            .manifest
            .show_in_sidebar
    );
}

#[test]
fn legacy_history_cannot_switch_project_ownership_on_rollback() {
    let dir = tempfile::tempdir().unwrap();
    let mut registry = Registry::open(dir.path()).unwrap();
    let id = "local.generated.history";
    let manifest = MANIFEST.replace(ID, id);
    let first = Package::read(&archive(&manifest, None)).unwrap();
    let second = Package::read(&archive(&manifest.replace("1.0.0", "1.1.0"), None)).unwrap();
    registry.install(&first, None).unwrap();
    let revision = registry.list().unwrap().remove(0).revision;
    registry.install(&second, Some(&revision)).unwrap();
    let current = registry.list().unwrap().remove(0);
    let db = rusqlite::Connection::open(dir.path().join("registry.sqlite")).unwrap();
    db.execute("INSERT INTO plugin_origins(id,digest,agent,chat,recent) VALUES (?1,?2,'agent','chat','work')", [id, &first.digest]).unwrap();
    assert!(registry.rollback(id, &current.revision).is_err());
    std::fs::write(installed_dir(dir.path(), id).join("main.js"), b"corrupt").unwrap();
    assert!(registry.rollback(id, &current.revision).is_err());
    assert_eq!(registry.list().unwrap()[0].revision, current.revision);
}

#[test]
fn damaged_current_archive_can_only_recover_from_verified_history() {
    let dir = tempfile::tempdir().unwrap();
    let mut registry = Registry::open(dir.path()).unwrap();
    let original = Package::read(&archive(MANIFEST, None)).unwrap();
    registry.install(&original, None).unwrap();
    let first = registry.list().unwrap().remove(0);
    registry
        .install(&Package::bundled(false).unwrap(), Some(&first.revision))
        .unwrap();
    let current = registry.list().unwrap().remove(0);
    assert!(registry
        .install(&original, Some(&current.revision))
        .is_err());
    std::fs::write(installed_dir(dir.path(), ID).join("main.js"), b"corrupt").unwrap();
    assert!(matches!(
        registry.list().unwrap()[0].source,
        super::registry::PackageSource::Unknown
    ));
    assert!(registry
        .install(&original, Some(&current.revision))
        .is_err());
    registry.rollback(ID, &current.revision).unwrap();
    let restored = registry.list().unwrap().remove(0);
    assert_eq!(restored.digest, original.digest);
    assert!(!restored.enabled);
    assert!(restored.previous.is_none());
}

#[test]
fn corrupted_archives_are_never_exported_or_restored() {
    let dir = tempfile::tempdir().unwrap();
    let mut registry = Registry::open(dir.path()).unwrap();
    let original = Package::read(&archive(MANIFEST, None)).unwrap();
    registry.install(&original, None).unwrap();
    let first = registry.list().unwrap().pop().unwrap();
    let update = Package::bundled(false).unwrap();
    registry.install(&update, Some(&first.revision)).unwrap();
    let updated = registry.list().unwrap().pop().unwrap();
    let db = rusqlite::Connection::open(dir.path().join("registry.sqlite")).unwrap();
    db.execute("UPDATE packages SET previous_folder=folder", [])
        .unwrap();
    assert!(registry.rollback(ID, &updated.revision).is_err());
    assert_eq!(registry.list().unwrap()[0].revision, updated.revision);
    std::fs::write(installed_dir(dir.path(), ID).join("main.js"), b"corrupt").unwrap();
    assert!(registry.export(ID, &updated.revision).is_err());
}

#[test]
fn permissions_and_publisher_cannot_be_silently_substituted() {
    let dir = tempfile::tempdir().unwrap();
    let mut registry = Registry::open(dir.path()).unwrap();
    let original = Package::read(&archive(MANIFEST, None)).unwrap();
    registry.install(&original, None).unwrap();
    let first = registry.list().unwrap().pop().unwrap();
    let next = MANIFEST.replace("1.0.0", "1.1.0");
    let changed = Package::read(&archive(&next.replace("BlockCell Demo", "Other"), None)).unwrap();
    assert!(registry.install(&changed, Some(&first.revision)).is_err());
    let duplicate = next.replace("\"onView:board\"", "\"onView:board\",\"onView:board\"");
    assert!(Package::read(&archive(&duplicate, None)).is_err());
    let expanded = next.replace("\"ui.workspace\"", "\"ui.workspace\",\"storage.private\"");
    let package = Package::read(&archive(&expanded, None)).unwrap();
    assert_eq!(
        package.manifest.added_capabilities(&first.manifest),
        ["storage.private"]
    );
}

#[test]
fn installed_packages_round_trip_and_mutations_are_revision_bound() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut registry = Registry::open(root).unwrap();
    let original = Package::read(&archive(MANIFEST, None)).unwrap();
    assert!(original.manifest.show_in_sidebar);
    registry.install(&original, None).unwrap();
    let first = registry.list().unwrap().pop().unwrap();
    assert!(registry.install(&original, None).is_err());
    registry.install(&original, Some(&first.revision)).unwrap();
    assert_eq!(registry.list().unwrap()[0].revision, first.revision);
    let changed = Package::read(&archive(MANIFEST, Some(("README.md", b"changed")))).unwrap();
    assert!(registry.install(&changed, Some(&first.revision)).is_err());
    let update = Package::bundled(false).unwrap();
    registry.install(&update, Some(&first.revision)).unwrap();
    assert!(registry.remove(ID, &first.revision).is_err());
    drop(registry);
    let mut registry = Registry::open(root).unwrap();
    let second = registry.list().unwrap().pop().unwrap();
    assert_eq!(second.previous.as_deref(), Some("1.0.0"));
    registry.rollback(ID, &second.revision).unwrap();
    let restored = registry.list().unwrap().pop().unwrap();
    let bytes = registry.export(ID, &restored.revision).unwrap();
    assert_eq!(Package::read(&bytes).unwrap().digest, original.digest);
    registry.remove(ID, &restored.revision).unwrap();
    assert!(registry.list().unwrap().is_empty());
}
