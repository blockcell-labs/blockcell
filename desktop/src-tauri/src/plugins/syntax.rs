const PARSER: &str = concat!(
    "/*\n",
    include_str!("../../../node_modules/@babel/parser/LICENSE"),
    "\n*/\nvar exports = {};\n",
    include_str!("../../../node_modules/@babel/parser/lib/index.js"),
    "\n",
    include_str!("syntax.js")
);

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
    use sha2::{Digest, Sha256};
    use std::sync::Mutex;
    static CACHE: Mutex<Vec<([u8; 32], bool)>> = Mutex::new(Vec::new());
    let digest: [u8; 32] = Sha256::digest(source.as_bytes()).into();
    let Ok(mut cache) = CACHE.lock() else {
        return false;
    };
    if let Some((_, valid)) = cache.iter().find(|(key, _)| key == &digest) {
        return *valid;
    }
    let valid = check(source).is_ok();
    if cache.len() >= 128 {
        cache.remove(0);
    }
    cache.push((digest, valid));
    valid
}

pub(super) fn check(source: &str) -> Result<(), String> {
    if source.len() > 1024 * 1024 {
        return Err("main.js 不能超过 1 MiB".into());
    }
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
    let reason = match status {
        0 => return Ok(()),
        1 => "JavaScript 模块语法错误",
        2 => "请将依赖打包到单个文件，不支持导入或跨文件转出",
        3 => "缺少入口 export function activate(ctx)",
        _ => return Err("无法解析 main.js，请检查文件复杂度或重试".into()),
    };
    Err(format!("main.js:{line}:{column} {reason}"))
}

#[cfg(test)]
mod tests {
    use super::check;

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
