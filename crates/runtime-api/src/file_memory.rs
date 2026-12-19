//! File-memory DTOs and host-injected persistence contracts. No filesystem implementation.
use crate::knowledge_index::KnowledgeIndexFactory;
use crate::write_guard::WriteGuard;
use crate::MemoryFileStoreHandle;
use blockcell_core::{Paths, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MemoryFileTarget {
    User,
    Memory,
}

impl MemoryFileTarget {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Memory => "memory",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MemoryFileSnapshot {
    pub user_block: Option<String>,
    pub memory_block: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MemoryFileMutation {
    pub target: MemoryFileTarget,
    pub action: String,
    pub snapshot_ref: Option<String>,
    pub message: String,
}

/// 记忆类型枚举
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub enum MemoryType {
    /// 用户记忆 - 角色、偏好、知识背景
    User,
    /// 项目记忆 - 工作内容、目标、事件
    Project,
    /// 反馈记忆 - 用户纠正、工作指导
    Feedback,
    /// 引用记忆 - 外部系统资源指针
    Reference,
}

impl MemoryType {
    /// 获取所有记忆类型
    pub fn all() -> Vec<Self> {
        vec![Self::User, Self::Project, Self::Feedback, Self::Reference]
    }

    /// 获取记忆类型名称
    pub fn name(&self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Project => "project",
            Self::Feedback => "feedback",
            Self::Reference => "reference",
        }
    }

    /// 获取记忆文件名
    pub fn filename(&self) -> &'static str {
        match self {
            Self::User => "user.md",
            Self::Project => "project.md",
            Self::Feedback => "feedback.md",
            Self::Reference => "reference.md",
        }
    }

    /// Canonical durable-memory file after Layer 5 source consolidation.
    pub fn canonical_filename(&self) -> &'static str {
        match self {
            Self::User => "USER.md",
            Self::Project | Self::Feedback | Self::Reference => "MEMORY.md",
        }
    }

    /// 获取记忆类型描述
    pub fn description(&self) -> &'static str {
        match self {
            Self::User => "用户角色、偏好、知识背景",
            Self::Project => "项目工作、目标、事件",
            Self::Feedback => "用户纠正、工作指导",
            Self::Reference => "外部系统资源指针",
        }
    }

    /// 获取记忆类型用途说明
    pub fn usage_guide(&self) -> &'static str {
        match self {
            Self::User => {
                "记录用户的永久信息，用于个性化 AI 助手：\n\
                - 用户角色和职责\n\
                - 技术背景和知识领域\n\
                - 代码风格偏好\n\
                - 沟通习惯\n\
                - 常见请求模式\n\n\
                **何时保存**: 当用户提供个人信息或表达偏好时\n\
                **如何使用**: 为用户提供个性化建议和解释"
            }
            Self::Project => {
                "记录项目相关的持久信息：\n\
                - 项目目标和里程碑\n\
                - 当前进度和状态\n\
                - 重要决策和决策理由\n\
                - 技术栈和架构选择\n\
                - 团队成员和职责分配\n\n\
                **何时保存**: 当讨论项目进度、决策或计划时\n\
                **如何使用**: 保持项目上下文连贯性"
            }
            Self::Feedback => {
                "记录用户的纠正和指导，改进 AI 行为：\n\
                - 用户明确纠正的行为\n\
                - 用户要求的工作方式\n\
                - 成功或失败的方法记录\n\
                - 需要避免的做法\n\n\
                **格式**: 每条包含规则 + 原因 + 应用场景\n\n\
                **何时保存**: 当用户说 \"不要做X\" 或 \"保持做Y\" 时\n\
                **如何使用**: 在后续对话中遵循用户指导"
            }
            Self::Reference => {
                "记录外部系统资源的指针：\n\
                - 文档链接和位置\n\
                - API 端点和配置\n\
                - 外部系统访问方式\n\
                - 重要文件路径\n\n\
                **何时保存**: 当用户提到外部资源时\n\
                **如何使用**: 快速定位和访问外部系统"
            }
        }
    }

    /// 获取记忆文件模板
    pub fn template(&self) -> &'static str {
        match self {
            Self::User => {
                "---\n\
                name: user_memory\n\
                description: 用户角色、偏好、知识背景\n\
                type: user\n\
                ---\n\n\
                # User Memory\n\n\
                此文件记录关于用户的永久信息。\n\n\
                ## Role and Responsibilities\n\n\
                _用户的主要角色和工作职责._\n\n\
                ## Technical Background\n\n\
                _用户的技术背景和知识领域._\n\n\
                ## Preferences\n\n\
                _用户的偏好和习惯._\n\n\
                ## Common Requests\n\n\
                _用户常见的请求模式._"
            }
            Self::Project => {
                "---\n\
                name: project_memory\n\
                description: 项目工作、目标、事件\n\
                type: project\n\
                ---\n\n\
                # Project Memory\n\n\
                此文件记录项目相关的持久信息。\n\n\
                ## Project Goals\n\n\
                _项目的主要目标和里程碑._\n\n\
                ## Current Status\n\n\
                _当前进度和状态._\n\n\
                ## Key Decisions\n\n\
                _重要决策及其理由._\n\n\
                ## Team Structure\n\n\
                _团队成员和职责._"
            }
            Self::Feedback => {
                "---\n\
                name: feedback_memory\n\
                description: 用户纠正、工作指导\n\
                type: feedback\n\
                ---\n\n\
                # Feedback Memory\n\n\
                此文件记录用户的纠正和指导。\n\n\
                **格式**: 每条记录包含规则、原因和应用场景。\n\n\
                ## Work Guidance\n\n\
                _用户要求的工作方式._\n\n\
                ## Corrections\n\n\
                _用户纠正的行为._\n\n\
                ## Approaches to Avoid\n\n\
                _需要避免的做法._"
            }
            Self::Reference => {
                "---\n\
                name: reference_memory\n\
                description: 外部系统资源指针\n\
                type: reference\n\
                ---\n\n\
                # Reference Memory\n\n\
                此文件记录外部系统资源的指针。\n\n\
                ## Documentation\n\n\
                _重要文档链接和位置._\n\n\
                ## External Systems\n\n\
                _外部系统访问方式._\n\n\
                ## API References\n\n\
                _API 端点和配置._"
            }
        }
    }
}

