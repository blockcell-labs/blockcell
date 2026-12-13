//! Local toggles.json settings with the original path/mtime/length cache semantics.
use blockcell_core::file_store::{atomic_write, ExclusiveFileLock};
use blockcell_core::{Error, Paths, Result};
use blockcell_runtime_api::toggle_settings::{DisabledToggles, ToggleSettingsOps};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

type TogglesCache = HashMap<PathBuf, (std::time::SystemTime, u64, serde_json::Value)>;
static CACHE: LazyLock<Mutex<TogglesCache>> = LazyLock::new(|| Mutex::new(HashMap::new()));

pub struct JsonToggleSettings {
    path: PathBuf,
    builtin: Option<PathBuf>,
}

impl JsonToggleSettings {
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            builtin: None,
        }
    }

    pub fn for_paths(paths: &Paths) -> Self {
        Self {
            path: paths.toggles_file(),
            builtin: Some(paths.builtin_skills_dir()),
        }
    }

    fn legacy_marker(&self, name: &str) -> std::io::Result<Option<PathBuf>> {
        if Path::new(name).file_name() != Some(std::ffi::OsStr::new(name)) {
            return Ok(None);
        }
        let user = self.path.with_file_name("skills");
        for root in std::iter::once(&user).chain(self.builtin.iter()) {
            let dir = root.join(name);
            match dir.symlink_metadata() {
                Ok(meta) if meta.is_dir() => {
                    let marker = dir.join(".disabled");
                    return Ok(marker.try_exists()?.then_some(marker));
                }
                Ok(_) => continue,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => return Err(error),
            }
        }
        Ok(None)
    }

    fn legacy_markers(&self) -> HashSet<String> {
        let mut markers = HashSet::new();
        let user = self.path.with_file_name("skills");
        for root in self.builtin.iter().chain(std::iter::once(&user)) {
            let Ok(entries) = std::fs::read_dir(root) else {
                continue;
            };
            for entry in entries.flatten() {
                if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                    continue;
                }
                let Ok(name) = entry.file_name().into_string() else {
                    continue;
                };
                let marker = entry.path().join(".disabled");
                if marker.exists() {
                    markers.insert(name);
                } else {
                    markers.remove(&name);
                }
            }
        }
        markers
    }

    fn with_markers(&self, mut store: Value) -> Value {
        for name in self.legacy_markers() {
            if !store["skills"].is_object() {
                store["skills"] = json!({});
            }
            store["skills"][name] = json!(false);
        }
        store
    }

    pub fn effective_store(&self) -> Value {
        self.with_markers(
            cached_toggles_json(&self.path)
                .filter(Value::is_object)
                .unwrap_or_else(|| json!({"skills": {}, "tools": {}})),
        )
    }

    pub fn try_effective_store(&self) -> Result<Value> {
        Ok(self.with_markers(self.read_store()?))
    }

    pub fn check_tool_enabled(&self, name: &str) -> Result<()> {
        if self.read_store()?["tools"][name] == false {
            return Err(Error::PermissionDenied(format!(
                "'{name}' is disabled via toggles"
            )));
        }
        Ok(())
    }

    pub async fn set_skill_enabled(self, name: &str, enabled: bool) -> Result<()> {
        self.set_enabled("skills", name, enabled).await
    }

    pub async fn set_enabled(self, category: &str, name: &str, enabled: bool) -> Result<()> {
        let category = category.to_owned();
        let name = name.to_owned();
        blockcell_core::blocking::spawn_blocking(move || {
            self.write_enabled(&category, &name, enabled)
        })
        .await
        .map_err(|error| Error::Other(error.to_string()))?
    }

    pub(crate) fn write_skill_enabled(&self, name: &str, enabled: bool) -> Result<()> {
        self.write_enabled("skills", name, enabled)
    }

    pub fn write_tool_enabled(&self, name: &str, enabled: bool) -> Result<()> {
        self.write_enabled("tools", name, enabled)
    }

    fn read_store(&self) -> Result<Value> {
        let store: Value = match std::fs::read(&self.path) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|error| {
                Error::Config(format!(
                    "Failed to parse JSON store {}: {error}",
                    self.path.display()
                ))
            })?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                json!({"skills": {}, "tools": {}})
            }
            Err(error) => return Err(error.into()),
        };
        let root = store
            .as_object()
            .ok_or_else(|| Error::Config("Toggle store root must be a JSON object".into()))?;
        for category in ["tools", "skills"] {
            let Some(entries) = root.get(category) else {
                continue;
            };
            let entries = entries.as_object().ok_or_else(|| {
                Error::Config(format!("Toggle store '{category}' must be an object"))
            })?;
            if !entries.values().all(Value::is_boolean) {
                return Err(Error::Config(format!(
                    "Toggle store '{category}' values must be boolean"
                )));
            }
        }
        Ok(store)
    }

    fn write_enabled(&self, category: &str, name: &str, enabled: bool) -> Result<()> {
        if !matches!(category, "skills" | "tools") {
            return Err(Error::Config("category must be 'skills' or 'tools'".into()));
        }
        if name.is_empty() || name.trim() != name {
            return Err(Error::Config("Invalid toggle name".into()));
        }
        let _guard = ExclusiveFileLock::acquire(&self.path.with_extension("lock"))?;
        let mut store = self.read_store()?;
        if store.get(category).is_none() {
            store[category] = json!({});
        }
        let entries = store[category]
            .as_object_mut()
            .ok_or_else(|| Error::Config(format!("Toggle store '{category}' must be an object")))?;
        let marker = if enabled && category == "skills" {
            self.legacy_marker(name)?
        } else {
            None
        };
        let changed = if enabled {
            entries.remove(name).is_some()
        } else {
            entries.insert(name.to_owned(), json!(false)) != Some(Value::Bool(false))
        };
        if changed {
            atomic_write(&self.path, &serde_json::to_vec_pretty(&store)?)?;
            CACHE
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .remove(&self.path);
        }
        if let Some(marker) = marker {
            std::fs::remove_file(marker)?;
        }
        Ok(())
    }
}

