use super::*;

impl AgentRuntime {
    pub(crate) async fn run_prompt_skill_for_session(
        &mut self,
        active_skill: &ActiveSkillContext,
        msg: &InboundMessage,
        history: &[ChatMessage],
        session_key: &str,
        tool_names: &[String],
    ) -> Result<(String, Vec<ChatMessage>, serde_json::Value)> {
        let (disabled_tools, disabled_skills) = load_disabled_toggles_pair(
            &self.services.toggle_settings(&self.paths),
            "tools",
            "skills",
        );
        let mut tool_names = tool_names.to_vec();
        self.services
            .tool_runtime()
            .retain_configured_web_tools(&mut tool_names, &self.config);
        let tool_names = tool_names.as_slice();

        let mode_names = vec![format!("Skill:{}", active_skill.name)];
        let prompt_ctx = blockcell_runtime_api::PromptContext {
            channel: &msg.channel,
            intents: &mode_names,
            default_timezone: self.config.default_timezone.as_deref(),
        };
        let tool_name_refs = tool_names
            .iter()
            .map(|name| name.as_str())
            .collect::<Vec<_>>();
        let tool_prompt_rules = self
            .tool_registry
            .get_prompt_rules(&tool_name_refs, &prompt_ctx);
        let pending_intent = msg
            .metadata
            .get("media_pending_intent")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let mut session_metadata = self.session_store.load_metadata(session_key)?;
        let mut task_context = crate::task_context::TaskContext::from_metadata(&session_metadata);
        let continuing = task_context.observe_user(&msg.content);
        let mut skill_msg = msg.clone();
        if let Some(contract) = msg.metadata.get("task_contract").or_else(|| {
            continuing
                .then(|| session_metadata.get("runtime_task_contract"))
                .flatten()
        }) {
            skill_msg.metadata["task_contract"] = contract.clone();
        }
        // 先异步预取项目环境探测（git 子进程），避免同步构建阻塞 executor
        self.context_builder
            .prefetch_project_environment(session_key)
            .await;
        let mut messages = self
            .context_builder
            .build_messages_for_session_mode_with_channel(
                session_key,
                history,
                &msg.content,
                &msg.media,
                InteractionMode::Skill,
                Some(active_skill),
                &disabled_skills,
                &disabled_tools,
                &msg.channel,
                pending_intent,
                tool_names,
                &tool_prompt_rules,
            );

        if let Some(context) = task_context.render() {
            messages = append_ephemeral_context_to_latest_user_message(&messages, Some(&context))
                .into_owned();
        }

        let mut tools = if tool_names.is_empty() {
            Vec::new()
        } else {
            self.tool_registry.get_tiered_schemas(
                &tool_name_refs,
                blockcell_tool_api::registry::GLOBAL_CORE_TOOL_NAMES,
            )
        };
        if !disabled_tools.is_empty() {
            tools.retain(|schema| {
                let name = schema
                    .get("function")
                    .and_then(|f| f.get("name"))
                    .and_then(|n| n.as_str())
                    .unwrap_or("");
                !disabled_tools.contains(name)
            });
        }

        let prompt_result = self
            .run_prompt_skill_loop(
                &skill_msg,
                messages,
                tools,
                tool_names,
                Some(active_skill.skill_dir.clone()),
            )
            .await?;

        session_metadata["runtime_task_contract"] =
            serde_json::to_value(&prompt_result.task_contract)?;

        for (name, outcome) in &prompt_result.tool_outcomes {
            task_context.record_tool(name, outcome);
        }
        task_context.write_metadata(&mut session_metadata);
        let mut final_response = prompt_result.final_response;
        if let Some(last_local_exec_tool_name) =
            Self::last_local_exec_tool_name(&prompt_result.trace_messages)
        {
            if let Some(summary_bundle) = self
                .context_builder
                .skill_manager()
                .and_then(|manager| manager.get(&active_skill.name))
                .and_then(|skill| skill.load_summary_bundle())
            {
                let summary_system_prompt = concat!(
                    "You are blockcell, an AI assistant with access to tools.\n\n",
                    "You are in a final summary-only step for a script-backed skill. ",
                    "Follow the skill summary instructions, preserve factual meaning, and output only the user-facing answer. ",
                    "Do not call tools.\n"
                );
                let summary_prompt = build_script_skill_summary_prompt(
                    &msg.content,
                    &active_skill.name,
                    &last_local_exec_tool_name,
                    &summary_bundle,
                    &final_response,
                );
                let summary_messages = vec![
                    ChatMessage::system(summary_system_prompt),
                    ChatMessage::user(&summary_prompt),
                ];
                let summary_response = self
                    .chat_with_provider(&summary_messages, &[])
                    .await?
                    .0
                    .content
                    .unwrap_or_default();
                if !summary_response.trim().is_empty() {
                    final_response = summary_response;
                }
            }
        }

        if final_response.trim().is_empty() {
            if let Some(summary) = self
                .summarize_skill_tool_trace(&msg.content, &prompt_result.trace_messages)
                .await
            {
                final_response = summary;
            }
        }

        final_response =
            apply_skill_fallback_response(final_response, active_skill.fallback_message.as_deref());

        Ok((
            final_response,
            prompt_result.trace_messages,
            session_metadata,
        ))
    }

