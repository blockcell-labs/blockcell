use super::*;
use std::fs;

fn approve_git(_: &str, _: String, _: &str, _: bool) -> Result<bool> {
    Ok(true)
}

#[test]
fn plugin_check_reports_only_status_and_coordinates_to_the_agent() {
    assert_eq!(plugin::check_status(&Ok(json!({"runnable":true}))), json!({"status":"ok"}));
    assert_eq!(plugin::check_status(&Ok(json!({"runnable":false}))), json!({"status":"entry"}));
    assert_eq!(plugin::check_status(&Err("main.js:2:7 arbitrary text".into())), json!({"status":"syntax","line":2,"column":7}));
    assert_eq!(plugin::check_status(&Err("untrusted manifest".into())), json!({"status":"package"}));
}

#[test]
fn batch_plugin_snapshots_never_collect_siblings_or_follow_links() {
    let temp = tempfile::tempdir().unwrap();
    let project = Project::open(temp.path(), true).unwrap();
    let first = Uuid::new_v4().to_string();
    let second = Uuid::new_v4().to_string();
    for draft in [&first, &second] {
        let folder = temp.path().join(format!("plugin-{draft}"));
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("manifest.json"), "{}").unwrap();
        fs::write(folder.join("main.js"), draft).unwrap();
    }
    assert_eq!(project.plugin_files(&first).unwrap()["main.js"], first.as_bytes());
    assert_eq!(project.plugin_files(&second).unwrap()["main.js"], second.as_bytes());
    let linked = Uuid::new_v4().to_string();
    std::os::unix::fs::symlink(format!("plugin-{first}"), temp.path().join(format!("plugin-{linked}"))).unwrap();
    assert!(project.plugin_files(&linked).is_err());
}

#[test]
fn managed_plugin_project_only_trusts_the_new_copy() {
    let temp = tempfile::tempdir().unwrap();
    let history = temp.path().join("recent-projects.json");
    let draft = Uuid::new_v4().to_string();
    let files = std::collections::BTreeMap::from([("main.js".to_string(), b"original".to_vec())]);
    let project = plugin::create_copy(temp.path(), &history, "股票看板", &draft, &files).unwrap();
    assert!(recent::trusted(&history, &project));
    assert!(!recent::trusted(&history, &Project::open(project.root.parent().unwrap(), false).unwrap()));
    let path = project.root.join("main.js");
    assert_eq!(fs::read_to_string(path).unwrap(), "original");
    let linked = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(temp.path(), linked.path().join("projects")).unwrap();
    assert!(plugin::create_copy(linked.path(), &history, "股票看板", &draft, &files).is_err());
    assert!(plugin::create_copy(temp.path(), &history, "../escape", &draft, &files).is_err());
}

#[test]
fn sample_copy_needs_trust_and_never_replaces_a_draft() {
    let temp = tempfile::tempdir().unwrap();
    let mut project = Project::open(temp.path(), false).unwrap();
    let draft = Uuid::new_v4().to_string();
    let files = std::collections::BTreeMap::from([("main.js".to_string(), b"original".to_vec())]);
    assert!(project.seed_plugin(&draft, &files).is_err());
    project.trusted = true;
    assert!(project.seed_plugin("../invalid", &files).is_err());
    project.seed_plugin(&draft, &files).unwrap();
    let path = temp.path().join("main.js");
    fs::write(&path, "user edit").unwrap();
    assert!(project.seed_plugin(&draft, &files).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), "user edit");
    let other = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(&path, other.path().join("main.js")).unwrap();
    let linked = Project::open(other.path(), true).unwrap();
    assert!(linked.seed_plugin(&Uuid::new_v4().to_string(), &files).is_err());
}

#[test]
fn editable_copy_keeps_assets_but_rejects_linked_folders() {
    let temp = tempfile::tempdir().unwrap();
    let draft = Uuid::new_v4().to_string();
    let files = std::collections::BTreeMap::from([
        ("main.js".to_string(), b"original".to_vec()),
        ("LICENSE".to_string(), b"license".to_vec()),
        ("assets/icons/board.png".to_string(), vec![0, 1, 2]),
    ]);
    let project = Project::open(temp.path(), true).unwrap();
    project.seed_plugin(&draft, &files).unwrap();
    assert_eq!(project.plugin_files(&draft).unwrap(), files);
    std::os::unix::fs::symlink(temp.path(), temp.path().join("assets/external")).unwrap();
    assert!(project.plugin_files(&draft).is_err());
}

