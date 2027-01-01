use crate::fs::{parse_edits, replace_edits};
use crate::fs_backend::{FilesystemBackend, LocalFilesystem};
use crate::{ExecutionEnvironment, Tool, ToolContext, ToolSchema};
use async_trait::async_trait;
use blockcell_core::{Error, Idempotency, Result};
use blockcell_tool_api::patch::decode;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs::{self, Permissions};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

const LIMIT: usize = 1024 * 1024;
pub(crate) struct ApplyPatch;

#[async_trait]
impl Tool for ApplyPatch {
    fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: "apply_patch".into(),
            description: format!("{} For deletion use *** Delete File: path; for a rename use *** Update File: path followed only by *** Move to: new_path.", blockcell_tool_api::patch::USAGE),
            parameters: json!({"type":"object","required":["patch"],"additionalProperties":false,
                "properties":{"patch":{"type":"string","minLength":1}}}),
        }
    }
    fn coding_exposure(&self) -> crate::base_packs::CodingExposure {
        crate::base_packs::CodingExposure::primary()
    }
    fn execution_environment(&self, _: &Value) -> ExecutionEnvironment {
        ExecutionEnvironment::WorkspaceWrite
    }
    fn idempotency(&self, _: &Value) -> Idempotency {
        Idempotency::Required
    }
    fn requires_confirmation(&self, args: &Value) -> bool {
        let Ok(parsed) = decode(args) else {
            return true;
        };
        let args = parsed.as_ref().unwrap_or(args);
        args["files"].as_array().is_some_and(|files| {
            files
                .iter()
                .any(|file| file.get("delete").is_some() || file.get("move_to").is_some())
        })
    }
    fn validate(&self, params: &Value) -> Result<()> {
        let parsed = decode(params)?;
        let params = parsed.as_ref().unwrap_or(params);
        let files = params["files"]
            .as_array()
            .filter(|files| (1..=10).contains(&files.len()))
            .ok_or_else(|| Error::Validation(
                "Invalid patch: supply a single patch string from *** Begin Patch through *** End Patch. Nothing changed. For one file use edit_file.".into(),
            ))?;
        for file in files {
            if file.as_object().map(|object| object.len()) != Some(2) || !file["path"].is_string() {
                return Err(Error::Validation(
                    "Supply path and exactly one of content, edits, move_to, delete".into(),
                ));
            }
            for name in [file["path"].as_str(), file["move_to"].as_str()]
                .into_iter()
                .flatten()
            {
                if name.trim().is_empty()
                    || Path::new(name).components().any(|part| match part {
                        Component::Normal(name) => name.eq_ignore_ascii_case(".git") || name == "~",
                        Component::CurDir => false,
                        _ => true,
                    })
                {
                    return Err(Error::Validation(format!(
                        "Invalid project-relative path: {name}"
                    )));
                }
            }
            if file.get("edits").is_some() {
                parse_edits(file)?;
            } else if !(file["content"].is_string()
                || file["move_to"].is_string()
                || file["delete"] == true)
            {
                return Err(Error::Validation("Invalid patch operation".into()));
            }
        }
        Ok(())
    }
    async fn execute(&self, ctx: ToolContext, params: Value) -> Result<Value> {
        let params = decode(&params)?.unwrap_or(params);
        self.validate(&params)?;
        apply(&ctx.workspace, params["files"].as_array().unwrap(), false).await
    }
}

struct Change {
    path: PathBuf,
    before: Option<String>,
    after: Option<String>,
    permissions: Option<Permissions>,
}

