use super::*;

#[test]
fn plugin_builder_guides_single_and_batch_without_defaulting_to_mock_data() {
    let draft = uuid::Uuid::new_v4().to_string();
    let targets = [
        PluginTarget {
            name: "股票看板".into(),
            draft: draft.clone(),
        },
        PluginTarget {
            name: "翻译".into(),
            draft: uuid::Uuid::new_v4().to_string(),
        },
    ];
    for rules in [
        plugin_guidance(&draft).unwrap(),
        batch_guidance(&targets).unwrap(),
    ] {
        assert_eq!(rules.matches("# Desktop Plugin Builder").count(), 1);
        assert_eq!(rules.matches("# Desktop Plugin UI Design").count(), 1);
        assert_eq!(rules.matches("action=reference").count(), 1);
        assert_eq!(rules.matches("ui.chart(").count(), 1);
        for marker in [
            "360px",
            "深色",
            "主操作",
            "保留现有",
            "sideFirst",
            "ui.icons",
        ] {
            assert!(rules.contains(marker), "missing UI guidance: {marker}");
        }
        assert!(rules.contains("股票看板") && rules.contains("自选"));
        assert!(rules.contains("翻译") && rules.contains("ctx.llm"));
        assert!(rules.contains("逐项验收"));
        assert!(rules.contains("不重复征求同意"));
        assert!(rules.contains("lsp(action=diagnostics)") && rules.contains("不调用"));
        assert!(rules.contains("不读取真实凭据"));
        assert!(rules.contains("预览和安装共用真实 SDK"));
        assert!(rules.contains("ctx.ui") && rules.contains("ui.card("));
        assert!(
            !rules.contains("Preview has no live bridge") && !rules.contains("simulated search")
        );
        assert!(!rules.contains("Use clearly labeled mock data if live data is unavailable"));
    }
}

#[test]
fn batch_guidance_assigns_distinct_ids_and_restricts_writes() {
    let draft = uuid::Uuid::new_v4().to_string();
    let batch = vec![PluginTarget {
        name: "天气看板".into(),
        draft: draft.clone(),
    }];
    let rules = batch_guidance(&batch).unwrap();
    assert!(rules.contains(&format!("plugin-{draft}/")));
    assert!(rules.contains("天气看板"));
    assert!(!rules.contains("root IS the plugin directory"));
    assert!(batch_path(
        &batch,
        Path::new(&format!("plugin-{draft}/main.js"))
    ));
    assert!(!batch_path(&batch, Path::new("main.js")));
    assert!(!batch_path(&batch, Path::new("plugin-other/main.js")));
}

#[test]
fn plugin_guidance_is_scoped_to_a_canonical_draft_id() {
    let draft = uuid::Uuid::new_v4().to_string();
    let rules = plugin_guidance(&draft).unwrap();
    assert!(rules.contains("project root"));
    assert!(!rules.contains(&format!("plugins/{draft}/")));
    assert!(rules.contains(&format!("local.generated.{draft}")));
    assert!(rules.contains(r#""storageVersion":2,"storageMigrations":[{"from":1"#));
    assert!(plugin_guidance("../other").is_none());
}

fn identity(root: &Path) -> (u64, u64) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = root.metadata().unwrap();
        (meta.dev(), meta.ino())
    }
    #[cfg(not(unix))]
    {
        let _ = root;
        (0, 0)
    }
}

#[tokio::test]
async fn plugin_delivery_is_explicit_scoped_and_uses_one_shot_native_results() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let (dev, ino) = identity(&root);
    let draft = uuid::Uuid::new_v4().to_string();
    let mut grant: Grant = serde_json::from_value(serde_json::json!({
        "agent":"default","chat":"batch","id":"demo","root":root,"dev":dev,"ino":ino,"plugin":draft,
        "review":{"directory":root,"turn":"turn-a"}
    })).unwrap();
    scope(grant.clone(), async { assert!(PluginDelivery::current().is_none()) }).await;
    grant.plugin_delivery = true;
    scope(grant.clone(), async {
        let delivery = PluginDelivery::current().unwrap();
        assert_eq!(delivery.missing(), ["manifest.json", "main.js", "styles.css"]);
        for file in delivery.missing() {
            std::fs::write(root.join(file), "fixture").unwrap();
        }
        let (events, mut inbox) = tokio::sync::broadcast::channel(2);
        let check = delivery.check(Some(&events), Some("owner"));
        let respond = async {
            let frame: serde_json::Value = serde_json::from_str(&inbox.recv().await.unwrap()).unwrap();
            assert_eq!(frame["ws_connection_id"], "owner");
            assert_eq!(frame["turn"], "turn-a");
            let reply = serde_json::json!({"plugin_check":frame["request_id"],"project":"demo","draft":draft,
                "status":"syntax","line":8,"column":9,"error":"untrusted contents"});
            register(reply.clone()).unwrap();
            assert!(register(reply).is_err());
        };
        let (issues, ()) = tokio::join!(check, respond);
        let issue = issues.unwrap().join(" ");
        assert!(issue.contains("main.js:8:9") && !issue.contains("untrusted"));
    }).await;
    grant.batch = vec![PluginTarget { name:"selected".into(), draft:draft.clone() }];
    scope(grant, async {
        let delivery = PluginDelivery::current().unwrap();
        assert_eq!(delivery.missing().len(), 3);
        assert!(delivery.missing().iter().all(|file| file.starts_with(&format!("plugin-{draft}/"))));
    }).await;
}