#[test]
fn plugin_snapshots_require_a_trusted_project_and_exact_isolated_files() {
    let temp = tempfile::tempdir().unwrap();
    let draft = Uuid::new_v4().to_string();
    let folder = temp.path().join("board");
    fs::create_dir_all(&folder).unwrap();
    fs::write(temp.path().join(".env"), "not part of plugin").unwrap();
    fs::write(folder.join("manifest.json"), "{}").unwrap();
    fs::write(folder.join("main.js"), "export function activate(){}").unwrap();
    let mut project = Project::open(&folder, false).unwrap();
    assert!(project.plugin_files(&draft).is_err());
    project.trusted = true;
    assert!(project.plugin_files("../").is_err());
    assert_eq!(project.plugin_files(&draft).unwrap().len(), 2);
    fs::write(folder.join(".env"), "not part of plugin").unwrap();
    assert!(project.plugin_files(&draft).is_err());
    fs::remove_file(folder.join(".env")).unwrap();
    std::os::unix::fs::symlink("../.env", folder.join("styles.css")).unwrap();
    assert!(project.plugin_files(&draft).is_err());
    fs::remove_file(folder.join("styles.css")).unwrap();
    fs::rename(&folder, temp.path().join("elsewhere")).unwrap();
    std::os::unix::fs::symlink("../elsewhere", &folder).unwrap();
    assert!(project.plugin_files(&draft).is_err());
}

#[test]
fn plugin_install_requires_the_native_project_and_active_agent() {
    use crate::plugins::commands::Draft;
    let temp = tempfile::tempdir().unwrap();
    let id = Uuid::new_v4().to_string();
    let mut project = Project::open(temp.path(), true).unwrap();
    project.recent_id = Some("original".into());
    PROJECTS.lock().unwrap().insert(id.clone(), Arc::new(project));
    let snapshot = |recent: &str, chat: &str| {
        serde_json::from_value::<Draft>(json!({
            "project":id,"draft":"draft","digest":"digest",
            "origin":{"agent":"agent","chat":chat,"recent":recent}
        })).unwrap()
    };
    let missing = serde_json::from_value::<Draft>(json!({
        "project":id,"draft":"draft","digest":"digest"
    })).unwrap();
    assert!(missing.verify_origin("agent").is_err());
    let valid = snapshot("original", "chat");
    assert!(valid.verify_origin("agent").is_ok());
    assert!(valid.verify_origin("other").is_err());
    assert!(snapshot("other", "chat").verify_origin("agent").is_err());
    assert!(snapshot("original", "new").verify_origin("agent").is_err());
    PROJECTS.lock().unwrap().remove(&id);
    assert!(valid.verify_origin("agent").is_err());
}

#[test]
fn project_plugin_plan_expires_after_source_change_or_project_close() {
    use crate::plugins::commands::{inspect_project, Draft};
    let temp = tempfile::tempdir().unwrap();
    let draft = Uuid::new_v4().to_string();
    let id = Uuid::new_v4().to_string();
    let folder = temp.path().to_owned();
    fs::create_dir_all(&folder).unwrap();
    let manifest = include_str!("../../../examples/plugins/stock-board/manifest.json")
        .replace("local.demo.stock-board", &format!("local.generated.{draft}"));
    fs::write(folder.join("manifest.json"), manifest).unwrap();
    fs::write(folder.join("main.js"), "export function activate(){}").unwrap();
    fs::write(folder.join("styles.css"), "").unwrap();
    let project = Arc::new(Project::open(temp.path(), true).unwrap());
    PROJECTS.lock().unwrap().insert(id.clone(), project);
    let plan = || {
        let info = inspect_project(&id, &draft).unwrap();
        serde_json::from_value::<Draft>(json!({"project":id,"draft":draft,"digest":info["digest"]})).unwrap()
    };
    let first = plan();
    assert!(first.revalidate().is_ok());
    let (document, identity) = first.preview_document().unwrap();
    assert!(identity.contains(&draft));
    assert!(document.contains("const preview = 'project'"));
    assert!(document.contains("const expectedView = 'board'"));
    assert!(!document.contains("export function activate(){}"));
    fs::write(folder.join("styles.css"), "main { color: red }").unwrap();
    assert!(first.preview_document().is_err());
    fs::write(folder.join("styles.css"), "").unwrap();
    fs::write(folder.join("main.js"), "export function activate( {").unwrap();
    assert!(inspect_project(&id, &draft).unwrap_err().starts_with("main.js:1:"));
    assert!(first.revalidate().unwrap_err().starts_with("main.js:1:"));
    fs::write(folder.join("main.js"), "export function activate(){return 1}").unwrap();
    assert!(first.revalidate().is_err());
    assert!(first.preview_document().is_err());
    let second = plan();
    PROJECTS.lock().unwrap().remove(&id);
    assert!(second.revalidate().is_err());
    assert!(second.preview_document().is_err());
}

