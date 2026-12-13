use super::plugin_plan::HostPluginPlan;
use blockcell_core::{config::write_raw_validated_config_json5, Config, Error, Result};
use std::path::Path;

fn validate(config: &Config) -> Result<()> {
    HostPluginPlan::from_config(config)
        .map(|_| ())
        .map_err(|error| Error::Config(error.to_string()))
}

pub(super) fn load(path: &Path) -> Result<Config> {
    let config = Config::load(path)?;
    validate(&config)?;
    Ok(config)
}

pub(super) fn save(config: &Config, path: &Path) -> Result<()> {
    config.save_checked(path, validate)
}

pub(super) fn save_raw(path: &Path, content: &str) -> Result<()> {
    write_raw_validated_config_json5(path, content, validate).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_validation_rejects_unknown_backends_before_any_commit() -> anyhow::Result<()> {
        let directory = tempfile::tempdir()?;
        let path = directory.path().join("config.json5");
        let initial = "{ // retained\n plugins: { only: [] } }";
        save_raw(&path, initial)?;
        for raw in [
            "{memory:{storeBackend:'missing'}}",
            "{memory:{knowledgeSystem:{sources:['missing']}}}",
        ] {
            let candidate = blockcell_core::config::validate_config_json5_str(raw)?;
            assert!(save(&candidate, &path).is_err());
            assert!(save_raw(&path, raw).is_err());
            assert_eq!(std::fs::read_to_string(&path)?, initial);
        }
        Ok(())
    }
}
