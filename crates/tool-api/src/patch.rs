use blockcell_core::{Error, Result};
use serde_json::{json, Value};
use std::iter::Peekable;
use std::str::Lines;

pub const USAGE: &str = concat!(
    "Apply one text patch to 1–10 project-relative files. Read existing files first. Example patch:\n",
    "*** Begin Patch\n*** Update File: src/a.rs\n@@\n fn main() {\n-    old();\n+    new();\n }\n*** Add File: note.txt\n+hello\n*** End Patch\n",
    "One header per file. Repeat @@ for separate edits. Prefix every whole line: space for unchanged context, - to remove, + to add (including blank lines). Match exactly once with indentation. Anchor insertions with context."
);

fn invalid(reason: &str) -> Error {
    Error::Validation(format!("Invalid patch: {reason}. No changes applied."))
}

fn hunk(lines: &mut Peekable<Lines<'_>>) -> Result<Value> {
    let mut before = String::new();
    let mut after = String::new();
    while let Some(&line) = lines.peek() {
        if line.starts_with("*** ") || line.starts_with("@@") || line.is_empty() {
            break;
        }
        let Some(text) = line.strip_prefix([' ', '-', '+']) else {
            return Err(invalid("prefix each hunk line with space, - or +"));
        };
        if !line.starts_with('+') {
            before.push_str(text);
            before.push('\n');
        }
        if !line.starts_with('-') {
            after.push_str(text);
            after.push('\n');
        }
        lines.next();
    }
    if before.is_empty() {
        return Err(invalid(
            "each @@ needs existing lines; anchor insertions with space-prefixed context",
        ));
    }
    Ok(json!({"old_text":before,"new_text":after,"whole_lines":true}))
}

fn update(path: &str, lines: &mut Peekable<Lines<'_>>) -> Result<Value> {
    if let Some(target) = lines
        .peek()
        .and_then(|line| line.strip_prefix("*** Move to: "))
    {
        lines.next();
        return Ok(json!({"path":path,"move_to":target.trim()}));
    }
    let mut edits = Vec::new();
    while lines
        .next_if(|line| *line == "@@" || line.starts_with("@@ "))
        .is_some()
    {
        edits.push(hunk(lines)?);
        while lines.next_if(|line| line.is_empty()).is_some() {}
    }
    if !edits
        .last()
        .is_some_and(|edit| edit["old_text"] != edit["new_text"])
    {
        return Err(invalid("expected a final @@ with an actual change"));
    }
    Ok(json!({"path":path,"edits":edits}))
}

pub fn decode(args: &Value) -> Result<Option<Value>> {
    let Some(patch) = args.get("patch").or_else(|| args.get("input")) else {
        return Ok(None);
    };
    let text = patch
        .as_str()
        .filter(|_| args.as_object().is_some_and(|obj| obj.len() == 1))
        .ok_or_else(|| invalid("supply only the patch string"))?;
    if text.contains('\0') || text.len() > 24 * 1024 * 1024 {
        return Err(invalid("expected UTF-8 text up to 24 MiB without NUL"));
    }
    let mut body = text.trim().lines();
    if body.next() != Some("*** Begin Patch") || body.next_back() != Some("*** End Patch") {
        return Err(invalid(
            "wrap the patch in *** Begin Patch and *** End Patch on separate lines",
        ));
    }
    let mut lines = body.peekable();
    let mut files = Vec::new();
    while let Some(header) = lines.next() {
        if header.is_empty() {
            continue;
        }
        if files.len() == 10 {
            return Err(invalid("at most 10 files per patch"));
        }
        let file = if let Some(path) = header.strip_prefix("*** Update File: ") {
            update(path.trim(), &mut lines)?
        } else if let Some(path) = header.strip_prefix("*** Add File: ") {
            let mut content = String::new();
            while let Some(line) = lines.next_if(|line| line.starts_with('+')) {
                content.push_str(&line[1..]);
                content.push('\n');
            }
            if content.is_empty() {
                return Err(invalid("prefix every new file line with +"));
            }
            json!({"path":path.trim(),"content":content})
        } else if let Some(path) = header.strip_prefix("*** Delete File: ") {
            json!({"path":path.trim(),"delete":true})
        } else {
            return Err(invalid(
                "expected a *** file header or @@ for another change in this file",
            ));
        };
        files.push(file);
    }
    if files.is_empty() {
        return Err(invalid("include at least one file"));
    }
    Ok(Some(json!({"files":files})))
}
