use super::*;
use blockcell_change_review::{key, Baseline, Check, Entry, Journal};
use similar::{DiffTag, TextDiff};
use std::ops::Range;

#[derive(Debug)]
struct Hunk {
    old: Range<usize>,
    new: Range<usize>,
    line: usize,
    added: usize,
    removed: usize,
}

impl Hunk {
    fn accept(&self, before: &str, after: &str) -> String {
        let mut next = before.to_owned();
        next.replace_range(self.old.clone(), &after[self.new.clone()]);
        next
    }

    fn reject(&self, before: &str, after: &str) -> String {
        let mut next = after.to_owned();
        next.replace_range(self.new.clone(), &before[self.old.clone()]);
        next
    }
}

fn hunks(before: &str, after: &str) -> Vec<Hunk> {
    let left: Vec<_> = before.split_inclusive('\n').collect();
    let right: Vec<_> = after.split_inclusive('\n').collect();
    let mut old = 0;
    let mut new = 0;
    let mut changes = Vec::new();
    let diff = TextDiff::configure()
        .timeout(std::time::Duration::from_millis(80))
        .diff_slices(&left, &right);
    for op in diff.ops() {
        let start = old;
        let end = new;
        old += left[op.old_range()]
            .iter()
            .map(|line| line.len())
            .sum::<usize>();
        new += right[op.new_range()]
            .iter()
            .map(|line| line.len())
            .sum::<usize>();
        if op.tag() != DiffTag::Equal {
            changes.push(Hunk {
                old: start..old,
                new: end..new,
                line: op.new_range().start + 1,
                added: op.new_range().len(),
                removed: op.old_range().len(),
            });
        }
    }
    changes
}

fn rebase(
    before: &str,
    after: &str,
    disk: &str,
) -> std::result::Result<String, (&'static str, &'static str)> {
    let manual = hunks(after, disk);
    let mut restored = disk.to_owned();
    let changes = hunks(before, after);
    if changes.len().saturating_mul(manual.len()) > 100_000 {
        return Err(("updated", "文件变化过多"));
    }
    for change in changes.iter().rev() {
        let mut offset = 0isize;
        for edit in &manual {
            if edit.old.start == change.new.start && (edit.old.is_empty() || change.new.is_empty())
            {
                return Err(("overlap", "修改位置重叠"));
            }
            if edit.old.end <= change.new.start {
                offset += edit.new.len() as isize - edit.old.len() as isize;
            } else if edit.old.start < change.new.end {
                return Err(("overlap", "存在重叠的手工修改"));
            }
        }
        let start = change
            .new
            .start
            .checked_add_signed(offset)
            .ok_or(("updated", "无法定位修改"))?;
        let range = start..start + change.new.len();
        if restored.get(range.clone()) != Some(&after[change.new.clone()]) {
            return Err(("updated", "修改位置已变化"));
        }
        restored.replace_range(range, &before[change.old.clone()]);
    }
    Ok(restored)
}

#[derive(serde::Deserialize)]
struct Decision {
    path: String,
    version: String,
    accept: bool,
    index: Option<usize>,
}

pub(super) struct Undo {
    entry: Entry,
    expected: Option<String>,
    revision: Option<String>,
}

struct Review {
    entry: Entry,
    status: &'static str,
    changes: Vec<Hunk>,
    conflict: Option<String>,
    version: String,
}

impl Review {
    fn summary(&self, details: bool) -> Value {
        let entry = &self.entry;
        let before = entry.before.as_deref().unwrap_or_default();
        let blocks: Vec<_> = self
            .changes
            .iter()
            .map(|change| {
                let mut item =
                    json!({"line":change.line,"added":change.added,"removed":change.removed});
                if details {
                    item["old"] = json!(&before[change.old.clone()]);
                    item["new"] = json!(&entry.after[change.new.clone()]);
                }
                item
            })
            .collect();
        json!({"path":entry.path,"turn":entry.turn,"version":self.version,"created":entry.before.is_none(),
            "status":self.status,"conflict":self.conflict,"blocks":blocks})
    }
}