#[tokio::test]
async fn batch_ticket_limits_edits_to_the_selected_plugin() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let (dev, ino) = identity(&root);
    let token = uuid::Uuid::new_v4().to_string();
    let draft = uuid::Uuid::new_v4().to_string();
    let folder = format!("plugin-{draft}");
    std::fs::create_dir(root.join(&folder)).unwrap();
    register(serde_json::json!({"token":token,"agent":"default","chat":"batch","id":"demo","root":root,"dev":dev,"ino":ino,"plugin":draft,"batch":[{"name":"天气","draft":draft}]})).unwrap();
    let grant = claim(&token, "default", "batch").await.unwrap();
    scope(grant, async {
        assert!(plugin_rules().unwrap().contains(&folder));
        assert!(validate(
            "plugin_project",
            &serde_json::json!({"action":"reference","template":"weather"})
        )
        .is_ok());
        assert!(validate(
            "plugin_project",
            &serde_json::json!({"action":"create","names":["天气"]})
        )
        .is_err());
        let path = format!("{folder}/main.js");
        assert!(validate("write_file", &serde_json::json!({"path":path})).is_ok());
        assert!(validate(
            "write_file",
            &serde_json::json!({"files":[{"path":path},{"path":"plugin-other/main.js"}]})
        )
        .is_err());
        assert!(validate("shell_run", &serde_json::json!({})).is_err());
        assert!(current_grant()
            .unwrap()
            .validate_write(&root.join("main.js"), "incorrect")
            .is_err());
    })
    .await;
}

#[tokio::test]
async fn ticket_is_single_use_and_bound_to_the_chat_and_agent() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let token = uuid::Uuid::new_v4().to_string();
    let (dev, ino) = identity(&root);
    register(serde_json::json!({"token":token,"agent":"default","chat":"first","id":"demo","root":root,"dev":dev,"ino":ino})).unwrap();
    assert!(claim(&token, "other", "first").await.is_err());
    assert!(claim(&token, "default", "second").await.is_err());
    let grant = claim(&token, "default", "first").await.unwrap();
    assert_eq!(grant.root, root);
    for path in [".", "..", "src/../other", ".git/config", "/tmp/outside", ""] {
        assert!(grant.checked_scope(&[path.into()]).is_err());
    }
    assert_eq!(grant.checked_scope(&["src/".into()]).unwrap(), root);
    scope(grant, async { assert!(plugin_rules().is_none()) }).await;
    assert!(claim(&token, "default", "first").await.is_err());
}

