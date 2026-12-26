use async_trait::async_trait;
use blockcell_core::{Error, Result};
use ignore::WalkBuilder;
use regex::Regex;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use crate::tool_guard::{
    current_nested_tool_admission, standalone_path_admission, NestedToolAdmission,
};
use crate::{Tool, ToolContext, ToolSchema};

mod analysis;

const DEFAULT_MAX_RESULTS: usize = 200;
const MAX_RESULTS: usize = 2_000;
const MAX_OUTPUT_BYTES: usize = 256 * 1024;
const MAX_OUTPUT_CHARS: usize = 4_000;

pub struct GrepTool;

pub struct GlobTool;

fn required_string<'a>(params: &'a Value, name: &str) -> Result<&'a str> {
    params
        .get(name)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| Error::Validation(format!("Missing required parameter: {name}")))
}

fn max_results(params: &Value) -> usize {
    params
        .get("max_results")
        .and_then(Value::as_u64)
        .map(|value| value.clamp(1, MAX_RESULTS as u64) as usize)
        .unwrap_or(DEFAULT_MAX_RESULTS)
}

fn build_glob(pattern: Option<&str>) -> Result<Option<glob::Pattern>> {
    let Some(pattern) = pattern.filter(|value| !value.is_empty()) else {
        return Ok(None);
    };
    glob::Pattern::new(pattern)
        .map(Some)
        .map_err(|e| Error::Validation(format!("Invalid glob pattern: {e}")))
}

fn walk_builder(root: &Path) -> WalkBuilder {
    let mut builder = WalkBuilder::new(root);
    builder
        .standard_filters(true)
        .require_git(false)
        .hidden(false)
        .follow_links(false);
    builder
}

fn walker(root: &Path) -> ignore::Walk {
    walk_builder(root).build()
}

fn path_matches(root: &Path, path: &Path, pattern: Option<&glob::Pattern>) -> bool {
    pattern.is_none_or(|pattern| pattern.matches(&relative_path(root, path)))
}