fn cached_toggles_json(path: &Path) -> Option<serde_json::Value> {
    let meta = std::fs::metadata(path).ok()?;
    let mtime = meta.modified().ok()?;
    let len = meta.len();
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((t, l, v)) = cache.get(path) {
        if *t == mtime && *l == len {
            return Some(v.clone());
        }
    }
    let val =
        serde_json::from_str::<serde_json::Value>(&std::fs::read_to_string(path).ok()?).ok()?;
    if cache.len() >= 16 {
        cache.clear();
    }
    cache.insert(path.to_path_buf(), (mtime, len, val.clone()));
    Some(val)
}

fn collect_disabled(val: &serde_json::Value, category: &str) -> HashSet<String> {
    val.get(category)
        .and_then(|value| value.as_object())
        .into_iter()
        .flat_map(|items| items.iter())
        .filter_map(|(name, enabled)| (enabled == false).then(|| name.clone()))
        .collect()
}

impl ToggleSettingsOps for JsonToggleSettings {
    fn disabled_for_skill(&self, name: &str) -> DisabledToggles {
        let store = cached_toggles_json(&self.path).unwrap_or_default();
        let mut disabled = DisabledToggles {
            tools: collect_disabled(&store, "tools"),
            skills: HashSet::new(),
        };
        if store["skills"][name] == false || self.legacy_marker(name).ok().flatten().is_some() {
            disabled.skills.insert(name.to_owned());
        }
        disabled
    }

    fn disabled(&self) -> DisabledToggles {
        let value = self.effective_store();
        DisabledToggles {
            tools: collect_disabled(&value, "tools"),
            skills: collect_disabled(&value, "skills"),
        }
    }