impl Project {
    fn inspect_review(&self, mut entry: Entry, baseline: &Baseline<'_>) -> Review {
        let disk = self.read(&entry.path).ok();
        let head = &baseline.head;
        let (status, conflict) = match (baseline.check(&entry), disk.as_ref()) {
            (Ok(Check::Unmerged), _) => ("unmerged", Some("Git 存在未解决的合并冲突".into())),
            (_, None)
                if self.file_parent(&entry.path).is_ok_and(|(parent, name)| {
                    matches!(
                        rustix::fs::statat(&parent, name, AtFlags::SYMLINK_NOFOLLOW),
                        Err(rustix::io::Errno::NOENT)
                    )
                }) =>
            {
                ("missing", Some("文件已删除或移动".into()))
            }
            (_, None) => ("unavailable", Some("文件不可读取，请检查类型和权限".into())),
            (Ok(Check::Committed), Some(text)) if text == &entry.after => ("committed", None),
            (Ok(Check::Pending), Some(text)) => {
                entry.head.clone_from(head);
                if text == &entry.after {
                    ("pending", None)
                } else if let Some(before) = &entry.before {
                    match rebase(before, &entry.after, text) {
                        Ok(before) => {
                            entry.before = Some(before);
                            entry.after = text.clone();
                            ("rebased", None)
                        }
                        Err((status, reason)) => (status, Some(reason.into())),
                    }
                } else {
                    ("updated", Some("新文件已被编辑，不能自动删除".into()))
                }
            }
            (Err(_), _) => ("unavailable", Some("无法安全确认文件的 Git 基线".into())),
            _ => (
                "updated",
                Some("文件的提交或暂存内容已变化，不能自动恢复".into()),
            ),
        };
        let before = entry.before.as_deref().unwrap_or_default();
        let mut changes = if status == "committed" {
            Vec::new()
        } else {
            hunks(before, &entry.after)
        };
        if status != "committed" && (changes.len() > 200 || entry.before.is_none()) {
            changes = vec![Hunk {
                old: 0..before.len(),
                new: 0..entry.after.len(),
                line: 1,
                added: entry.after.lines().count(),
                removed: before.lines().count(),
            }];
        }
        let version = key(&format!(
            "{}:{head}:{status}:{:?}:{changes:?}",
            entry.revision,
            disk.as_deref().map(key)
        ));
        Review {
            entry,
            status,
            changes,
            conflict,
            version,
        }
    }

    fn decide(
        &self,
        journal: &Journal,
        baseline: &Baseline<'_>,
        decision: Decision,
    ) -> Result<Option<Undo>> {
        let entry = journal
            .get(&decision.path)
            .map_err(error)?
            .ok_or("修改已处理")?;
        let review = self.inspect_review(entry, baseline);
        if review.status == "committed" || decision.version != review.version {
            return Err("版本已变化，请刷新后重试".into());
        }
        let entry = review.entry;
        if let Some(reason) = review.conflict {
            if !decision.accept || decision.index.is_some() {
                return Err(reason);
            }
            journal.remove(&entry.path).map_err(error)?;
            return Ok(None);
        }
        let mut next = entry.clone();
        if let Some(index) = decision.index {
            let change = review.changes.get(index).ok_or("修改块已失效")?;
            if let Some(before) = &entry.before {
                if decision.accept {
                    next.before = Some(change.accept(before, &entry.after));
                } else {
                    next.after = change.reject(before, &entry.after);
                }
            }
        }
        let remaining = decision.index.is_some()
            && next.before.is_some()
            && next.before.as_ref() != Some(&next.after);
        next.revision = Uuid::new_v4().to_string();
        let pending = remaining
            .then(|| journal.prepare(&next))
            .transpose()
            .map_err(error)?;
        let expected = if decision.accept {
            Some(entry.after.clone())
        } else if decision.index.is_none() || entry.before.is_none() {
            entry.before.clone()
        } else {
            Some(next.after)
        };
        if let Some(text) = &expected {
            if !decision.accept {
                self.save(&entry.path, &entry.after, text)?;
            }
        } else {
            if self.read(&entry.path)? != entry.after {
                return Err("新文件已被编辑".into());
            }
            self.trash(&entry.path)?;
        }
        if let Some(pending) = pending {
            pending.publish().map_err(error)?;
        } else {
            journal.remove(&entry.path).map_err(error)?;
        }
        Ok(Some(Undo {
            entry,
            expected,
            revision: remaining.then_some(next.revision),
        }))
    }

