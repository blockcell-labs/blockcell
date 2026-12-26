use super::*;

#[test]
fn history_search_and_cursor_pages_are_complete() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let request = |body| manage(temp.path(), body);
    let thread = uuid::Uuid::new_v4().to_string();
    for index in 0..151 {
        let id = if index <= 50 {
            thread.clone()
        } else {
            uuid::Uuid::new_v4().to_string()
        };
        let body = json!({"thread":id,"scope":{"kind":"all"},"question":format!("记录 {index}")});
        record_answer(
            temp.path(),
            &body,
            &json!({"answer":if index==1 {"检索命中"} else {"结果"},"sources":[]}),
        )?;
    }
    let recent = request(json!({"action":"threads"}))?;
    assert_eq!(recent["more"], true);
    let older = request(json!({"action":"threads","before":recent["entries"][99]["cursor"]}))?;
    assert_eq!(older["entries"][0]["id"], thread);
    assert_eq!(
        request(json!({"action":"threads","query":"检索命中"}))?["entries"],
        older["entries"]
    );
    let latest = request(json!({"action":"thread","thread":thread}))?;
    assert_eq!(latest["more"], true);
    let first =
        request(json!({"action":"thread","thread":thread,"before":latest["entries"][0]["id"]}))?;
    assert_eq!(first["entries"][0]["question"], "记录 0");
    assert_eq!(first["more"], false);
    let indexed = request(json!({"action":"thread","thread":thread,"limit":20,"index":true}))?;
    assert_eq!(indexed["entries"].as_array().unwrap().len(), 20);
    assert_eq!(indexed["older"].as_array().unwrap().len(), 31);
    let page = request(
        json!({"action":"thread","thread":thread,"limit":15,"before":indexed["entries"][0]["id"]}),
    )?;
    assert_eq!(page["entries"][0]["id"], indexed["older"][16]);
    assert_eq!(page["entries"][14]["id"], indexed["older"][30]);
    Ok(())
}

#[test]
fn continuation_preserves_long_unicode_lines() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let text = format!("{}尾部\n下一行", "中".repeat(5000));
    manage(
        temp.path(),
        json!({"action":"save","path":"a.md","text":text}),
    )?;
    let scope = Scope::parse(&json!([{"kind":"all"}]))?;
    let first = scope.query(temp.path(), "knowledge_read", &json!({"path":"a.md"}))?;
    assert_eq!(first[0]["nextOffset"], 1);
    assert_eq!(first[0]["nextColumn"], 5000);
    let next = scope.query(
        temp.path(),
        "knowledge_read",
        &json!({"path":"a.md","offset":first[0]["nextOffset"],"column":first[0]["nextColumn"]}),
    )?;
    assert_eq!(next[0]["text"], "尾部\n下一行");
    assert_eq!(next[0]["hasMore"], false);
    Ok(())
}

#[test]
fn grouped_edits_and_recovered_draft_decisions() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let request = |body| manage(temp.path(), body);
    request(json!({"action":"save","path":"a.md","text":"甲乙丙"}))?;
    let thread = uuid::Uuid::new_v4().to_string();
    let body = json!({"question":"修改两处","scope":{"kind":"file","path":"a.md"},"thread":thread});
    let question = Question::prepare(temp.path(), &body)?;
    let draft = question
        .edit(&json!({"path":"a.md","edits":[{"old":"丙","new":"丁"},{"old":"甲","new":"戊"}]}))?;
    assert_eq!(draft["text"], "戊乙丁");
    assert!(question
        .edit(&json!({"path":"a.md","edits":[{"old":"甲乙","new":"丁"},{"old":"乙","new":"戊"}]}))
        .is_err());
    record_answer(
        temp.path(),
        &body,
        &json!({"answer":"","sources":[],"drafts":[draft]}),
    )?;
    let history = json!({"action":"thread","thread":thread});
    let turn = request(history.clone())?["entries"][0].clone();
    assert_eq!(turn["drafts"][0]["text"], "戊乙丁");
    let accept = json!({"action":"decide_draft","thread":thread,"turn":turn["id"],"index":0,"decision":"save"});
    request(accept.clone())?;
    assert!(request(accept).is_err());
    assert_eq!(
        request(json!({"action":"read","path":"a.md"}))?["text"],
        "戊乙丁"
    );
    assert_eq!(
        request(history)?["entries"][0]["drafts"][0]["decision"],
        "saved"
    );
    Ok(())
}

