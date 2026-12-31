const PARSER: &str = concat!(
    "/*\n",
    include_str!("../../../node_modules/@babel/parser/LICENSE"),
    "\n*/\nvar exports = {};\n",
    include_str!("../../../node_modules/@babel/parser/lib/index.js"),
    "\n",
    include_str!("syntax.js")
);

#[cfg(target_os = "macos")]
extern "C" {
    fn plugin_check_module(
        parser: *const u8,
        parser_len: usize,
        source: *const u8,
        len: usize,
        line: *mut i32,
        column: *mut i32,
    ) -> i32;
}

pub(super) fn compatible(source: &str) -> bool {
    check(source).is_ok()
}

pub(super) fn check(source: &str) -> Result<(), String> {
    use sha2::{Digest, Sha256};
    use std::sync::Mutex;
    if source.len() > 1024 * 1024 {
        return Err("main.js 不能超过 1 MiB".into());
    }
    static CACHE: Mutex<Vec<([u8; 32], Result<(), String>)>> = Mutex::new(Vec::new());
    let digest: [u8; 32] = Sha256::digest(source.as_bytes()).into();
    if let Ok(cache) = CACHE.lock() {
        if let Some((_, result)) = cache.iter().find(|(key, _)| key == &digest) {
            return result.clone();
        }
    }
    let (status, line, column) = parse(source)?;
    let result = match status {
        0 => Ok(()),
        1 => Err(format!("main.js:{line}:{column} JavaScript 模块语法错误")),
        2 => Err(format!(
            "main.js:{line}:{column} 请将依赖打包到单个文件，不支持导入或跨文件转出"
        )),
        3 => Err(format!(
            "main.js:{line}:{column} 缺少入口 export function activate(ctx)"
        )),
        _ => return Err("无法解析 main.js，请检查文件复杂度或重试".into()),
    };
    let Ok(mut cache) = CACHE.lock() else {
        return result;
    };
    if cache.len() >= 128 {
        let _ = cache.remove(0);
    }
    cache.push((digest, result.clone()));
    result
}

#[cfg(target_os = "macos")]
fn parse(source: &str) -> Result<(i32, i32, i32), String> {
    let (mut line, mut column) = (1, 1);
    let status = unsafe {
        plugin_check_module(
            PARSER.as_ptr(),
            PARSER.len(),
            source.as_ptr(),
            source.len(),
            &mut line,
            &mut column,
        )
    };
    Ok((status, line, column))
}

#[cfg(windows)]
static APP: std::sync::OnceLock<tauri::AppHandle> = std::sync::OnceLock::new();

#[cfg(windows)]
pub(crate) fn initialize(app: &tauri::AppHandle) {
    let _ = APP.set(app.clone());
}

#[cfg(windows)]
fn parse(source: &str) -> Result<(i32, i32, i32), String> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    use tauri::Manager;
    let window = APP
        .get()
        .and_then(|app| app.get_webview_window("main"))
        .ok_or("插件解析器未就绪")?;
    let (sender, receiver) = std::sync::mpsc::channel();
    let data = STANDARD.encode(source);
    let script = format!("(() => {{\n{PARSER}\nreturn validatePlugin(new TextDecoder().decode(Uint8Array.from(atob('{data}'), char => char.charCodeAt(0))));\n}})()");
    window
        .eval_with_callback(script, move |result| {
            let _ = sender.send(result);
        })
        .map_err(|_| "无法调用插件解析器")?;
    let result = receiver
        .recv_timeout(std::time::Duration::from_secs(4))
        .map_err(|_| "插件语法校验超时")?;
    serde_json::from_str(&result).map_err(|_| "插件解析器返回异常".into())
}

#[cfg(test)]
mod tests {
    use super::check;

    #[cfg(windows)]
    #[test]
    fn missing_webview_never_approves_or_executes_source() {
        assert!(check("export function activate(ctx) {}")
            .unwrap_err()
            .contains("未就绪"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn checks_modules_without_running_or_echoing_source() {
        check("throw Error(); export async function activate(ctx) {}").unwrap();
        let error = check("export function activate() {\n const secret = ;\n}").unwrap_err();
        assert!(error.starts_with("main.js:2:"), "{error}");
        assert!(!error.contains("secret"));
        for invalid in [
            "// export function activate(){}",
            "export function activate(){}; import './other.js'",
            "export function activate(){return import('other')}",
            "export function activate(){}; export * from './other.js'",
            "export function activate(){}; export function activate(){}",
        ] {
            assert!(check(invalid).is_err(), "{invalid}");
        }
    }
}
