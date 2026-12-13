//! ResponseCache 的纯工具函数：预览截断、大小格式化、键名清洗。
//!
//! 这些都是无状态的叶子函数，从 `response_cache.rs` 抽出以缩小主文件。
//! 通过父模块 `pub use` 重导出，保持对外路径 `response_cache::*` 不变。

/// 在换行边界截断以保持可读性，确保按字符数（而非字节数）截断
pub fn generate_preview(content: &str, max_chars: usize) -> (String, bool) {
    // 按字符数判断是否需要截断
    let char_count = content.chars().count();
    if char_count <= max_chars {
        return (content.to_string(), false);
    }

    // 在字符边界处截断，查找合适的新行断点
    let char_boundary: usize = content.chars().take(max_chars).map(|c| c.len_utf8()).sum();

    // 在截断范围内查找最后一个换行符，避免在行中间截断
    let truncated = &content[..char_boundary];
    let last_newline = truncated.rfind('\n');

    // 如果找到换行符且位置合理（> 50% 限制），使用它
    let cut_point = last_newline
        .filter(|&pos| pos > char_boundary / 2)
        .unwrap_or(char_boundary);

    (content[..cut_point].to_string(), true)
}

/// 格式化字符数（用于 preview 大小显示）
pub(crate) fn format_chars(size: usize) -> String {
    if size < 1024 {
        format!("{} chars", size)
    } else if size < 1024 * 1024 {
        format!("{:.1}K chars", size as f64 / 1024.0)
    } else {
        format!("{:.1}M chars", size as f64 / (1024.0 * 1024.0))
    }
}

/// 格式化字节数（用于原始内容大小显示）
pub(crate) fn format_bytes(size: usize) -> String {
    if size < 1024 {
        format!("{} B", size)
    } else if size < 1024 * 1024 {
        format!("{:.1} KB", size as f64 / 1024.0)
    } else {
        format!("{:.1} MB", size as f64 / (1024.0 * 1024.0))
    }
}

/// 清理 session_key 用于文件系统路径，并追加哈希后缀保证不同会话的唯一性。
///
/// ## 问题背景
/// `sanitize_tool_use_id` 对 session_key 过于激进：只保留 ascii 字母数字、`-`、`_`，
/// 且截断到 64 字符。不同 session_key（如 `"wechat:user@domain"` 与 `"wechat:user#domain"`）
/// 可能映射到同一目录名，导致 session_recall 跨会话读到错误工具输出。
///
/// ## 解决方案
/// 1. 保留可读前缀（48 字符，留出空间给哈希后缀）
/// 2. 对原始 session_key 计算 8 位十六进制哈希，保证唯一性
/// 3. 即使两个 session_key 清洗后前缀相同，哈希后缀也不同
///
/// ## 使用位置
/// - 写入侧：`runtime::try_persist_large_tool_result`、`response_cache::persist_tool_result`
/// - 读取侧：`tools::session_recall`（需保持相同算法）
pub fn sanitize_session_key(session_key: &str) -> String {
    // 保留可读前缀：仅 ascii 字母数字、-、_，限制 48 字符
    let clean: String = session_key
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .take(48)
        .collect();

    // 使用 SHA-256 稳定哈希后缀保证唯一性和跨版本兼容性
    // （与 tools/session_recall 复用同一实现，避免两边算法漂移）
    let hash_suffix = blockcell_core::stable_hash_session_key(session_key);

    if clean.is_empty() {
        format!("session_{hash_suffix}")
    } else {
        format!("{clean}_{hash_suffix}")
    }
}

