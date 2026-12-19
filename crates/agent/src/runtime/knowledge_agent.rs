use crate::{
    forked::create_allowlist_can_use_tool, run_forked_agent, CacheSafeParams, ForkedAgentParams,
};
use blockcell_core::{
    types::{ChatMessage, LLMResponse, StreamChunk},
    Error,
};
use blockcell_markdown_library::Question;
use blockcell_model_api::{CallResult, Provider, ProviderPool, RoutingContext, RoutingStrategy};
use blockcell_runtime_api::fork_tools::{
    ForkToolExecutor, ForkToolRequest, ForkedAgentError, WorkspaceScopeEntry,
};
use serde_json::{json, Value};
use std::{
    path::PathBuf,
    sync::{Arc, Mutex},
};
use tokio::sync::mpsc::Sender;

struct StreamingModel {
    current: Mutex<(usize, Arc<dyn Provider>)>,
    automatic: bool,
    failure: Mutex<Option<&'static str>>,
    events: Sender<Value>,
    pool: Arc<ProviderPool>,
}

#[async_trait::async_trait]
impl Provider for StreamingModel {
    async fn chat(
        &self,
        messages: &[ChatMessage],
        tools: &[Value],
    ) -> blockcell_core::Result<LLMResponse> {
        let mut attempted = Vec::new();
        loop {
            let (index, provider) = self.current.lock().unwrap().clone();
            attempted.push(index);
            let mut started = false;
            let _ = self.events.send(json!({"type":"thinking"})).await;
            let result = async {
                let mut chunks = provider.chat_stream(messages, tools).await?;
                while let Some(chunk) = chunks.recv().await {
                    match chunk {
                        StreamChunk::TextDelta { delta } => {
                            started |= !delta.is_empty();
                            if self
                                .events
                                .send(json!({"type":"delta","text":delta}))
                                .await
                                .is_err()
                            {
                                return Err(Error::Provider("请求已停止".into()));
                            }
                        }
                        StreamChunk::Done { response } if response.finish_reason != "length" => {
                            return Ok(response)
                        }
                        StreamChunk::RequestFailed { failure, .. } => {
                            return Err(Error::ProviderFailure(failure))
                        }
                        StreamChunk::Error { message } => return Err(Error::Provider(message)),
                        StreamChunk::Done { .. } => {
                            return Err(Error::Provider("模型输出被截断".into()))
                        }
                        _ => (),
                    }
                }
                Err(Error::Provider("模型连接中断".into()))
            }
            .await;
            if self.events.is_closed() {
                return result;
            }
            let status = result
                .as_ref()
                .err()
                .map(ProviderPool::classify_failure)
                .unwrap_or(CallResult::Success);
            self.pool.report(index, status.clone());
            *self.failure.lock().unwrap() = match status {
                CallResult::Success => None,
                CallResult::AuthError => Some("模型鉴权失败，请检查 API 密钥或切换模型"),
                CallResult::RateLimit => Some("模型请求受限，请稍后重试或切换模型"),
                CallResult::ServerError => Some("模型服务暂不可用，请稍后重试"),
                CallResult::Transient => Some("模型连接中断或响应异常，请重试"),
            };
            if result.is_err() && self.automatic && !started && attempted.len() < 3 {
                if let Some(next) = self.pool.acquire_with_strategy_excluding(
                    RoutingStrategy::QualityFirst,
                    &RoutingContext::default(),
                    &attempted,
                ) {
                    *self.current.lock().unwrap() = next;
                    let _ = self.events.send(json!({"type":"fallback"})).await;
                    continue;
                }
            }
            return result;
        }
    }
}

struct LibraryTools {
    base: PathBuf,
    question: Question,
    names: Vec<String>,
    events: Sender<Value>,
    drafts: Mutex<Vec<Value>>,
    sources: Mutex<Vec<Value>>,
}

#[async_trait::async_trait]
impl ForkToolExecutor for LibraryTools {
    fn validate_inputs(
        &self,
        name: &str,
        input: &Value,
        _dir: &Option<PathBuf>,
        _scope: &[WorkspaceScopeEntry],
    ) -> Result<(), ForkedAgentError> {
        if input.is_object() && self.names.iter().any(|allowed| allowed == name) {
            Ok(())
        } else {
            Err(ForkedAgentError::ToolError("知识库工具未授权".into()))
        }
    }

    async fn execute(&self, request: ForkToolRequest) -> Result<String, ForkedAgentError> {
        let name = request.name;
        let input = request.input;
        self.validate_inputs(&name, &input, &None, &[])?;
        let detail = input["path"]
            .as_str()
            .or(input["query"].as_str())
            .unwrap_or_default();
        let detail = detail.chars().take(180).collect::<String>();
        let _ = self
            .events
            .send(json!({"type":"tool","name":name,"detail":detail}))
            .await;
        let result = self.perform(&name, input).await;
        let event = match &result {
            Ok((_, summary)) => {
                json!({"type":"tool_result","name":name,"detail":detail,"ok":true,"summary":summary})
            }
            Err(_) => {
                json!({"type":"tool_result","name":name,"detail":detail,"ok":false,"summary":"未完成"})
            }
        };
        let _ = self.events.send(event).await;
        result.map(|(output, _)| output)
    }
}

