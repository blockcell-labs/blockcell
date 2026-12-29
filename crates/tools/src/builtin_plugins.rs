use std::sync::{Arc, OnceLock};

use blockcell_core::plugin::{Contribution, Descriptor, Scope};

use crate::agent::AgentTool;
use crate::agent_status::AgentStatusTool;
use crate::alert_rule::AlertRuleTool;
use crate::app_control::AppControlTool;
use crate::audio_transcribe::AudioTranscribeTool;
use crate::browser::BrowseTool;
use crate::camera::CameraCaptureTool;
use crate::chart_generate::ChartGenerateTool;
use crate::code_search::{GlobTool, GrepTool};
use crate::community_hub::CommunityHubTool;
use crate::context_remaining::GetContextRemainingTool;
use crate::cron::CronTool;
use crate::data_process::DataProcessTool;
use crate::email::EmailTool;
use crate::encrypt::EncryptTool;
use crate::evolution_workflow::EvolutionWorkflowTool;
use crate::exec::ExecTool;
use crate::exec_jobs::{JobKillTool, JobOutputTool};
use crate::exec_local::ExecLocalTool;
use crate::exec_skill_script::ExecSkillScriptTool;
use crate::file_ops::FileOpsTool;
use crate::fs::{EditFileTool, ListDirTool, ReadFileTool, WriteFileTool};
use crate::http_request::HttpRequestTool;
use crate::image_understand::ImageUnderstandTool;
use crate::knowledge_forget::KnowledgeForgetTool;
use crate::knowledge_graph::KnowledgeGraphTool;
use crate::memory::{MemoryForgetTool, MemoryManageTool, MemoryQueryTool, MemoryUpsertTool};
use crate::memory_maintenance::MemoryMaintenanceTool;
use crate::message::MessageTool;
use crate::network_monitor::NetworkMonitorTool;
use crate::ocr::OcrTool;
use crate::office_write::OfficeWriteTool;
use crate::plan::UpdatePlanTool;
use crate::plugin_project::PluginProjectTool;
use crate::send_message::SendMessageTool;
use crate::session_recall::SessionRecallTool;
use crate::session_search::SessionSearchTool;
use crate::shell_actions::ShellActionTool;
use crate::shell_session::ShellTool;
use crate::skills::{ListSkillsTool, SkillManageTool, SkillViewTool};
use crate::spawn::SpawnTool;
use crate::stream_subscribe::StreamSubscribeTool;
use crate::system_info::{CapabilityEvolveTool, SystemInfoTool};
use crate::tasks::{CancelTaskTool, ListTasksTool};
use crate::termux_api::TermuxApiTool;
use crate::toggle_manage::ToggleManageTool;
use crate::tool_search::ToolSearchTool;
use crate::tts::TtsTool;
use crate::video_process::VideoProcessTool;
use crate::web::{WebFetchTool, WebSearchTool};
use crate::{Tool, ToolRegistry};

pub(crate) struct BuiltinToolContext {
    execution: OnceLock<ExecutionTools>,
    exec_config: Option<blockcell_core::config::ExecConfig>,
    search: Arc<ToolSearchTool>,
}

struct ExecutionTools {
    exec: Arc<ExecTool>,
    local: Arc<ExecLocalTool>,
    script: Arc<ExecSkillScriptTool>,
}

impl BuiltinToolContext {
    pub(crate) fn configured(
        config: Option<&blockcell_core::config::ExecConfig>,
        search: Arc<ToolSearchTool>,
    ) -> Self {
        Self {
            execution: OnceLock::new(),
            exec_config: config.cloned(),
            search,
        }
    }

    fn execution(&self) -> &ExecutionTools {
        self.execution.get_or_init(|| match &self.exec_config {
            Some(config) => ExecutionTools {
                exec: Arc::new(ExecTool::from_config(config)),
                local: Arc::new(ExecLocalTool::from_config(config)),
                script: Arc::new(ExecSkillScriptTool::from_config(config)),
            },
            None => ExecutionTools {
                exec: Arc::new(ExecTool::default()),
                local: Arc::new(ExecLocalTool::default()),
                script: Arc::new(ExecSkillScriptTool::default()),
            },
        })
    }
}

pub(crate) type ToolPackageFactory = fn(&BuiltinToolContext) -> Vec<Arc<dyn Tool>>;

#[derive(Clone, Copy)]
pub(crate) struct BuiltinToolPackage {
    pub(crate) id: &'static str,
    pub(crate) descriptor: Descriptor,
    pub(crate) factory: ToolPackageFactory,
    pub(crate) names: &'static [&'static str],
}

macro_rules! package {
    ($id:expr, $factory:expr, &[$($name:expr),* $(,)?] $(,)?) => {
        selectable_package(Descriptor {
            id: $id,
            scope: Scope::Agent,
            requires: &[],
            contributions: &[$(Contribution::Tool($name)),*],
            replacement: None,
        }, $factory, &[$($name),*])
    };
}