fn checked_path(root: &Path, name: &str, batch: bool) -> Result<PathBuf> {
    let path = Path::new(name);
    let relative = if batch {
        path.strip_prefix(root).unwrap_or(path)
    } else {
        path
    };
    let mut current = root.to_owned();
    for component in relative.components() {
        if component == Component::CurDir {
            continue;
        }
        let Component::Normal(part) = component else {
            return Err(Error::Validation(format!(
                "Expected project-relative path: {name}"
            )));
        };
        if part.eq_ignore_ascii_case(".git") || part == "~" {
            return Err(Error::Validation(format!("Invalid project path: {name}")));
        }
        current.push(part);
        match current.symlink_metadata() {
            Ok(meta) if meta.is_symlink() => {
                return Err(Error::Validation(format!("Symlink in {name}")))
            }
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error.into()),
            _ => {}
        }
    }
    if current == root || name.trim().is_empty() {
        return Err(Error::Validation("Empty file path".into()));
    }
    Ok(current)
}

fn snapshot(path: &Path) -> Result<(Option<String>, Option<Permissions>)> {
    let meta = match path.symlink_metadata() {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok((None, None)),
        Err(error) => return Err(error.into()),
    };
    if !meta.is_file() || meta.len() > LIMIT as u64 {
        return Err(Error::Validation(format!(
            "Expected text file up to 1 MiB: {}",
            path.display()
        )));
    }
    let mut text = String::new();
    fs::File::open(path)?
        .take(LIMIT as u64 + 1)
        .read_to_string(&mut text)?;
    validate_text(&text)?;
    Ok((Some(text), Some(meta.permissions())))
}

fn validate_text(text: &str) -> Result<()> {
    if text.len() > LIMIT || text.contains('\0') {
        return Err(Error::Validation(
            "Patch requires UTF-8 text up to 1 MiB per file".into(),
        ));
    }
    Ok(())
}

fn apply_hunks(path: &Path, original: &str, hunks: &[Value]) -> Result<String> {
    let crlf = original.contains("\r\n");
    let mut text = original.to_owned();
    let final_newline = text.ends_with('\n');
    if !final_newline && !text.is_empty() {
        text.push_str(if crlf { "\r\n" } else { "\n" });
    }
    let mut search_from = 0;
    for (index, hunk) in hunks.iter().enumerate() {
        let convert = |field: &str| -> Result<String> {
            let value = hunk[field]
                .as_str()
                .ok_or_else(|| Error::Validation("Invalid patch hunk".into()))?;
            Ok(if crlf {
                value.replace('\n', "\r\n")
            } else {
                value.to_owned()
            })
        };
        let before = convert("old_text")?;
        let after = convert("new_text")?;
        if before.is_empty()
            || !before.ends_with('\n')
            || (!after.is_empty() && !after.ends_with('\n'))
        {
            return Err(Error::Validation(
                "Invalid patch hunk: expected whole lines".into(),
            ));
        }
        let line_starts = text[search_from..]
            .match_indices('\n')
            .map(|(offset, _)| search_from + offset + 1);
        let mut offsets = std::iter::once(search_from)
            .chain(line_starts)
            .filter(|&offset| text[offset..].starts_with(&before));
        let mismatch = |reason: &str| {
            Error::Tool(format!(
                "FS_EDIT_PRECONDITION: hunk {} {reason} in {}. No changes applied. Reread and include unique space-prefixed context lines.",
                index + 1, path.display()
            ))
        };
        let start = offsets.next().ok_or_else(|| mismatch("not found"))?;
        if before == after {
            search_from = start + before.len();
            continue;
        }
        if offsets.next().is_some() {
            return Err(mismatch("ambiguous"));
        }
        text.replace_range(start..start + before.len(), &after);
        search_from = 0;
    }
    if !final_newline && text.ends_with('\n') {
        text.pop();
        if text.ends_with('\r') {
            text.pop();
        }
    }
    Ok(text)
}

