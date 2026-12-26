use std::{io::Write, path::PathBuf, sync::Mutex};
use tempfile::NamedTempFile;

#[derive(Default)]
pub(super) struct Exports(Mutex<Option<Export>>);

struct Export {
    ticket: String,
    file: NamedTempFile,
    target: PathBuf,
}

impl Exports {
    fn begin(&self, target: PathBuf) -> Result<String, String> {
        if !target
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
        {
            return Err("请选择 Markdown (.md) 文件".into());
        }
        let parent = target.parent().ok_or("目录无效")?;
        let file = NamedTempFile::new_in(parent).map_err(|err| err.to_string())?;
        let ticket = uuid::Uuid::new_v4().to_string();
        let mut slot = self.0.lock().map_err(|_| "导出不可用")?;
        if slot.is_some() {
            return Err("已有导出正在进行".into());
        }
        *slot = Some(Export {
            ticket: ticket.clone(),
            file,
            target,
        });
        Ok(ticket)
    }

    fn apply(&self, ticket: &str, operation: &str, text: Option<String>) -> Result<(), String> {
        let mut slot = self.0.lock().map_err(|_| "导出不可用")?;
        if slot.as_ref().map(|job| job.ticket.as_str()) != Some(ticket) {
            return Err("导出已失效".into());
        }
        let mut job = slot.take().ok_or("导出已失效")?;
        match operation {
            "write" => {
                let chunk = text
                    .filter(|part| part.len() <= 1024 * 1024)
                    .ok_or("分块无效")?;
                job.file
                    .write_all(chunk.as_bytes())
                    .map_err(|err| err.to_string())?;
                *slot = Some(job);
            }
            "commit" => {
                job.file
                    .as_file()
                    .sync_all()
                    .map_err(|err| err.to_string())?;
                job.file
                    .persist(job.target)
                    .map_err(|err| err.to_string())?;
            }
            "abort" => (),
            _ => return Err("无效操作".into()),
        }
        Ok(())
    }
}

#[tauri::command]
pub(super) async fn history_export(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, Exports>,
    operation: String,
    name: Option<String>,
    ticket: Option<String>,
    text: Option<String>,
) -> Result<Option<String>, String> {
    if window.label() != "main" {
        return Err("仅主窗口可导出会话".into());
    }
    if operation == "begin" {
        let filename = name
            .filter(|value| {
                !value.contains(['/', '\\', '\0']) && value.ends_with(".md") && value.len() <= 255
            })
            .unwrap_or_else(|| "会话.md".into());
        let selection = rfd::AsyncFileDialog::new()
            .set_title("导出会话")
            .set_file_name(filename)
            .add_filter("Markdown", &["md"])
            .save_file()
            .await;
        return selection
            .map(|file| state.begin(file.path().to_owned()))
            .transpose();
    }
    state.apply(&ticket.ok_or("缺少导出票据")?, &operation, text)?;
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atomic_export_and_stale_tickets() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("chat.md");
        std::fs::write(&path, "old").unwrap();
        let state = Exports::default();
        assert!(state.begin(dir.path().join("chat.js")).is_err());
        let first = state.begin(path.clone()).unwrap();
        state
            .apply(&first, "write", Some("partial".into()))
            .unwrap();
        state.apply(&first, "abort", None).unwrap();
        let next = state.begin(path.clone()).unwrap();
        assert!(state.apply(&first, "commit", None).is_err());
        for part in ["记录", "🌸"] {
            state.apply(&next, "write", Some(part.into())).unwrap();
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "old");
        state.apply(&next, "commit", None).unwrap();
        assert_eq!(std::fs::read_to_string(path).unwrap(), "记录🌸");
    }
}