const fn selectable_package(
    descriptor: Descriptor,
    factory: ToolPackageFactory,
    names: &'static [&'static str],
) -> BuiltinToolPackage {
    BuiltinToolPackage {
        id: descriptor.id,
        descriptor,
        factory,
        names,
    }
}

pub(crate) const BUILTIN_PACKAGES: &[BuiltinToolPackage] = &[
    package!(
        "tools.filesystem",
        filesystem,
        &[
            "read_file",
            "write_file",
            "edit_file",
            "apply_patch",
            "list_dir",
            "grep",
            "glob",
        ],
    ),
    package!(
        "tools.planning",
        planning,
        &["update_plan", "get_context_remaining", "plugin_project"],
    ),
    package!(
        "tools.execution",
        execution,
        &[
            "exec",
            "shell",
            "job_output",
            "job_kill",
            "shell_run",
            "shell_poll",
            "shell_input",
            "shell_close",
            "lsp",
            "exec_local",
            "exec_skill_script",
        ],
    ),
    package!("tools.discovery", discovery, &["tool_search"]),
    package!("tools.web", web, &["web_search", "web_fetch"]),
    package!("tools.messaging", messaging, &["message"]),
    package!(
        "tools.agents",
        agents,
        &[
            "spawn",
            "agent",
            "list_tasks",
            "cancel_task",
            "send_message",
        ],
    ),
    package!("tools.browser", browser, &["browse"]),
    package!("tools.scheduler", scheduler, &["cron"]),
    package!(
        "tools.memory",
        memory,
        &[
            "memory_query",
            "memory_manage",
            "memory_upsert",
            "memory_forget",
            "knowledge_forget",
            "session_search",
        ],
    ),
    package!(
        "tools.skills",
        skills,
        &["list_skills", "skill_view", "skill_manage"],
    ),
    package!(
        "tools.system",
        system,
        &[
            "system_info",
            "agent_status",
            "capability_evolve",
            "evolution_workflow",
        ],
    ),
    package!("tools.camera", camera, &["camera_capture"]),
    package!("tools.apps", apps, &["app_control"]),
    package!(
        "tools.filesystem.operations",
        file_operations,
        &["file_ops"],
    ),
    package!("tools.data", data, &["data_process"]),
    package!("tools.http", http, &["http_request"]),
    package!("tools.email", email, &["email"]),
    package!(
        "tools.audio.transcription",
        transcription,
        &["audio_transcribe"],
    ),
    package!("tools.charts", charts, &["chart_generate"]),
    package!("tools.office", office, &["office_write"]),
    package!("tools.audio.speech", speech, &["tts"]),
    package!("tools.ocr", ocr, &["ocr"]),
    package!("tools.images", images, &["image_understand"]),
    package!("tools.video", video, &["video_process"]),
    package!("tools.crypto", crypto, &["encrypt"]),
    package!("tools.network", network, &["network_monitor"]),
    package!("tools.knowledge", knowledge, &["knowledge_graph"]),
    package!("tools.streams", streams, &["stream_subscribe"]),
    package!("tools.alerts", alerts, &["alert_rule"]),
    package!("tools.community", community, &["community_hub"]),
    package!(
        "tools.memory.maintenance",
        memory_maintenance,
        &["memory_maintenance"],
    ),
    package!("tools.toggles", toggles, &["toggle_manage"]),
    package!("tools.termux", termux, &["termux_api"]),
    package!("tools.sessions.recall", session_recall, &["session_recall"]),
    #[cfg(feature = "napcat")]
    package!(
        "tools.napcat.groups",
        napcat_groups,
        &[
            "napcat_get_group_list",
            "napcat_get_group_info",
            "napcat_get_group_member_list",
            "napcat_get_group_member_info",
            "napcat_set_group_kick",
            "napcat_set_group_ban",
            "napcat_set_group_whole_ban",
            "napcat_set_group_admin",
            "napcat_set_group_card",
            "napcat_set_group_name",
            "napcat_set_group_special_title",
            "napcat_set_group_leave",
        ],
    ),
    #[cfg(feature = "napcat")]
    package!(
        "tools.napcat.users",
        napcat_users,
        &[
            "napcat_get_login_info",
            "napcat_get_status",
            "napcat_get_version_info",
            "napcat_get_stranger_info",
            "napcat_get_friend_list",
            "napcat_send_like",
            "napcat_set_friend_remark",
            "napcat_delete_friend",
            "napcat_set_qq_profile",
        ],
    ),
    #[cfg(feature = "napcat")]
    package!(
        "tools.napcat.messages",
        napcat_messages,
        &[
            "napcat_delete_msg",
            "napcat_get_msg",
            "napcat_set_friend_add_request",
            "napcat_set_group_add_request",
            "napcat_get_cookies",
            "napcat_get_csrf_token",
        ],
    ),
    #[cfg(feature = "napcat")]
    package!(
        "tools.napcat.extensions",
        napcat_extensions,
        &[
            "napcat_get_forward_msg",
            "napcat_set_msg_emoji_like",
            "napcat_mark_msg_as_read",
            "napcat_set_essence_msg",
            "napcat_delete_essence_msg",
            "napcat_get_essence_msg_list",
            "napcat_get_group_at_all_remain",
            "napcat_get_image",
            "napcat_get_record",
            "napcat_get_video",
            "napcat_download_file",
        ],
    ),
];

