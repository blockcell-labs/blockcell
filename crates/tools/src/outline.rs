use regex::Regex;
use serde_json::{json, Value};
use std::{path::Path, sync::LazyLock};

static DECLARATION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
    r"^\s*(?:(?:pub(?:\([^)]*\))?|export|default|async|unsafe|abstract|declare|public|private|protected|static|readonly|final|sealed|extern|const)\s+)*(?P<kind>fn|struct|trait|enum|impl|mod|type|const|static|class|interface|function|def|func|let|var|record|namespace)\s+(?:<[^>]+>\s+)?(?:\([^)]*\)\s+)?(?P<name>[\p{XID_Start}_$][\p{XID_Continue}$]*)"
).expect("declaration pattern")
});

pub(crate) fn javascript(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|ext| ext.to_str()),
        Some("ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs")
    )
}

pub(crate) fn declaration(line: &str, js: bool) -> Option<(&str, &str)> {
    if line.len() > 8192 {
        return None;
    }
    let captures = DECLARATION.captures(line)?;
    let kind = captures.name("kind")?.as_str();
    (js || !matches!(kind, "let" | "var")).then_some((kind, captures.name("name")?.as_str()))
}

pub(crate) fn outline(path: &Path, text: &str, query: Option<&str>) -> Value {
    let query = query.unwrap_or_default().to_lowercase();
    let mut symbols = Vec::new();
    let mut truncated = false;
    let js = javascript(path);
    for (index, line) in text.lines().enumerate() {
        let Some((kind, name)) = declaration(line, js) else {
            continue;
        };
        if !name.to_lowercase().contains(&query) {
            continue;
        }
        if symbols.len() == 120 {
            truncated = true;
            break;
        }
        symbols.push(
            json!({"kind":kind,"name":name.chars().take(128).collect::<String>(),"line":index+1}),
        );
    }
    json!({"path":path,"symbols":symbols,"truncated":truncated,"source":"lexical","total_lines":text.lines().count()})
}