#[test]
fn external_edits_and_recycled_names_do_not_leak_old_contents() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let base = temp.path();
    let request = |body| manage(base, body);
    request(json!({"action":"save","path":"a.md","text":"oldmarker"}))?;
    let search = json!({"action":"search","query":"oldmarker"});
    assert_eq!(request(search.clone())?[0]["path"], "a.md");
    fs::write(base.join("knowledge/a.md"), "freshmarker")?;
    assert_eq!(request(search)?, json!([]));
    let changed = request(json!({"action":"read","path":"a.md"}))?;
    request(json!({"action":"save","path":"a.md","text":"next","revision":changed["revision"]}))?;
    let receipt = request(json!({"action":"trash","path":"a.md"}))?;
    request(json!({"action":"save","path":"a.md","text":"replacement"}))?;
    let versions = json!({"action":"versions","path":"a.md"});
    assert_eq!(request(versions.clone())?["entries"], json!([]));
    request(json!({"action":"move","path":"a.md","to":"b.md"}))?;
    request(json!({"action":"restore","id":receipt["id"]}))?;
    assert_eq!(request(versions)?["entries"][0]["preview"], "freshmarker");
    Ok(())
}

#[test]
fn history_is_agent_thread_and_scope_bound() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let base = temp.path();
    let mut body = json!({"thread":uuid::Uuid::new_v4().to_string(),"scope":{"kind":"all"},"question":"先前的问题"});
    record_answer(base, &body, &json!({"answer":"仅在本库中","sources":[]}))?;
    assert_eq!(conversations::context(base, &body)?.len(), 2);
    assert!(conversations::context(&base.join("other"), &body)?.is_empty());
    body["scope"] = json!({"kind":"folder","path":"文件夹"});
    assert!(conversations::context(base, &body)?.is_empty());
    assert_eq!(
        manage(base, json!({"action":"thread","thread":body["thread"]}))?["entries"][0]["answer"],
        "仅在本库中"
    );
    manage(
        base,
        json!({"action":"delete_thread","thread":body["thread"]}),
    )?;
    assert_eq!(
        manage(base, json!({"action":"threads"}))?["entries"],
        json!([])
    );
    Ok(())
}

#[test]
fn durable_search_versions_and_scoped_edits() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let base = temp.path();
    let request = |body| manage(base, body);
    let original = format!("{}\n## 数据库\n使用 MySQL", "说明".repeat(9000));
    let saved = request(json!({"action":"save","path":"研发/a.md","text":original}))?;
    let query = json!({"action":"search","query":"数据库"});
    assert!(request(query.clone())?[0]["text"]
        .as_str()
        .unwrap()
        .contains("MySQL"));
    assert!(base.join("knowledge-data/index.sqlite").is_file());
    let question = Question::prepare(
        base,
        &json!({"scope":{"kind":"file","path":"研发/a.md"},"question":"修改数据库","thread":uuid::Uuid::new_v4().to_string()}),
    )?;
    let edit = json!({"path":"研发/a.md","old":"使用 MySQL","new":"使用 PostgreSQL"});
    let draft = question.edit(&edit)?;
    assert_eq!(draft["revision"], saved["revision"]);
    assert!(question
        .edit(&json!({"path":"其他.md","old":"使用 MySQL","new":"错误"}))
        .is_err());
    assert!(question
        .edit(&json!({"path":"研发/a.md","old":"说明","new":"错误"}))
        .is_err());
    let changed = request(
        json!({"action":"save","path":"研发/a.md","text":draft["text"],"revision":draft["revision"]}),
    )?;
    assert!(request(query)?[0]["text"]
        .as_str()
        .unwrap()
        .contains("PostgreSQL"));
    let versions = request(json!({"action":"versions","path":"研发/a.md"}))?;
    let version = &versions["entries"][0]["id"];
    assert!(request(
        json!({"action":"restore_version","path":"研发/a.md","id":version,"revision":"stale"})
    )
    .is_err());
    request(
        json!({"action":"restore_version","path":"研发/a.md","id":version,"revision":changed["revision"]}),
    )?;
    assert_eq!(
        request(json!({"action":"read","path":"研发/a.md"}))?["text"],
        original
    );
    Ok(())
}