/// 清理 tool_use_id 以防止路径注入
///
/// `tool_use_id` 来自 LLM 输出，可能包含：
/// - 路径遍历字符 (`../`, `..\\`)
/// - 换行符 (`\n`, `\r`)
/// - 空字符 (`\0`)
/// - 其他可能导致路径问题的字符
///
/// 清理策略：
/// 1. 只保留字母、数字、连字符和下划线
/// 2. 检查是否为 Windows 保留文件名
/// 3. 限制长度
pub fn sanitize_tool_use_id(tool_use_id: &str) -> String {
    // 移除或替换危险字符
    let sanitized: String = tool_use_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();

    // 如果清理后为空，使用默认值
    if sanitized.is_empty() {
        return format!("tool-{}", uuid::Uuid::new_v4().simple());
    }

    // 限制长度（按字符边界安全截断，避免 panic）
    let result = if sanitized.len() > 64 {
        let boundary = sanitized.floor_char_boundary(64);
        sanitized[..boundary].to_string()
    } else {
        sanitized
    };

    // 检查 Windows 保留文件名
    // CON, PRN, AUX, NUL, COM1-COM9, LPT1-LPT9
    let upper = result.to_uppercase();
    let is_reserved = matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    );

    if is_reserved {
        // 添加后缀避免保留名
        format!("{}-{}", result, uuid::Uuid::new_v4().simple())
    } else {
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_generate_preview_short() {
        let content = "short content";
        let (preview, has_more) = generate_preview(content, 100);
        assert_eq!(preview, content);
        assert!(!has_more);
    }

    #[test]
    fn test_generate_preview_long() {
        let content = "line1\nline2\nline3\nline4\nline5\n";
        let (preview, has_more) = generate_preview(content, 20);
        // 按字符数截断：预览字符数不超过 20
        assert!(preview.chars().count() <= 20);
        assert!(has_more);
        // 应在换行符处截断
        assert!(preview.ends_with('\n') || preview.chars().count() < 20);
    }

    #[test]
    fn test_format_chars() {
        assert_eq!(format_chars(500), "500 chars");
        assert_eq!(format_chars(1024), "1.0K chars");
        assert_eq!(format_chars(1024 * 1024), "1.0M chars");
    }

    #[test]
    fn test_format_bytes() {
        assert_eq!(format_bytes(500), "500 B");
        assert_eq!(format_bytes(1024), "1.0 KB");
        assert_eq!(format_bytes(1024 * 1024), "1.0 MB");
    }

    #[test]
    fn test_generate_preview_utf8_boundary() {
        // 测试按字符数截断：每个中文字符 3 字节
        let content = "你好世界".repeat(1000); // 多字节字符，共 4000 字符 / 12000 字节
        let (preview, has_more) = generate_preview(&content, 100);

        // 预览字符数不超过 100（字节长度可能 > 100，因为每字符 3 字节）
        assert!(preview.chars().count() <= 100);
        assert!(has_more);
        // 确保没有 panic 且字符串有效
        assert!(preview.is_char_boundary(preview.len()));
    }

    #[test]
    fn test_sanitize_tool_use_id() {
        // 正常 ID
        assert_eq!(sanitize_tool_use_id("tool-123"), "tool-123");

        // 包含路径遍历
        let sanitized = sanitize_tool_use_id("../../../etc/passwd");
        assert!(!sanitized.contains(".."));
        assert!(!sanitized.contains("/"));

        // 空字符串生成默认值
        let empty = sanitize_tool_use_id("");
        assert!(empty.starts_with("tool-"));

        // Windows 保留文件名
        let con = sanitize_tool_use_id("CON");
        assert!(con.starts_with("CON-"));
        assert!(con.len() > "CON".len());

        let aux = sanitize_tool_use_id("aux");
        assert!(aux.starts_with("aux-"));

        let com1 = sanitize_tool_use_id("COM1");
        assert!(com1.starts_with("COM1-"));

        let lpt9 = sanitize_tool_use_id("LPT9");
        assert!(lpt9.starts_with("LPT9-"));

        // 非保留名不受影响
        let normal = sanitize_tool_use_id("normal_file");
        assert_eq!(normal, "normal_file");
    }

    #[test]
    fn test_sanitize_session_key_uniqueness() {
        // 不同 session_key 不应映射到同一目录名
        let a = sanitize_session_key("wechat:user@domain");
        let b = sanitize_session_key("wechat:user#domain");
        let c = sanitize_session_key("wechat-user-domain");

        // 三者必须不同（虽然前缀可能相似，但哈希后缀保证唯一性）
        assert_ne!(a, b);
        assert_ne!(a, c);
        assert_ne!(b, c);

        // 同一个 session_key 产生确定性结果
        assert_eq!(sanitize_session_key("test"), sanitize_session_key("test"));
    }

    #[test]
    fn test_sanitize_session_key_format() {
        // 正常 session_key 包含可读前缀 + SHA-256 哈希后缀
        let key = sanitize_session_key("cli:test-session");
        assert!(key.starts_with("clitest-session_"));
        // 哈希后缀为 16 位十六进制（SHA-256 前 64 位）
        let parts: Vec<&str> = key.rsplitn(2, '_').collect();
        assert_eq!(parts[0].len(), 16);
        assert!(parts[0].chars().all(|c| c.is_ascii_hexdigit()));

        // 空 session_key 使用默认前缀
        let empty = sanitize_session_key("");
        assert!(empty.starts_with("session_"));
    }

    #[test]
    fn test_sanitize_session_key_special_chars() {
        // 特殊字符被过滤，但哈希保证唯一性
        let key = sanitize_session_key("a.b/c\\d:e@f");
        // 不包含路径分隔符
        assert!(!key.contains('/'));
        assert!(!key.contains('\\'));
        // 点号、冒号、@ 被过滤
        let prefix_part = key.rsplit_once('_').unwrap().0;
        // 前缀仍然以 '_' 结尾（因为过滤后可能存在 trailing _）
        // 关键是不包含危险字符
        assert!(!prefix_part.contains('.'));
        assert!(!prefix_part.contains('@'));
        assert!(!prefix_part.contains(':'));
    }
}