/// 记忆文件名映射
pub const MEMORY_FILE_NAMES: &[(&str, &str)] = &[
    ("user", "user.md"),
    ("project", "project.md"),
    ("feedback", "feedback.md"),
    ("reference", "reference.md"),
];

/// 获取记忆文件路径
pub fn get_memory_file_path(config_dir: &Path, memory_type: MemoryType) -> PathBuf {
    config_dir
        .join("memory")
        .join(memory_type.name())
        .with_extension("md")
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Layer5ConsolidationResult {
    pub migrated: usize,
    pub legacy_files: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileMemoryRecallItem {
    pub source: &'static str,
    pub content: String,
    pub score: usize,
}

/// A backend-approved direct-edit target for one typed legacy memory resource.
/// `file` must identify exactly the same resource used by `read_legacy(kind)`
/// and `restore_legacy(kind, ...)`; `directory` supplies its tool scope and
/// working directory. Callers must use this location instead of deriving paths
/// from the Agent's configuration root. No caller-supplied path is accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LegacyMemoryEditLocation {
    pub file: PathBuf,
    pub directory: PathBuf,
}

pub type CanonicalRevision = [Option<(std::time::SystemTime, u64)>; 2];

pub trait FileMemoryAccessOps: Send + Sync {
    fn canonical_revision(&self) -> Option<CanonicalRevision> {
        None
    }
    fn read_canonical(&self, target: MemoryFileTarget) -> std::io::Result<Option<String>>;
    fn read_session(
        &self,
        session_key: &str,
        target: MemoryFileTarget,
    ) -> std::io::Result<Option<String>>;
    fn read_legacy(&self, kind: MemoryType) -> std::io::Result<Option<String>>;
    /// Opt in only when direct tool edits preserve the backend's resource
    /// identity. Unsupported backends must fail before invoking the model.
    fn legacy_edit_location(&self, _kind: MemoryType) -> Result<LegacyMemoryEditLocation> {
        Err(blockcell_core::Error::Storage(
            "backend does not support direct edits".into(),
        ))
    }
    fn restore_legacy(&self, kind: MemoryType, content: &str) -> std::io::Result<()>;
    fn ensure_legacy_dir(&self) -> std::io::Result<()>;
    fn recall(
        &self,
        session_key: Option<&str>,
        query: &str,
        limit: usize,
    ) -> Result<Vec<FileMemoryRecallItem>>;
    fn consolidate_legacy_layer5(&self) -> Result<Layer5ConsolidationResult>;
}

pub type FileMemoryAccessHandle = Arc<dyn FileMemoryAccessOps>;
pub type FileMemoryAccessFactory =
    Arc<dyn Fn(&Paths, KnowledgeIndexFactory) -> Result<FileMemoryAccessHandle> + Send + Sync>;

pub type CanonicalMemoryFileStoreFactory = Arc<
    dyn Fn(&Paths, KnowledgeIndexFactory, Arc<WriteGuard>) -> Result<MemoryFileStoreHandle>
        + Send
        + Sync,
>;

pub type ReviewMemoryFileStoreFactory = Arc<
    dyn Fn(
            &Paths,
            Option<&str>,
            bool,
            KnowledgeIndexFactory,
            Option<Arc<WriteGuard>>,
        ) -> Result<MemoryFileStoreHandle>
        + Send
        + Sync,
>;