fn prepare(root: &Path, files: &[Value], batch: bool) -> Result<Vec<Change>> {
    let mut changes = Vec::new();
    for file in files {
        let path = checked_path(root, file["path"].as_str().unwrap(), batch)?;
        let (before, permissions) = snapshot(&path)?;
        let after = if let Some(text) = file["content"].as_str() {
            if !batch && before.is_some() {
                return Err(Error::Validation(format!(
                    "Already exists: {}. Use *** Update File instead.",
                    path.display()
                )));
            }
            validate_text(text)?;
            Some(text.to_owned())
        } else {
            let original = before
                .as_ref()
                .ok_or_else(|| Error::NotFound(path.display().to_string()))?;
            if let Some(destination) = file["move_to"].as_str() {
                let target = checked_path(root, destination, false)?;
                if target.try_exists()? {
                    return Err(Error::Validation(format!(
                        "Destination exists: {destination}"
                    )));
                }
                changes.push(Change {
                    path: target,
                    before: None,
                    after: Some(original.clone()),
                    permissions: permissions.clone(),
                });
                None
            } else if file["delete"] == true {
                None
            } else {
                let text = if file["edits"][0]["whole_lines"] == true {
                    apply_hunks(&path, original, file["edits"].as_array().unwrap())?
                } else {
                    replace_edits(&path, original.clone(), &parse_edits(file)?)?
                };
                validate_text(&text)?;
                Some(text)
            }
        };
        changes.push(Change {
            path,
            before,
            after,
            permissions,
        });
    }
    Ok(changes)
}

fn validate_target(root: &Path, path: &Path) -> Result<()> {
    checked_path(
        root,
        path.to_str()
            .ok_or_else(|| Error::Validation("Non-UTF8 path".into()))?,
        true,
    )?;
    Ok(())
}

fn verify_snapshot(root: &Path, change: &Change, expected: &Option<String>) -> Result<()> {
    let path = &change.path;
    validate_target(root, path)?;
    let (text, permissions) = snapshot(path)?;
    if text != *expected
        || (expected.is_some() && change.permissions.is_some() && permissions != change.permissions)
    {
        return Err(Error::Tool(format!(
            "FS_STALE_VERSION: {} changed during patch; reread before retrying",
            path.display()
        )));
    }
    Ok(())
}

fn install(root: &Path, change: &Change, restore: bool) -> Result<()> {
    let path = &change.path;
    let (expected, desired) = if restore {
        (&change.after, &change.before)
    } else {
        (&change.before, &change.after)
    };
    if let Some(text) = desired {
        validate_target(root, path)?;
        let mut temp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
        temp.write_all(text.as_bytes())?;
        if let Some(mode) = &change.permissions {
            temp.as_file().set_permissions(mode.clone())?;
        }
        temp.as_file().sync_all()?;
        verify_snapshot(root, change, expected)?;
        if expected.is_none() {
            temp.persist_noclobber(path)
        } else {
            temp.persist(path)
        }
        .map_err(|error| error.error)?;
    } else {
        verify_snapshot(root, change, expected)?;
        fs::remove_file(path)?;
    }
    Ok(())
}

fn commit(root: &Path, changes: &[Change]) -> Result<Value> {
    if changes.len() > 1 {
        for change in changes {
            verify_snapshot(root, change, &change.before)
                .map_err(|error| Error::Tool(format!("{error}; no files installed")))?;
        }
    }
    let mut results = Vec::new();
    for (index, change) in changes.iter().enumerate() {
        if let Err(error) = install(root, change, false) {
            let failed: Vec<_> = changes[..index]
                .iter()
                .rev()
                .filter(|prior| install(root, prior, true).is_err())
                .map(|prior| prior.path.display().to_string())
                .collect();
            let recovery = if failed.is_empty() {
                "no patch changes retained".to_owned()
            } else {
                format!("FS_PARTIAL_WRITE: unrestored paths: {failed:?}; inspect before retrying")
            };
            return Err(Error::Tool(format!(
                "Patch failed at {}: {error}; {recovery}",
                change.path.display()
            )));
        }
        let status = if change.after.is_none() {
            "deleted"
        } else if change.before.is_none() {
            "created"
        } else {
            "updated"
        };
        results.push(json!({"ok":true,"result":{"path":change.path,"status":status,"bytes_written":change.after.as_ref().map_or(0,String::len)}}));
    }
    Ok(json!({"files":results}))
}

