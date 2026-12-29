use super::optional_ghost_memory_provider_factory;
use blockcell_core::{Config, Paths};
use blockcell_memory::ghost_memory_provider::GhostMemoryProviderManager;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};

fn unused_index() -> blockcell_runtime_api::knowledge_index::KnowledgeIndexFactory {
    Arc::new(|_| panic!("construction must not open the index"))
}

#[test]
fn disabled_learning_skips_host_ghost_business_factory_before_construction() {
    let directory = tempfile::tempdir().unwrap();
    let paths = Paths::with_base(directory.path().to_owned());
    let constructions = Arc::new(AtomicUsize::new(0));
    let observed = constructions.clone();
    let factory =
        optional_ghost_memory_provider_factory(Arc::new(move |paths, _, index_factory| {
            observed.fetch_add(1, Ordering::SeqCst);
            Ok(Some(Arc::new(
            GhostMemoryProviderManager::new().with_provider(Arc::new(
                blockcell_storage::local_ghost_memory_provider::LocalFileGhostMemoryProvider::new(
                    paths.clone(),
                    index_factory,
                ),
            )),
        )))
        }));
    let mut config = Config::default();
    config.memory.learning_system.enabled = Some(false);
    // A sub-domain opt-in cannot undo the global learning exclusion.
    config.agents.ghost.learning.enabled = true;
    assert!(factory(&paths, &config, unused_index()).unwrap().is_none());
    assert_eq!(constructions.load(Ordering::SeqCst), 0);
    assert!(
        !paths.workspace().exists(),
        "disabled assembly must not initialize a backend"
    );
}

#[test]
fn enabled_learning_or_explicit_capture_constructs_one_host_ghost_manager() {
    for (enabled, capture) in [(None, true), (Some(true), false), (None, false)] {
        let directory = tempfile::tempdir().unwrap();
        let paths = Paths::with_base(directory.path().to_owned());
        let constructions = Arc::new(AtomicUsize::new(0));
        let observed = constructions.clone();
        let factory = optional_ghost_memory_provider_factory(Arc::new(
            move |actual_paths, config, index_factory| {
                observed.fetch_add(1, Ordering::SeqCst);
                assert!(config.ghost_memory_provider_enabled());
                Ok(Some(Arc::new(GhostMemoryProviderManager::new().with_provider(
                    Arc::new(blockcell_storage::local_ghost_memory_provider::LocalFileGhostMemoryProvider::new(
                        actual_paths.clone(), index_factory,
                    )),
                ))))
            },
        ));
        let mut config = Config::default();
        config.memory.learning_system.enabled = enabled;
        config.agents.ghost.learning.enabled = capture;
        let expected = enabled.unwrap_or(capture);
        assert_eq!(
            factory(&paths, &config, unused_index()).unwrap().is_some(),
            expected
        );
        assert_eq!(constructions.load(Ordering::SeqCst), usize::from(expected));
    }
}

#[test]
fn disabled_learning_does_not_invoke_even_a_failing_host_constructor() {
    let factory = optional_ghost_memory_provider_factory(Arc::new(|_, _, _| {
        panic!("excluded Ghost business constructor must never execute")
    }));
    let mut config = Config::default();
    config.memory.learning_system.enabled = Some(false);
    let directory = tempfile::tempdir().unwrap();
    assert!(factory(
        &Paths::with_base(directory.path().to_owned()),
        &config,
        unused_index()
    )
    .unwrap()
    .is_none());
}

#[test]
fn enabled_learning_preserves_explicit_absent_backend_without_fallback() {
    let constructions = Arc::new(AtomicUsize::new(0));
    let observed = constructions.clone();
    let factory = optional_ghost_memory_provider_factory(Arc::new(move |_, _, _| {
        observed.fetch_add(1, Ordering::SeqCst);
        Ok(None)
    }));
    let directory = tempfile::tempdir().unwrap();
    let mut config = Config::default();
    config.memory.learning_system.enabled = Some(true);
    assert!(factory(
        &Paths::with_base(directory.path().to_owned()),
        &config,
        unused_index()
    )
    .unwrap()
    .is_none());
    assert_eq!(constructions.load(Ordering::SeqCst), 1);
}
