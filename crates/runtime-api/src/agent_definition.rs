//! Typed agent definitions and host-selected discovery contracts.
use blockcell_core::{Paths, Result};
use serde::{Deserialize, Serialize};
use std::{path::PathBuf, sync::Arc};

/// Agent 定义来源
///
/// 标识 Agent 定义从何处加载:
/// - `BuiltIn`: Rust 源码中硬编码
/// - `UserLevel`: 从 `~/.blockcell/workspace/agents/*.md` 加载
/// - `ProjectLevel`: 从 `<project>/.blockcell/agents/*.md` 加载
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub enum AgentSource {
    /// 内置 Agent (Rust 源码硬编码)
    #[default]
    BuiltIn,
    /// 用户级 Agent (~/.blockcell/workspace/agents/)
    UserLevel,
    /// 项目级 Agent (<project>/.blockcell/agents/)
    ProjectLevel,
}

/// Agent 类型的权限模式
///
/// 决定父子 Agent 之间的权限流转方式:
/// - `Inherit`: 子 Agent 继承父 Agent 的权限 (默认)
/// - `Bubble`: 权限请求向上冒泡到父 Agent
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub enum PermissionMode {
    /// 继承父 Agent 的权限
    #[default]
    Inherit,
    /// 权限请求向上冒泡到父 Agent
    Bubble,
}

/// Agent 执行隔离模式
///
/// 决定 Agent 是否在隔离环境中运行:
/// - `None`: 无隔离，共享工作目录 (默认)
/// - `Worktree`: Git worktree 隔离，适用于代码编写类 Agent
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub enum IsolationMode {
    /// 无隔离，共享工作目录
    #[default]
    None,
    /// Git worktree 隔离，适用于代码编写类 Agent
    Worktree,
}

/// Agent 类型定义
///
/// 定义 Agent 类型的完整配置，包括:
/// - 类型标识符和使用场景描述
/// - 禁止的工具列表
/// - 可选的最大轮次限制
/// - 可选的系统提示模板
/// - ONE_SHOT 标志 (完成后不能继续 SendMessage)
/// - 父子 Agent 之间的权限流转模式
/// - 可选的允许工具列表 (None = 所有工具)
/// - 可选的模型覆盖
/// - 预加载技能列表
/// - MCP 服务器引用
/// - 可选的首轮提示注入
/// - 后台执行标志
/// - UI 显示颜色
/// - 定义来源和文件元数据
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AgentTypeDefinition {
    /// Agent 类型标识符
    pub agent_type: String,

    /// 使用场景描述 (注入到系统提示中)
    pub when_to_use: String,

    /// 禁止的工具列表
    pub disallowed_tools: Vec<String>,

    /// 最大轮次限制 (可选)
    pub max_turns: Option<u32>,

    /// 系统提示模板 (可选)
    pub system_prompt_template: Option<String>,

    /// ONE_SHOT 标志 — 为 true 时完成后不能继续 SendMessage
    pub one_shot: bool,

    /// 权限流转模式
    pub permission_mode: PermissionMode,

    /// 隔离模式 (可选) — 决定执行环境的隔离方式
    pub isolation: Option<IsolationMode>,

    // === 自定义 Agent 配置字段 ===
    /// 允许的工具列表 (None = 所有工具, Some(["*"]) 也表示所有工具)
    #[serde(default)]
    pub tools: Option<Vec<String>>,

    /// 模型覆盖 (None = 继承父 Agent 的模型)
    #[serde(default)]
    pub model: Option<String>,

    /// 预加载技能列表
    #[serde(default)]
    pub skills: Vec<String>,

    /// MCP 服务器引用 (必须在全局配置中存在)
    #[serde(default)]
    pub mcp_servers: Vec<String>,

    /// 首轮提示注入 (在第一条用户消息之前)
    #[serde(default)]
    pub initial_prompt: Option<String>,

    /// 是否始终后台运行
    #[serde(default)]
    pub background: bool,

    /// UI 显示颜色
    #[serde(default)]
    pub color: Option<String>,

    /// Agent 定义来源
    #[serde(skip)]
    pub source: AgentSource,

    /// 原始文件名 (不含 .md 扩展名)
    #[serde(skip)]
    pub filename: Option<String>,

    /// 定义文件所在目录
    #[serde(skip)]
    pub base_dir: Option<PathBuf>,
}

impl Default for AgentTypeDefinition {
    fn default() -> Self {
        Self {
            agent_type: "general".to_string(),
            when_to_use: String::new(),
            disallowed_tools: vec![],
            max_turns: None,
            system_prompt_template: None,
            one_shot: false,
            permission_mode: PermissionMode::default(),
            isolation: None,
            tools: None,
            model: None,
            skills: vec![],
            mcp_servers: vec![],
            initial_prompt: None,
            background: false,
            color: None,
            source: AgentSource::default(),
            filename: None,
            base_dir: None,
        }
    }
}

pub trait AgentDefinitionCatalogOps: Send + Sync {
    fn load_user_definitions(&self) -> Vec<AgentTypeDefinition>;
    fn load_project_definitions(&self) -> Vec<AgentTypeDefinition>;
}

pub type AgentDefinitionCatalogHandle = Arc<dyn AgentDefinitionCatalogOps>;
pub type AgentDefinitionCatalogFactory =
    Arc<dyn Fn(&Paths) -> Result<AgentDefinitionCatalogHandle> + Send + Sync>;

/// Agent 加载错误类型
#[derive(Debug, thiserror::Error)]
pub enum AgentLoadError {
    /// IO 错误
    #[error("读取 {0} 时 IO 错误: {1}")]
    Io(String, #[source] std::io::Error),

    /// YAML 解析错误
    #[error("解析 {0} 时 YAML 错误: {1}")]
    YamlParse(String, #[source] Box<dyn std::error::Error + Send + Sync>),

    /// 缺少必填字段
    #[error("Agent 文件 {0} 缺少必填字段: {1}")]
    MissingField(String, String),

    /// Agent 类型名无效
    #[error("Agent 文件 {0} 中的类型名 '{1}' 无效: 必须为 3-50 个字母数字/连字符")]
    InvalidTypeName(String, String),

    /// Frontmatter 格式错误
    #[error("Agent 文件 {0} 的 frontmatter 格式错误: {1}")]
    InvalidFrontmatter(String, String),
}