impl LibraryTools {
    async fn perform(
        &self,
        name: &str,
        input: Value,
    ) -> Result<(String, String), ForkedAgentError> {
        if matches!(name, "knowledge_save" | "knowledge_edit") {
            let draft = if name == "knowledge_edit" {
                self.question.edit(&input)
            } else {
                self.question.draft(&input)
            }
            .map_err(|error| ForkedAgentError::ToolError(error.to_string()))?;
            let mut drafts = self.drafts.lock().unwrap();
            if drafts.len() >= 8
                || drafts
                    .iter()
                    .any(|previous| previous["path"] == draft["path"])
            {
                return Err(ForkedAgentError::ToolError(
                    "本轮每篇文档只能提交一次，最多 8 篇".into(),
                ));
            }
            drafts.push(draft);
            return Ok(("已生成草稿，尚未保存，等待用户确认".into(), "待确认".into()));
        }
        let scope = self.question.scope.clone();
        let base = self.base.clone();
        let tool = name.to_owned();
        let mut rows = tokio::task::spawn_blocking(move || scope.query(&base, &tool, &input))
            .await
            .map_err(|_| ForkedAgentError::ToolError("检索任务中断".into()))?
            .map_err(|error| ForkedAgentError::ToolError(error.to_string()))?;
        let count = rows.as_array().map_or(0, Vec::len);
        let summary = match name {
            "knowledge_read" => format!("第 {}–{} 行", rows[0]["line"], rows[0]["endLine"]),
            "knowledge_search" => format!("命中 {count} 处"),
            _ => format!("{count} 项"),
        };
        let mut sources = self.sources.lock().unwrap();
        for row in rows
            .as_array_mut()
            .into_iter()
            .flatten()
            .filter(|row| row["path"].is_string())
        {
            if let Some(source) = sources
                .iter()
                .find(|source| source["path"] == row["path"] && source["line"] == row["line"])
            {
                row["number"] = source["number"].clone();
            } else if sources.len() < 128 {
                row["number"] = json!(sources.len() + 1);
                sources.push(json!({"number":row["number"],"path":row["path"],"line":row["line"],"title":row["title"]}));
            }
        }
        Ok((rows.to_string(), summary))
    }
}

pub async fn run(
    base: PathBuf,
    mut question: Question,
    pool: Arc<ProviderPool>,
    route: Option<(String, String)>,
    denied: Vec<String>,
    events: Sender<Value>,
) -> Result<Value, String> {
    let automatic = route.is_none();
    let (index, provider) = match route {
        Some((provider, model)) => pool.acquire_matching(Some(&provider), &model, &[]),
        None => pool.acquire(),
    }
    .ok_or("所选模型不可用，请选择其他模型")?;
    let identity = pool.served_by(index).ok_or("模型路由不存在")?;
    let model = Arc::new(StreamingModel {
        current: Mutex::new((index, provider)),
        automatic,
        failure: Mutex::new(None),
        events: events.clone(),
        pool,
    });
    let routed =
        ProviderPool::from_single_provider(&identity.model, &identity.provider, model.clone());
    let mut schemas = super::markdown_library::schemas().to_vec();
    if !denied.iter().any(|name| name == "knowledge_save") {
        schemas.push(question.schema());
        if question.can_edit() {
            schemas.push(json!({"type":"function","function":{"name":"knowledge_edit","description":"Propose all non-overlapping edits to the selected document in one call. Each old string must occur exactly once in the original. Never writes directly.","parameters":{"type":"object","properties":{"path":{"type":"string"},"edits":{"type":"array","minItems":1,"maxItems":32,"items":{"type":"object","properties":{"old":{"type":"string"},"new":{"type":"string"}},"required":["old","new"],"additionalProperties":false}}},"required":["path","edits"],"additionalProperties":false}}}));
        }
    }
    schemas.retain(|schema| {
        !denied
            .iter()
            .any(|name| schema["function"]["name"] == *name)
    });
    let names: Vec<_> = schemas
        .iter()
        .map(|schema| schema["function"]["name"].as_str().unwrap().to_owned())
        .collect();
    let messages = std::mem::take(&mut question.messages);
    let sources = Mutex::new(std::mem::take(&mut question.sources));
    let executor = Arc::new(LibraryTools {
        base,
        question,
        names: names.clone(),
        events,
        drafts: Mutex::default(),
        sources,
    });
    let mut params = ForkedAgentParams::new(routed, messages, CacheSafeParams::default())
        .with_tool_executor(executor.clone())
        .with_can_use_tool(create_allowlist_can_use_tool(names.clone()))
        .with_tool_schemas(schemas)
        .with_max_turns(10)
        .with_query_source("knowledge")
        .with_fork_label("knowledge");
    params.tools = Some(names);
    params.skip_cache_write = true;
    let result = run_forked_agent(params).await.map_err(|_| {
        model
            .failure
            .lock()
            .unwrap()
            .unwrap_or("知识库问答失败，请稍后重试")
    })?;
    if result.truncated {
        return Err("检索步骤已达上限，请缩小问题范围".into());
    }
    let answer = result.final_content.unwrap_or_default();
    let actual = model.current.lock().unwrap().0;
    let identity = model.pool.served_by(actual).ok_or("模型路由不存在")?;
    let mut sources = executor.sources.lock().unwrap();
    for source in sources.iter_mut() {
        source["cited"] = json!(answer.contains(&format!("[{}]", source["number"])));
    }
    sources.sort_by_key(|source| source["cited"] != true);
    let drafts = executor.drafts.lock().unwrap();
    if drafts.is_empty() && answer.trim().is_empty() {
        return Err("模型未返回有效内容".into());
    }
    Ok(
        json!({"answer":answer,"drafts":*drafts,"sources":*sources,"model":identity.model,"provider":identity.provider}),
    )
}
