use super::tool_pipeline::{evolution_signal, ToolExecution};
use super::*;

impl AgentRuntime {
    pub(super) async fn evolution_tick(&mut self) {
        // Wake skill evolution worker. The worker owns the long LLM/audit/compile
        // pipeline, so this select branch stays responsive.
        if let Some(ref worker) = self.skill_evolution_worker {
            worker.notify();
        }

        // 唤醒核心进化 worker — 轻量操作，不执行长任务，不拿 mutex
        if let Some(ref worker) = self.evolution_worker {
            worker.notify();
        }

        let disabled = self.services.toggle_settings(&self.paths).disabled();
        self.sync_skill_tools(&disabled.tools);

        // Periodic skill hot-reload (picks up skills created by chat)
        let new_skills = self.context_builder.reload_skills();
        if !new_skills.is_empty() {
            info!(skills = ?new_skills, "🔄 Tick: hot-reloaded new skills");
            if let Some(ref event_tx) = self.event_tx {
                let event = serde_json::json!({
                    "type": "skills_updated",
                    "new_skills": new_skills,
                });
                let _ = event_tx.send(event.to_string());
            }
        }

        // Refresh capability brief for prompt injection + sync capability IDs to SkillManager
        if let Some(ref registry_handle) = self.capability_registry {
            let brief = registry_handle.generate_brief().await;
            self.context_builder.set_capability_brief(brief);
            // Sync available capability IDs so SkillManager can validate skill dependencies
            let cap_ids = registry_handle.list_available_ids().await;
            self.context_builder.sync_capabilities(cap_ids);
        } else {
            self.context_builder.sync_capabilities(Vec::new());
        }

        let Some(store) = self.evolution_workflow_store.as_ref() else {
            return;
        };
        let missing = self.context_builder.get_missing_capabilities();
        let now = chrono::Utc::now().timestamp();
        for (skill, capability) in missing {
            if disabled.skills.contains(&skill)
                || disabled.tools.contains(&capability)
                || profile_denies_tool(&self.config, self.agent_id.as_deref(), &capability)
            {
                continue;
            }
            let enqueued = request_capability(
                &mut self.cap_request_cooldown,
                &skill,
                &capability,
                now,
                || store.is_active_or_blocked(&capability),
                || {
                    let description = format!("Auto-requested: required by skill '{}'", skill);
                    store.enqueue(&capability, &description, "script")
                },
            );
            if enqueued {
                if let Some(worker) = &self.evolution_worker {
                    worker.notify();
                }
            }
        }
    }

    pub(super) async fn report_provider_failure(&mut self, error: &str) {
        let Some(service) = self.context_builder.evolution_service() else {
            return;
        };
        if let Ok(report) = service
            .report_error("__llm_provider__", error, None, vec![])
            .await
        {
            if report.evolution_triggered.is_some() {
                if let Some(worker) = &self.skill_evolution_worker {
                    worker.notify();
                }
            }
        }
    }

    /// 结果归类：失败时上报自进化并生成学习提示，同时上报灰度统计。
    pub(super) async fn classify_tool_outcome(
        &mut self,
        tool_call: &ToolCallRequest,
        outcome: &ToolExecution,
    ) -> Option<String> {
        let mut learning_hint: Option<String> = None;
        let signal = evolution_signal(outcome.outcome);
        if outcome.is_error() && outcome.result_str.contains("Unknown tool:") {
            learning_hint = Some(format!(
                "[系统] 工具 `{}` 未注册/不可用（Unknown tool）。这不是可通过技能自进化修复的问题。\
                请改用已存在的工具完成任务，或提示用户安装/启用对应工具。",
                tool_call.name
            ));
        } else if signal == Some(true) {
            if let Some(evo_service) = self.context_builder.evolution_service() {
                // OpenClaw skill 不触发自进化
                let is_openclaw = self
                    .context_builder
                    .skill_manager()
                    .is_some_and(|sm| sm.is_tool_from_openclaw(&tool_call.name));
                if is_openclaw {
                    debug!(
                        tool = %tool_call.name,
                        "Skipping evolution for OpenClaw skill"
                    );
                } else {
                    // Preserve any legacy top-level Rhai asset as supplemental evolution context.
                    let source_snippet = self.context_builder.skill_manager().and_then(|sm| {
                        let selected = sm.get(&tool_call.name)?;
                        sm.read_rhai(&selected)
                    });
                    match evo_service
                        .report_error(&tool_call.name, &outcome.result_str, source_snippet, vec![])
                        .await
                    {
                        Ok(report) => {
                            if report.evolution_triggered.is_some() {
                                if let Some(ref worker) = self.skill_evolution_worker {
                                    worker.notify();
                                }
                                learning_hint = Some(format!(
                                    "[系统] 技能 `{}` 执行失败，已自动触发进化学习。\
                                请向用户坦诚说明：你暂时还不具备这个技能，但已经开始学习，\
                                学会后会自动生效。同时尝试用其他方式帮助用户解决当前问题。",
                                    tool_call.name
                                ));
                            } else if report.evolution_in_progress {
                                learning_hint = Some(format!(
                                    "[系统] 技能 `{}` 执行失败，该技能正在学习改进中。\
                                请告诉用户：这个技能正在学习中，请稍后再试。",
                                    tool_call.name
                                ));
                            }
                        }
                        Err(e) => {
                            debug!(error = %e, "Evolution report_error failed");
                        }
                    }
                }
            }
        }
        // 报告调用结果给灰度统计（OpenClaw skill 跳过；非技能缺陷类结论不计入）
        if let (Some(is_error), Some(evo_service)) =
            (signal, self.context_builder.evolution_service())
        {
            let is_openclaw = self
                .context_builder
                .skill_manager()
                .is_some_and(|sm| sm.is_tool_from_openclaw(&tool_call.name));
            if !is_openclaw {
                evo_service
                    .report_skill_call(&tool_call.name, is_error)
                    .await;
            }
        }
        learning_hint
    }
}

fn request_capability(
    cooldown: &mut HashMap<String, i64>,
    skill: &str,
    capability: &str,
    now: i64,
    active: impl FnOnce() -> blockcell_core::Result<bool>,
    enqueue: impl FnOnce() -> blockcell_core::Result<String>,
) -> bool {
    const COOLDOWN_SECS: i64 = 86_400;
    if cooldown
        .get(capability)
        .is_some_and(|last| now - *last < COOLDOWN_SECS)
    {
        return false;
    }
    match active() {
        Ok(false) => {}
        Ok(true) => {
            debug!(capability_id = %capability, "Capability workflow active or blocked");
            return false;
        }
        Err(error) => {
            warn!(%error, "检查工作流状态失败");
            return false;
        }
    }
    let result = enqueue();
    cooldown.insert(capability.to_owned(), now);
    match result {
        Ok(_) => {
            info!(capability_id = %capability, %skill, "自动入队缺失能力");
            true
        }
        Err(error) => {
            debug!(capability_id = %capability, %error, "入队能力进化失败（已设冷却）");
            false
        }
    }
}

#[cfg(test)]
#[path = "evolution_tests.rs"]
mod tests;