fn relative_path(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

fn estimated_json_bytes(value: &Value) -> usize {
    serde_json::to_vec(value)
        .map(|bytes| bytes.len())
        .unwrap_or(0)
}

fn capped_grep_result(
    mut matches: Vec<Value>,
    total_matches: usize,
    search_path: &str,
) -> Result<Value> {
    loop {
        let omitted = total_matches.saturating_sub(matches.len());
        let match_count = matches.len();
        let mut result = json!({
            "search_path": search_path,
            "matches": matches.clone(),
            "count": match_count,
            "truncated": omitted > 0,
        });
        if omitted > 0 {
            result["note"] = json!(format!(
                "[truncated: {omitted} more matches; refine the pattern]"
            ));
        }
        let chars = serde_json::to_string(&result)
            .map(|serialized| serialized.chars().count())
            .unwrap_or(usize::MAX);
        if chars <= MAX_OUTPUT_CHARS {
            return Ok(result);
        }
        if matches.pop().is_none() {
            return Err(Error::Validation(
                "grep search path exceeds the output limit".into(),
            ));
        }
    }
}

fn admit_grep_path(admission: &NestedToolAdmission, path: &Path) -> Result<()> {
    let path = path.to_str().ok_or_else(|| {
        Error::PermissionDenied("grep cannot check the read policy of a non-UTF-8 path".into())
    })?;
    admission("grep", &json!({"path": path}))
}

pub(crate) fn grep_sync(
    root: PathBuf,
    params: Value,
    admission: NestedToolAdmission,
) -> Result<Value> {
    GrepTool.validate(&params)?;
    let root = root.canonicalize()?;
    let search_path = match params.get("path").and_then(Value::as_str) {
        Some(path) => root.join(path).canonicalize().map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                Error::Tool("GREP_PATH_NOT_FOUND: no search was run. Use list_dir to verify the directory, or glob to locate the file before retrying. Put wildcard filters in glob, not path.".into())
            } else {
                error.into()
            }
        })?,
        None => root.clone(),
    };
    if !search_path.starts_with(&root) {
        return Err(Error::PermissionDenied(
            "grep path must remain within the workspace".into(),
        ));
    }
    admit_grep_path(&admission, &search_path)?;
    let pattern = required_string(&params, "pattern")?;
    let regex = Regex::new(pattern)
        .map_err(|e| Error::Validation(format!("Invalid regular expression: {e}")))?;
    let file_glob = build_glob(params.get("glob").and_then(Value::as_str))?;
    let context = params
        .get("context")
        .and_then(Value::as_u64)
        .unwrap_or(0)
        .min(50) as usize;
    let result_limit = max_results(&params);
    let view = params["view"].as_str().unwrap_or("text");
    let mut analysis = analysis::Analysis::default();
    let analysis_limit = result_limit.min(64);
    let mut matches = Vec::new();
    let mut total_matches = 0usize;

    for entry in walker(&search_path) {
        let entry = match entry {
            Ok(entry) if entry.file_type().is_some_and(|kind| kind.is_file()) => entry,
            _ => continue,
        };
        if !path_matches(&root, entry.path(), file_glob.as_ref()) {
            continue;
        }
        let Ok(candidate) = entry.path().canonicalize() else {
            continue;
        };
        if !candidate.starts_with(&root) || admit_grep_path(&admission, &candidate).is_err() {
            continue;
        }
        // Skip huge files instead of slurping them into memory: grep output is
        // already capped, but the read itself was unbounded.
        const MAX_GREP_FILE_BYTES: u64 = 32 * 1024 * 1024;
        if std::fs::metadata(&candidate)
            .map(|metadata| metadata.len() > MAX_GREP_FILE_BYTES)
            .unwrap_or(false)
        {
            tracing::debug!(
                path = %entry.path().display(),
                "Skipping oversized file during grep"
            );
            continue;
        }
        let content = match std::fs::read_to_string(&candidate) {
            Ok(content) => content,
            Err(_) => continue,
        };
        if view != "text" {
            analysis.collect(
                view,
                &relative_path(&root, entry.path()),
                &content,
                &regex,
                analysis_limit,
            );
            continue;
        }
        let lines: Vec<&str> = content.lines().collect();
        for (index, line) in lines.iter().enumerate() {
            if !regex.is_match(line) {
                continue;
            }
            total_matches += 1;
            let before_start = index.saturating_sub(context);
            let after_end = (index + context + 1).min(lines.len());
            let item = json!({
                "path": relative_path(&root, entry.path()),
                "line_number": index + 1,
                "line": line,
                "before": lines[before_start..index],
                "after": lines[index + 1..after_end],
            });
            if matches.len() < result_limit && estimated_json_bytes(&item) <= MAX_OUTPUT_CHARS {
                matches.push(item);
            }
        }
    }

    if view != "text" {
        (matches, total_matches) = analysis.finish(analysis_limit);
    }
    capped_grep_result(matches, total_matches, &relative_path(&root, &search_path))
}

