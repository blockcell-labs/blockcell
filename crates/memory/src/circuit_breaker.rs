//! Circuit Breaker - Protects against cascading failures.
//!
//! Implements the circuit breaker pattern with three states:
//! - **Closed**: Normal operation, all requests pass through
//! - **Open**: Failing fast, all requests are rejected
//! - **HalfOpen**: Testing recovery, limited requests pass through

use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// Circuit breaker states.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum CircuitState {
    /// Normal state - requests pass through.
    Closed,
    /// Open state - requests are rejected.
    Open,
    /// Half-open state - testing recovery.
    HalfOpen,
}

/// Circuit breaker configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CircuitBreakerConfig {
    /// Maximum consecutive failures before opening.
    pub max_failures: u64,
    /// Time to wait before transitioning to half-open.
    pub reset_timeout: Duration,
    /// Maximum calls allowed in half-open state.
    pub half_open_max_calls: u64,
}

impl CircuitBreakerConfig {
    /// 从 blockcell_core 的配置结构创建运行时熔断器配置。
    ///
    /// 将用户配置（`CircuitBreakerSettings`）转换为运行时使用的
    /// `CircuitBreakerConfig`，其中 `half_open_max_calls` 固定为 1。
    pub fn from_memory_config(config: &blockcell_core::config::CircuitBreakerSettings) -> Self {
        Self {
            max_failures: config.max_failures,
            reset_timeout: Duration::from_secs(config.reset_timeout_secs),
            half_open_max_calls: 1,
        }
    }
}

impl Default for CircuitBreakerConfig {
    fn default() -> Self {
        Self {
            max_failures: 3,
            reset_timeout: Duration::from_secs(60),
            half_open_max_calls: 1,
        }
    }
}

enum Phase {
    Closed,
    Open(Instant),
    HalfOpen { admitted: u64 },
}

struct BreakerState {
    phase: Phase,
    failures: u64,
    config: CircuitBreakerConfig,
}

pub struct CircuitBreaker {
    inner: Mutex<BreakerState>,
}