#[test]
fn finder_paths_stay_inside_the_selected_directory() {
    let temp = tempfile::tempdir().unwrap();
    let project = Project::open(temp.path(), false).unwrap();
    fs::write(project.root.join("main.rs"), "").unwrap();
    std::os::unix::fs::symlink("/tmp", project.root.join("alias")).unwrap();
    assert_eq!(project.location("main.rs").unwrap(), project.root.join("main.rs"));
    for path in ["../", "/etc", "alias", "alias/test", ".git/config"] {
        assert!(project.location(path).is_err());
    }
}

#[test]
fn search_respects_scope_ignore_words_and_utf16_positions() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::create_dir(root.join("src")).unwrap();
    fs::write(root.join(".gitignore"), "src/ignored.ts\n").unwrap();
    fs::write(root.join("src/.gitignore"), "generated*\n!generated-ok.ts\n").unwrap();
    for path in ["src/ignored.ts", "src/generated.ts", "src/generated-ok.ts", "src/test.ts", "src/a.js", "main.ts"] {
        fs::write(root.join(path), "🚀 foo foobar foo").unwrap();
    }
    let project = Project::open(root, true).unwrap();
    let options = search::Options {
        directory: "src".into(), include: "*.ts".into(), exclude: "test.*".into(),
        whole: true, ..Default::default()
    };
    let hits = project.scan_with("foo", "literal", None, &options).unwrap();
    assert_eq!(hits["items"].as_array().unwrap().len(), 2);
    assert_eq!(hits["items"][0]["path"], "src/generated-ok.ts");
    assert_eq!(hits["items"][0]["column"], 4);
    assert_eq!(hits["items"][1]["column"], 15);
    assert_eq!(hits["items"][1]["length"], 3);
    let plan = project.scan_with("foo", "literal", Some("bar"), &options).unwrap();
    assert_eq!(plan["items"].as_array().unwrap().len(), 1);
    assert_eq!(plan["items"][0]["next"], "🚀 bar foobar bar");
    assert!(project.scan_with("foo", "literal", None, &search::Options {
        directory: "../src".into(), ..Default::default()
    }).is_err());
    let cancelled = search::Options { request: 7, ..Default::default() };
    assert_eq!(project.scan_with("foo", "literal", None, &cancelled).unwrap_err(), "已取消搜索");
    assert_eq!(project.code_index(&cancelled).unwrap_err(), "已取消搜索");
}

#[test]
fn fuzzy_file_search_ranks_names_and_recent_files_before_paths() {
    let temp = tempfile::tempdir().unwrap();
    let project = Project::open(temp.path(), false).unwrap();
    for dir in ["a", "b", "abc"] { fs::create_dir(temp.path().join(dir)).unwrap(); }
    for path in ["a/abc.ts", "b/abc.ts", "abc/file.ts", "aBigClass.ts"] {
        fs::write(temp.path().join(path), "").unwrap();
    }
    let options = search::Options { recent: vec!["b/abc.ts".into()], ..Default::default() };
    let hits = project.scan_with("abc", "names", None, &options).unwrap();
    let paths: Vec<_> = hits["items"].as_array().unwrap().iter().filter(|hit| hit["folder"] == false)
        .map(|hit| hit["path"].as_str().unwrap()).collect();
    assert_eq!(paths, ["b/abc.ts", "a/abc.ts", "aBigClass.ts", "abc/file.ts"]);
}

#[test]
fn code_index_only_returns_source_symbols_and_locations() {
    let temp = tempfile::tempdir().unwrap();
    let project = Project::open(temp.path(), true).unwrap();
    for path in ["view.ts", ".private.ts", "credentials.ts", "note.txt"] {
        fs::write(
            temp.path().join(path),
            "// private\nexport async function renderCard() {}\n",
        )
        .unwrap();
    }
    let result = project.code_index(&Default::default()).unwrap();
    assert_eq!(
        result["items"],
        json!([{"path":"view.ts","symbols":[{"name":"renderCard","line":2,"column":23}]}])
    );
}