pub(crate) fn glob_sync(
    root: PathBuf,
    params: Value,
    admission: Option<NestedToolAdmission>,
) -> Result<Value> {
    let root = root.canonicalize()?;
    let scope = root
        .join(params["path"].as_str().unwrap_or("."))
        .canonicalize()?;
    if !scope.starts_with(&root) {
        return Err(Error::PermissionDenied(
            "glob path must remain within the workspace".into(),
        ));
    }
    let pattern = required_string(&params, "pattern")?;
    let file_glob = build_glob(Some(pattern))?;
    let result_limit = max_results(&params);
    if let Some(check) = admission.as_ref().filter(|_| params["inventory"] == true) {
        let check = check.clone();
        let workspace = root.clone();
        let mut builder = walk_builder(&scope);
        builder.sort_by_file_name(|left, right| left.cmp(right));
        builder.filter_entry(move |entry| {
            entry.file_type().is_some_and(|kind| kind.is_file() || kind.is_dir())
                && entry.path().canonicalize().is_ok_and(|candidate| {
                    candidate.starts_with(&workspace)
                        && candidate.to_str().is_some_and(|path| {
                            check("glob", &json!({"path":path})).is_ok()
                        })
                })
        });
        let mut paths = Vec::new();
        let mut output_bytes = 0usize;
        let mut truncated = false;
        for entry in builder.build() {
            let Ok(entry) = entry else {
                truncated = true;
                continue;
            };
            if entry.depth() == 0 || !path_matches(&scope, entry.path(), file_glob.as_ref()) {
                continue;
            }
            let mut path = relative_path(&root, entry.path());
            if entry.file_type().is_some_and(|kind| kind.is_dir()) {
                path.push('/');
            }
            let item = Value::String(path);
            output_bytes = output_bytes.saturating_add(estimated_json_bytes(&item) + 1);
            if paths.len() >= result_limit || output_bytes > MAX_OUTPUT_BYTES {
                truncated = true;
                break;
            }
            paths.push(item);
        }
        return Ok(json!({"paths": paths, "count": paths.len(), "truncated": truncated}));
    }
    let mut files = Vec::new();

    for entry in walker(&scope) {
        let entry = match entry {
            Ok(entry) if entry.file_type().is_some_and(|kind| kind.is_file()) => entry,
            _ => continue,
        };
        if !path_matches(&scope, entry.path(), file_glob.as_ref()) {
            continue;
        }
        if let Some(check) = &admission {
            let Ok(candidate) = entry.path().canonicalize() else {
                continue;
            };
            let Some(path) = candidate.to_str() else {
                continue;
            };
            if !candidate.starts_with(&root) || check("glob", &json!({"path":path})).is_err() {
                continue;
            }
        }
        let metadata = match entry.metadata() {
            Ok(metadata) => metadata,
            Err(_) => continue,
        };
        let modified_ms = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|duration| duration.as_millis() as u64)
            .unwrap_or(0);
        files.push(json!({
            "path": relative_path(&root, entry.path()),
            "modified_ms": modified_ms,
            "size": metadata.len(),
        }));
    }

    files.sort_by(|left, right| {
        right["modified_ms"]
            .as_u64()
            .cmp(&left["modified_ms"].as_u64())
            .then_with(|| left["path"].as_str().cmp(&right["path"].as_str()))
    });

    let total = files.len();
    let mut selected = Vec::new();
    let mut output_bytes = 0usize;
    for file in files {
        let item_bytes = estimated_json_bytes(&file);
        if selected.len() >= result_limit
            || output_bytes.saturating_add(item_bytes) > MAX_OUTPUT_BYTES
        {
            break;
        }
        output_bytes += item_bytes;
        selected.push(file);
    }
    let truncated = selected.len() < total;

    Ok(json!({
        "files": selected,
        "count": selected.len(),
        "truncated": truncated,
    }))
}

#[async_trait]
impl Tool for GrepTool {
    fn coding_exposure(&self) -> crate::base_packs::CodingExposure {
        crate::base_packs::CodingExposure::primary()
    }

    fn execution_environment(&self, _params: &Value) -> crate::ExecutionEnvironment {
        crate::ExecutionEnvironment::Local
    }

    fn idempotency(&self, _params: &Value) -> blockcell_core::Idempotency {
        blockcell_core::Idempotency::Safe
    }

    fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: "grep".to_string(),
            description: "Search file contents with regex. Use path only for a known workspace file or directory; omit it if unsure. glob filters workspace-relative filenames. context adds surrounding lines. Results report search_path and truncation.".to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "pattern": {"type": "string"},
                    "view": {"type":"string","enum":["text","symbols","impact"],"description":"Default text. symbols searches indexed declaration names by regex. impact groups lexical matches by likely role, not resolved types. Both return compact locations, at most 64."},
                    "path": {"type": "string", "minLength": 1},
                    "glob": {"type": "string"},
                    "context": {"type": "integer", "minimum": 0, "maximum": 50},
                    "max_results": {"type": "integer", "minimum": 1, "maximum": MAX_RESULTS}
                },
                "required": ["pattern"],
                "additionalProperties": false
            }),
        }
    }

    fn validate(&self, params: &Value) -> Result<()> {
        let properties = self.schema().parameters["properties"]
            .as_object()
            .unwrap()
            .clone();
        if let Some(unknown) = params
            .as_object()
            .and_then(|object| object.keys().find(|key| !properties.contains_key(*key)))
        {
            return Err(Error::Validation(format!("Unknown grep parameter: {unknown}; use path for a file/directory and glob for filename filtering")));
        }
        if params.get("path").is_some() {
            required_string(params, "path")?;
        }
        if params
            .get("view")
            .is_some_and(|view| !matches!(view.as_str(), Some("text" | "symbols" | "impact")))
        {
            return Err(Error::Validation(
                "grep view must be text, symbols or impact".into(),
            ));
        }
        let pattern = required_string(params, "pattern")?;
        Regex::new(pattern)
            .map(|_| ())
            .map_err(|e| Error::Validation(format!("Invalid regular expression: {e}")))?;
        build_glob(params.get("glob").and_then(Value::as_str))?;
        Ok(())
    }

    async fn execute(&self, ctx: ToolContext, params: Value) -> Result<Value> {
        let admission =
            current_nested_tool_admission().unwrap_or_else(|| standalone_path_admission(&ctx));
        blockcell_core::blocking::spawn_blocking(move || {
            grep_sync(ctx.workspace, params, admission)
        })
        .await
        .map_err(|e| Error::Tool(format!("grep worker failed: {e}")))?
    }
}

#[async_trait]
impl Tool for GlobTool {
    fn coding_exposure(&self) -> crate::base_packs::CodingExposure {
        crate::base_packs::CodingExposure::full()
    }

    fn execution_environment(&self, _params: &Value) -> crate::ExecutionEnvironment {
        crate::ExecutionEnvironment::Local
    }

    fn idempotency(&self, _params: &Value) -> blockcell_core::Idempotency {
        blockcell_core::Idempotency::Safe
    }

    fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: "glob".to_string(),
            description:
                "Find files by glob pattern. Respects .gitignore and returns newest files first."
                    .to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "pattern": {"type": "string", "description": "File glob such as **/*.rs"},
                    "max_results": {"type": "integer", "minimum": 1, "maximum": MAX_RESULTS}
                },
                "required": ["pattern"]
            }),
        }
    }

    fn validate(&self, params: &Value) -> Result<()> {
        let pattern = required_string(params, "pattern")?;
        build_glob(Some(pattern))?;
        Ok(())
    }

    async fn execute(&self, ctx: ToolContext, params: Value) -> Result<Value> {
        blockcell_core::blocking::spawn_blocking(move || glob_sync(ctx.workspace, params, None))
            .await
            .map_err(|e| Error::Tool(format!("glob worker failed: {e}")))?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Tool, ToolContext};
    use serde_json::json;
    use std::sync::Arc;
    use std::time::{Duration, SystemTime};
    use tempfile::tempdir;

    fn context(workspace: &std::path::Path) -> ToolContext {
        let mut config = blockcell_core::Config::default();
        config.security.path_access.enabled = true;
        config.security.path_access.policy_file = String::new();
        std::fs::write(
            workspace.join("path_access.json5"),
            json!({"builtin_protected_paths": false}).to_string(),
        )
        .unwrap();
        ToolContext {
            workspace: workspace.to_path_buf(),
            sandbox_writable_roots: None,
            base: workspace.to_path_buf(),
            builtin_skills_dir: None,
            active_skill_dir: None,
            session_key: "test-session".to_string(),
            channel: "cli".to_string(),
            account_id: None,
            sender_id: None,
            sender_role: None,
            chat_id: "test-chat".to_string(),
            config,
            permissions: crate::PermissionSet::new(),
            task_manager: None,
            memory_store: None,
            memory_file_store: None,
            ghost_memory_lifecycle: None,
            skill_file_store: None,
            session_search: None,
            outbound_tx: None,
            capability_registry: None,
            core_evolution: None,
            event_emitter: None,
            channel_contacts_file: None,
            channel_contacts: None,
            response_cache: None,
            tool_results: None,
            runtime_handle: None,
            agent_identity: None,
            skill_mutex: None,
            agent_type_registry: None,
            evolution_workflow_store: None,
        }
    }

    #[test]
    fn project_analysis_symbols_refresh_and_recheck_permissions() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("api.rs");
        std::fs::write(&path, "// fn save() {}\npub fn save() { private_body(); }").unwrap();
        let query = json!({"pattern":"^save$", "view":"symbols"});
        let search = |admission| grep_sync(dir.path().into(), query.clone(), admission).unwrap();
        let first = search(Arc::new(|_, _| Ok(())));
        assert_eq!(first["matches"][0]["name"], "save");
        assert_eq!(first["matches"][0]["line_number"], 2);
        assert!(!first.to_string().contains("private_body"));
        let denied = search(Arc::new(|_, args| {
            if args["path"].as_str().unwrap().ends_with("api.rs") {
                return Err(Error::PermissionDenied("blocked".into()));
            }
            Ok(())
        }));
        assert_eq!(denied["count"], 0);
        std::fs::write(&path, "// fn save() {}\npub fn load() { private_body(); }").unwrap();
        assert_eq!(search(Arc::new(|_, _| Ok(())))["count"], 0);
        std::fs::remove_file(path).unwrap();
        assert_eq!(search(Arc::new(|_, _| Ok(())))["count"], 0);
        assert!(GrepTool
            .validate(&json!({"pattern":"save","view":"bad"}))
            .is_err());
    }

    #[test]
    fn project_analysis_impact_preserves_rare_roles_under_limits() {
        let dir = tempdir().unwrap();
        for (path, text) in [
            ("calls.ts", "save();\n".repeat(60)),
            ("api.ts", "export function save() {}".into()),
            ("api.test.ts", "save();".into()),
            ("lib.ts", "import { save } from './api';".into()),
            ("ignored.ts", "save();".into()),
            (".gitignore", "ignored.ts".into()),
        ] {
            std::fs::write(dir.path().join(path), text).unwrap();
        }
        let result = grep_sync(
            dir.path().into(),
            json!({"pattern":r"\bsave\b", "view":"impact", "glob":"*.ts", "max_results":4}),
            Arc::new(|_, _| Ok(())),
        )
        .unwrap();
        let hits = result["matches"].as_array().unwrap();
        assert_eq!(hits.len(), 4);
        for role in ["definition", "test", "import", "call"] {
            assert!(hits.iter().any(|hit| hit["role"] == role), "{result}");
        }
        assert_eq!(result["truncated"], true);
        assert!(!result.to_string().contains("ignored.ts"));
        assert!(result.to_string().chars().count() <= MAX_OUTPUT_CHARS);
    }

    #[test]
    fn grep_bounds_escaped_path_metadata_without_matches() {
        let search_path = "\u{1}".repeat(MAX_OUTPUT_CHARS / 5);
        let error = capped_grep_result(Vec::new(), 0, &search_path).unwrap_err();
        assert!(matches!(error, Error::Validation(_)));
        assert!(error.to_string().chars().count() <= MAX_OUTPUT_CHARS);
    }

    #[tokio::test]
    async fn grep_registry_applies_standalone_policy_to_all_read_candidates() {
        let dir = tempdir().unwrap();
        let ctx = context(dir.path());
        let private = dir.path().join("private");
        std::fs::create_dir(&private).unwrap();
        std::fs::write(private.join("blocked.txt"), "needle blocked").unwrap();
        std::fs::write(dir.path().join("allowed.txt"), "needle allowed").unwrap();
        std::fs::write(
            dir.path().join("path_access.json5"),
            json!({
                "builtin_protected_paths": false,
                "rules": [{"name": "private", "action": "deny", "ops": ["read"], "paths": [private]}],
            })
            .to_string(),
        )
        .unwrap();
        let mut registry = crate::registry::ToolRegistry::new();
        registry.register(Arc::new(GrepTool));

        let result = registry
            .execute("grep", ctx.clone(), json!({"pattern": "^needle"}))
            .await
            .unwrap();
        assert_eq!(result["count"], 1, "{result}");
        assert_eq!(result["matches"][0]["path"], "allowed.txt");
        assert!(matches!(
            registry
                .execute(
                    "grep",
                    ctx,
                    json!({"pattern": "^needle", "path": "private/blocked.txt"})
                )
                .await,
            Err(Error::PermissionDenied(_))
        ));
    }

    #[tokio::test]
    async fn grep_path_limits_search_to_file_or_directory() {
        let dir = tempdir().unwrap();
        std::fs::create_dir(dir.path().join("src")).unwrap();
        std::fs::write(dir.path().join("src/main.rs"), "needle\n").unwrap();
        std::fs::write(dir.path().join("notes.txt"), "needle\n").unwrap();
        for path in [dir.path().join("src/main.rs"), PathBuf::from("src")] {
            let result = GrepTool
                .execute(context(dir.path()), json!({"pattern":"needle","path":path}))
                .await
                .unwrap();
            assert_eq!(result["count"], 1);
            assert_eq!(result["matches"][0]["path"], "src/main.rs");
            assert!(result.get("search_path").is_some());
        }
        let missing = GrepTool
            .execute(
                context(dir.path()),
                json!({"pattern":"needle","path":"missing"})
            )
            .await
            .unwrap_err()
            .to_string();
        assert!(missing.contains("GREP_PATH_NOT_FOUND") && missing.contains("list_dir"));
        assert!(!missing.contains("notes.txt"));
        let outside = tempdir().unwrap();
        assert!(GrepTool
            .execute(
                context(dir.path()),
                json!({"pattern":"needle","path":outside.path()})
            )
            .await
            .is_err());
    }

    #[tokio::test]
    async fn scoped_grep_includes_scope_in_output_limit() {
        let dir = tempdir().unwrap();
        let scope = "a".repeat(180);
        std::fs::create_dir(dir.path().join(&scope)).unwrap();
        for length in (3400..3900).step_by(20) {
            std::fs::write(
                dir.path().join(&scope).join("match.txt"),
                "x".repeat(length),
            )
            .unwrap();
            let result = GrepTool
                .execute(context(dir.path()), json!({"pattern":"x","path":scope}))
                .await
                .unwrap();
            assert!(serde_json::to_string(&result).unwrap().chars().count() <= MAX_OUTPUT_CHARS);
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn scoped_grep_rejects_symlink_escape() {
        let dir = tempdir().unwrap();
        let outside = tempdir().unwrap();
        std::fs::write(outside.path().join("secret.txt"), "needle").unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.path().join("escape")).unwrap();
        assert!(GrepTool
            .execute(
                context(dir.path()),
                json!({"pattern":"needle","path":"escape"})
            )
            .await
            .is_err());
        let result = GrepTool
            .execute(context(dir.path()), json!({"pattern":"needle","path":"."}))
            .await
            .unwrap();
        assert_eq!(result["count"], 0);
    }

    #[test]
    fn grep_rejects_unknown_or_invalid_scope_parameters() {
        assert!(GrepTool
            .validate(&json!({"pattern":"x","paths":["src"]}))
            .is_err());
        assert!(GrepTool
            .validate(&json!({"pattern":"x","path":42}))
            .is_err());
    }

    #[tokio::test]
    async fn grep_respects_gitignore_and_reports_line_context() {
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join(".gitignore"), "ignored.rs\n").unwrap();
        std::fs::write(
            dir.path().join("main.rs"),
            "before\nfn target_symbol() {}\nafter\n",
        )
        .unwrap();
        std::fs::write(dir.path().join("ignored.rs"), "fn target_symbol() {}\n").unwrap();

        let result = GrepTool
            .execute(
                context(dir.path()),
                json!({"pattern": "target_symbol", "context": 1}),
            )
            .await
            .unwrap();

        let matches = result["matches"].as_array().unwrap();
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0]["path"], "main.rs");
        assert_eq!(matches[0]["line_number"], 2);
        assert_eq!(matches[0]["before"][0], "before");
        assert_eq!(matches[0]["after"][0], "after");
    }

    #[tokio::test]
    async fn grep_filters_paths_with_glob_and_truncates_output() {
        let dir = tempdir().unwrap();
        std::fs::create_dir(dir.path().join("src")).unwrap();
        std::fs::write(dir.path().join("src/lib.rs"), "needle\nneedle\n").unwrap();
        std::fs::write(dir.path().join("notes.txt"), "needle\n").unwrap();

        let result = GrepTool
            .execute(
                context(dir.path()),
                json!({"pattern": "needle", "glob": "src/**/*.rs", "max_results": 1}),
            )
            .await
            .unwrap();

        assert_eq!(result["matches"].as_array().unwrap().len(), 1);
        assert_eq!(result["matches"][0]["path"], "src/lib.rs");
        assert_eq!(result["truncated"], true);
        assert_eq!(
            result["note"],
            "[truncated: 1 more matches; refine the pattern]"
        );
        assert!(serde_json::to_string(&result).unwrap().chars().count() <= MAX_OUTPUT_CHARS);
    }

    #[tokio::test]
    async fn glob_returns_newest_files_first_and_respects_gitignore() {
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join(".gitignore"), "ignored.rs\n").unwrap();
        let old = dir.path().join("old.rs");
        let new = dir.path().join("new.rs");
        std::fs::write(&old, "old").unwrap();
        std::thread::sleep(Duration::from_millis(20));
        std::fs::write(&new, "new").unwrap();
        std::fs::write(dir.path().join("ignored.rs"), "ignored").unwrap();

        let result = GlobTool
            .execute(context(dir.path()), json!({"pattern": "**/*.rs"}))
            .await
            .unwrap();

        let files = result["files"].as_array().unwrap();
        assert_eq!(files.len(), 2);
        assert_eq!(files[0]["path"], "new.rs");
        assert_eq!(files[1]["path"], "old.rs");
        assert!(
            files[0]["modified_ms"].as_u64().unwrap()
                >= SystemTime::UNIX_EPOCH.elapsed().unwrap().as_millis() as u64 - 60_000
        );
    }

    #[test]
    fn fork_inventory_respects_ignore_rules_and_reports_truncation() {
        let dir = tempdir().unwrap();
        std::fs::write(dir.path().join(".gitignore"), "a.txt\n").unwrap();
        for name in ["a.txt", "b.txt", "c.txt"] {
            std::fs::write(dir.path().join(name), "data").unwrap();
        }
        let result = glob_sync(
            dir.path().to_path_buf(),
            json!({"pattern":"**/*.txt", "inventory": true, "max_results": 1}),
            Some(Arc::new(|_, _| Ok(()))),
        )
        .unwrap();
        assert_eq!(result, json!({"paths":["b.txt"], "count":1, "truncated":true}));
    }

    #[test]
    fn search_schemas_expose_expected_parameters() {
        let grep = GrepTool.schema();
        let glob = GlobTool.schema();
        assert_eq!(grep.name, "grep");
        assert!(grep.parameters["properties"].get("context").is_some());
        assert!(grep.parameters["properties"].get("glob").is_some());
        assert_eq!(glob.name, "glob");
        assert!(glob.parameters["properties"].get("pattern").is_some());
        let _tools: Vec<Arc<dyn Tool>> = vec![Arc::new(GrepTool), Arc::new(GlobTool)];
    }
}