#[test]
fn recycle_batches_preserve_conflicts_and_only_purge_confirmed_ids() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let request = |body| manage(temp.path(), body);
    request(json!({"action":"save","path":"资料/a.md","text":"旧"}))?;
    let file = request(json!({"action":"trash","path":"资料/a.md"}))?;
    request(json!({"action":"save","path":"资料/a.md","text":"新"}))?;
    let folder = request(json!({"action":"trash","path":"资料"}))?;
    let list = request(json!({"action":"recycle"}))?;
    let rows = list["entries"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows
        .iter()
        .any(|row| row["folder"] == true && row["deletedAt"].is_u64()));
    let result = request(json!({"action":"restore","ids":[file["id"],folder["id"]]}))?;
    assert_eq!(result["succeeded"], json!([folder["id"]]));
    assert_eq!(result["failed"][0]["id"], file["id"]);
    assert_eq!(
        request(json!({"action":"read","path":"资料/a.md"}))?["text"],
        "新"
    );
    let later = request(json!({"action":"trash","path":"资料"}))?;
    assert!(request(json!({"action":"purge","ids":[]})).is_err());
    assert!(request(json!({"action":"purge","ids":[file["id"],"../escape"]})).is_err());
    let result = request(json!({"action":"purge","ids":[file["id"],folder["id"]]}))?;
    assert_eq!(result["succeeded"], json!([file["id"]]));
    assert_eq!(result["failed"][0]["id"], folder["id"]);
    let remaining = request(json!({"action":"recycle"}))?;
    assert_eq!(remaining["entries"][0]["id"], later["id"]);
    request(json!({"action":"purge","id":later["id"]}))?;
    assert_eq!(request(json!({"action":"recycle"}))?["entries"], json!([]));
    Ok(())
}

#[test]
fn assistant_drafts_use_the_original_revision_and_never_write_directly() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let base = temp.path();
    let original = manage(
        base,
        json!({"action":"save","path":"资料/a.md","text":"第一版"}),
    )?;
    let question = Question::prepare(
        base,
        &json!({"question":"补充摘要","scope":{"kind":"file","path":"资料/a.md"},"thread":uuid::Uuid::new_v4().to_string()}),
    )?;
    assert!(question
        .messages
        .last()
        .unwrap()
        .content
        .to_string()
        .contains("第一版"));
    let mut args = json!({"mode":"update","path":"资料/a.md","text":"修改版"});
    let mut draft = question.draft(&args)?;
    assert_eq!(draft["revision"], original["revision"]);
    assert_eq!(
        manage(base, json!({"action":"read","path":"资料/a.md"}))?["text"],
        "第一版"
    );
    args["path"] = json!("其他.md");
    assert!(question.draft(&args).is_err());
    args["mode"] = json!("create");
    assert!(question.draft(&args)?.get("revision").is_none());
    args["path"] = json!("../越界.md");
    assert!(question.draft(&args).is_err());
    manage(
        base,
        json!({"action":"save","path":"资料/a.md","revision":original["revision"],"text":"外部修改"}),
    )?;
    draft["action"] = json!("save");
    assert!(manage(base, draft).is_err());
    Ok(())
}

