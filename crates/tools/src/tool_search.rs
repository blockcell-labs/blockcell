use async_trait::async_trait;
use blockcell_core::{Error, Result};
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap};
use std::sync::Mutex;

use crate::{Tool, ToolContext, ToolSchema};

pub use blockcell_tool_api::ToolSearchEntry;

const MAX_SESSIONS: usize = 256;
const SESSION_TTL: std::time::Duration = std::time::Duration::from_secs(3600);

struct SearchSession {
    touched: std::time::Instant,
    catalog: Vec<ToolSearchEntry>,
    activated: BTreeSet<String>,
}

#[derive(Default)]
pub struct ToolSearchTool {
    state: Mutex<HashMap<String, SearchSession>>,
}

impl ToolSearchTool {
    fn update(&self, key: &str, change: impl FnOnce(&mut SearchSession)) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        let now = std::time::Instant::now();
        state.retain(|_, session| now.duration_since(session.touched) < SESSION_TTL);
        if state.len() >= MAX_SESSIONS && !state.contains_key(key) {
            if let Some(oldest) = state
                .iter()
                .min_by_key(|(_, entry)| entry.touched)
                .map(|(key, _)| key.clone())
            {
                state.remove(&oldest);
            }
        }
        let session = state
            .entry(key.to_owned())
            .or_insert_with(|| SearchSession {
                touched: now,
                catalog: Vec::new(),
                activated: BTreeSet::new(),
            });
        session.touched = now;
        change(session);
    }

    pub fn set_catalog(&self, session_key: &str, entries: Vec<ToolSearchEntry>) {
        self.update(session_key, |session| {
            session
                .activated
                .retain(|name| entries.iter().any(|entry| &entry.name == name));
            session.catalog = entries;
        });
    }

    pub fn activate_schema(&self, session_key: &str, name: &str) {
        self.update(session_key, |session| {
            session.activated.insert(name.to_owned());
        });
    }

    pub fn activated_schemas(&self, session_key: &str) -> Vec<String> {
        self.state
            .lock()
            .ok()
            .and_then(|state| {
                state
                    .get(session_key)
                    .filter(|session| session.touched.elapsed() < SESSION_TTL)
                    .map(|session| session.activated.iter().cloned().collect())
            })
            .unwrap_or_default()
    }
}

#[async_trait]
impl Tool for ToolSearchTool {
    fn coding_exposure(&self) -> crate::base_packs::CodingExposure {
        crate::base_packs::CodingExposure::primary()
    }

    fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: "tool_search".to_string(),
            description: "Discover authorized tools by exact name or Chinese/English task description. Search before declaring an unexposed capability unavailable. Results reveal schemas, never grant permissions. If no match, inspect the bounded catalog summary; stop after one reformulation. Never search to bypass a policy/user denial.".to_string(),
            parameters: json!({
                "type": "object",
                "properties": {"query": {"type": "string"}},
                "required": ["query"]
            }),
        }
    }

    fn validate(&self, params: &Value) -> Result<()> {
        if params.get("query").and_then(Value::as_str).is_none() {
            return Err(Error::Validation(
                "Missing required parameter: query".to_string(),
            ));
        }
        Ok(())
    }

    async fn execute(&self, ctx: ToolContext, params: Value) -> Result<Value> {
        let query = params["query"].as_str().unwrap().trim().to_lowercase();
        let state = self
            .state
            .lock()
            .map_err(|_| Error::Tool("Tool search catalog is unavailable".to_string()))?;
        Ok(search_catalog(
            state
                .get(&ctx.session_key)
                .filter(|session| session.touched.elapsed() < SESSION_TTL)
                .map(|session| session.catalog.as_slice())
                .unwrap_or_default(),
            &query,
        ))
    }
}

const MAX_SEARCH_RESULTS: usize = 10;

// Small task vocabulary for cross-language authoring compatibility, not intent
// routing rules. Only retrieval scores are affected; the catalog is unchanged.
const TERM_ALIASES: &[(&str, &str)] = &[
    ("读取", "read"),
    ("写入", "write"),
    ("文件", "file"),
    ("搜索", "search"),
    ("网页", "web"),
    ("网站", "web"),
    ("图片", "image"),
    ("图表", "chart"),
    ("邮件", "email"),
    ("视频", "video"),
    ("音频", "audio"),
    ("转录", "transcribe"),
    ("文本", "text"),
    ("数据", "data"),
    ("分析", "analyze"),
    ("日程", "schedule"),
    ("日历", "calendar"),
    ("任务", "task"),
    ("取消", "cancel"),
    ("后台", "background"),
    ("委派", "delegate"),
    ("子代理", "subagent"),
    ("记忆", "memory"),
    ("长期", "durable"),
    ("表格", "xlsx"),
    ("文档", "office"),
    ("提醒", "reminder"),
    ("目录", "directory"),
    ("浏览", "browse"),
];

