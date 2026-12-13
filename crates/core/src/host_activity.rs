//! Cooperative cross-process host/writer activity lease. Never delete or replace
//! this lock anchor: every participant must lock the same stable file.
use crate::{Error, Paths, Result};
use fs2::FileExt;
use std::fs::{File, OpenOptions};

#[derive(Debug)]
pub struct HostActivityGuard {
    file: File,
}

impl HostActivityGuard {
    pub fn shared(paths: &Paths) -> Result<Self> {
        Self::acquire(paths, false)
    }
    pub fn exclusive(paths: &Paths) -> Result<Self> {
        Self::acquire(paths, true)
    }

    fn acquire(paths: &Paths, exclusive: bool) -> Result<Self> {
        let path = paths.activity_lock_file();
        let error = |source| {
            Error::Other(format!(
            "host activity lock unavailable at {}: {source}; stop active hosts/writers before downgrade and wait for any active updater to finish", path.display()
        ))
        };
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(error)?;
        }
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&path)
            .map_err(error)?;
        let locked = if exclusive {
            FileExt::try_lock_exclusive(&file)
        } else {
            FileExt::try_lock_shared(&file)
        };
        locked.map_err(error)?;
        Ok(Self { file })
    }
}

impl Drop for HostActivityGuard {
    fn drop(&mut self) {
        let _ = FileExt::unlock(&self.file);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};

    struct Fixture(Paths);

    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let root = std::env::temp_dir().join(format!(
                "blockcell-host-activity-{}-{}-{}",
                std::process::id(),
                chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default(),
                NEXT.fetch_add(1, Ordering::SeqCst)
            ));
            std::fs::create_dir(&root).unwrap();
            Self(Paths::with_base(root))
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0.base);
        }
    }

    fn child_probe(paths: &Paths, mode: &str) -> String {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "host_activity::tests::cross_process_probe",
                "--ignored",
                "--nocapture",
            ])
            .env("BLOCKCELL_HOST_ACTIVITY_TEST_ROOT", &paths.base)
            .env("BLOCKCELL_HOST_ACTIVITY_TEST_MODE", mode)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while child.try_wait().unwrap().is_none() {
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                panic!("activity lock must use nonblocking trylock");
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8(output.stdout).unwrap()
    }

    #[test]
    #[ignore = "subprocess fixture for the four host activity lock tests"]
    fn cross_process_probe() {
        let paths = Paths::with_base(
            std::env::var_os("BLOCKCELL_HOST_ACTIVITY_TEST_ROOT")
                .unwrap()
                .into(),
        );
        let result = match std::env::var("BLOCKCELL_HOST_ACTIVITY_TEST_MODE")
            .unwrap()
            .as_str()
        {
            "shared" => HostActivityGuard::shared(&paths),
            "exclusive" => HostActivityGuard::exclusive(&paths),
            mode => panic!("unexpected mode {mode}"),
        };
        println!(
            "activity-probe={}",
            if result.is_ok() {
                "acquired"
            } else {
                "blocked"
            }
        );
    }

    #[test]
    fn shared_hosts_coexist_but_block_exclusive_in_this_and_another_process() {
        let fixture = Fixture::new();
        let _first = HostActivityGuard::shared(&fixture.0).unwrap();
        let _second = HostActivityGuard::shared(&fixture.0).unwrap();
        assert!(child_probe(&fixture.0, "shared").contains("activity-probe=acquired"));
        assert!(HostActivityGuard::exclusive(&fixture.0).is_err());
        assert!(child_probe(&fixture.0, "exclusive").contains("activity-probe=blocked"));
    }

    #[test]
    fn exclusive_update_blocks_new_hosts_and_other_updaters_across_processes() {
        let fixture = Fixture::new();
        let _update = HostActivityGuard::exclusive(&fixture.0).unwrap();
        assert!(HostActivityGuard::shared(&fixture.0).is_err());
        assert!(HostActivityGuard::exclusive(&fixture.0).is_err());
        assert!(child_probe(&fixture.0, "shared").contains("activity-probe=blocked"));
        assert!(child_probe(&fixture.0, "exclusive").contains("activity-probe=blocked"));
    }

    #[test]
    fn drop_releases_lease_without_deleting_the_stable_lock_inode() {
        let fixture = Fixture::new();
        let shared = HostActivityGuard::shared(&fixture.0).unwrap();
        assert!(HostActivityGuard::exclusive(&fixture.0).is_err());
        drop(shared);
        let exclusive = HostActivityGuard::exclusive(&fixture.0).unwrap();
        assert!(fixture.0.activity_lock_file().exists());
        assert!(HostActivityGuard::shared(&fixture.0).is_err());
        drop(exclusive);
        assert!(fixture.0.activity_lock_file().exists());
        let _shared_again = HostActivityGuard::shared(&fixture.0).unwrap();
        assert!(child_probe(&fixture.0, "shared").contains("activity-probe=acquired"));
    }

    #[test]
    fn agent_lease_uses_root_identity_and_never_truncates_lock_contents() {
        let fixture = Fixture::new();
        let agent = fixture.0.for_agent("lease-probe");
        assert_eq!(agent.activity_lock_file(), fixture.0.activity_lock_file());
        let sentinel = b"lock-file-is-not-state-and-must-not-be-truncated";
        std::fs::write(fixture.0.activity_lock_file(), sentinel).unwrap();
        let shared = HostActivityGuard::shared(&agent).unwrap();
        assert!(HostActivityGuard::exclusive(&fixture.0).is_err());
        assert!(child_probe(&fixture.0, "exclusive").contains("activity-probe=blocked"));
        drop(shared);
        let _exclusive = HostActivityGuard::exclusive(&fixture.0).unwrap();
        assert_eq!(
            std::fs::read(fixture.0.activity_lock_file()).unwrap(),
            sentinel
        );
    }
}
