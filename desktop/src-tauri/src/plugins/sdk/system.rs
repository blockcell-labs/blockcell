use super::{broker, field, Access};
#[cfg(target_os = "macos")]
use security_framework::passwords::{
    delete_generic_password, get_generic_password, set_generic_password,
};
use serde_json::{json, Value};
use std::io::{Read, Write};
#[cfg(target_os = "macos")]
use std::{
    os::unix::fs::OpenOptionsExt,
    process::{Command, Stdio},
};

#[cfg(target_os = "macos")]
const SERVICE: &str = "dev.blockcell.desktop.plugin.http";
const LIMIT: u64 = 400 * 1024;
fn account(access: &Access, domain: &str) -> String {
    format!(
        "{}:{}:{}",
        access.session.snapshot.revision, access.scope, domain
    )
}
pub(super) fn credential(access: &Access, domain: &str) -> Result<Vec<u8>, String> {
    if access.session.snapshot.temporary {
        return access
            .registry
            .0
            .query_row(
                "SELECT secret FROM session_secrets WHERE account=?",
                [account(access, domain)],
                |row| row.get(0),
            )
            .map_err(|_| "请先为本次预览配置密钥".into());
    }
    #[cfg(windows)]
    return Err("Windows 暂不支持持久化插件密钥".into());
    #[cfg(target_os = "macos")]
    get_generic_password(SERVICE, &account(access, domain))
        .map_err(|_| "请先配置该域名的密钥".into())
}

pub(super) fn handle(access: &Access, method: &str, args: &Value) -> Result<Value, String> {
    if matches!(
        method,
        "secrets.configure" | "dialog.openFile" | "dialog.saveFile"
    ) && access.gesture != 1
    {
        return Err("请点击按钮选择文件或配置密钥".into());
    }
    let ask = |kind: &str, label: &str| broker::ask(access.token, access.session, kind, label);
    match method {
        "secrets.has" | "secrets.configure" => {
            let domain = field(args, "domain")?;
            access.require(&format!("http.request:{domain}"))?;
            if method == "secrets.has" {
                return Ok(json!(credential(access, domain).is_ok()));
            }
            #[cfg(windows)]
            if !access.session.snapshot.temporary {
                return Err("Windows 暂不支持持久化插件密钥".into());
            }
            let decision = ask("secret", domain)?;
            if !decision.accepted {
                return Ok(json!(false));
            }
            let secret = decision.secret.ok_or("未输入密钥")?;
            if secret.len() > 4096 || secret.chars().any(char::is_control) {
                return Err("密钥格式无效".into());
            }
            access.check()?;
            let account = account(access, domain);
            if access.session.snapshot.temporary {
                if secret.is_empty() {
                    access
                        .registry
                        .0
                        .execute("DELETE FROM session_secrets WHERE account=?", [account])
                } else {
                    access.registry.0.execute(
                        "INSERT OR REPLACE INTO session_secrets VALUES(?,?)",
                        rusqlite::params![account, secret.as_bytes()],
                    )
                }
                .map_err(|_| "无法更新临时密钥")?;
                return Ok(json!(true));
            }
            #[cfg(target_os = "macos")]
            if secret.is_empty() {
                delete_generic_password(SERVICE, &account)
            } else {
                set_generic_password(SERVICE, &account, secret.as_bytes())
            }
            .map_err(|_| "无法更新系统钥匙串")?;
            Ok(json!(true))
        }
        "dialog.confirm" => {
            access.require(method)?;
            let message = field(args, "message")?;
            if message.len() > 1500 {
                return Err("提示过长".into());
            }
            Ok(json!(ask("confirm", message)?.accepted))
        }
        "dialog.openFile" | "dialog.saveFile" => {
            access.require("dialog.file")?;
            let open = method == "dialog.openFile";
            let title = format!(
                "{} · {}",
                access.session.snapshot.manifest.name,
                if open {
                    "选择要读取的文本文件"
                } else {
                    "导出文本文件"
                }
            );
            let dialog = rfd::AsyncFileDialog::new().set_title(title);
            let Some(file) = tauri::async_runtime::block_on(async {
                if open {
                    dialog.pick_file().await
                } else {
                    dialog.set_file_name("export.txt").save_file().await
                }
            }) else {
                return Ok(Value::Null);
            };
            access.check()?;
            let path = file.path();
            if open {
                let mut text = String::new();
                #[cfg(windows)]
                let file =
                    crate::plugins::package::open_entry(path, false).map_err(|_| "无法读取文件")?;
                #[cfg(target_os = "macos")]
                let file = std::fs::OpenOptions::new()
                    .read(true)
                    .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                    .open(path)
                    .map_err(|_| "无法读取文件")?;
                if !file
                    .metadata()
                    .is_ok_and(|info| info.is_file() && info.len() <= LIMIT)
                {
                    return Err("仅支持 400 KiB 以内的文本文件".into());
                }
                file.take(LIMIT + 1)
                    .read_to_string(&mut text)
                    .map_err(|_| "需要 UTF-8 文件")?;
                if text.len() > LIMIT as usize {
                    return Err("文件过大".into());
                }
                Ok(
                    json!({"name":path.file_name().unwrap_or_default().to_string_lossy(),"text":text}),
                )
            } else {
                let mut output = tempfile::NamedTempFile::new_in(path.parent().ok_or("路径无效")?)
                    .map_err(|_| "无法导出")?;
                output
                    .write_all(field(args, "text")?.as_bytes())
                    .map_err(|_| "写入失败")?;
                access.check()?;
                output.persist(path).map_err(|_| "无法保存")?;
                Ok(json!(true))
            }
        }
        #[cfg(windows)]
        "clipboard.read" | "clipboard.write" => Err("Windows 暂不支持插件剪贴板访问".into()),
        #[cfg(target_os = "macos")]
        "clipboard.read" | "clipboard.write" => {
            access.require(method)?;
            if access.gesture == 0 || (method == "clipboard.write" && access.gesture != 1) {
                return Err("请通过复制或粘贴操作访问剪贴板".into());
            }
            if method == "clipboard.read" && access.gesture != 2 && !ask("once", method)?.accepted {
                return Err("已取消剪贴板访问".into());
            }
            access.check()?;
            let error = "无法访问剪贴板";
            if method == "clipboard.write" {
                let mut child = Command::new("/usr/bin/pbcopy")
                    .stdin(Stdio::piped())
                    .spawn()
                    .map_err(|_| error)?;
                let written = child
                    .stdin
                    .take()
                    .ok_or(error)?
                    .write_all(field(args, "text")?.as_bytes());
                if !child.wait().map_err(|_| error)?.success() || written.is_err() {
                    return Err(error.into());
                }
                Ok(Value::Null)
            } else {
                let mut child = Command::new("/usr/bin/pbpaste")
                    .stdout(Stdio::piped())
                    .spawn()
                    .map_err(|_| error)?;
                let mut text = String::new();
                let read = child
                    .stdout
                    .take()
                    .ok_or(error)?
                    .take(LIMIT + 1)
                    .read_to_string(&mut text);
                if !child.wait().map_err(|_| error)?.success()
                    || read.is_err()
                    || text.len() > LIMIT as usize
                {
                    return Err(error.into());
                }
                Ok(json!(text))
            }
        }
        _ => Err("无法访问该系统能力".into()),
    }
}
