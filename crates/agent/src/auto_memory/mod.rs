//! Auto Memory 模块 - Layer 5 自动记忆提取
//!
//! 后台自动提取四种类型的记忆：
//! - User: 用户角色、偏好、知识背景
//! - Project: 项目工作、目标、事件
//! - Feedback: 用户纠正、工作指导
//! - Reference: 外部系统资源指针
//!
//! ## 工具权限矩阵
//! | 工具 | 权限 |
//! |------|------|
//! | Read/Grep/Glob | ✅ 允许 |
//! | Bash | ✅ 只读命令 |
//! | Edit/Write | ✅ 仅 memory 目录 |

pub(crate) mod execution;
mod extractor;
pub mod scanner;

pub use extractor::AutoMemoryExtractor;
#[deprecated(note = "use crate::unified_security_scanner for learned content scanning")]
pub use scanner as deprecated_scanner;