pub(crate) fn install_packages(
    registry: &mut ToolRegistry,
    context: &BuiltinToolContext,
    packages: &[BuiltinToolPackage],
) -> blockcell_core::Result<()> {
    let catalog = registry.builtin_catalog();
    for package in packages {
        if !catalog.includes_factory(package) {
            continue;
        }
        tracing::debug!(
            package = package.id,
            "Installing static builtin tool package"
        );
        let tools = (package.factory)(context);
        let mut expected: std::collections::HashSet<_> = package.names.iter().copied().collect();
        if tools.len() != expected.len()
            || !tools
                .iter()
                .all(|tool| expected.remove(tool.schema().name.as_str()))
        {
            return Err(blockcell_core::Error::Validation(format!(
                "Tool factory '{}' does not match declared contributions {:?}",
                package.id, package.names
            )));
        }
        for tool in tools {
            registry.register(tool);
        }
    }
    Ok(())
}

macro_rules! factories {
    ($($name:ident => [$($tool:expr),+ $(,)?];)+) => {
        $(fn $name(_context: &BuiltinToolContext) -> Vec<Arc<dyn Tool>> {
            vec![$(Arc::new($tool)),+]
        })+
    };
}

factories! {
    filesystem => [
        ReadFileTool::default(), WriteFileTool::default(), EditFileTool::default(),
        crate::patch::ApplyPatch, ListDirTool::default(), GrepTool, GlobTool,
    ];
    planning => [UpdatePlanTool, GetContextRemainingTool, PluginProjectTool];
    web => [WebSearchTool, WebFetchTool];
    messaging => [MessageTool];
    agents => [SpawnTool, AgentTool, ListTasksTool, CancelTaskTool, SendMessageTool];
    browser => [BrowseTool::default()];
    scheduler => [CronTool];
    memory => [
        MemoryQueryTool, MemoryManageTool, MemoryUpsertTool, MemoryForgetTool,
        KnowledgeForgetTool, SessionSearchTool,
    ];
    skills => [ListSkillsTool, SkillViewTool, SkillManageTool];
    system => [SystemInfoTool, AgentStatusTool, CapabilityEvolveTool, EvolutionWorkflowTool::new()];
    camera => [CameraCaptureTool];
    apps => [AppControlTool];
    file_operations => [FileOpsTool];
    http => [HttpRequestTool];
    email => [EmailTool];
    transcription => [AudioTranscribeTool];
    charts => [ChartGenerateTool];
    office => [OfficeWriteTool];
    speech => [TtsTool];
    ocr => [OcrTool];
    images => [ImageUnderstandTool];
    video => [VideoProcessTool];
    crypto => [EncryptTool];
    network => [NetworkMonitorTool];
    knowledge => [KnowledgeGraphTool];
    data => [DataProcessTool];
    streams => [StreamSubscribeTool];
    alerts => [AlertRuleTool];
    community => [CommunityHubTool];
    memory_maintenance => [MemoryMaintenanceTool];
    toggles => [ToggleManageTool];
    termux => [TermuxApiTool];
    session_recall => [SessionRecallTool];
}

fn execution(context: &BuiltinToolContext) -> Vec<Arc<dyn Tool>> {
    let execution = context.execution();
    vec![
        execution.exec.clone(),
        Arc::new(ShellTool),
        Arc::new(JobOutputTool),
        Arc::new(JobKillTool),
        Arc::new(ShellActionTool::run()),
        Arc::new(ShellActionTool::poll()),
        Arc::new(ShellActionTool::input()),
        Arc::new(ShellActionTool::close()),
        Arc::new(crate::lsp::LspTool::default()),
        execution.local.clone(),
        execution.script.clone(),
    ]
}

fn discovery(context: &BuiltinToolContext) -> Vec<Arc<dyn Tool>> {
    vec![context.search.clone()]
}

#[cfg(feature = "napcat")]
fn napcat_groups(_context: &BuiltinToolContext) -> Vec<Arc<dyn Tool>> {
    crate::napcat::group::builtin_tools()
}

#[cfg(feature = "napcat")]
fn napcat_users(_context: &BuiltinToolContext) -> Vec<Arc<dyn Tool>> {
    crate::napcat::user::builtin_tools()
}

#[cfg(feature = "napcat")]
fn napcat_messages(_context: &BuiltinToolContext) -> Vec<Arc<dyn Tool>> {
    crate::napcat::message::builtin_tools()
}

#[cfg(feature = "napcat")]
fn napcat_extensions(_context: &BuiltinToolContext) -> Vec<Arc<dyn Tool>> {
    crate::napcat::extend::builtin_tools()
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod selection_tests;
