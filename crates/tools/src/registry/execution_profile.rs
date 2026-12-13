use blockcell_tool_api::BACKGROUND_REVIEW_TOOLS;

const INDEPENDENT_CHILD_TOOLS: &[&str] = &[
    "read_file",
    "write_file",
    "edit_file",
    "list_dir",
    "exec",
    "web_search",
    "web_fetch",
    "list_tasks",
    "browse",
    "memory_manage",
    "memory_query",
    "memory_upsert",
    "memory_forget",
    "list_skills",
    "skill_view",
    "skill_manage",
    "system_info",
    "capability_evolve",
    "camera_capture",
    "app_control",
    "file_ops",
    "data_process",
    "http_request",
    "email",
    "audio_transcribe",
    "chart_generate",
    "office_write",
    "tts",
    "ocr",
    "image_understand",
    "video_process",
    "encrypt",
    "network_monitor",
    "knowledge_graph",
    "stream_subscribe",
    "alert_rule",
    "community_hub",
    "memory_maintenance",
    "toggle_manage",
    "termux_api",
];

#[derive(Clone, Debug, Default)]
pub(super) struct ExecutionProfile {
    pub(super) independent_child: Option<std::sync::Arc<std::collections::HashSet<String>>>,
    pub(super) background_review: bool,
}

impl ExecutionProfile {
    pub(super) fn allows(&self, name: &str) -> bool {
        self.independent_child
            .as_ref()
            .is_none_or(|grant| grant.contains(name) && INDEPENDENT_CHILD_TOOLS.contains(&name))
            && (!self.background_review || BACKGROUND_REVIEW_TOOLS.contains(&name))
    }
}