    pub(super) async fn summarize_skill_tool_trace(
        &self,
        user_content: &str,
        trace_messages: &[ChatMessage],
    ) -> Option<String> {
        if !trace_messages.iter().any(|message| message.role == "tool") {
            return None;
        }
        let mut messages = vec![
            ChatMessage::system(
                "Summarize for the user, in the user's language, what was done and the results/outcome of the tool calls below; if the task failed say exactly what failed. Do not call tools.",
            ),
            ChatMessage::user(user_content),
        ];
        messages.extend_from_slice(trace_messages);
        match self.chat_with_provider(&messages, &[]).await {
            Ok((response, _)) => response
                .content
                .filter(|content| !content.trim().is_empty()),
            Err(error) => {
                tracing::warn!(error = %error, "Failed to summarize skill tool results");
                None
            }
        }
    }

    pub(super) async fn deliver_cron_response(
        &self,
        msg: &InboundMessage,
        channel: &str,
        chat: &str,
        content: &str,
        kind: Option<&str>,
        reasoning: Option<&str>,
        media: &[String],
    ) {
        if channel == "ws" {
            let mut event = serde_json::json!({
                "type": "message_done", "channel": "ws", "chat_id": chat,
                "agent_id": self.agent_id.as_deref().unwrap_or("default"),
                "task_id": "", "content": content, "tool_calls": 0, "duration_ms": 0,
                "media": media, "background_delivery": true, "delivery_kind": "cron",
            });
            if let Some(kind) = kind {
                event["cron_kind"] = kind.into();
            }
            if let Some(reasoning) = reasoning {
                event["reasoning_content"] = reasoning.into();
            }
            let pushed = self
                .event_tx
                .as_ref()
                .is_some_and(|sender| sender.send(event.to_string()).is_ok());
            if !pushed && !(msg.channel == "cron" && kind == Some("reminder")) {
                let _ = self
                    .turn
                    .delivery_error
                    .set("No WebSocket event receiver".into());
            }
            return;
        }
        let Some(sender) = self.outbound_tx.as_ref() else {
            let _ = self
                .turn
                .delivery_error
                .set("No outbound dispatcher".into());
            return;
        };
        let mut outbound =
            OutboundMessage::to_account(channel, msg.account_id.as_deref(), chat, content);
        outbound.reasoning_content = reasoning.map(str::to_owned);
        outbound.media = media.to_vec();
        let ack = (channel != "cli"
            && msg
                .metadata
                .get(blockcell_core::message_receipt::MESSAGE_RECEIPT_ID)
                .is_some())
        .then(|| outbound.request_delivery_ack());
        let dispatch = async {
            sender
                .send(outbound)
                .await
                .map_err(|_| "Outbound dispatcher closed".to_owned())?;
            if let Some(ack) = ack {
                ack.await
                    .map_err(|_| "Dispatcher dropped delivery acknowledgement".to_owned())??;
            }
            Ok::<(), String>(())
        };
        let result = tokio::time::timeout(std::time::Duration::from_secs(60), dispatch)
            .await
            .unwrap_or_else(|_| Err("Delivery deadline exceeded; outcome unknown".into()));
        if let Err(error) = result {
            let _ = self.turn.delivery_error.set(error);
        }
    }

    pub(crate) async fn deliver_skill_response(
        &self,
        msg: &InboundMessage,
        final_response: &str,
        cron_kind: Option<&str>,
    ) {
        if let Some((channel, to)) = resolve_cron_deliver_target(msg) {
            self.deliver_cron_response(msg, &channel, &to, final_response, cron_kind, None, &[])
                .await;
            return;
        }

        if msg.channel == "ws" {
            if let Some(ref event_tx) = self.event_tx {
                let event = serde_json::json!({
                    "type": "message_done",
                    "channel": msg.channel,
                    "agent_id": self.agent_id.clone().unwrap_or_else(|| "default".to_string()),
                    "chat_id": msg.chat_id,
                    "task_id": "",
                    "content": final_response,
                    "tool_calls": 0,
                    "duration_ms": 0,
                    "media": [],
                });
                let _ = event_tx.send(event.to_string());
            }
        }

        if let Some(tx) = &self.outbound_tx {
            let mut outbound = OutboundMessage::new(&msg.channel, &msg.chat_id, final_response);
            outbound.account_id = msg.account_id.clone();
            outbound.metadata = extract_reply_metadata(msg);
            let _ = tx.send(outbound).await;
        }
    }
}
