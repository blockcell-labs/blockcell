use super::*;

#[test]
fn snapshot_is_authoritative_and_index_failure_is_shared() {
    let temp = tempfile::tempdir().unwrap();
    let paths = Paths::with_base(temp.path().to_owned());
    let attempts = std::sync::atomic::AtomicUsize::new(0);
    let index = |_: &Paths| {
        attempts.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Err(Error::Storage("unavailable".into()))
    };
    let plan = SourceRegistry::default()
        .select(&["user-profile", "knowledge"])
        .unwrap();
    let mut request = KnowledgeRequest::new(&paths, "question", 5);
    request.index = Some(&index);
    request.snapshot = Some((Some("question one"), Some("question two")));
    assert_eq!(plan.retrieve(request).len(), 2);
    assert_eq!(attempts.load(std::sync::atomic::Ordering::SeqCst), 0);
    let mut request = KnowledgeRequest::new(&paths, "question", 5);
    request.index = Some(&index);
    assert!(plan.retrieve(request).is_empty());
    assert_eq!(attempts.load(std::sync::atomic::Ordering::SeqCst), 1);
}

#[test]
fn graph_requires_both_selection_and_host_permission() {
    struct Graph;
    impl blockcell_runtime_api::knowledge_graph::KnowledgeGraphOps for Graph {
        fn search(&self, query: &str, limit: usize) -> Result<Vec<String>> {
            assert_eq!(limit, 1);
            Ok(vec![query.into()])
        }
    }
    let temp = tempfile::tempdir().unwrap();
    let paths = Paths::with_base(temp.path().to_owned());
    let open: GraphFactory = Arc::new(|_| Ok(Arc::new(Graph)));
    let registry = SourceRegistry::default();
    let plan = registry.select(&["knowledge-graph"]).unwrap();
    assert!(plan
        .retrieve(KnowledgeRequest::new(&paths, "query", 1))
        .is_empty());
    let request = || {
        let mut request = KnowledgeRequest::new(&paths, "query", 1);
        request.graph = Some(&open);
        request
    };
    assert!(registry.select(&[]).unwrap().retrieve(request()).is_empty());
    assert_eq!(
        plan.retrieve(request())[0].source,
        RetrievalSource::KnowledgeGraph
    );
}

#[test]
fn item_budget_is_applied_before_section_budget() {
    let text = format!("{} END_MARKER", "detail ".repeat(2000));
    let rendered = RetrievalOrchestrator::render_with_item_cap(
        &[RetrievedItem::new(
            RetrievalSource::CanonicalKnowledge,
            text,
        )],
        500,
    );
    assert!(blockcell_memory::token::estimate_tokens(&rendered) <= 510);
    assert!(!rendered.contains("END_MARKER"));
}

#[test]
fn rank_survives_normalization_and_cross_source_deduplication() {
    let rows = RetrievalOrchestrator::deduplicate(vec![
        RetrievedItem::new(RetrievalSource::ShortTerm, "a match"),
        RetrievedItem::new(RetrievalSource::Session, "z match"),
        RetrievedItem::new(RetrievalSource::Session, "A  match"),
        RetrievedItem::new(RetrievalSource::UserProfile, "profile"),
    ]);
    assert_eq!(
        rows.iter()
            .map(|row| row.content.as_str())
            .collect::<Vec<_>>(),
        ["profile", "z match", "A match"]
    );
}

#[test]
fn selection_distinguishes_defaults_empty_and_invalid_ids() {
    let registry = SourceRegistry::default();
    assert!(registry.select(&[]).unwrap().sources.is_empty());
    assert!(registry.select(&["session", "session"]).is_err());
    assert!(registry.select(&["typo"]).is_err());
    assert_eq!(
        registry
            .select(&blockcell_core::config::KnowledgeSystemConfig::default().source_ids())
            .unwrap()
            .sources
            .len(),
        5
    );
}

struct Extra;
impl KnowledgeSource for Extra {
    fn id(&self) -> &'static str {
        "extra"
    }
    fn search(&self, request: &KnowledgeRequest<'_>) -> Result<Vec<String>> {
        Ok(vec![request.query.to_owned()])
    }
}

#[test]
fn missing_index_does_not_discard_independent_sources() {
    let mut registry = SourceRegistry::default();
    registry.register(Arc::new(Extra)).unwrap();
    assert!(registry.register(Arc::new(Extra)).is_err());
    let temp = tempfile::tempdir().unwrap();
    let paths = Paths::with_base(temp.path().to_owned());
    let plan = registry
        .select(&["knowledge", "extra", "session", "short-term"])
        .unwrap();
    let request = KnowledgeRequest::new(&paths, "question", 3);
    let rows = plan.retrieve(request);
    assert_eq!(
        rows,
        [RetrievedItem::new(
            RetrievalSource::Custom("extra"),
            "question"
        )]
    );
}