#[test]
fn explicit_long_documents_are_retrievable_without_a_keyword() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let mut selections = vec![];
    for number in 0..8 {
        let path = format!("资料/{number}.md");
        manage(
            temp.path(),
            json!({"action":"save","path":path,"text":"示例正文".repeat(500)}),
        )?;
        selections.push(json!({"kind":"file","path":path}));
    }
    let scope = Scope::parse(&json!(selections))?;
    let rows = scope.query(temp.path(), "knowledge_search", &json!({"query":"总结"}))?;
    assert_eq!(rows.as_array().unwrap().len(), 8);
    assert!(Scope::parse(&json!([{"kind":"all"}, {"kind":"file","path":"资料/0.md"}])).is_err());
    assert!(scope
        .query(temp.path(), "save", &json!({"path":"资料/0.md"}))
        .is_err());
    Ok(())
}

#[test]
fn scoped_documents_and_conflicts() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let base = temp.path();
    let request = |body| manage(base, body);
    request(json!({"action":"mkdir","path":"研发"}))?;
    let doc = request(
        json!({"action":"save","path":"研发/约定.md","text":"# 服务\n## 发布规范\n先灰度再发布"}),
    )?;
    request(json!({"action":"save","path":"其他.md","text":"发布规范 不应返回"}))?;
    assert!(request(json!({"action":"save","path":"研发/约定.md","text":"覆盖"})).is_err());
    let scope = Scope::parse(&json!([{"kind":"folder","path":"研发"}]))?;
    let hits = scope.query(base, "knowledge_search", &json!({"query":"如何发布"}))?;
    assert!(hits.to_string().contains("先灰度"));
    assert!(!hits.to_string().contains("不应返回"));
    struct Ranker;
    impl PassageRanker for Ranker {
        fn rank(&self, _: &str, _: &[Value]) -> Vec<usize> {
            vec![usize::MAX, 0, 0]
        }
    }
    assert_eq!(json!(scope.ranked_search(base, "如何发布", &Ranker)?), hits);
    assert!(scope
        .query(base, "knowledge_read", &json!({"path":"其他.md"}))
        .is_err());
    assert!(scope
        .query(base, "knowledge_read", &json!({"path":"研发/../其他.md"}))
        .is_err());
    let listed = scope.query(base, "knowledge_list", &json!({}))?;
    assert!(!listed.to_string().contains("其他.md"));
    let save =
        json!({"action":"save","path":"研发/约定.md","text":"新内容","revision":doc["revision"]});
    request(save.clone())?;
    assert!(request(save).is_err());
    assert!(!scope
        .query(base, "knowledge_search", &json!({"query":"发布"}))?
        .to_string()
        .contains("先灰度"));
    let receipt = request(json!({"action":"trash","path":"研发"}))?;
    assert!(request(json!({"action":"read","path":"研发/约定.md"})).is_err());
    request(json!({"action":"restore","id":receipt["id"]}))?;
    assert_eq!(
        request(json!({"action":"versions","path":"研发/约定.md"}))?["entries"][0]["preview"],
        "# 服务\n## 发布规范\n先灰度再发布"
    );
    assert_eq!(
        request(json!({"action":"read","path":"研发/约定.md"}))?["text"],
        "新内容"
    );
    Ok(())
}

#[test]
fn rejects_unsafe_paths_and_implicit_access() -> Result<()> {
    let temp = tempfile::tempdir()?;
    for path in [
        "../escape.md",
        "/tmp/file.md",
        ".trash/file.md",
        "a.js",
        "a\\b.md",
        ".env.md",
        "a//b.md",
    ] {
        assert!(manage(
            temp.path(),
            json!({"action":"save","path":path,"text":"unsafe"})
        )
        .is_err());
    }
    assert!(Scope::parse(&json!([])).is_err());
    assert!(Scope::parse(&json!([{"kind":"folder","path":""}])).is_err());
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(temp.path(), temp.path().join("knowledge/link"))?;
        assert!(manage(
            temp.path(),
            json!({"action":"save","path":"link/b.md","text":"bad"})
        )
        .is_err());
    }
    Ok(())
}