#[tokio::test]
async fn project_writes_are_scoped_without_creating_backups() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let (dev, ino) = identity(&root);
    let grant = Grant {
        plugin: None,
        plugin_delivery: false,
        batch: vec![],
        root: root.clone(),
        id: "demo".into(),
        agent: "default".into(),
        chat: "first".into(),
        review: None,
        dev,
        ino,
    };
    let file = root.join("main.rs");
    std::fs::write(&file, "dirty user text").unwrap();
    scope(grant, async {
        assert_eq!(workspace(&blockcell_core::Paths::new()), root);
        let child = current_grant().unwrap();
        tokio::spawn(async move {
            assert!(!active());
            assert!(child.allows_child_read("read_file", &serde_json::json!({"file_path":"main.rs"})));
            assert!(child.allows_child_read("read_file", &serde_json::json!({"path":"main.rs"})));
            assert!(child.allows_child_read("read_file", &serde_json::json!({"paths":["main.rs"]})));
            for path in ["../escape", ".git/config"] {
                assert!(!child.allows_child_read("read_file", &serde_json::json!({"paths":["main.rs",path]})));
                assert!(!child.allows_child_read("read_file", &serde_json::json!({"paths":["main.rs"],"path":path})));
                assert!(!child.allows_child_read("read_file", &serde_json::json!({"path":"main.rs","file_path":path})));
                assert!(!child.allows_child_read("read_file", &serde_json::json!({"file_path":path})));
                assert!(!child.allows_child_read("list_dir", &serde_json::json!({"dir_path":path})));
            }
            for name in ["exec", "shell", "write_file", "edit_file", "apply_patch"] {
                assert!(!child.allows_child_read(name, &serde_json::json!({"file_path":"main.rs"})));
            }
        }).await.unwrap();
        blockcell_tool_api::write_observer::validate(&file, "AI text").unwrap();
        std::fs::write(&file, "AI text").unwrap();
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
        assert!(
            blockcell_tool_api::write_observer::validate(&root.join("../escape"), "bad").is_err()
        );
    })
    .await;
    assert!(!active());
}

#[tokio::test]
#[cfg(unix)]
async fn review_tracks_commits_inside_one_turn_and_preserves_uncommitted_files() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let archive = tempfile::tempdir().unwrap();
    let (dev, ino) = identity(&root);
    let grant = Grant {
        plugin: None,
        plugin_delivery: false,
        batch: vec![],
        root: root.clone(),
        id: "demo".into(),
        agent: "default".into(),
        chat: "first".into(),
        dev,
        ino,
        review: Some(blockcell_change_review::Scope {
            directory: archive.path().into(),
            turn: "first".into(),
        }),
    };
    let git = |args: &[&str]| {
        let result = std::process::Command::new("/usr/bin/git")
            .current_dir(&root)
            .args([
                "-c",
                "user.name=Review",
                "-c",
                "user.email=review@example.invalid",
                "-c",
                "commit.gpgSign=false",
                "-c",
                "core.hooksPath=/dev/null",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(result.status.success());
    };
    git(&["init", "-q", "-b", "main"]);
    let phase = root.join("phase.txt");
    let pending = root.join("pending.txt");
    scope(grant, async {
        for content in ["one", "two"] {
            let finish =
                write_observer::begin(&[(&phase, Some(content)), (&pending, Some(content))])
                    .await
                    .unwrap();
            std::fs::write(&phase, content).unwrap();
            std::fs::write(&pending, content).unwrap();
            write_observer::finish(finish).unwrap();
            if content == "one" {
                git(&["add", "phase.txt"]);
                git(&["commit", "-qm", "phase one"]);
            }
        }
    })
    .await;
    let journal = blockcell_change_review::Journal::open(archive.path()).unwrap();
    let entry = journal.get("phase.txt").unwrap().unwrap();
    assert_eq!(entry.before.as_deref(), Some("one"));
    assert_eq!(
        entry.head,
        blockcell_change_review::Baseline::read(&root).unwrap().head
    );
    assert_eq!(journal.get("pending.txt").unwrap().unwrap().before, None);
}

#[tokio::test]
async fn review_only_publishes_successful_writes_and_keeps_original_baseline() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    let archive = tempfile::tempdir().unwrap();
    let (dev, ino) = identity(&root);
    let grant = Grant {
        plugin: None,
        plugin_delivery: false,
        batch: vec![],
        root: root.clone(),
        id: "demo".into(),
        agent: "default".into(),
        chat: "first".into(),
        dev,
        ino,
        review: Some(blockcell_change_review::Scope {
            directory: archive.path().into(),
            turn: "first".into(),
        }),
    };
    let file = root.join("main.rs");
    std::fs::write(&file, "user edits").unwrap();
    scope(grant, async {
        drop(
            write_observer::begin(&[(&file, Some("failed"))])
                .await
                .unwrap(),
        );
        for content in ["intermediate", "final"] {
            let finish = write_observer::begin(&[(&file, Some(content))])
                .await
                .unwrap();
            std::fs::write(&file, content).unwrap();
            write_observer::finish(finish).unwrap();
        }
    })
    .await;
    let journal = blockcell_change_review::Journal::open(archive.path()).unwrap();
    let entry = journal.get("main.rs").unwrap().unwrap();
    assert_eq!(entry.before.as_deref(), Some("user edits"));
    assert_eq!(entry.after, "final");
}
