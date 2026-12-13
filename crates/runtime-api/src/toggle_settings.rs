//! Host-selected tool/skill toggle settings. No JSON or filesystem implementation.
use blockcell_core::{Paths, Result};
use std::collections::HashSet;
use std::sync::Arc;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DisabledToggles {
    pub tools: HashSet<String>,
    pub skills: HashSet<String>,
}

pub trait ToggleSettingsOps: Send + Sync {
    fn disabled(&self) -> DisabledToggles;
    fn disabled_for_skill(&self, _name: &str) -> DisabledToggles {
        self.disabled()
    }
    fn disable_skill(&self, name: &str) -> Result<()>;
}

pub type ToggleSettingsHandle = Arc<dyn ToggleSettingsOps>;
pub type ToggleSettingsFactory = Arc<dyn Fn(&Paths) -> ToggleSettingsHandle + Send + Sync>;