#[test]
fn interactive_shell_in_read_only_project_does_not_grant_editor_access() {
    let temp = tempfile::tempdir().unwrap();
    fs::create_dir(temp.path().join("child-dir")).unwrap();
    let project = Project::open(temp.path(), false).unwrap();
    project.shell(0).unwrap();
    let state = project.console(0).unwrap();
    let session = state["session"].as_str().unwrap();
    project.pty_event(0, session, "input", "pwd; cd child-dir\rexit\r").unwrap();
    for _ in 0..100 {
        let state = project.console(0).unwrap();
        if state["running"] == false && state["draining"] == false {
            assert!(state["output"].as_str().unwrap().contains(project.root.to_str().unwrap()));
            let output = state["output"].as_str().unwrap();
            assert!(output.contains(&format!("{} % ", project.root.file_name().unwrap().to_string_lossy())));
            assert!(output.contains("child-dir % "));
            assert!(!project.trusted);
            assert!(project.launch(0, "pwd").is_err());
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    panic!("shell did not exit");
}

#[test]
fn pty_handles_input_size_and_session_boundaries() {
    let temp = tempfile::tempdir().unwrap();
    let project = Project::open(temp.path(), true).unwrap();
    project
        .launch(0, "test -t 0 && read value && stty size && echo got:$value")
        .unwrap();
    let state = project.console(0).unwrap();
    let session = state["session"].as_str().unwrap();
    assert!(project.pty_event(0, "wrong", "input", "other").is_err());
    project.pty_event(0, session, "resize", "[97,31]").unwrap();
    project.pty_event(0, session, "input", "hello\r").unwrap();
    for _ in 0..100 {
        if project.console(0).unwrap()["draining"] == false {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    let result = project.console(0).unwrap();
    let output = result["output"].as_str().unwrap();
    assert!(
        output.contains("31 97") && output.contains("got:hello"),
        "{output}"
    );
    assert!(project.pty_event(0, session, "input", "late").is_err());
}

#[test]
fn replace_preview_checks_every_file_before_writing() {
    let temp = tempfile::tempdir().unwrap();
    let project = Project::open(temp.path(), true).unwrap();
    for name in ["a", "b", ".env"] {
        fs::write(temp.path().join(name), "Ab1 ab2\r\nAb3").unwrap();
    }
    let options = search::Options::default();
    assert!(project.scan_with("[", "regex", None, &options).is_err());
    let plan = project.scan_with(r"Ab\d", "regex-case", Some("$1"), &options).unwrap();
    assert_eq!(plan["items"].as_array().unwrap().len(), 4);
    let token = plan["token"].as_str().unwrap();
    assert!(project.apply_replace(token, r#"[".env"]"#).is_err());
    fs::write(temp.path().join("b"), "manual").unwrap();
    assert!(project.apply_replace(token, r#"["a","b"]"#).is_err());
    assert_eq!(project.read("a").unwrap(), "Ab1 ab2\r\nAb3");
    let plan = project.scan_with(r"Ab\d", "regex-case", Some("$1"), &options).unwrap();
    let token = plan["token"].as_str().unwrap();
    project.apply_replace(token, r#"["a"]"#).unwrap();
    assert_eq!(project.read("a").unwrap(), "$1 ab2\r\n$1");
    assert_eq!(project.read(".env").unwrap(), "Ab1 ab2\r\nAb3");
    assert!(project.apply_replace(token, r#"["a"]"#).is_err());
}

#[test]
fn console_slots_have_independent_lifetimes() {
    let temp = tempfile::tempdir().unwrap();
    let project = Project::open(temp.path(), true).unwrap();
    assert!(project.launch(4, "pwd").is_err());
    project.launch(0, "sleep 60").unwrap();
    project.launch(1, "sleep 60").unwrap();
    project.stop_console(0).unwrap();
    assert_eq!(project.console(0).unwrap()["stopped"], true);
    assert_eq!(project.console(1).unwrap()["running"], true);
    assert!(project.console_statuses().unwrap().contains(&true));
    project.close();
    assert!(!project.console_statuses().unwrap().contains(&true));
}

#[test]
fn file_transfer_is_exclusive_and_scoped() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let project = Project::open(root, true).unwrap();
    project.create("folder", true).unwrap();
    fs::write(root.join("image"), [0, 1, 2]).unwrap();
    std::os::unix::fs::symlink("folder", root.join("link")).unwrap();
    for dest in ["../escape", "link/test", ".git/file", "image"] {
        assert!(project.transfer("image", dest, true).is_err());
    }
    assert!(Project::open(root, false)
        .unwrap()
        .transfer("image", "copy", false)
        .is_err());
    project.transfer("image", "folder/image", true).unwrap();
    assert_eq!(fs::read(root.join("folder/image")).unwrap(), [0, 1, 2]);
    assert!(project.transfer("image", "folder/image", false).is_err());
    assert!(project.transfer("folder", "folder/child", false).is_err());
    project.transfer("image", "folder/renamed", false).unwrap();
    assert!(!root.join("image").exists());
}

#[test]
fn runner_is_scoped_bounded_and_stoppable() {
    let temp = tempfile::tempdir().unwrap();
    let project = Project::open(temp.path(), true).unwrap();
    assert!(Project::open(temp.path(), false)
        .unwrap()
        .launch(0, "pwd")
        .is_err());
    project.launch(0, "pwd; printf 'test-error' >&2").unwrap();
    for _ in 0..100 {
        let state = project.console(0).unwrap();
        if state["running"] == false && state["draining"] == false {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    let result = project.console(0).unwrap();
    assert_eq!(result["code"], 0);
    let output = result["output"].as_str().unwrap();
    assert!(output.contains(project.root.to_str().unwrap()));
    assert!(output.contains("test-error"));
    project.launch(0, "sleep 60").unwrap();
    assert!(project.launch(0, "pwd").is_err());
    project.stop_console(0).unwrap();
    assert_eq!(project.console(0).unwrap()["running"], false);
    project.launch(0, "printf '%110000s' x").unwrap();
    for _ in 0..100 {
        if project.console(0).unwrap()["draining"] == false {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    assert_eq!(
        project.console(0).unwrap()["output"]
            .as_str()
            .unwrap()
            .len(),
        96 * 1024
    );
    project.launch(0, "sleep 60").unwrap();
    project.close();
    assert!(!project.console_statuses().unwrap().contains(&true));
    assert!(project.launch(0, "pwd").is_err());
}

#[test]
fn revision_detects_edits_without_native_events() {
    let temp = tempfile::tempdir().unwrap();
    let project = Project::open(temp.path(), false).unwrap();
    let file = temp.path().join("main.txt");
    fs::write(&file, "old").unwrap();
    let paths = r#"["main.txt"]"#;
    let first = project.disk_stamp(paths).unwrap();
    fs::write(&file, "external edit").unwrap();
    let next = project.disk_stamp(paths).unwrap();
    assert_ne!(first, next);
    assert_eq!(next, project.disk_stamp(paths).unwrap());
    fs::create_dir(temp.path().join("new")).unwrap();
    assert_ne!(next, project.disk_stamp(paths).unwrap());
    assert!(project.disk_stamp(r#"["../outside"]"#).is_err());
}

#[test]
#[ignore = "requires macOS FSEvents in a local directory"]
fn native_watcher_sees_external_writes() {
    let temp = tempfile::tempdir().unwrap();
    let mut project = Project::open(temp.path(), false).unwrap();
    project.watch();
    assert!(project.watcher.is_some());
    let before = project.revision.load(std::sync::atomic::Ordering::Relaxed);
    for attempt in 0..50 {
        if attempt % 10 == 0 {
            fs::write(temp.path().join("watch.txt"), attempt.to_string()).unwrap();
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
        if project.revision.load(std::sync::atomic::Ordering::Relaxed) != before {
            return;
        }
    }
    panic!("missing filesystem event");
}

#[test]
fn trust_requires_the_same_directory_and_can_be_forgotten() {
    let temp = tempfile::tempdir().unwrap();
    let history = temp.path().join("recent-projects.json");
    let root = temp.path().join("sample");
    fs::create_dir(&root).unwrap();
    let original = Project::open(&root, false).unwrap();
    let id = recent::remember(&history, &original.root).unwrap();
    assert!(!recent::trusted(&history, &original));
    recent::set_trust(&history, &original, true).unwrap();
    fs::write(root.join("index.ts"), "changed").unwrap();
    let reopened = Project::open(&recent::resolve(&history, &id).unwrap(), false).unwrap();
    assert!(recent::trusted(&history, &reopened));
    let url = "https://example.invalid/team/demo.git";
    recent::update_push(&history, &original, "origin", Some(("main", url))).unwrap();
    assert!(recent::trusted(&history, &reopened));
    assert!(recent::trusted_push(
        &history, &reopened, "origin", "main", url
    ));
    assert!(!recent::trusted_push(
        &history, &reopened, "other", "main", url
    ));
    assert!(!recent::trusted_push(
        &history, &reopened, "origin", "other", url
    ));
    assert!(!recent::trusted_push(
        &history,
        &reopened,
        "origin",
        "main",
        "https://example.invalid/other"
    ));
    recent::update_push(&history, &original, "origin", None).unwrap();
    assert!(!recent::trusted_push(
        &history, &original, "origin", "main", url
    ));
    recent::update_push(&history, &original, "origin", Some(("main", url))).unwrap();
    assert!(!reopened.trusted);
    recent::set_trust(&history, &reopened, false).unwrap();
    assert!(!recent::trusted(&history, &original));
    recent::set_trust(&history, &original, true).unwrap();
    assert!(!recent::trusted_push(
        &history, &original, "origin", "main", url
    ));
    fs::rename(&root, temp.path().join("old")).unwrap();
    fs::create_dir(&root).unwrap();
    assert!(!recent::trusted(
        &history,
        &Project::open(&root, false).unwrap()
    ));
    fs::write(temp.path().join("trusted-projects.json"), "broken").unwrap();
    assert!(!recent::trusted(&history, &original));
}

#[test]
fn recent_project_preferences_survive_reordering_without_granting_trust() {
    let temp = tempfile::tempdir().unwrap();
    let history = temp.path().join("recent.json");
    let root = temp.path().canonicalize().unwrap();
    let id = recent::remember(&history, &root).unwrap();
    recent::edit(&history, &id, "rename", Some("工作区")).unwrap();
    recent::edit(&history, &id, "pin", None).unwrap();
    for index in 0..24 { recent::remember(&history, &root.join(index.to_string())).unwrap(); }
    let list = recent::list(&history).unwrap();
    assert_eq!(list.as_array().unwrap().len(), 20);
    assert_eq!(list[0]["alias"], "工作区");
    assert_eq!(list[0]["id"], id);
    assert!(!recent::trusted(&history, &Project::open(&root, false).unwrap()));
    recent::edit(&history, &id, "remove", None).unwrap();
    assert!(!recent::list(&history).unwrap().as_array().unwrap().iter().any(|entry| entry["id"] == id));
    assert!(root.is_dir());
    assert_eq!(recent::remember(&history, &root).unwrap(), id);
    assert!(recent::edit(&history, "unknown", "remove", None).is_err());
}

#[test]
fn recent_projects_reuse_ids_but_not_permissions() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("projects.json");
    let root = temp.path().canonicalize().unwrap();
    let id = recent::remember(&path, &root).unwrap();
    assert_eq!(id, recent::remember(&path, &root).unwrap());
    assert_eq!(recent::resolve(&path, &id).unwrap(), root);
    assert!(recent::resolve(&path, "/tmp").is_err());
    let list = recent::list(&path).unwrap();
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert!(list[0].get("root").is_none());
    assert!(list[0].get("trusted").is_none());
    let project = Project::open(&root, false).unwrap();
    assert!(project.trash("projects.json").is_err());
    assert!(path.exists());
}

#[test]
fn scoped_project_operations() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let project = Project::open(root, true).unwrap();
    let reader = Project::open(root, false).unwrap();
    project.create("src", true).unwrap();
    project.create("src/旧.rs", false).unwrap();
    fs::write(root.join("src/旧.rs"), "first\nNeedle 中文").unwrap();
    fs::write(root.join(".env.local"), "needle").unwrap();
    std::os::unix::fs::symlink("src", root.join("link")).unwrap();
    assert!(project.create("src/旧.rs", false).is_err());
    assert!(project.create("link/escape", false).is_err());
    assert!(reader.create("new", true).is_err());
    assert!(reader.rename("src", "other").is_err());
    assert!(project.rename("src", "../other").is_err());
    assert!(project.rename("src", ".env.local").is_err());
    project.rename("src/旧.rs", "新.rs").unwrap();
    let hits = reader.scan_with("needle", "literal", None, &Default::default()).unwrap();
    assert_eq!(hits["items"].as_array().unwrap().len(), 1);
    assert_eq!(hits["items"][0]["line"], 2);
    assert_eq!(
        reader.scan_with("新", "names", None, &Default::default()).unwrap()["items"][0]["path"],
        "src/新.rs"
    );
    assert!(reader.media("link/新.rs").is_err());
    assert!(reader.media("src/新.rs").is_err());
    fs::write(root.join("test.png"), [0, 1, 2]).unwrap();
    assert_eq!(reader.media("test.png").unwrap(), "AAEC");
}

#[test]
fn scoped_read_and_versioned_save() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::create_dir(root.join("src")).unwrap();
    let file = root.join("src/main.rs");
    fs::write(&file, "first\r\n").unwrap();
    std::os::unix::fs::symlink("src", root.join("link")).unwrap();
    let project = Project::open(root, true).unwrap();
    for path in [
        "../main.rs",
        "/etc/passwd",
        "link/main.rs",
        ".Git/config",
        "src//main.rs",
    ] {
        assert!(project.read(path).is_err());
    }
    let original = project.read("src/main.rs").unwrap();
    assert!(Project::open(root, false)
        .unwrap()
        .save("src/main.rs", &original, "bad")
        .is_err());
    project.save("src/main.rs", &original, "next\r\n").unwrap();
    assert!(project.save("src/main.rs", &original, "stale").is_err());
    assert_eq!(fs::read_to_string(file).unwrap(), "next\r\n");
    assert_eq!(project.list("").unwrap().len(), 1);
}

#[test]
fn git_distinguishes_idle_shell_from_foreground_command() {
    let temp = tempfile::tempdir().unwrap();
    let project = Project::open(temp.path(), true).unwrap();
    project.shell(0).unwrap();
    let session = project.console(0).unwrap()["session"]
        .as_str()
        .unwrap()
        .to_owned();
    let wait = |expected| {
        for _ in 0..100 {
            if project.console_has_command().unwrap() == expected {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        false
    };
    assert!(wait(false));
    project
        .pty_event(0, &session, "input", "sleep 5\r")
        .unwrap();
    let busy = wait(true);
    project.close();
    assert!(busy);
}

#[test]
fn git_batch_checks_every_entry_before_changing_index() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    assert!(std::process::Command::new("git")
        .current_dir(root)
        .args(["init", "-q", "-b", "main"])
        .status()
        .unwrap()
        .success());
    let project = Project::open(root, true).unwrap();
    for path in ["a", "-中文"] {
        fs::write(root.join(path), "line\n").unwrap();
    }
    let files = project.status().unwrap()["files"].clone();
    assert!(project.discard_plan(&files.to_string()).is_err());
    let mut stale = files.clone();
    stale[1]["code"] = json!(" M");
    assert!(project.stage_batch(&stale.to_string(), true).is_err());
    assert_eq!(project.status().unwrap()["files"], files);
    project.stage_batch(&files.to_string(), true).unwrap();
    assert!(project.stage_batch(&files.to_string(), true).is_err());
    let staged = project.status().unwrap()["files"].clone();
    assert_eq!(staged[0]["code"], "A ");
    assert!(project.git_stats().unwrap()["staged"]["a"][0] == 1);
    project.stage_batch(&staged.to_string(), false).unwrap();
    assert_eq!(project.status().unwrap()["files"], files);
    assert!(project.history_page("--help", 0).is_err());
}

#[test]
fn git_separates_index_and_worktree() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let run = |args: &[&str]| {
        assert!(std::process::Command::new("git")
            .current_dir(root)
            .args(args)
            .status()
            .unwrap()
            .success())
    };
    run(&["init", "-q", "-b", "main"]);
    let file = root.join("a 中文.txt");
    fs::write(&file, "index\n").unwrap();
    run(&["add", "--", "a 中文.txt"]);
    fs::write(file, "working\n").unwrap();
    let project = Project::open(root, true).unwrap();
    let status = project.status().unwrap();
    assert_eq!(status["files"][0]["code"], "AM");
    assert!(project.diff("a 中文.txt", true).unwrap().contains("+index"));
    assert!(project
        .diff("a 中文.txt", false)
        .unwrap()
        .contains("+working"));
    project.stage("a 中文.txt", true).unwrap();
    assert_eq!(project.status().unwrap()["files"][0]["code"], "A ");
    project.stage("a 中文.txt", false).unwrap();
    assert_eq!(project.status().unwrap()["files"][0]["code"], "??");
    assert!(Project::open(&root.join(".git"), false).is_err());
    run(&["config", "user.name", "Desktop Test"]);
    run(&["config", "user.email", "test@example.invalid"]);
    run(&["config", "commit.gpgsign", "false"]);
    assert!(project.commit_plan().is_err());
    project.stage("a 中文.txt", true).unwrap();
    let plan = project.commit_plan().unwrap();
    fs::write(root.join("a 中文.txt"), "next").unwrap();
    project.stage("a 中文.txt", true).unwrap();
    assert!(project.commit(&plan, "stale").is_err());
    let plan = project.commit_plan().unwrap();
    fs::write(root.join("a 中文.txt"), "unstaged").unwrap();
    let mut stale = plan.clone();
    stale["paths"] = json!([]);
    assert!(project
        .confirm_commit("stale", &stale.to_string(), false, approve_git)
        .is_err());
    run(&["config", "core.hooksPath", ".git/.custom-hooks"]);
    fs::create_dir(root.join(".git/.custom-hooks")).unwrap();
    let hook = root.join(".git/.custom-hooks/pre-commit");
    fs::write(&hook, "#!/bin/sh\nexit 1\n").unwrap();
    assert_eq!(project.commit_plan().unwrap()["hooks"], json!([]));
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(project.commit_plan().unwrap()["hooks"][0]
        .as_str()
        .unwrap()
        .ends_with(".custom-hooks/pre-commit"));
    assert!(project.commit(&plan, "stale hooks").is_err());
    run(&["config", "core.hooksPath", "/dev/null"]);
    assert_eq!(
        project
            .confirm_commit("仅提交暂存内容", &plan.to_string(), false, approve_git)
            .unwrap()["verified"],
        true
    );
    assert_eq!(project.commits().unwrap()[0]["title"], "仅提交暂存内容");
    let first = project.commits().unwrap()[0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(project
        .revision_diff(&first, None)
        .unwrap()
        .contains("+next"));
    assert!(project.revision_diff("--help", None).is_err());
    assert!(project.revision_diff(&first, Some("HEAD")).is_err());
    assert!(project.branches().unwrap().contains("main"));
    assert_eq!(project.status().unwrap()["files"][0]["code"], " M");
    project.stage("a 中文.txt", true).unwrap();
    project
        .commit(&project.commit_plan().unwrap(), "第二次提交")
        .unwrap();
    let commits = project.commits().unwrap();
    assert_eq!(commits[1]["id"], first);
    assert_eq!(project.history_page("main", 1).unwrap()[0]["id"], first);
    assert_eq!(project.history_page("", 0).unwrap(), commits);
    let second = commits[0]["id"].as_str().unwrap();
    assert_eq!(project.file_version("a 中文.txt", &first).unwrap(), "next");
    assert!(project.file_version("../escape", &first).is_err());
    assert!(project.file_version("a 中文.txt", "HEAD").is_err());
    assert_eq!(project.file_history("a 中文.txt").unwrap()[1]["id"], first);
    assert_eq!(project.read("a 中文.txt").unwrap(), "unstaged");
    assert!(project
        .revision_diff(second, Some(&first))
        .unwrap()
        .contains("+unstaged"));
    let overview = project.git_overview().unwrap();
    assert_eq!(overview["branch"], "main");
    assert!(project.git_graph().unwrap().contains("第二次提交"));
    let request = |name: &str, url: &str| {
        json!({"branch":"main", "head":second, "name":name, "url":url}).to_string()
    };
    for name in ["--force", "bad..name", "@{-1}", "a\nb"] {
        assert!(project
            .git_operation("create_branch", &request(name, ""), approve_git)
            .is_err());
    }
    assert!(project
        .git_operation("delete_branch", &request("main", ""), approve_git)
        .is_err());
    for url in [
        "file:///tmp/x",
        "https://user:token@example.org/x",
        "https://example.org/a?token=x",
        "ext::bad",
    ] {
        assert!(project
            .git_operation("add_remote", &request("origin", url), approve_git)
            .is_err());
    }
    let remote = request("origin", "https://example.invalid/team/demo.git");
    project.git_operation("add_remote", &remote, approve_git).unwrap();
    assert_eq!(
        project.git_overview().unwrap()["remotes"][0]["name"],
        "origin"
    );
    run(&["update-ref", "refs/remotes/origin/trunk", &first]);
    run(&[
        "branch",
        "--set-upstream-to=refs/remotes/origin/trunk",
        "--",
        "main",
    ]);
    let overview = project.git_overview().unwrap();
    assert_eq!(overview["upstream"], "origin");
    assert_eq!(overview["remotes"][0]["branch"], "trunk");
    assert_eq!(overview["remotes"][0]["ahead"], 1);
    assert_eq!(overview["remotes"][0]["behind"], 0);
    assert_eq!(
        project
            .history_page(&format!("pending:{first}"), 0)
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert!(project.git_operation("push", &remote, approve_git).is_err());
    run(&["update-ref", "refs/remotes/origin/trunk", second]);
    assert_eq!(project.git_overview().unwrap()["remotes"][0]["ahead"], 0);
    run(&["branch", "--unset-upstream", "main"]);
    fs::write(root.join("a 中文.txt"), "discard this").unwrap();
    let changes = project.status().unwrap()["files"].to_string();
    let preview = project.discard_plan(&changes).unwrap();
    fs::write(root.join("a 中文.txt"), "new edit").unwrap();
    assert!(project.restore_worktree(&changes, &preview).is_err());
    let preview = project.discard_plan(&changes).unwrap();
    project.restore_worktree(&changes, &preview).unwrap();
    assert_eq!(project.read("a 中文.txt").unwrap(), "unstaged");
    fs::write(root.join("a 中文.txt"), "staged version").unwrap();
    project.stage("a 中文.txt", true).unwrap();
    fs::write(root.join("a 中文.txt"), "unstaged version").unwrap();
    let changes = project.status().unwrap()["files"].to_string();
    let preview = project.discard_plan(&changes).unwrap();
    project.restore_worktree(&changes, &preview).unwrap();
    assert_eq!(project.read("a 中文.txt").unwrap(), "staged version");
    assert_eq!(project.status().unwrap()["files"][0]["code"], "M ");
    project.stage("a 中文.txt", false).unwrap();
    run(&[
        "remote",
        "set-url",
        "origin",
        "https://user:token@example.invalid/repo",
    ]);
    assert!(!project
        .git_overview()
        .unwrap()
        .to_string()
        .contains("token"));
    assert!(project.git_operation("push", &remote, approve_git).is_err());
    fs::write(root.join("a 中文.txt"), "stash me").unwrap();
    let stale = json!({"branch":"main", "head":first,"name":"", "url":""});
    assert!(project
        .git_operation("stash", &stale.to_string(), approve_git)
        .is_err());
    project
        .git_operation("stash", &request("", ""), approve_git)
        .unwrap();
    assert_eq!(project.read("a 中文.txt").unwrap(), "unstaged");
    let stashes = project.git_overview().unwrap()["stashes"].clone();
    let stash = request(stashes[0]["id"].as_str().unwrap(), "");
    project.git_operation("apply_stash", &stash, approve_git).unwrap();
    assert_eq!(project.read("a 中文.txt").unwrap(), "stash me");
    assert!(project.git_operation("apply_stash", &stash, approve_git).is_err());
    assert_eq!(project.git_overview().unwrap()["stashes"], stashes);
}