    fn undo_review(&self, journal: &Journal, baseline: &Baseline<'_>, undo: &Undo) -> Result<()> {
        let entry = &undo.entry;
        let path = &entry.path;
        if baseline.head != entry.head
            || baseline.unmerged(path)
            || journal
                .get(path)
                .map_err(error)?
                .map(|record| record.revision)
                != undo.revision
        {
            return Err("修改记录已变化，无法撤销".into());
        }
        let pending = journal.prepare(entry).map_err(error)?;
        if let Some(expected) = &undo.expected {
            if self.read(path)? != *expected {
                return Err("文件已变化，无法撤销".into());
            }
            if expected != &entry.after {
                self.save(path, expected, &entry.after)?;
            }
        } else {
            self.create(path, false)?;
            self.save(path, "", &entry.after)?;
        }
        pending.publish().map_err(error)
    }

    pub(super) fn review(&self, action: &str, text: Option<&str>) -> Result<Value> {
        if !self.trusted {
            return Err("只读项目不可审阅".into());
        }
        self.location("")?;
        let directory = self.review_dir.as_ref().ok_or("审阅目录不可用")?;
        if action == "review_list" && !directory.exists() {
            return Ok(json!([]));
        }
        let payload = text.unwrap_or("[]");
        if action == "review_list" {
            let entries = Journal::open(directory)
                .and_then(|journal| journal.list())
                .map_err(error)?;
            if entries.is_empty() {
                return Ok(json!([]));
            }
            let baseline = Baseline::read(&self.root).map_err(error)?;
            let paths: Vec<String> = serde_json::from_str(payload).map_err(error)?;
            let mut items = Vec::new();
            let mut updates = Vec::new();
            for entry in entries {
                let details = paths.contains(&entry.path);
                let stale = entry.head != baseline.head;
                let review = self.inspect_review(entry, &baseline);
                if stale && review.conflict.is_none() {
                    updates.push((
                        review.entry.path.clone(),
                        review.entry.revision.clone(),
                        review.status == "committed",
                    ));
                }
                items.push(review.summary(details));
            }
            if !updates.is_empty() {
                let _git = self
                    .git_operation_lock
                    .try_lock()
                    .map_err(|_| "Git 正在操作项目")?;
                let latest = Baseline::read(&self.root).map_err(error)?;
                if latest.head != baseline.head {
                    return Err("Git 版本已变化，请刷新审阅".into());
                }
                let journal = Journal::open(directory).map_err(error)?;
                for (path, revision, committed) in updates {
                    let mut record = journal
                        .get(&path)
                        .map_err(error)?
                        .ok_or("修改已处理，请刷新审阅")?;
                    if record.revision != revision || latest.unmerged(&path) {
                        return Err("修改已变化，请刷新审阅".into());
                    }
                    if committed {
                        if self.read(&path)? != record.after {
                            return Err("文件已变化，请刷新审阅".into());
                        }
                        journal.remove(&path).map_err(error)?;
                    } else {
                        record.head.clone_from(&latest.head);
                        journal
                            .prepare(&record)
                            .and_then(|pending| pending.publish())
                            .map_err(error)?;
                    }
                }
            }
            items.sort_by(|left, right| left["path"].as_str().cmp(&right["path"].as_str()));
            return Ok(Value::Array(items));
        }
        let _git = self
            .git_operation_lock
            .try_lock()
            .map_err(|_| "Git 正在操作项目")?;
        let journal = Journal::open(directory).map_err(error)?;
        let baseline = Baseline::read(&self.root).map_err(error)?;
        let mut undo = self.review_undo.lock().map_err(error)?;
        let mut errors = Vec::new();
        let mut removed = Vec::new();
        let mut done = Vec::new();
        if action == "review_undo" {
            for item in std::mem::take(&mut *undo) {
                match self.undo_review(&journal, &baseline, &item) {
                    Ok(()) => done.push(item.entry.path),
                    Err(reason) => errors.push(format!("{}：{reason}", item.entry.path)),
                }
            }
        } else {
            let decisions: Vec<Decision> = serde_json::from_str(payload).map_err(error)?;
            undo.clear();
            for decision in decisions {
                let path = decision.path.clone();
                match self.decide(&journal, &baseline, decision) {
                    Ok(change) => {
                        if let Some(change) = change {
                            if change.expected.is_none() {
                                removed.push(path.clone());
                            }
                            undo.push(change);
                        }
                        done.push(path);
                    }
                    Err(reason) => errors.push(format!("{path}：{reason}")),
                }
            }
        }
        Ok(json!({"done":done,"removed":removed,"errors":errors,"undo":!undo.is_empty()}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(root: &Path, args: &[&str]) {
        let output = std::process::Command::new("/usr/bin/git")
            .current_dir(root)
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
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    #[test]
    fn historical_reviews_follow_file_content_across_commits() {
        let root = tempfile::tempdir().unwrap();
        let archive = tempfile::tempdir().unwrap();
        let mut project = Project::open(root.path(), true).unwrap();
        project.review_dir = Some(archive.path().into());
        let run = |args: &[&str]| git(root.path(), args);
        run(&["init", "-q", "-b", "main"]);
        for path in ["phase", "unrelated", "committed", "overlap", "changed"] {
            std::fs::write(root.path().join(path), "initial").unwrap();
        }
        run(&["add", "."]);
        run(&["commit", "-qm", "initial"]);
        let old = Baseline::read(root.path()).unwrap().head;
        for (path, text) in [
            ("phase", "baseline"),
            ("committed", "AI"),
            ("changed", "different"),
        ] {
            std::fs::write(root.path().join(path), text).unwrap();
        }
        run(&["commit", "-qam", "phase one"]);
        for (path, before) in [
            ("phase", Some("baseline")),
            ("unrelated", Some("initial")),
            ("committed", Some("initial")),
            ("new file", None),
            ("overlap", Some("initial")),
            ("changed", Some("initial")),
            ("staged", None),
            ("missing", None),
        ] {
            std::fs::write(
                root.path().join(path),
                if path == "overlap" { "manual" } else { "AI" },
            )
            .unwrap();
            let entry = Entry {
                path: path.into(),
                before: before.map(String::from),
                after: "AI".into(),
                head: old.clone(),
                turn: "turn".into(),
                revision: path.into(),
            };
            Journal::open(archive.path())
                .unwrap()
                .prepare(&entry)
                .unwrap()
                .publish()
                .unwrap();
        }
        run(&["add", "staged"]);
        std::fs::remove_file(root.path().join("missing")).unwrap();
        let list = || project.review("review_list", None).unwrap();
        let items = list();
        let item = |path: &str| {
            items
                .as_array()
                .unwrap()
                .iter()
                .find(|row| row["path"] == path)
                .unwrap()
        };
        for path in ["phase", "unrelated", "new file"] {
            assert!(item(path)["conflict"].is_null(), "{}", item(path));
        }
        assert_eq!(item("committed")["status"], "committed");
        assert_eq!(item("overlap")["status"], "overlap");
        assert_eq!(item("changed")["status"], "updated");
        assert_eq!(item("staged")["status"], "updated");
        assert_eq!(item("missing")["status"], "missing");
        assert_eq!(list().as_array().unwrap().len(), 7);
        let reject = |path: &str| {
            project
                .review(
                    "review_decide",
                    Some(
                        &json!([{"path":path,"version":item(path)["version"],"accept":false}])
                            .to_string(),
                    ),
                )
                .unwrap()
        };
        assert_eq!(reject("changed")["done"], json!([]));
        assert_eq!(reject("phase")["done"], json!(["phase"]));
        assert_eq!(
            std::fs::read_to_string(root.path().join("phase")).unwrap(),
            "baseline"
        );
        assert_eq!(
            project.review("review_undo", None).unwrap()["errors"],
            json!([])
        );
        assert_eq!(
            std::fs::read_to_string(root.path().join("phase")).unwrap(),
            "AI"
        );
        let meta = std::process::Command::new("/usr/bin/git")
            .current_dir(root.path())
            .args(["rev-parse", "HEAD:phase"])
            .output()
            .unwrap();
        let blob = String::from_utf8(meta.stdout).unwrap();
        let mut update = std::process::Command::new("/usr/bin/git")
            .current_dir(root.path())
            .args(["update-index", "--index-info"])
            .stdin(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = update.stdin.take().unwrap();
        writeln!(stdin, "0 {}\tphase", "0".repeat(blob.trim().len())).unwrap();
        writeln!(stdin, "100644 {} 2\tphase", blob.trim()).unwrap();
        drop(stdin);
        assert!(update.wait().unwrap().success());
        let rows = list();
        assert_eq!(
            rows.as_array()
                .unwrap()
                .iter()
                .find(|row| row["path"] == "phase")
                .unwrap()["status"],
            "unmerged"
        );
        assert_eq!(reject("phase")["done"], json!([]));
    }

    #[test]
    fn decisions_check_disk_revision_preserve_user_edits_and_support_undo() {
        let root = tempfile::tempdir().unwrap();
        let archive = tempfile::tempdir().unwrap();
        let mut project = Project::open(root.path(), true).unwrap();
        project.review_dir = Some(archive.path().into());
        let entry = Entry {
            path: "test.txt".into(),
            before: Some("user\na\nmid\nb".into()),
            after: "user\nA\nmid\nB".into(),
            turn: "turn".into(),
            head: String::new(),
            revision: "1".into(),
        };
        let file = root.path().join(&entry.path);
        std::fs::write(&file, &entry.after).unwrap();
        Journal::open(archive.path())
            .unwrap()
            .prepare(&entry)
            .unwrap()
            .publish()
            .unwrap();
        let list = || project.review("review_list", None).unwrap();
        let decision = |version: &Value, accept: bool, index: Option<usize>| {
            let payload =
                json!([{"path":"test.txt", "version":version, "accept":accept, "index":index}]);
            project
                .review("review_decide", Some(&payload.to_string()))
                .unwrap()
        };
        let stale = list();
        std::fs::write(&file, "manual\nA\nmid\nB").unwrap();
        assert_eq!(
            decision(&stale[0]["version"], false, None)["done"],
            json!([])
        );
        assert_eq!(
            decision(&list()[0]["version"], true, Some(0))["errors"],
            json!([])
        );
        assert_eq!(
            decision(&list()[0]["version"], false, None)["errors"],
            json!([])
        );
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "manual\nA\nmid\nb");
        assert_eq!(list(), json!([]));
        project.review("review_undo", None).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "manual\nA\nmid\nB");
        assert_eq!(list()[0]["blocks"].as_array().unwrap().len(), 1);
        std::fs::write(&file, "manual\nA\nmid\nexternal").unwrap();
        let conflict = list();
        assert!(conflict[0]["conflict"].is_string());
        assert_eq!(
            decision(&conflict[0]["version"], false, None)["done"],
            json!([])
        );
        project.trusted = false;
        assert!(project.review("review_list", None).is_err());
    }

    #[test]
    fn rebase_keeps_independent_user_edits_and_blocks_overlap() {
        let before = "user\nbase\nsecond\n";
        let after = "user\nAI\nsecond\n";
        assert_eq!(
            rebase(before, after, "manual\nAI\nsecond\n").unwrap(),
            "manual\nbase\nsecond\n"
        );
        assert!(rebase(before, after, "user\nmanual\nsecond\n").is_err());
    }

    #[test]
    fn decisions_do_not_undo_accepted_hunks() {
        let before = "a\r\nmid\r\nb";
        let after = "A\r\nmid\r\nB";
        let changes = hunks(before, after);
        assert_eq!(changes.len(), 2);
        assert_eq!(changes[0].accept(before, after), "A\r\nmid\r\nb");
        assert_eq!(changes[1].reject(before, after), "A\r\nmid\r\nb");
    }
}
