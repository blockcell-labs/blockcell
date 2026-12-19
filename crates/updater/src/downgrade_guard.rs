//! Old executables cannot be assumed to enforce plugin selections or recognize
//! the Cron unknown-execution quarantine. Never erase either to permit rollback.
use blockcell_core::{Config, Error, Paths, Result};
use std::path::Path;

fn unsafe_downgrade(reason: impl std::fmt::Display) -> Error {
    Error::Validation(format!(
        "Unsafe downgrade: {reason}. Keep the service stopped or use a version supporting these restrictions; do not clear configuration or execution quarantine to bypass this check"
    ))
}

fn check_selection(config: &Config, source: &str) -> Result<()> {
    if !config.plugins.is_default() {
        return Err(unsafe_downgrade(format!(
            "{source} plugins selection cannot be enforced by an unverified older binary"
        )));
    }
    if !config.agents.defaults.plugins.is_default() {
        return Err(unsafe_downgrade(format!("{source} agents.defaults.plugins selection cannot be enforced by an unverified older binary")));
    }
    for (index, agent) in config.agents.list.iter().enumerate() {
        // Disabled/unloaded agents can still hold restrictions and persisted
        // jobs. A downgrade must not silently discard their future policy.
        if !agent.plugins.is_default() {
            return Err(unsafe_downgrade(format!("{source} agents.list[{index}].plugins selection cannot be enforced by an unverified older binary")));
        }
    }
    Ok(())
}

fn exists_or_refuse(path: &Path) -> Result<bool> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err(unsafe_downgrade(format!(
            "cannot inspect downgrade state at {}",
            path.display()
        ))),
    }
}

fn check_execution_quarantine(path: &Path) -> Result<()> {
    if !exists_or_refuse(path)? {
        return Ok(());
    }
    let bytes = std::fs::read(path).map_err(|_| {
        unsafe_downgrade(format!(
            "cannot read Cron execution quarantine {}",
            path.display()
        ))
    })?;
    let journal: serde_json::Value = serde_json::from_slice(&bytes).map_err(|_| {
        unsafe_downgrade(format!(
            "invalid Cron execution quarantine {}",
            path.display()
        ))
    })?;
    if !journal
        .as_object()
        .is_some_and(|entries| entries.is_empty())
    {
        return Err(unsafe_downgrade(format!(
            "unresolved Cron executions in {}; the older binary may replay unknown results",
            path.display()
        )));
    }
    Ok(())
}

fn check_cron_directory(directory: &Path) -> Result<()> {
    check_execution_quarantine(&directory.join("executions.json"))?;
    let path = directory.join("jobs.json");
    if !exists_or_refuse(&path)? {
        return Ok(());
    }
    let bytes = std::fs::read(&path)
        .map_err(|_| unsafe_downgrade(format!("cannot read Cron store {}", path.display())))?;
    let store: blockcell_core::cron::JobStore = serde_json::from_slice(&bytes)
        .map_err(|_| unsafe_downgrade(format!("invalid Cron store {}", path.display())))?;
    if store.version != 1
        || store.jobs.iter().any(|job| {
            use blockcell_core::cron::{ExecutionPolicy, JobStatus};
            job.policy != ExecutionPolicy::default()
                || matches!(
                    job.state.last_status,
                    Some(JobStatus::DeliveryFailed | JobStatus::Cancelled | JobStatus::TimedOut)
                )
        })
    {
        return Err(unsafe_downgrade(format!(
            "older binaries may not recognize Cron records in {}",
            path.display()
        )));
    }
    Ok(())
}

pub(super) fn check(config: &Config, paths: &Paths) -> Result<()> {
    check_selection(config, "captured configuration")?;
    let current_config = paths.config_file();
    if exists_or_refuse(&current_config)? {
        // API saves do not replace the running updater's startup snapshot.
        // Use the ordinary validating parser and never fall back on failure.
        // Parser diagnostics may contain source excerpts/credentials: keep the
        // operator error specific to the path rather than echoing that source.
        let latest = Config::load(&current_config).map_err(|_| {
            unsafe_downgrade(format!(
                "cannot read, parse or validate latest root configuration {}",
                current_config.display()
            ))
        })?;
        check_selection(&latest, "latest disk configuration")?;
    }
    check_cron_directory(&paths.cron_dir())?;
    let agents = paths.base.join("agents");
    if exists_or_refuse(&agents)? {
        let entries = std::fs::read_dir(&agents).map_err(|_| {
            unsafe_downgrade(format!(
                "cannot enumerate persisted Agent directories {}",
                agents.display()
            ))
        })?;
        for entry in entries {
            let entry = entry
                .map_err(|_| unsafe_downgrade("cannot inspect a persisted Agent directory"))?;
            let metadata = std::fs::metadata(entry.path()).map_err(|_| {
                unsafe_downgrade(format!(
                    "cannot inspect persisted Agent directory {}",
                    entry.path().display()
                ))
            })?;
            if metadata.is_dir() {
                check_cron_directory(&entry.path().join("cron"))?;
            }
        }
    }
    Ok(())
}