pub(crate) async fn apply(root: &Path, files: &[Value], batch: bool) -> Result<Value> {
    let workspace = root.to_owned();
    let inputs = files.to_owned();
    let changes =
        blockcell_core::blocking::spawn_blocking(move || prepare(&workspace, &inputs, batch))
            .await
            .map_err(|error| Error::Tool(error.to_string()))??;
    let mut paths = BTreeMap::new();
    for change in &changes {
        blockcell_tool_api::write_observer::validate(
            &change.path,
            change.after.as_deref().unwrap_or_default(),
        )?;
        let key = change.path.to_string_lossy().to_lowercase();
        if paths.insert(key, &change.path).is_some()
            || changes
                .iter()
                .any(|other| other.path != change.path && other.path.starts_with(&change.path))
        {
            return Err(Error::Validation(format!(
                "Overlapping patch paths: {}",
                change.path.display()
            )));
        }
    }
    let mut guards = Vec::new();
    for path in paths.into_values() {
        guards.push(LocalFilesystem.lock_for_write(path).await?);
    }
    let tracked = changes
        .iter()
        .map(|change| (change.path.as_path(), change.after.as_deref()))
        .collect::<Vec<_>>();
    let pending = blockcell_tool_api::write_observer::begin(&tracked).await?;
    let root = root.to_owned();
    blockcell_core::blocking::spawn_blocking(move || {
        let _guards = guards;
        let result = commit(&root, &changes)?;
        blockcell_tool_api::write_observer::finish(pending)?;
        Ok(result)
    })
    .await
    .map_err(|error| Error::Tool(error.to_string()))?
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_patch_context_hunks_constrain_only_the_next_edit() {
        let args = json!({"patch": concat!(
            "*** Begin Patch\n*** Update File: a\n",
            "@@\n section\n@@\n-same\n+changed\n",
            "@@\n-top\n+first\n",
            "@@\n-tag\n+tag\n@@\n-end\n+last\n*** End Patch"
        )});
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a");
        fs::write(&path, "top\nsame\nsection\nline\nsame\ntag\nline\ntag\nend").unwrap();
        let decoded = decode(&args).unwrap().unwrap();
        let changes = prepare(dir.path(), decoded["files"].as_array().unwrap(), false).unwrap();
        assert_eq!(
            changes[0].after.as_deref(),
            Some("first\nsame\nsection\nline\nchanged\ntag\nline\ntag\nlast")
        );
    }

    #[test]
    fn text_patch_context_hunks_never_guess_or_apply_on_their_own() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a"), "top\nsection\nsame\nsame\nend\n").unwrap();
        for body in [
            "@@\n section",
            "@@\n-end\n+end",
            "@@\n-top\n+new\n@@\n section",
        ] {
            let args = json!({"patch":format!("*** Begin Patch\n*** Update File: a\n{body}\n*** End Patch")});
            assert!(ApplyPatch.validate(&args).is_err(), "{body}");
        }
        for (anchor, target, reason) in [
            ("missing", "end", "not found"),
            ("section", "top", "not found"),
            ("section", "same", "ambiguous"),
        ] {
            let args = json!({"patch":format!("*** Begin Patch\n*** Update File: a\n@@\n {anchor}\n@@\n-{target}\n+new\n*** End Patch")});
            let decoded = decode(&args).unwrap().unwrap();
            let error = prepare(dir.path(), decoded["files"].as_array().unwrap(), false)
                .err()
                .unwrap();
            assert!(error.to_string().contains(reason), "{error}");
        }
    }

    #[test]
    fn text_patch_accepts_input_only_as_a_single_text_payload() {
        let text = "*** Begin Patch\n*** Delete File: a\n*** End Patch";
        let input = json!({"input":text});
        ApplyPatch.validate(&input).unwrap();
        assert!(ApplyPatch.requires_confirmation(&input));
        assert_eq!(
            decode(&input).unwrap(),
            decode(&json!({"patch":text})).unwrap()
        );
        for invalid in [
            json!({"patch":text,"input":text}),
            json!({"files":[{"path":"a","delete":true}],"input":text}),
            json!({"input":"*** Begin Patch\n*** Delete File: a"}),
            json!({"input":{"patch":text}}),
        ] {
            assert!(ApplyPatch.validate(&invalid).is_err());
        }
    }

    #[test]
    fn text_patch_schema_and_validation_fail_closed() {
        let schema = ApplyPatch.schema().parameters;
        assert_eq!(schema["required"], json!(["patch"]));
        assert_eq!(schema["properties"]["patch"]["type"], "string");
        assert_eq!(schema["properties"].as_object().unwrap().len(), 1);
        for invalid in [
            json!({}),
            json!({"patch":42}),
            json!({"patch":"*** Begin Patch\n*** Add File: a\n+code"}),
            json!({"patch":"*** Begin Patch\n*** End Patch"}),
            json!({"patch":"*** Begin Patch\n*** Delete File: a\n*** End Patch", "files":[]}),
        ] {
            let reason = ApplyPatch.validate(&invalid).unwrap_err().to_string();
            assert!(reason.contains("Invalid patch"), "{reason}");
        }
        let unsafe_path =
            json!({"patch":"*** Begin Patch\n*** Add File: ../escape\n+wrong\n*** End Patch"});
        assert!(ApplyPatch.validate(&unsafe_path).is_err());
        for operation in ["*** Delete File: a", "*** Update File: a\n*** Move to: b"] {
            let args = json!({"patch":format!("*** Begin Patch\n{operation}\n*** End Patch")});
            ApplyPatch.validate(&args).unwrap();
            assert!(ApplyPatch.requires_confirmation(&args));
        }
    }

    #[test]
    #[cfg(unix)]
    fn incremental_permission_change_blocks_install_and_rollback() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let path = root.join("script");
        fs::write(&path, "original").unwrap();
        fs::set_permissions(&path, Permissions::from_mode(0o600)).unwrap();
        let changes = prepare(root, &[json!({"path":"script","content":"new"})], true).unwrap();
        fs::set_permissions(&path, Permissions::from_mode(0o700)).unwrap();
        assert!(commit(root, &changes)
            .unwrap_err()
            .to_string()
            .contains("FS_STALE_VERSION"));
        assert_eq!(fs::read_to_string(&path).unwrap(), "original");
        fs::set_permissions(&path, Permissions::from_mode(0o600)).unwrap();
        install(root, &changes[0], false).unwrap();
        fs::set_permissions(&path, Permissions::from_mode(0o700)).unwrap();
        assert!(install(root, &changes[0], true).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "new");
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o700
        );
    }

    #[test]
    fn reliability_conflict_does_not_replace_an_earlier_file() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("a"), "first").unwrap();
        let changes = prepare(
            root,
            &[
                json!({"path":"a","content":"changed"}),
                json!({"path":"b","content":"new"}),
            ],
            true,
        )
        .unwrap();
        fs::write(root.join("b"), "editor").unwrap();
        let error = commit(root, &changes).unwrap_err().to_string();
        assert!(
            error.contains("FS_STALE_VERSION") && error.contains("no files installed"),
            "{error}"
        );
        assert_eq!(fs::read_to_string(root.join("a")).unwrap(), "first");
        assert_eq!(fs::read_to_string(root.join("b")).unwrap(), "editor");
    }

    #[test]
    fn conflict_after_preflight_rolls_back_without_overwriting_external_change() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        fs::write(root.join("a"), "original").unwrap();
        let changes = prepare(
            root,
            &[
                json!({"path":"a","content":"first"}),
                json!({"path":"b","content":"second"}),
            ],
            true,
        )
        .unwrap();
        fs::write(root.join("b"), "external").unwrap();
        assert!(commit(root, &changes).is_err());
        assert_eq!(fs::read_to_string(root.join("a")).unwrap(), "original");
        assert_eq!(fs::read_to_string(root.join("b")).unwrap(), "external");
    }
}
