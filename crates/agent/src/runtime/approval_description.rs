use serde_json::{json, Value};

pub(super) fn describe(tool: &str, args: &Value, environment: &str) -> Value {
    let operation = match tool {
        "shell" | "shell_run" | "exec" => "script",
        "exec_local" | "exec_skill_script" => "skill",
        "read_file" | "list_dir" => "read",
        "write_file" => "write",
        "edit_file" | "apply_patch" => "edit",
        "file_ops" if args["action"] == "delete" => "delete",
        "web_fetch" | "http_request" => "network",
        name if name.starts_with("mcp_")
            || blockcell_tool_api::mcp::McpToolTarget::parse(name).is_some() => "mcp",
        _ => "other",
    };
    let mut description = json!({"operation": operation, "environment": environment,
        "sandbox_policy": args["sandbox_policy"].as_str()});
    if tool == "apply_patch" {
        description["files"] = json!(args["files"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|file| json!({
                "path":file["path"],"move_to":file["move_to"],"delete":file["delete"] == true
            }))
            .collect::<Vec<_>>());
    }
    if operation == "script" {
        if let Some(command) = args["command"].as_str() {
            let program = match command.split_whitespace().next() {
                Some("node" | "nodejs") => "Node.js",
                Some("python" | "python3") => "Python",
                Some("npm") => "npm",
                _ => "Shell",
            };
            description["program"] = json!(program);
            description["command"] = json!(command);
        }
        if args["verification"]["kind"] == "test" {
            description["test_target"] = json!(args["verification"]["target"].as_str());
        }
    }
    description
}

#[test]
fn approval_description_separates_declared_target_from_execution_scope() {
    let description = describe(
        "shell",
        &json!({"command":"node -e 'check()'", "content":"private",
        "verification":{"kind":"test","target":"page.html"},"sandbox_policy":"full-access"}),
        "native",
    );
    assert_eq!(description["program"], "Node.js");
    assert_eq!(description["test_target"], "page.html");
    assert_eq!(description["sandbox_policy"], "full-access");
    assert!(description.get("content").is_none());
}