fn is_chinese(ch: char) -> bool {
    matches!(ch, '\u{3400}'..='\u{4dbf}' | '\u{4e00}'..='\u{9fff}')
}

/// Latin words and Chinese bigrams avoid requiring an external tokenizer/model.
fn lexical_terms(text: &str) -> BTreeSet<String> {
    let text = text.to_lowercase();
    let mut terms = BTreeSet::new();
    let mut latin = String::new();
    let mut chinese = Vec::new();
    let flush = |latin: &mut String, chinese: &mut Vec<char>, terms: &mut BTreeSet<String>| {
        if !latin.is_empty() {
            let word = std::mem::take(latin);
            if !matches!(
                word.as_str(),
                "a" | "an" | "the" | "to" | "of" | "in" | "and" | "for" | "into" | "please"
            ) {
                terms.insert(word);
            }
        }
        if chinese.len() == 1 {
            terms.insert(chinese[0].to_string());
        } else {
            for pair in chinese.windows(2) {
                terms.insert(pair.iter().collect());
            }
        }
        chinese.clear();
    };
    for ch in text.chars() {
        if is_chinese(ch) {
            if !latin.is_empty() {
                flush(&mut latin, &mut chinese, &mut terms);
            }
            chinese.push(ch);
        } else if ch.is_ascii_alphanumeric() {
            if !chinese.is_empty() {
                flush(&mut latin, &mut chinese, &mut terms);
            }
            latin.push(ch);
        } else {
            flush(&mut latin, &mut chinese, &mut terms);
        }
    }
    flush(&mut latin, &mut chinese, &mut terms);
    terms
}

fn query_terms(query: &str) -> BTreeSet<String> {
    let mut terms = lexical_terms(query);
    for &(chinese, english) in TERM_ALIASES {
        if query.contains(chinese) {
            terms.insert(english.into());
        }
        if terms.contains(english) {
            terms.extend(lexical_terms(chinese));
        }
    }
    terms
}

/// Deterministic for a fixed query/catalog. Scores are lexical ranking weights,
/// not confidence values and must not be interpreted as measured recall.
pub fn search_entries(entries: &[ToolSearchEntry], query: &str) -> Vec<Value> {
    let query = query.trim().to_lowercase();
    let terms = query_terms(&query);
    let mut ranked: Vec<_> = entries
        .iter()
        .filter_map(|entry| {
            let name = entry.name.to_lowercase();
            let names = lexical_terms(&name);
            let description = lexical_terms(&entry.description);
            let score = if query.is_empty() {
                1
            } else if name == query {
                100_000
            } else {
                let name_hits = terms.intersection(&names).count();
                let description_hits = terms.intersection(&description).count();
                let prefix = usize::from(name.starts_with(&query));
                prefix * 10_000 + name_hits * 100 + description_hits * 30
            };
            (score > 0).then_some((score, entry))
        })
        .collect();
    ranked.sort_by(|(a_score, a), (b_score, b)| {
        b_score
            .cmp(a_score)
            .then_with(|| a.name.cmp(&b.name))
            .then_with(|| a.description.cmp(&b.description))
    });
    let mut seen = BTreeSet::new();
    ranked
        .into_iter()
        .filter(|(_, entry)| seen.insert(entry.name.as_str()))
        .take(MAX_SEARCH_RESULTS)
        .map(|(_, entry)| json!({"name": entry.name, "description": entry.description}))
        .collect()
}

