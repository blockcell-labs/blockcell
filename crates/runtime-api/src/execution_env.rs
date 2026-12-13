//! Pure execution environment declarations.
use serde::{Deserialize, Serialize};

/// 工具声明的执行环境：在什么环境里运行、触及哪些外部资源。
///
/// 纯描述性声明，用于审计（`tool/call` 事件、工具调用审计记录），本身不改变工具的执行
/// 方式，也不决定是否需要用户确认（那是 `Tool::requires_confirmation` 的职责）。
///
/// 字符串表示以 [`ExecutionEnvironment::as_str`] 为唯一来源：`Display`、`Serialize` 与
/// `Deserialize` 都走它，避免 `as_str` 与 serde 各写一份而漂移。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ExecutionEnvironment {
    /// 进程内纯计算：不访问文件 / 网络 / 子进程（如时间、上下文查询）。
    #[default]
    InProcess,
    /// 读取本地文件（工作区或已授权目录内）。
    Local,
    /// 写入本地文件（工作区或已授权目录内）。
    WorkspaceWrite,
    /// 访问网络（HTTP 请求 / 抓取 / 搜索 / 消息外发）。
    Network,
    /// 启动本地子进程 / shell（受沙箱限制，如 read-only / workspace-write）。
    Shell,
    /// 无限制本地访问（如以 `full-access` 沙箱运行的 shell、直接 `exec` 的命令）。
    FullAccess,
}

impl ExecutionEnvironment {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InProcess => "in-process",
            Self::Local => "local",
            Self::WorkspaceWrite => "workspace-write",
            Self::Network => "network",
            Self::Shell => "shell",
            Self::FullAccess => "full-access",
        }
    }

    /// 解析 [`as_str`](Self::as_str) 产出的字符串；未知取值返回 `None`。
    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "in-process" => Self::InProcess,
            "local" => Self::Local,
            "workspace-write" => Self::WorkspaceWrite,
            "network" => Self::Network,
            "shell" => Self::Shell,
            "full-access" => Self::FullAccess,
            _ => return None,
        })
    }
}

impl std::fmt::Display for ExecutionEnvironment {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for ExecutionEnvironment {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for ExecutionEnvironment {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct EnvironmentVisitor;

        impl serde::de::Visitor<'_> for EnvironmentVisitor {
            type Value = ExecutionEnvironment;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a tool execution environment string")
            }

            fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Self::Value, E> {
                ExecutionEnvironment::parse(value).ok_or_else(|| {
                    E::unknown_variant(
                        value,
                        &[
                            "in-process",
                            "local",
                            "workspace-write",
                            "network",
                            "shell",
                            "full-access",
                        ],
                    )
                })
            }
        }

        deserializer.deserialize_str(EnvironmentVisitor)
    }
}
