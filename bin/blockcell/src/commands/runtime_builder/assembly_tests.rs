use super::super::agent_catalog;
use super::super::plugin_plan::{HostPluginPlan, Selection};
use super::*;

#[tokio::test]
async fn explicit_registry_assembly_preserves_exclusions_and_injected_pool() -> anyhow::Result<()> {
    let directory = tempfile::tempdir()?;
    let paths = Paths::with_base(directory.path().to_owned());
    paths.ensure_dirs()?;
    let config = Config::default();
    let host = HostPluginPlan::compile(
        Selection {
            only: None,
            exclude: &["tools.data"],
        },
        Selection::default(),
    )?;
    let plan = host.agent("default", Selection::default())?;
    let registry = agent_catalog::build_agent_tool_registry(&plan, &config, None).await?;
    let registries = [registry.evaluation_view(), registry];
    let pool = ProviderPool::from_entries(Vec::new());
    for registry in registries {
        assert!(registry.get("read_file").is_some());
        assert!(registry.get("data_process").is_none());
        assert!(registry
            .builtin_catalog()
            .empty()
            .is_excluded_builtin("data_process"));
        let expected = registry.evaluation_view().tool_names();
        assert_eq!(registry.tool_names(), expected);
        let runtime = RuntimeBuilder::from_registry(&config, &paths, &pool, registry)?;
        assert!(Arc::ptr_eq(runtime.provider_pool(), &pool));
    }
    Ok(())
}