/// Structured search result; only `matches` are eligible for schema promotion.
pub fn search_catalog(entries: &[ToolSearchEntry], query: &str) -> Value {
    let query = query.trim().to_lowercase();
    let matches = search_entries(entries, &query);
    if !matches.is_empty() {
        return json!({"query": query, "matches": matches, "strategy": "lexical", "status": "matched"});
    }

    // One bounded recovery surface, not a second source of authorization. Keep
    // fallback outside `matches`: runtime may promote only actual matches.
    let mut catalog: Vec<_> = entries.iter().collect();
    catalog.sort_by(|a, b| {
        a.name
            .cmp(&b.name)
            .then_with(|| a.description.cmp(&b.description))
    });
    catalog.dedup_by(|a, b| a.name == b.name);
    let catalog_size = catalog.len();
    let mut remaining_chars = 1_200;
    let mut summary = Vec::new();
    for entry in catalog {
        if summary.len() >= MAX_SEARCH_RESULTS {
            break;
        }
        let name_chars = entry.name.chars().count();
        if name_chars > remaining_chars {
            continue;
        }
        remaining_chars -= name_chars;
        let description: String = entry
            .description
            .chars()
            .take(96.min(remaining_chars))
            .collect();
        remaining_chars -= description.chars().count();
        summary.push(json!({"name": entry.name, "description": description}));
    }
    json!({
        "query": query,
        "matches": [],
        "strategy": "lexical",
        "status": "empty",
        "recovery": {
            "kind": "catalog_summary",
            "catalog_summary": summary,
            "omitted_count": catalog_size.saturating_sub(summary.len()),
            "max_reformulations": 1,
            "hint": "No lexical match. Use an exact listed name or reformulate once; if still unavailable, explain the limitation or ask for clarification. Do not retry or bypass policy/user denials."
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, description: &str) -> ToolSearchEntry {
        ToolSearchEntry {
            name: name.into(),
            description: description.into(),
        }
    }

    #[test]
    fn discovery_guidance_does_not_assume_catalog_contents() {
        let description = ToolSearchTool::default().schema().description;
        assert!(description.contains("exact name or Chinese/English task description"));
        assert!(description.contains("never grant permissions"));
        assert!(description.contains("one reformulation"));
        for name in [
            "data_process",
            "office_write",
            "memory_manage",
            "list_tasks",
            "cancel_task",
            "agent",
        ] {
            assert!(
                !description.contains(name),
                "unexpected recommendation: {name}"
            );
        }
    }

    #[test]
    fn search_ranks_multiword_english_by_relevance() {
        let entries = vec![
            entry("audio_transcribe", "Transcribe audio recordings into text"),
            entry("text_read", "Read text files"),
            entry("video_process", "Process video files"),
        ];
        let matches = search_entries(&entries, "transcribe audio into text");
        assert_eq!(matches[0]["name"], "audio_transcribe");
    }

    #[test]
    fn search_finds_chinese_requests_against_english_descriptions() {
        let entries = vec![
            entry("read_file", "Read a text file"),
            entry("web_search", "Search the web"),
        ];
        let matches = search_entries(&entries, "读取文件");
        assert_eq!(
            matches.first().map(|m| m["name"].as_str()),
            Some(Some("read_file"))
        );
    }

    #[test]
    fn search_matches_chinese_description_without_whole_query_substring() {
        let entries = vec![
            entry("quote", "查询股票行情和股价"),
            entry("calendar", "管理日历事件"),
        ];
        let matches = search_entries(&entries, "帮我查询今天股票的股价");
        assert_eq!(
            matches.first().map(|m| m["name"].as_str()),
            Some(Some("quote"))
        );
    }

    #[test]
    fn search_caps_after_ranking_and_is_catalog_order_independent() {
        let mut entries: Vec<_> = (0..20)
            .map(|i| entry(&format!("a{i:02}"), "Find video files"))
            .collect();
        entries.push(entry("video_process", "Process videos"));
        let forward = search_entries(&entries, "video_process");
        entries.reverse();
        assert_eq!(forward, search_entries(&entries, "video_process"));
        assert_eq!(forward[0]["name"], "video_process");
        let forward = search_entries(&entries, "");
        entries.reverse();
        assert_eq!(forward, search_entries(&entries, ""));
        assert_eq!(forward.len(), 10);
    }

    #[test]
    fn empty_search_returns_bounded_authorized_summary_not_matches() {
        let entries: Vec<_> = (0..30)
            .map(|i| entry(&format!("tool_{i:02}"), &"描述".repeat(200)))
            .collect();
        let result = search_catalog(&entries, "unfindable");
        assert_eq!(result["matches"], json!([]));
        let recovery = &result["recovery"];
        assert_eq!(recovery["kind"], "catalog_summary");
        let summary = recovery["catalog_summary"]
            .as_array()
            .expect("bounded summary");
        assert!(!summary.is_empty());
        assert!(summary.len() <= 10);
        let chars: usize = summary
            .iter()
            .map(|v| {
                v["name"].as_str().unwrap().chars().count()
                    + v["description"].as_str().unwrap().chars().count()
            })
            .sum();
        assert!(chars <= 1200);
        assert!(recovery["omitted_count"].as_u64().unwrap() > 0);
        for v in summary {
            assert!(entries
                .iter()
                .any(|e| e.name == v["name"].as_str().unwrap()));
        }
        let mut reversed = entries.clone();
        reversed.reverse();
        assert_eq!(result, search_catalog(&reversed, "unfindable"));
    }

    #[test]
    fn matching_search_has_no_fallback_summary() {
        let result = search_catalog(&[entry("read_file", "Read a file")], "read_file");
        assert_eq!(result["status"], "matched");
        assert!(result["recovery"].is_null());
    }

    #[test]
    fn search_never_returns_a_duplicate_tool_name() {
        let entries = [
            entry("read_file", "Read"),
            entry("read_file", "Read local file text"),
            entry("read_text", "Read a file"),
        ];
        let results = search_entries(&entries, "read file text");
        let names: BTreeSet<_> = results
            .iter()
            .map(|e| e["name"].as_str().unwrap())
            .collect();
        assert_eq!(names.len(), results.len());
    }

    #[test]
    fn search_returns_sorted_allowed_tool_summaries() {
        let entries = vec![
            ToolSearchEntry {
                name: "web_fetch".to_string(),
                description: "Fetch a web page".to_string(),
            },
            ToolSearchEntry {
                name: "video_process".to_string(),
                description: "Process videos".to_string(),
            },
        ];
        let matches = search_entries(&entries, "video");
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0]["name"], "video_process");
    }

    #[test]
    fn session_limit_expiry_and_catalog_refresh_drop_stale_activations() {
        let search = ToolSearchTool::default();
        for index in 0..=MAX_SESSIONS {
            search.activate_schema(&index.to_string(), "read_file");
        }
        assert!(search.activated_schemas("0").is_empty());
        search.set_catalog("1", vec![]);
        assert!(search.activated_schemas("1").is_empty());
        search.state.lock().unwrap().get_mut("2").unwrap().touched -= SESSION_TTL;
        assert!(search.activated_schemas("2").is_empty());
    }

    #[test]
    fn searched_tools_remain_activated_for_session() {
        let search = ToolSearchTool::default();
        search.activate_schema("tool-search-test-session", "video_process");
        assert_eq!(
            search.activated_schemas("tool-search-test-session"),
            vec!["video_process"]
        );
    }

    #[tokio::test]
    async fn same_session_interleaved_search_and_activation_stay_with_registry() -> Result<()> {
        use crate::{build_tool_registry_for_agent_config_with_catalog, ToolRegistry};

        let session = "chat:registry-isolation";
        let ctx = ToolContext {
            workspace: Default::default(),
            sandbox_writable_roots: None,
            base: Default::default(),
            builtin_skills_dir: None,
            active_skill_dir: None,
            session_key: session.into(),
            channel: "chat".into(),
            account_id: None,
            sender_id: None,
            sender_role: None,
            chat_id: "registry-isolation".into(),
            config: Default::default(),
            permissions: blockcell_core::types::PermissionSet::new(),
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
        };
        let enabled = ToolRegistry::with_defaults();
        let excluded = build_tool_registry_for_agent_config_with_catalog(
            &ctx.config,
            None,
            crate::BuiltinToolCatalog::default().without_packages(&["tools.data"]),
        )
        .await?;
        let enabled_view = enabled.clone();
        let excluded_view = excluded.clone();
        enabled.tool_search().set_catalog(
            session,
            enabled.tool_search_entries(&["data_process".into()]),
        );
        let search = json!({"query": ""});
        let first = enabled_view
            .execute("tool_search", ctx.clone(), search.clone())
            .await?;
        enabled_view
            .tool_search()
            .activate_schema(session, first["matches"][0]["name"].as_str().unwrap());
        excluded
            .tool_search()
            .set_catalog(session, excluded.tool_search_entries(&["read_file".into()]));
        let from_enabled = enabled_view
            .execute("tool_search", ctx.clone(), search.clone())
            .await?;
        let from_excluded = excluded_view.execute("tool_search", ctx, search).await?;
        let enabled_name = from_enabled["matches"][0]["name"].as_str().unwrap();
        let excluded_name = from_excluded["matches"][0]["name"].as_str().unwrap();
        excluded_view
            .tool_search()
            .activate_schema(session, excluded_name);
        assert_eq!(
            (
                enabled_name,
                excluded_name,
                enabled.tool_search().activated_schemas(session),
                excluded.tool_search().activated_schemas(session)
            ),
            (
                "data_process",
                "read_file",
                vec!["data_process".to_owned()],
                vec!["read_file".to_owned()]
            )
        );
        Ok(())
    }
}
