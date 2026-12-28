use blockcell_agent::session_metrics::{get_metrics_summary, reset_metrics};
use blockcell_memory::circuit_breaker::{
    get_compact_circuit_breaker, get_dream_circuit_breaker, get_memory_extraction_circuit_breaker,
};
use blockcell_memory::metrics::get_memory_metrics;

#[test]
fn agent_summary_and_reset_use_memory_domain_state() {
    let metrics = get_memory_metrics();
    let breakers = [
        get_compact_circuit_breaker(),
        get_memory_extraction_circuit_breaker(),
        get_dream_circuit_breaker(),
    ];
    metrics.layer1.record_persisted(1000, 100);
    for breaker in breakers {
        breaker.record_failure();
    }
    let summary = get_metrics_summary();
    assert_eq!(summary.layer1.persisted_count, 1);
    assert_eq!(summary.compact_circuit_breaker.failures, 1);
    assert_eq!(summary.memory_extraction_circuit_breaker.failures, 1);
    assert_eq!(summary.dream_circuit_breaker.failures, 1);
    reset_metrics();
    assert_eq!(metrics.layer1.persisted_count(), 0);
    for breaker in breakers {
        assert_eq!(breaker.failure_count(), 0);
    }
}

#[test]
fn learning_summary_observes_workspace_metrics() {
    let temp = tempfile::tempdir().expect("isolated workspace");
    let paths = blockcell_core::Paths::with_base(temp.path().to_path_buf());
    let metrics = blockcell_learning::get_ghost_metrics(&paths);
    metrics.record_episode_captured();
    assert_eq!(
        blockcell_learning::ghost_metrics_summary(&paths).episodes_captured,
        1
    );
}