    fn disable_skill(&self, name: &str) -> Result<()> {
        self.write_skill_enabled(name, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_toggle_store_blocks_both_writers_without_replacing_contents() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("toggles.json");
        let settings = JsonToggleSettings::new(path.clone());
        for original in [
            "{broken",
            "[]",
            r#"{"tools":[],"extra":42}"#,
            r#"{"skills":null}"#,
            r#"{"tools":{"exec":"false"}}"#,
        ] {
            std::fs::write(&path, original).unwrap();
            assert!(settings.write_tool_enabled("exec", true).is_err());
            assert!(settings.write_skill_enabled("fixture", false).is_err());
            assert!(settings.check_tool_enabled("exec").is_err());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
        }
    }

    #[test]
    fn concurrent_writers_preserve_unrelated_entries_and_unknown_fields() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("toggles.json");
        let settings = JsonToggleSettings::new(path.clone());
        std::fs::write(&path, r#"{"tools":{"other":false},"extra":42}"#).unwrap();
        std::thread::scope(|scope| {
            scope.spawn(|| settings.write_tool_enabled("exec", false).unwrap());
            scope.spawn(|| settings.write_skill_enabled("fixture", false).unwrap());
        });
        assert!(settings.check_tool_enabled("exec").is_err());
        settings.write_tool_enabled("exec", true).unwrap();
        settings.check_tool_enabled("exec").unwrap();
        assert_eq!(
            settings.try_effective_store().unwrap(),
            json!({"tools":{"other":false},"skills":{"fixture":false},"extra":42})
        );
    }

    #[test]
    fn legacy_markers_follow_workspace_overrides_without_changing_other_skills() {
        let temp = tempfile::tempdir().unwrap();
        let paths =
            Paths::with_base_and_workspace(temp.path().join("base"), temp.path().join("custom"));
        let builtin = paths.managed_builtin_skills_dir().join("fixture");
        let user = paths.skills_dir().join("fixture");
        std::fs::create_dir_all(&builtin).unwrap();
        assert_eq!(
            paths.builtin_skills_dir(),
            paths.managed_builtin_skills_dir()
        );
        std::fs::write(builtin.join(".disabled"), "").unwrap();
        let settings = JsonToggleSettings::for_paths(&paths);
        assert!(settings.disabled().skills.contains("fixture"));
        std::fs::create_dir_all(&user).unwrap();
        assert!(!settings.disabled().skills.contains("fixture"));
        settings.disable_skill("other").unwrap();
        std::fs::write(user.join(".disabled"), "").unwrap();
        assert!(settings
            .disabled_for_skill("fixture")
            .skills
            .contains("fixture"));
        std::fs::remove_file(user.join(".disabled")).unwrap();
        assert!(!settings
            .disabled_for_skill("fixture")
            .skills
            .contains("fixture"));
        std::fs::write(user.join(".disabled"), "").unwrap();
        assert!(settings.disabled().skills.contains("fixture"));
        settings.write_skill_enabled("fixture", true).unwrap();
        assert!(!user.join(".disabled").exists());
        assert!(builtin.join(".disabled").exists());
        assert_eq!(
            settings.disabled().skills,
            HashSet::from(["other".to_string()])
        );
    }

    #[test]
    fn selected_path_retains_tool_skill_layout_and_best_effort_read_failures() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("selected/toggles.json");
        let settings = JsonToggleSettings::new(path.clone());
        assert_eq!(settings.disabled(), DisabledToggles::default());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            r#"{"tools":{"exec":false,"read_file":true},"skills":{"before":false},"other":42}"#,
        )
        .unwrap();
        assert!(settings.disabled().tools.contains("exec"));
        settings.disable_skill("after").unwrap();
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["tools"]["exec"], false);
        assert_eq!(saved["skills"]["before"], false);
        assert_eq!(saved["skills"]["after"], false);
        assert_eq!(saved["other"], 42);
        assert!(!temp.path().join("toggles.json").exists());
        std::fs::write(&path, "broken-json").unwrap();
        assert_eq!(settings.disabled(), DisabledToggles::default());
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert_eq!(settings.disabled(), DisabledToggles::default());
        assert!(settings.disable_skill("must_fail").is_err());
    }

    #[test]
    fn unchanged_mtime_and_length_reuses_cached_value_as_before() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("toggles.json");
        let settings = JsonToggleSettings::new(path.clone());
        std::fs::write(&path, r#"{"skills":{"aaaa":false}}"#).unwrap();
        let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
        assert!(settings.disabled().skills.contains("aaaa"));
        std::fs::write(&path, r#"{"skills":{"bbbb":false}}"#).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(modified))
            .unwrap();
        assert!(settings.disabled().skills.contains("aaaa"));
        std::fs::write(&path, r#"{"skills":{"different_length":false}}"#).unwrap();
        assert!(settings.disabled().skills.contains("different_length"));
    }
}
