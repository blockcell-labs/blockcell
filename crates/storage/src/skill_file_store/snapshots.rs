use super::{copy_dir_recursive, SkillFileStore, SkillTarget};
use blockcell_core::Result;
use chrono::Utc;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use uuid::Uuid;

static SNAPSHOT_SEQUENCE: AtomicU64 = AtomicU64::new(0);

fn snapshot_dir_name(skill_name: &str, stamp: &str) -> String {
    let sequence = SNAPSHOT_SEQUENCE.fetch_add(1, Ordering::Relaxed);
    format!(
        "{}_{stamp}_{sequence:020}_{}",
        snapshot_skill_key(skill_name),
        Uuid::new_v4()
    )
}

fn snapshot_skill_key(skill_name: &str) -> String {
    skill_name.replace(['/', '\\'], "~")
}

impl SkillFileStore {
    pub(super) fn snapshot_skill_dir(&self, target: &SkillTarget) -> Result<Option<String>> {
        let source_dir = &target.dir;
        if !source_dir.exists() {
            return Ok(None);
        }
        let snapshot_dir = self.new_snapshot_dir(&target.display_name)?;
        if let Err(error) = copy_dir_recursive(source_dir, &snapshot_dir) {
            if let Err(cleanup_error) = fs::remove_dir_all(&snapshot_dir) {
                tracing::warn!(target: super::LOG_TARGET, path = %snapshot_dir.display(), error = %cleanup_error, "Failed to remove incomplete skill snapshot");
            }
            return Err(error);
        }
        if let Err(error) = self.prune_old_snapshots(&target.display_name) {
            tracing::warn!(target: super::LOG_TARGET, skill = %target.display_name, error = %error, "Failed to prune old skill snapshots");
        }
        Ok(Some(snapshot_dir.to_string_lossy().to_string()))
    }

    fn new_snapshot_dir(&self, skill_name: &str) -> Result<PathBuf> {
        let stamp = Utc::now().format("%Y%m%dT%H%M%S%.3fZ").to_string();
        let dir = self
            .snapshots_dir
            .join(snapshot_dir_name(skill_name, &stamp));
        fs::create_dir_all(&dir)?;
        Ok(dir)
    }

    /// Keep only the most recent snapshots per skill. Every mutation copies the
    /// whole skill directory into `.snapshots`, so without a bound the
    /// directory grows forever.
    fn prune_old_snapshots(&self, skill_name: &str) -> Result<()> {
        const MAX_SNAPSHOTS_PER_SKILL: usize = 20;
        let prefix = format!("{}_", snapshot_skill_key(skill_name));
        let mut names: Vec<String> = Vec::new();
        for entry in fs::read_dir(&self.snapshots_dir)? {
            let entry = entry?;
            let Some(name) = entry.file_name().to_str().map(str::to_string) else {
                continue;
            };
            if name.starts_with(&prefix) {
                names.push(name);
            }
        }
        if names.len() <= MAX_SNAPSHOTS_PER_SKILL {
            return Ok(());
        }
        names.sort();
        let remove_count = names.len() - MAX_SNAPSHOTS_PER_SKILL;
        for name in names.into_iter().take(remove_count) {
            fs::remove_dir_all(self.snapshots_dir.join(name))?;
        }
        Ok(())
    }

    pub(super) fn latest_snapshot_for(&self, skill_name: &str) -> Result<Option<PathBuf>> {
        let prefix = format!("{}_", snapshot_skill_key(skill_name));
        let mut latest: Option<PathBuf> = None;
        for entry in fs::read_dir(&self.snapshots_dir)? {
            let entry = entry?;
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|value| value.to_str()) else {
                continue;
            };
            if !name.starts_with(&prefix) {
                continue;
            }
            if latest
                .as_ref()
                .and_then(|existing| existing.file_name())
                .and_then(|value| value.to_str())
                .map(|existing_name| name > existing_name)
                .unwrap_or(true)
            {
                latest = Some(path);
            }
        }
        Ok(latest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use blockcell_core::Paths;

    #[test]
    fn snapshot_retention_keeps_newest_twenty_for_each_skill() {
        let base = tempfile::tempdir().unwrap();
        let store = SkillFileStore::open(&Paths::with_base(base.path().to_path_buf())).unwrap();
        for index in 0..21 {
            fs::create_dir(store.snapshots_dir.join(format!("group~demo_{index:03}"))).unwrap();
        }
        let other = store.snapshots_dir.join("group~demo2_000");
        fs::create_dir(&other).unwrap();

        store.prune_old_snapshots("group/demo").unwrap();

        assert!(!store.snapshots_dir.join("group~demo_000").exists());
        for index in 1..21 {
            assert!(store
                .snapshots_dir
                .join(format!("group~demo_{index:03}"))
                .is_dir());
        }
        assert!(other.is_dir());
        assert_eq!(
            store.latest_snapshot_for("group/demo").unwrap(),
            Some(store.snapshots_dir.join("group~demo_020"))
        );
    }

    #[test]
    fn failed_snapshot_preserves_completed_snapshots() {
        let base = tempfile::tempdir().unwrap();
        let paths = Paths::with_base(base.path().to_path_buf());
        let store = SkillFileStore::open(&paths).unwrap();
        store.create("example", "Example", "Instructions").unwrap();
        let mut target = store.resolve_existing_skill_target("example").unwrap();
        for _ in 0..20 {
            store.snapshot_skill_dir(&target).unwrap();
        }
        let names = || {
            let mut names: Vec<_> = fs::read_dir(&store.snapshots_dir)
                .unwrap()
                .map(|entry| entry.unwrap().file_name())
                .collect();
            names.sort();
            names
        };
        let before = names();
        // Model a source directory replaced by a file before copying begins.
        target.dir = target.dir.join("SKILL.md");
        assert!(store.snapshot_skill_dir(&target).is_err());
        assert_eq!(
            names(),
            before,
            "failed copy must not evict a completed snapshot"
        );
    }

    #[test]
    fn snapshot_names_are_monotonic_within_same_millisecond() {
        let stamp = "20260803T120000.123Z";

        let first = snapshot_dir_name("restore_skill", stamp);
        let second = snapshot_dir_name("restore_skill", stamp);

        assert!(
            first < second,
            "snapshot names must preserve creation order"
        );
    }
}
