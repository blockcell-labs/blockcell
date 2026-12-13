use std::collections::{HashMap, HashSet};

/// 会话级别的内容替换决策状态
///
/// 关键原则：决策一旦做出，永不改变
/// - seenIds 中的 ID，其命运已确定
/// - 已替换的永远替换相同内容 (存储在 replacements Map)
/// - 未替换的永不替换
///   目的：保证 Prompt Cache 前缀稳定
///
/// ## 线程安全性
///
/// 此类型实现了 `Send`（因为内部集合类型是 `Send`），但**不应在多个并发任务间共享**。
///
/// ### 安全使用模式
///
/// 1. **单任务所有权**: 此类型应始终由单个异步任务独占持有
/// 2. **顺序操作**: 所有读写操作应在同一任务中顺序执行
/// 3. **跨 .await 点**: 使用克隆-修改-写回模式，而非共享引用
///
/// ### 为什么不使用 `Arc<RwLock<...>>`？
///
/// 虽然 `Arc<RwLock<ContentReplacementState>>` 可以安全共享，但会破坏 Prompt Cache 语义：
/// - Prompt Cache 要求决策一旦做出就**永不改变**
/// - 共享状态可能导致不同任务看到不同的决策
/// - 这会破坏缓存前缀的稳定性
///
/// ## 在 MemorySystem 中的安全使用模式
///
/// 当前设计通过以下方式确保安全性：
///
/// 1. **独占所有权**: 调用方持有 `MemorySystem` 的独占所有权 (`&mut self`)
/// 2. **顺序执行**: 所有操作都在单个异步任务中顺序执行
/// 3. **克隆-修改-写回模式**: 跨 `.await` 点时使用
///
/// ### 克隆-修改-写回模式示例
///
/// ```ignore
/// // 1. 克隆状态（在 .await 之前）
/// let state = memory_system.content_replacement_state().clone();
/// let mut state_mut = state.clone();
///
/// // 2. 传递副本给异步函数
/// let result = apply_budget_async(&messages, &candidates, &mut state_mut, ...).await;
///
/// // 3. 写回状态（在 .await 之后）
/// *memory_system.content_replacement_state_mut() = state_mut;
/// ```
///
/// ## Forked Agent 使用
///
/// Forked Agent 通过 `clone_state()` 创建独立副本，与父代理状态隔离：
///
/// ```ignore
/// // 在 SubagentOverrides 中设置
/// let overrides = SubagentOverrides {
///     content_replacement_state: Some(parent_state.clone_state()),
///     ..Default::default()
/// };
/// ```
///
/// 这确保了 Forked Agent 的状态修改不会影响父代理的 Prompt Cache 一致性。
#[derive(Debug, Clone)]
pub struct ContentReplacementState {
    /// 已处理的 tool_use_id 集合
    pub seen_ids: HashSet<String>,
    /// id -> 替换内容映射
    pub replacements: HashMap<String, String>,
    /// 插入顺序（用于淘汰最早插入的条目）
    insertion_order: Vec<String>,
    /// 最大条目数限制（来自 Layer1Config）
    max_replacement_entries: usize,
}

/// 最大条目数限制 — 仅用作 Default 回退值，运行时使用 Layer1Config.max_replacement_entries
pub const MAX_REPLACEMENT_ENTRIES: usize = 1000;

/// 可序列化的替换决策记录，写入 transcript
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ContentReplacementRecord {
    /// 替换类型
    pub kind: String,
    /// 工具调用 ID
    pub tool_use_id: String,
    /// 替换后的内容（精确字符串）
    pub replacement: String,
}

impl Default for ContentReplacementState {
    fn default() -> Self {
        Self {
            seen_ids: HashSet::new(),
            replacements: HashMap::new(),
            insertion_order: Vec::new(),
            max_replacement_entries: MAX_REPLACEMENT_ENTRIES,
        }
    }
}

impl ContentReplacementState {
    /// 创建新的状态
    pub fn new() -> Self {
        Self::default()
    }

    /// 创建指定最大条目数的 ContentReplacementState
    pub fn with_max_entries(max_replacement_entries: usize) -> Self {
        Self {
            seen_ids: HashSet::new(),
            replacements: HashMap::new(),
            insertion_order: Vec::new(),
            max_replacement_entries,
        }
    }

    /// 检查是否已处理
    pub fn is_seen(&self, tool_use_id: &str) -> bool {
        self.seen_ids.contains(tool_use_id)
    }

    /// 标记为已处理
    pub fn mark_seen(&mut self, tool_use_id: String) {
        if self.seen_ids.insert(tool_use_id.clone()) {
            self.insertion_order.push(tool_use_id);
        }
        self.prune_if_needed();
    }

    /// 获取替换内容
    pub fn get_replacement(&self, tool_use_id: &str) -> Option<&str> {
        self.replacements.get(tool_use_id).map(|s| s.as_str())
    }

    /// 设置替换内容
    pub fn set_replacement(&mut self, tool_use_id: String, replacement: String) {
        let is_new = !self.seen_ids.contains(&tool_use_id);

        self.seen_ids.insert(tool_use_id.clone());
        self.replacements.insert(tool_use_id.clone(), replacement);

        if is_new {
            self.insertion_order.push(tool_use_id);
        }

        self.prune_if_needed();
    }