impl CircuitBreaker {
    /// Create a new circuit breaker with the given configuration.
    pub fn new(config: CircuitBreakerConfig) -> Self {
        Self {
            inner: Mutex::new(BreakerState {
                phase: Phase::Closed,
                failures: 0,
                config,
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, BreakerState> {
        self.inner.lock().unwrap_or_else(|error| error.into_inner())
    }

    /// Check if a request should be allowed.
    ///
    /// Returns `true` if the request should proceed, `false` if it should be rejected.
    pub fn allow(&self) -> bool {
        let mut state = self.lock();
        if let Phase::Open(since) = state.phase {
            if since.elapsed() < state.config.reset_timeout {
                return false;
            }
            state.phase = Phase::HalfOpen { admitted: 0 };
            tracing::info!(target: "blockcell.session_metrics.circuit_breaker", "Circuit breaker transitioned to HALF_OPEN");
        }
        let limit = state.config.half_open_max_calls;
        match &mut state.phase {
            Phase::Closed => true,
            Phase::HalfOpen { admitted } if *admitted < limit => {
                *admitted += 1;
                true
            }
            _ => false,
        }
    }

    /// Record a successful operation.
    ///
    /// If in half-open state, transitions to closed.
    pub fn record_success(&self) {
        let mut state = self.lock();
        if matches!(state.phase, Phase::Open(_)) {
            return;
        }
        state.failures = 0;
        if matches!(state.phase, Phase::HalfOpen { .. }) {
            state.phase = Phase::Closed;
            tracing::info!(
                target: "blockcell.session_metrics.circuit_breaker",
                "Circuit breaker recovered to CLOSED state"
            );
        }
    }

    /// Record a failed operation.
    ///
    /// Increments failure count and may transition to open state.
    pub fn record_failure(&self) {
        let mut state = self.lock();
        state.failures = state.failures.saturating_add(1);
        if matches!(state.phase, Phase::HalfOpen { .. }) {
            state.phase = Phase::Open(Instant::now());
            tracing::warn!(
                target: "blockcell.session_metrics.circuit_breaker",
                "Circuit breaker returned to OPEN state after half-open failure"
            );
        } else if state.failures >= state.config.max_failures {
            state.phase = Phase::Open(Instant::now());
            tracing::error!(
                target: "blockcell.session_metrics.circuit_breaker",
                failures = state.failures,
                max_failures = state.config.max_failures,
                "Circuit breaker tripped to OPEN state"
            );
        }
    }

    /// Get the current state.
    pub fn state(&self) -> CircuitState {
        match self.lock().phase {
            Phase::Closed => CircuitState::Closed,
            Phase::Open(_) => CircuitState::Open,
            Phase::HalfOpen { .. } => CircuitState::HalfOpen,
        }
    }

    /// Get the current failure count.
    pub fn failure_count(&self) -> u64 {
        self.lock().failures
    }

    /// 从配置更新熔断器阈值。注意：此方法仅在熔断器初始化时调用，
    /// 不会覆盖运行时状态（如当前失败计数）。
    pub fn apply_config(&self, config: &CircuitBreakerConfig) {
        self.lock().config = config.clone();
    }

    /// Reset the circuit breaker to closed state.
    pub fn reset(&self) {
        let mut state = self.lock();
        state.phase = Phase::Closed;
        state.failures = 0;
    }
}

// ============================================================================
// Global Circuit Breakers for Different Layers
// ============================================================================

/// Layer 4: Compact circuit breaker (快速恢复 - 用户在等待)
///
/// 用户同步操作，需要快速响应
/// 配置: max_failures=3, reset_timeout=60s
static COMPACT_CIRCUIT_BREAKER: OnceLock<CircuitBreaker> = OnceLock::new();

/// Layer 5: Memory Extraction circuit breaker (中等恢复 - 后台操作)
///
/// 后台异步操作，可接受较长恢复时间
/// 配置: max_failures=3, reset_timeout=300s (5 分钟)
static MEMORY_EXTRACTION_CIRCUIT_BREAKER: OnceLock<CircuitBreaker> = OnceLock::new();

/// Layer 6: Dream Consolidation circuit breaker (慢恢复 - 定时任务)
///
/// 定时后台任务，最长冷却期
/// 配置: max_failures=2, reset_timeout=900s (15 分钟)
static DREAM_CIRCUIT_BREAKER: OnceLock<CircuitBreaker> = OnceLock::new();

// ============================================================================
// Circuit Breaker Getter Functions
// ============================================================================

/// Get the global compact circuit breaker (Layer 4).
///
/// 配置: 连续 3 次失败后熔断，60 秒后尝试恢复
pub fn get_compact_circuit_breaker() -> &'static CircuitBreaker {
    COMPACT_CIRCUIT_BREAKER.get_or_init(|| {
        CircuitBreaker::new(CircuitBreakerConfig {
            max_failures: 3,
            reset_timeout: Duration::from_secs(60),
            half_open_max_calls: 1,
        })
    })
}

/// Get the global memory extraction circuit breaker (Layer 5).
///
/// 配置: 连续 3 次失败后熔断，300 秒 (5 分钟) 后尝试恢复
pub fn get_memory_extraction_circuit_breaker() -> &'static CircuitBreaker {
    MEMORY_EXTRACTION_CIRCUIT_BREAKER.get_or_init(|| {
        CircuitBreaker::new(CircuitBreakerConfig {
            max_failures: 3,
            reset_timeout: Duration::from_secs(300),
            half_open_max_calls: 1,
        })
    })
}

/// Get the global dream consolidation circuit breaker (Layer 6).
///
/// 配置: 连续 2 次失败后熔断，900 秒 (15 分钟) 后尝试恢复
/// 失败可能意味着系统性问题，需要更长恢复时间
pub fn get_dream_circuit_breaker() -> &'static CircuitBreaker {
    DREAM_CIRCUIT_BREAKER.get_or_init(|| {
        CircuitBreaker::new(CircuitBreakerConfig {
            max_failures: 2,
            reset_timeout: Duration::from_secs(900),
            half_open_max_calls: 1,
        })
    })
}

/// Reset all circuit breakers to closed state.
pub fn reset_all_circuit_breakers() {
    get_compact_circuit_breaker().reset();
    get_memory_extraction_circuit_breaker().reset();
    get_dream_circuit_breaker().reset();
}

/// 从全局配置更新所有熔断器阈值。仅在熔断器初始化时调用，
/// 不会覆盖运行时状态（如当前失败计数）。
///
/// 调用方必须先确认用户显式配置了 circuitBreaker。这样既能让省略配置时
/// 保留各层独立默认值，也能让用户显式写入 60 秒默认值时真正生效：
/// - L4 Compact:      3 次失败, 60 秒恢复
/// - L5 Extraction:   3 次失败, 300 秒恢复
/// - L6 Dream:        2 次失败, 900 秒恢复
pub fn set_circuit_breaker_configs(config: &CircuitBreakerConfig) {
    get_compact_circuit_breaker().apply_config(config);
    get_memory_extraction_circuit_breaker().apply_config(config);
    get_dream_circuit_breaker().apply_config(config);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;
    use std::time::Duration;

    #[test]
    fn regression_half_open_probe_quota() {
        for limit in [1, 0, 3] {
            let breaker = CircuitBreaker::new(CircuitBreakerConfig {
                max_failures: 1,
                reset_timeout: Duration::ZERO,
                half_open_max_calls: limit,
            });
            breaker.record_failure();
            let admitted = thread::scope(|scope| {
                let probes: Vec<_> = (0..8).map(|_| scope.spawn(|| breaker.allow())).collect();
                probes
                    .into_iter()
                    .map(|probe| u64::from(probe.join().unwrap()))
                    .sum::<u64>()
            });
            assert_eq!(admitted, limit);
        }
    }

    #[test]
    fn test_circuit_breaker_closed_state() {
        let cb = CircuitBreaker::new(CircuitBreakerConfig::default());

        assert_eq!(cb.state(), CircuitState::Closed);
        assert!(cb.allow());

        cb.record_success();
        assert_eq!(cb.state(), CircuitState::Closed);
    }

    #[test]
    fn test_circuit_breaker_open_state() {
        let config = CircuitBreakerConfig {
            max_failures: 2,
            reset_timeout: Duration::from_millis(100),
            half_open_max_calls: 1,
        };
        let cb = CircuitBreaker::new(config);

        // First failure
        cb.record_failure();
        assert_eq!(cb.state(), CircuitState::Closed);

        // Second failure -> Open
        cb.record_failure();
        assert_eq!(cb.state(), CircuitState::Open);
        assert!(!cb.allow());
    }

    #[test]
    fn test_circuit_breaker_half_open_state() {
        let config = CircuitBreakerConfig {
            max_failures: 1,
            reset_timeout: Duration::from_millis(50),
            half_open_max_calls: 1,
        };
        let cb = CircuitBreaker::new(config);

        // Trigger open
        cb.record_failure();
        assert_eq!(cb.state(), CircuitState::Open);

        // Wait for timeout
        thread::sleep(Duration::from_millis(100));

        // Should transition to half-open on next allow
        assert!(cb.allow());
        assert_eq!(cb.state(), CircuitState::HalfOpen);
    }

    #[test]
    fn test_circuit_breaker_recovery() {
        let config = CircuitBreakerConfig {
            max_failures: 1,
            reset_timeout: Duration::from_millis(50),
            half_open_max_calls: 1,
        };
        let cb = CircuitBreaker::new(config);

        // Trigger open
        cb.record_failure();
        assert_eq!(cb.state(), CircuitState::Open);

        // Wait for timeout
        thread::sleep(Duration::from_millis(100));

        // Allow and succeed -> Closed
        assert!(cb.allow());
        cb.record_success();
        assert_eq!(cb.state(), CircuitState::Closed);
    }

    #[test]
    fn test_circuit_breaker_half_open_failure() {
        let config = CircuitBreakerConfig {
            max_failures: 1,
            reset_timeout: Duration::from_millis(50),
            half_open_max_calls: 1,
        };
        let cb = CircuitBreaker::new(config);

        // Trigger open
        cb.record_failure();

        // Wait for timeout
        thread::sleep(Duration::from_millis(100));

        // Allow and fail -> Open
        assert!(cb.allow());
        cb.record_failure();
        assert_eq!(cb.state(), CircuitState::Open);
    }

    // ============================================================================
    // Multi-layer Circuit Breaker Tests
    // ============================================================================

    #[test]
    fn test_global_circuit_breakers_configurations() {
        // 验证所有全局熔断器初始状态为 Closed
        let compact_cb = get_compact_circuit_breaker();
        assert_eq!(compact_cb.state(), CircuitState::Closed);

        let extraction_cb = get_memory_extraction_circuit_breaker();
        assert_eq!(extraction_cb.state(), CircuitState::Closed);

        let dream_cb = get_dream_circuit_breaker();
        assert_eq!(dream_cb.state(), CircuitState::Closed);
    }

    #[test]
    fn test_reset_all_circuit_breakers() {
        // 触发所有熔断器
        for _ in 0..3 {
            get_compact_circuit_breaker().record_failure();
            get_memory_extraction_circuit_breaker().record_failure();
        }
        for _ in 0..2 {
            get_dream_circuit_breaker().record_failure();
        }

        // 验证全部进入 Open 状态
        assert_eq!(get_compact_circuit_breaker().state(), CircuitState::Open);
        assert_eq!(
            get_memory_extraction_circuit_breaker().state(),
            CircuitState::Open
        );
        assert_eq!(get_dream_circuit_breaker().state(), CircuitState::Open);

        // 重置所有熔断器
        reset_all_circuit_breakers();

        // 验证全部回到 Closed 状态
        assert_eq!(get_compact_circuit_breaker().state(), CircuitState::Closed);
        assert_eq!(
            get_memory_extraction_circuit_breaker().state(),
            CircuitState::Closed
        );
        assert_eq!(get_dream_circuit_breaker().state(), CircuitState::Closed);
    }

    #[test]
    fn test_circuit_breaker_independence() {
        // 首先重置所有熔断器确保初始状态
        reset_all_circuit_breakers();

        // 仅触发 Layer 4 Compact 熔断器 (max_failures=3)
        let compact_cb = get_compact_circuit_breaker();
        compact_cb.record_failure();
        compact_cb.record_failure();
        compact_cb.record_failure();

        // 验证 Layer 4 进入 Open 状态
        assert_eq!(compact_cb.state(), CircuitState::Open);

        // 验证 Layer 5/6 保持 Closed 状态（独立性）
        assert_eq!(
            get_memory_extraction_circuit_breaker().state(),
            CircuitState::Closed
        );
        assert_eq!(get_dream_circuit_breaker().state(), CircuitState::Closed);

        // 清理：重置所有熔断器
        reset_all_circuit_breakers();
    }

    // ============================================================================
    // Integration Tests: Circuit Breaker Blocking Operations
    // ============================================================================

    /// Integration test: Circuit breaker blocks operation when Open
    ///
    /// Tests that:
    /// 1. Circuit breaker correctly blocks requests when in Open state
    /// 2. Blocked requests are rejected immediately (no waiting)
    /// 3. Recovery works correctly after timeout
    #[test]
    fn test_circuit_breaker_blocks_operations_when_open() {
        let config = CircuitBreakerConfig {
            max_failures: 1,
            reset_timeout: Duration::from_millis(100),
            half_open_max_calls: 1,
        };
        let cb = CircuitBreaker::new(config);

        // Initially allows operations
        assert!(
            cb.allow(),
            "Circuit breaker should allow operations initially"
        );

        // Trigger open state with one failure
        cb.record_failure();
        assert_eq!(cb.state(), CircuitState::Open);

        // Verify operations are blocked
        assert!(
            !cb.allow(),
            "Circuit breaker should block operations when Open"
        );

        // Multiple calls should all be blocked (fast rejection)
        for _ in 0..10 {
            assert!(!cb.allow(), "All requests should be rejected in Open state");
        }
    }

    /// Integration test: Circuit breaker recovers after timeout
    ///
    /// Tests the full recovery cycle:
    /// 1. Open -> HalfOpen transition after timeout
    /// 2. HalfOpen -> Closed transition on success
    /// 3. Operations resume after recovery
    #[test]
    fn test_circuit_breaker_recovery_cycle() {
        let config = CircuitBreakerConfig {
            max_failures: 1,
            reset_timeout: Duration::from_millis(50),
            half_open_max_calls: 1,
        };
        let cb = CircuitBreaker::new(config);

        // Trigger open state
        cb.record_failure();
        assert_eq!(cb.state(), CircuitState::Open);

        // Operations blocked immediately after failure
        assert!(!cb.allow());

        // Wait for timeout
        thread::sleep(Duration::from_millis(100));

        // First call should transition to HalfOpen and allow
        assert!(
            cb.allow(),
            "Should allow after timeout (HalfOpen transition)"
        );
        assert_eq!(cb.state(), CircuitState::HalfOpen);

        // Record success -> Closed
        cb.record_success();
        assert_eq!(cb.state(), CircuitState::Closed);

        // Operations should resume normally
        assert!(cb.allow(), "Operations should resume after recovery");
    }

    /// Integration test: Circuit breaker handles sustained failures
    ///
    /// Tests behavior when failures continue:
    /// 1. HalfOpen -> Open transition on continued failures
    /// 2. Timeout period increases before next recovery attempt
    #[test]
    fn test_circuit_breaker_sustained_failures() {
        let config = CircuitBreakerConfig {
            max_failures: 1,
            reset_timeout: Duration::from_millis(50),
            half_open_max_calls: 1,
        };
        let cb = CircuitBreaker::new(config);

        // Open the circuit breaker
        cb.record_failure();
        assert_eq!(cb.state(), CircuitState::Open);

        // Wait for timeout -> HalfOpen
        thread::sleep(Duration::from_millis(100));
        assert!(cb.allow());
        assert_eq!(cb.state(), CircuitState::HalfOpen);

        // Failure during HalfOpen -> Open again
        cb.record_failure();
        assert_eq!(cb.state(), CircuitState::Open);

        // Operations blocked again
        assert!(!cb.allow());

        // Need to wait for another timeout cycle
        thread::sleep(Duration::from_millis(100));
        assert!(cb.allow());
        assert_eq!(cb.state(), CircuitState::HalfOpen);
    }

    /// Integration test: Circuit breaker doesn't affect other breakers
    ///
    /// Validates that operations blocked by one circuit breaker
    /// don't affect the state of other circuit breakers.
    #[test]
    fn test_circuit_breaker_operation_isolation() {
        // Reset all to clean state
        reset_all_circuit_breakers();

        // Create local test breakers to avoid affecting globals
        let config1 = CircuitBreakerConfig {
            max_failures: 2,
            reset_timeout: Duration::from_secs(60),
            half_open_max_calls: 1,
        };
        let config2 = CircuitBreakerConfig {
            max_failures: 3,
            reset_timeout: Duration::from_secs(300),
            half_open_max_calls: 1,
        };

        let cb1 = CircuitBreaker::new(config1);
        let cb2 = CircuitBreaker::new(config2);

        // Both allow initially
        assert!(cb1.allow());
        assert!(cb2.allow());

        // Trigger cb1 to Open
        cb1.record_failure();
        cb1.record_failure();
        assert_eq!(cb1.state(), CircuitState::Open);

        // cb1 blocked, cb2 still allows
        assert!(!cb1.allow());
        assert!(cb2.allow(), "cb2 should not be affected by cb1 state");

        // cb2 allows multiple operations
        cb2.record_success();
        cb2.record_success();
        assert!(cb2.allow());

        // cb1 still blocked
        assert!(!cb1.allow());
    }
}
