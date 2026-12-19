use super::{resolve, trash_dir, trash_info, walk};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::{collections::HashSet, fs, path::Path, time::UNIX_EPOCH};
use uuid::Uuid;

pub(super) fn list(root: &Path) -> Result<Value> {
    let bin = trash_dir(root)?;
    let mut entries = Vec::new();
    for item in fs::read_dir(&bin)? {
        let item = item?;
        let id = item.file_name().to_string_lossy().into_owned();
        let Ok((target, path)) = trash_info(&bin, &id) else {
            continue;
        };
        let deleted_at = item
            .path()
            .join("original")
            .symlink_metadata()?
            .modified()?
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as u64;
        entries.push(json!({"id":id, "path":path, "folder":target.symlink_metadata()?.is_dir(), "deletedAt":deleted_at}));
    }
    entries.sort_by_key(|row| std::cmp::Reverse(row["deletedAt"].as_u64()));
    Ok(json!({"entries":entries}))
}

fn process(root: &Path, bin: &Path, id: &str, restore: bool) -> Result<String> {
    let (target, path) = trash_info(bin, id).context("回收记录不存在或已失效")?;
    let folder = target.symlink_metadata()?.is_dir();
    if folder {
        walk(&target, "", &mut Vec::new(), true)?;
    }
    if restore {
        let dest = resolve(root, &path, true)?;
        ensure!(
            !dest.try_exists()?,
            "原位置已有同名文件或文件夹，请先重命名"
        );
        super::versions::relocate(root, &path, &path, id, "", || fs::rename(&target, dest))
            .context("无法恢复到原位置")?;
    } else {
        super::versions::purge(root, id, || {
            if folder {
                fs::remove_dir_all(&target).context("无法永久删除文件夹")
            } else {
                fs::remove_file(&target).context("无法永久删除文档")
            }
        })?;
    }
    if let Some(slot) = target.parent() {
        let _ = fs::remove_file(slot.join("original"));
        let _ = fs::remove_dir(slot);
    }
    Ok(path)
}

pub(super) fn apply(root: &Path, body: &Value, restore: bool) -> Result<Value> {
    let bin = trash_dir(root)?;
    if let Some(id) = body["id"].as_str() {
        ensure!(body.get("ids").is_none(), "请指定单条或批量记录");
        ensure!(Uuid::parse_str(id)?.to_string() == id, "回收记录无效");
        return Ok(json!({"path":process(root, &bin, id, restore)?}));
    }
    let ids = body["ids"].as_array().context("缺少回收记录")?;
    ensure!(!ids.is_empty(), "请先选择回收记录");
    let mut seen = HashSet::new();
    let mut records = Vec::with_capacity(ids.len());
    for value in ids {
        let id = value.as_str().context("回收记录无效")?;
        ensure!(
            Uuid::parse_str(id)?.to_string() == id && seen.insert(id),
            "回收记录无效或重复"
        );
        records.push(id);
    }
    if restore {
        records.sort_by_cached_key(|id| {
            trash_info(&bin, id)
                .map(|(_, path)| path.matches('/').count())
                .unwrap_or(usize::MAX)
        });
    }
    let mut succeeded = Vec::new();
    let mut failed = Vec::new();
    for id in records {
        match process(root, &bin, id, restore) {
            Ok(_) => succeeded.push(id),
            Err(error) => failed.push(json!({"id":id,"error":error.to_string()})),
        }
    }
    Ok(json!({"succeeded":succeeded,"failed":failed}))
}
