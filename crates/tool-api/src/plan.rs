use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const MAX_MODULE_FILES: usize = 10;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FunctionalModule {
    pub module: String,
    pub files: Vec<String>,
    pub acceptance: String,
}

impl FunctionalModule {
    pub fn from_step(step: &serde_json::Value) -> Result<Self, &'static str> {
        let spec = Self::deserialize(step).map_err(|_| "requires module, files and acceptance")?;
        if spec.module.is_empty()
            || spec.module.len() > 64
            || spec
                .module
                .chars()
                .any(|ch| !(ch.is_alphanumeric() || matches!(ch, '-' | '_' | '.')))
            || spec.acceptance.trim().is_empty()
            || spec.acceptance.chars().count() > 400
            || step["target"]
                .as_str()
                .is_some_and(|target| !target.is_empty())
        {
            return Err("needs a short module id, acceptance (1–400 characters) and files instead of target");
        }
        if !(1..=MAX_MODULE_FILES).contains(&spec.files.len()) {
            return Err("requires 1–10 workspace-relative files");
        }
        let mut paths = Vec::<PathBuf>::new();
        for file in &spec.files {
            let path = PathBuf::from(file.to_lowercase());
            if file.trim().is_empty()
                || file.len() > 512
                || file.contains('\\')
                || file.chars().any(char::is_control)
                || file.split('/').any(|part| matches!(part, "" | "." | ".."))
                || paths
                    .iter()
                    .any(|other| other.starts_with(&path) || path.starts_with(other))
            {
                return Err("requires distinct workspace-relative file paths without traversal");
            }
            paths.push(path);
        }
        Ok(spec)
    }
}
