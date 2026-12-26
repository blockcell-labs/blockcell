use crate::fs::{edit_item_schema, parse_edits, replace_edits};
use crate::fs_backend::{FilesystemBackend, LocalFilesystem};
use crate::{ExecutionEnvironment, Tool, ToolContext, ToolSchema};
use async_trait::async_trait;
use blockcell_core::{Error, Idempotency, Result};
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
            description: concat!(
                "Preflight 1–10 related files as JSON, not a unified diff. One entry per project-relative path and exactly one operation: content creates a NEW file, edits modify existing text, move_to needs an absent destination, delete=true removes a file. ",
                "Read existing files first. Group ordered edits per path: each old_text must match once after prior edits. Keep distinguishing surrounding lines in both strings; replace_all=true only for all occurrences. ",
                "If preflight fails, no files are changed. Reread stale or ambiguous regions and correct the batch; do not replay successful calls."
            ).into(),
            parameters: json!({"type":"object","required":["files"],"properties":{"files":{
                "type":"array","minItems":1,"maxItems":10,"items":{"type":"object","required":["path"],"additionalProperties":false,
                "properties":{"path":{"type":"string","minLength":1},"content":{"type":"string"},"delete":{"type":"boolean","enum":[true]},"move_to":{"type":"string","minLength":1},
                "edits":{"type":"array","minItems":1,"items":edit_item_schema()}},
                "oneOf":[{"required":["content"]},{"required":["delete"]},{"required":["move_to"]},{"required":["edits"]}]}}}}),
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
        args["files"].as_array().is_some_and(|files| {
            files
                .iter()
                .any(|file| file.get("delete").is_some() || file.get("move_to").is_some())
        })
    }
    fn validate(&self, params: &Value) -> Result<()> {
        let files = params["files"]
            .as_array()
            .filter(|files| (1..=10).contains(&files.len()))
            .ok_or_else(|| Error::Validation("Expected files with 1–10 changes".into()))?;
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

fn prepare(root: &Path, files: &[Value], batch: bool) -> Result<Vec<Change>> {
    let mut changes = Vec::new();
    for file in files {
        let path = checked_path(root, file["path"].as_str().unwrap(), batch)?;
        let (before, permissions) = snapshot(&path)?;
        let after = if let Some(text) = file["content"].as_str() {
            if !batch && before.is_some() {
                return Err(Error::Validation(format!(
                    "Already exists: {}. Use edits.",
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
                let text = replace_edits(&path, original.clone(), &parse_edits(file)?)?;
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