    /// 如果超过限制，删除最老的条目
    fn prune_if_needed(&mut self) {
        while self.insertion_order.len() > self.max_replacement_entries {
            if let Some(oldest_id) = self.insertion_order.first().cloned() {
                self.seen_ids.remove(&oldest_id);
                self.replacements.remove(&oldest_id);
                self.insertion_order.drain(0..1);
            } else {
                break;
            }
        }
    }

    /// 克隆状态用于 cache-sharing fork
    pub fn clone_state(&self) -> Self {
        Self {
            seen_ids: self.seen_ids.clone(),
            replacements: self.replacements.clone(),
            insertion_order: self.insertion_order.clone(),
            max_replacement_entries: self.max_replacement_entries,
        }
    }

    /// 清空状态
    pub fn clear(&mut self) {
        self.seen_ids.clear();
        self.replacements.clear();
        self.insertion_order.clear();
    }

    /// 从 transcript 记录重建状态
    ///
    /// 使用 `max_replacement_entries` 参数确保重建后的状态保留
    /// 用户配置的条目上限，而非静默回退到默认值。
    pub fn reconstruct(
        tool_use_ids: &[String],
        records: &[ContentReplacementRecord],
        inherited_replacements: Option<&HashMap<String, String>>,
        max_replacement_entries: usize,
    ) -> Self {
        let mut state = Self::with_max_entries(max_replacement_entries);

        // 收集所有候选 tool_use_id
        for tool_use_id in tool_use_ids {
            state.seen_ids.insert(tool_use_id.clone());
            state.insertion_order.push(tool_use_id.clone());
        }

        // 从 records 恢复 replacements
        for record in records {
            // 将 record 的 tool_use_id 加入 seen_ids，维持 "一旦决定，永不更改" 不变量
            state.seen_ids.insert(record.tool_use_id.clone());
            state
                .replacements
                .insert(record.tool_use_id.clone(), record.replacement.clone());
            // 确保顺序跟踪
            if !state.insertion_order.contains(&record.tool_use_id) {
                state.insertion_order.push(record.tool_use_id.clone());
            }
        }

        // 从继承的 replacements 填充空缺
        if let Some(inherited) = inherited_replacements {
            for (id, replacement) in inherited {
                // 将继承的 ID 也加入 seen_ids
                state.seen_ids.insert(id.clone());
                if !state.replacements.contains_key(id) {
                    state.replacements.insert(id.clone(), replacement.clone());
                    if !state.insertion_order.contains(id) {
                        state.insertion_order.push(id.clone());
                    }
                }
            }
        }

        // 强制执行 max_replacement_entries 限制
        state.prune_if_needed();

        state
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_content_replacement_state() {
        let mut state = ContentReplacementState::default();
        state.seen_ids.insert("tool-1".to_string());
        state
            .replacements
            .insert("tool-1".to_string(), "replacement".to_string());

        let cloned = state.clone_state();
        assert!(cloned.seen_ids.contains("tool-1"));
        assert_eq!(
            cloned.replacements.get("tool-1"),
            Some(&"replacement".to_string())
        );
    }

    #[test]
    fn test_content_replacement_state_seen_tracking() {
        let mut state = ContentReplacementState::default();

        // 初始状态：未处理
        assert!(!state.is_seen("tool-1"));

        // 标记为已处理
        state.mark_seen("tool-1".to_string());
        assert!(state.is_seen("tool-1"));

        // 重复标记不会出问题
        state.mark_seen("tool-1".to_string());
        assert!(state.is_seen("tool-1"));
    }

    #[test]
    fn test_content_replacement_state_replacement() {
        let mut state = ContentReplacementState::default();

        // 设置替换内容
        state.set_replacement("tool-1".to_string(), "replacement content".to_string());

        // 验证替换
        assert!(state.is_seen("tool-1"));
        assert_eq!(state.get_replacement("tool-1"), Some("replacement content"));

        // 未处理的工具没有替换
        assert!(!state.is_seen("tool-2"));
        assert_eq!(state.get_replacement("tool-2"), None);
    }

    #[test]
    fn test_content_replacement_state_reconstruct() {
        let tool_ids = vec!["tool-1".to_string(), "tool-2".to_string()];
        let records = vec![ContentReplacementRecord {
            kind: "persist".to_string(),
            tool_use_id: "tool-1".to_string(),
            replacement: "replacement-1".to_string(),
        }];
        let inherited = Some(&HashMap::from([(
            "tool-3".to_string(),
            "inherited".to_string(),
        )]));

        let state = ContentReplacementState::reconstruct(
            &tool_ids,
            &records,
            inherited,
            MAX_REPLACEMENT_ENTRIES,
        );

        // 验证 tool_ids 中的 ID 被标记为已处理
        assert!(state.is_seen("tool-1"));
        assert!(state.is_seen("tool-2"));

        // 验证替换内容
        assert_eq!(state.get_replacement("tool-1"), Some("replacement-1"));
        assert_eq!(state.get_replacement("tool-3"), Some("inherited"));
    }

    #[test]
    fn test_content_replacement_state_pruning() {
        let mut state = ContentReplacementState::default();

        // 添加超过限制的条目
        for i in 0..MAX_REPLACEMENT_ENTRIES + 100 {
            state.set_replacement(format!("tool-{}", i), format!("content-{}", i));
        }

        // 验证条目数被限制
        assert!(state.seen_ids.len() <= MAX_REPLACEMENT_ENTRIES);
        assert!(state.replacements.len() <= MAX_REPLACEMENT_ENTRIES);
        assert!(state.insertion_order.len() <= MAX_REPLACEMENT_ENTRIES);
    }
}
