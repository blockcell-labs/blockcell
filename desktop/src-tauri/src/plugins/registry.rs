use super::{
    package::{Manifest, Package},
    runtime::Launch,
};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::Serialize;
use std::{path::Path, sync::Arc};
use uuid::Uuid;

mod data;
mod diagnostics;
mod files;
mod permissions;
pub(super) use data::Retained;
pub(super) use diagnostics::EventKind;

const STALE: &str = "插件状态已经变化，请刷新后重试";
pub(super) const STORAGE_QUOTA: usize = 5 * 1024 * 1024;

enum Replacement {
    Install {
        enable: bool,
        review: Option<(String, Vec<String>)>,
    },
    Rollback,
}

#[cfg(test)]
thread_local! {
    pub(super) static ARCHIVE_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[derive(serde::Deserialize)]
#[serde(tag = "op", rename_all = "lowercase", deny_unknown_fields)]
enum StorageRequest {
    Get { key: String },
    Set { key: String, value: String },
    Delete { key: String },
}

fn db_error(_: rusqlite::Error) -> String {
    "无法访问本机插件库，请检查磁盘空间和目录权限".into()
}

#[derive(Clone, PartialEq, Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ProjectLink {
    pub agent: String,
    pub chat: String,
    pub recent: String,
}

#[derive(Clone, Copy, PartialEq, Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) enum PackageSource {
    Project,
    Official,
    Bundled,
    Zip,
    Unknown,
}

impl PackageSource {
    fn identify(package: &Package, link: Option<&ProjectLink>) -> Self {
        if package.manifest.requires_signature() {
            Self::Official
        } else if package.runnable && package.manifest.id.starts_with("local.demo.") {
            Self::Bundled
        } else if link.is_some() && package.manifest.id.starts_with("local.generated.") {
            Self::Project
        } else {
            Self::Zip
        }
    }

    pub fn check_update(
        self,
        current: Option<&ProjectLink>,
        package: &Package,
        next: Option<&ProjectLink>,
    ) -> Result<(), String> {
        if self != Self::identify(package, next) || current != next {
            return Err("插件来源冲突，不能覆盖已安装版本。请从原项目或原发布渠道更新，或为新插件使用不同标识。".into());
        }
        Ok(())
    }
}

#[derive(Serialize)]
pub(super) struct Installed {
    pub reviewed: bool,
    pub grants: Vec<String>,
    pub adapted: bool,
    pub events: Vec<diagnostics::Event>,
    pub signer: Option<String>,
    pub bytes: u64,
    pub source: PackageSource,
    pub origin: Option<ProjectLink>,
    pub failures: u8,
    pub exits: u8,
    pub runnable: bool,
    pub restriction: Option<String>,
    pub enabled: bool,
    pub manifest: Manifest,
    pub revision: String,
    pub digest: String,
    pub previous: Option<String>,
}

pub(super) struct Registry(pub(super) Connection, std::path::PathBuf);

#[derive(PartialEq)]
pub(super) struct RuntimeSnapshot {
    pub temporary: bool,
    pub manifest: Manifest,
    pub revision: String,
    pub epoch: String,
    digest: String,
    pub(super) installation: Option<String>,
}

#[cfg(test)]
impl RuntimeSnapshot {
    pub fn fixture() -> Arc<Self> {
        Arc::new(Self {
            temporary: false,
            manifest: Package::bundled(false).unwrap().manifest,
            revision: "installed".into(),
            epoch: "test".into(),
            digest: "test".into(),
            installation: None,
        })
    }
}

impl Registry {
    pub fn record_fork(&self, id: &str, source: &str) -> Result<(), String> {
        self.0
            .execute(
                "INSERT INTO plugin_forks(id,source) VALUES (?1,?2)",
                [id, source],
            )
            .map_err(db_error)?;
        Ok(())
    }

    pub fn adapted(&self, id: &str) -> Result<bool, String> {
        self.0
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM plugin_forks WHERE id=?1)",
                [id],
                |row| row.get(0),
            )
            .map_err(db_error)
    }

    pub fn connect_runtime(root: &Path) -> Result<Self, String> {
        #[cfg(windows)]
        super::package::open_entry(root, true).map_err(|reason| reason.to_string())?;
        Connection::open_with_flags(
            root.join("registry.sqlite"),
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
        )
        .map(|db| Self(db, root.to_owned()))
        .map_err(db_error)
    }

    pub fn open(root: &Path) -> Result<Self, String> {
        std::fs::create_dir_all(root).map_err(|_| "无法创建插件目录")?;
        #[cfg(windows)]
        super::package::open_entry(root, true).map_err(|reason| reason.to_string())?;
        let db = Connection::open(root.join("registry.sqlite")).map_err(db_error)?;
        Self::initialize(db, root)
    }

    pub fn preview(
        manifest: &Manifest,
        digest: &str,
        scope: &str,
        allow: bool,
    ) -> Result<(Self, Arc<RuntimeSnapshot>), String> {
        manifest.workspace_view()?;
        let db = Connection::open_in_memory().map_err(db_error)?;
        let registry = Self::initialize(db, Path::new(""))?;
        registry.0.execute_batch(
            "CREATE TABLE session_tools (scope TEXT, capability TEXT, instance TEXT, version TEXT, PRIMARY KEY(scope,capability));
             CREATE TABLE session_secrets (account TEXT PRIMARY KEY, secret BLOB NOT NULL);"
        ).map_err(db_error)?;
        let revision = Uuid::new_v4().to_string();
        let serialized = serde_json::to_string(manifest).map_err(|_| "预览清单无效")?;
        registry
            .0
            .execute(
                "INSERT INTO packages(id,revision,manifest,digest,folder) VALUES(?,?,?,?,'')",
                params![manifest.id, revision, serialized, digest],
            )
            .map_err(db_error)?;
        registry
            .0
            .execute(
                "INSERT INTO plugin_activation VALUES(?,?,?)",
                params![manifest.id, revision, digest],
            )
            .map_err(db_error)?;
        let snapshot = Arc::new(RuntimeSnapshot {
            temporary: true,
            manifest: manifest.clone(),
            epoch: registry.activation_epoch(&revision)?,
            revision,
            digest: digest.to_owned(),
            installation: manifest
                .private_storage()
                .then(|| Uuid::new_v4().to_string()),
        });
        registry.check_snapshot(&snapshot)?;
        if allow {
            registry.grant_preview(
                &snapshot,
                scope,
                &manifest.external().cloned().collect::<Vec<_>>(),
            )?;
        }
        Ok((registry, snapshot))
    }

    pub fn grant_preview(
        &self,
        snapshot: &RuntimeSnapshot,
        scope: &str,
        keys: &[String],
    ) -> Result<(), String> {
        if !snapshot.temporary || !self.0.path().is_none_or(str::is_empty) {
            return Err(STALE.into());
        }
        let tx = self.0.unchecked_transaction().map_err(db_error)?;
        self.check_snapshot(snapshot)?;
        Self::record_review(&tx, &snapshot.revision, scope, &snapshot.manifest, keys)?;
        tx.commit().map_err(db_error)
    }

    fn initialize(db: Connection, root: &Path) -> Result<Self, String> {
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS packages (
            id TEXT PRIMARY KEY, revision TEXT NOT NULL, manifest TEXT NOT NULL,
            digest TEXT NOT NULL, folder TEXT NOT NULL,
            previous_version TEXT, previous_digest TEXT, previous_folder TEXT
        );
        CREATE TABLE IF NOT EXISTS plugin_forks (id TEXT PRIMARY KEY, source TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS market_cache (channel TEXT PRIMARY KEY, envelope BLOB NOT NULL);
        CREATE TABLE IF NOT EXISTS plugin_activation (id TEXT PRIMARY KEY, revision TEXT NOT NULL, digest TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS sdk_grants (revision TEXT, scope TEXT, capability TEXT, PRIMARY KEY(revision,scope,capability));
        DROP TRIGGER IF EXISTS sdk_revoke;
        CREATE TRIGGER IF NOT EXISTS sdk_uninstall AFTER DELETE ON packages BEGIN DELETE FROM sdk_grants WHERE revision=OLD.revision; END;
        CREATE TABLE IF NOT EXISTS plugin_health (revision TEXT PRIMARY KEY, failures INTEGER NOT NULL);
        CREATE TABLE IF NOT EXISTS plugin_events (seq INTEGER PRIMARY KEY, revision TEXT NOT NULL, at INTEGER NOT NULL, kind TEXT NOT NULL, stopped INTEGER NOT NULL);
        CREATE INDEX IF NOT EXISTS plugin_events_revision ON plugin_events(revision,seq);
        CREATE TRIGGER IF NOT EXISTS clear_replaced_events AFTER UPDATE OF revision ON packages WHEN NEW.revision != OLD.revision BEGIN DELETE FROM plugin_events WHERE revision=OLD.revision; END;
        CREATE TRIGGER IF NOT EXISTS clear_removed_events AFTER DELETE ON packages BEGIN DELETE FROM plugin_events WHERE revision=OLD.revision; END;
        CREATE TABLE IF NOT EXISTS plugin_runtime (revision TEXT PRIMARY KEY, epoch TEXT NOT NULL, exits INTEGER NOT NULL DEFAULT 0);
        INSERT OR IGNORE INTO plugin_runtime(revision,epoch) SELECT revision,hex(randomblob(16)) FROM plugin_activation;
        CREATE TRIGGER IF NOT EXISTS new_runtime AFTER INSERT ON plugin_activation BEGIN INSERT OR REPLACE INTO plugin_runtime(revision,epoch) VALUES(NEW.revision,hex(randomblob(16))); END;
        CREATE TRIGGER IF NOT EXISTS update_runtime AFTER UPDATE ON packages BEGIN DELETE FROM plugin_runtime WHERE revision=OLD.revision; END;
        CREATE TRIGGER IF NOT EXISTS remove_runtime AFTER DELETE ON packages BEGIN DELETE FROM plugin_runtime WHERE revision=OLD.revision; END;
        CREATE TABLE IF NOT EXISTS plugin_origins (id TEXT NOT NULL, digest TEXT NOT NULL, agent TEXT NOT NULL, chat TEXT NOT NULL, recent TEXT NOT NULL, PRIMARY KEY(id,digest));
        CREATE TRIGGER IF NOT EXISTS forget_origin AFTER DELETE ON packages BEGIN DELETE FROM plugin_origins WHERE id=OLD.id; END;
        CREATE TRIGGER IF NOT EXISTS reset_health AFTER INSERT ON plugin_activation BEGIN DELETE FROM plugin_health WHERE revision=NEW.revision; END;
        CREATE TRIGGER IF NOT EXISTS reset_updated_health AFTER UPDATE ON packages BEGIN DELETE FROM plugin_health WHERE revision=OLD.revision; END;
        CREATE TRIGGER IF NOT EXISTS reset_removed_health AFTER DELETE ON packages BEGIN DELETE FROM plugin_health WHERE revision=OLD.revision; END;
        CREATE TABLE IF NOT EXISTS plugin_identity (id TEXT PRIMARY KEY, installation TEXT UNIQUE NOT NULL);
        CREATE TABLE IF NOT EXISTS plugin_data (installation TEXT NOT NULL, scope TEXT NOT NULL, key TEXT NOT NULL, value TEXT NOT NULL, PRIMARY KEY(installation,scope,key));
        CREATE TABLE IF NOT EXISTS plugin_retained (token TEXT PRIMARY KEY, partition TEXT UNIQUE NOT NULL, id TEXT NOT NULL, name TEXT NOT NULL, author TEXT NOT NULL, source TEXT NOT NULL, saved INTEGER NOT NULL);
        CREATE VIEW IF NOT EXISTS plugin_usage AS SELECT installation, substr(installation,1,36) AS base,
            SUM(length(CAST(key AS BLOB))+length(CAST(value AS BLOB))) AS bytes FROM plugin_data GROUP BY installation;
        CREATE TRIGGER IF NOT EXISTS forget_identity AFTER DELETE ON packages BEGIN DELETE FROM plugin_identity WHERE id=OLD.id; END;
        CREATE TRIGGER IF NOT EXISTS revoke_update AFTER UPDATE ON packages BEGIN DELETE FROM plugin_activation WHERE id=OLD.id; END;
        CREATE TRIGGER IF NOT EXISTS revoke_remove AFTER DELETE ON packages BEGIN DELETE FROM plugin_activation WHERE id=OLD.id; END;",
        )
        .map_err(db_error)?;
        Ok(Self(db, root.to_owned()))
    }

    fn origin(&self, id: &str, digest: &str) -> Result<Option<ProjectLink>, String> {
        self.0
            .query_row(
                "SELECT agent,chat,recent FROM plugin_origins WHERE id=?1 AND digest=?2",
                [id, digest],
                |row| {
                    Ok(ProjectLink {
                        agent: row.get(0)?,
                        chat: row.get(1)?,
                        recent: row.get(2)?,
                    })
                },
            )
            .optional()
            .map_err(db_error)
    }

    pub fn list(&self) -> Result<Vec<Installed>, String> {
        let usage = self.installed_usage()?;
        let mut query = self
            .0
            .prepare("SELECT manifest,revision,digest,previous_version,plugin_activation.id IS NOT NULL,COALESCE(failures,0),COALESCE(exits,0) FROM packages LEFT JOIN plugin_activation USING(id,revision,digest) LEFT JOIN plugin_health USING(revision) LEFT JOIN plugin_runtime USING(revision) ORDER BY packages.id")
            .map_err(db_error)?;
        let rows = query
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get(3)?,
                    row.get::<_, bool>(4)?,
                    row.get(5)?,
                    row.get(6)?,
                ))
            })
            .map_err(db_error)?;
        rows.map(|row| {
            let (json, revision, digest, previous, enabled, failures, exits) =
                row.map_err(db_error)?;
            let manifest: Manifest = serde_json::from_str(&json).map_err(|_| "本地插件清单损坏")?;
            let checked = self
                .checked_package(&manifest.id, &revision, false)
                .ok()
                .filter(|package| package.manifest == manifest);
            let restriction = match &checked {
                None => Some(
                    "本地包校验失败，不能直接覆盖。可尝试回滚到可信版本，或卸载后重新安装。"
                        .to_owned(),
                ),
                Some(package) => self.allow_execution(package).err(),
            };
            let runnable = restriction.is_none();
            let origin = self.origin(&manifest.id, &digest)?;
            let source = checked
                .as_ref()
                .map(|package| PackageSource::identify(package, origin.as_ref()))
                .unwrap_or(PackageSource::Unknown);
            Ok(Installed {
                reviewed: false,
                grants: Vec::new(),
                adapted: source == PackageSource::Project && self.adapted(&manifest.id)?,
                events: self.events(&revision)?,
                signer: checked.and_then(|package| package.signer),
                bytes: usage.get(&manifest.id).copied().unwrap_or(0),
                source,
                origin,
                failures,
                exits,
                runnable,
                restriction,
                enabled: runnable && enabled,
                manifest,
                revision,
                digest,
                previous,
            })
        })
        .collect()
    }

    pub fn activation_epoch(&self, revision: &str) -> Result<String, String> {
        self.0.query_row("SELECT epoch FROM plugin_runtime JOIN plugin_activation USING(revision) WHERE revision=?1", [revision], |row| row.get(0)).optional().map_err(db_error)?.ok_or_else(|| STALE.into())
    }

    pub fn record_exit(&mut self, revision: &str, epoch: &str) -> Result<u8, String> {
        let tx = self
            .0
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(db_error)?;
        let count: u8 = tx.query_row("UPDATE plugin_runtime SET exits=exits+1 WHERE revision=?1 AND epoch=?2 AND EXISTS(SELECT 1 FROM plugin_activation WHERE revision=?1) RETURNING exits", [revision, epoch], |row| row.get(0)).optional().map_err(db_error)?.ok_or(STALE)?;
        Self::log_event(&tx, revision, EventKind::Exited, count >= 3)?;
        if count >= 3 {
            tx.execute(
                "DELETE FROM plugin_activation WHERE revision=?1",
                [revision],
            )
            .map_err(db_error)?;
        }
        tx.commit().map_err(db_error)?;
        Ok(count)
    }

    pub fn record_launch(
        &mut self,
        revision: &str,
        epoch: &str,
        outcome: Launch,
    ) -> Result<Option<String>, String> {
        if outcome == Launch::Cancelled {
            return Ok(None);
        }
        let tx = self.runtime_tx(revision, epoch)?;
        if outcome == Launch::Unavailable {
            Self::log_event(&tx, revision, EventKind::Unavailable, false)?;
            tx.commit().map_err(db_error)?;
            return Ok(Some(
                "系统浏览器组件未能启动，请重启桌面端后重试。插件未被停用。".into(),
            ));
        }
        if outcome == Launch::Ready {
            Self::log_event(&tx, revision, EventKind::Ready, false)?;
            tx.execute("DELETE FROM plugin_health WHERE revision=?1", [revision])
                .map_err(db_error)?;
            tx.commit().map_err(db_error)?;
            return Ok(None);
        }
        tx.execute("INSERT INTO plugin_health VALUES (?1,1) ON CONFLICT(revision) DO UPDATE SET failures=failures+1", [revision]).map_err(db_error)?;
        let count: u8 = tx
            .query_row(
                "SELECT failures FROM plugin_health WHERE revision=?1",
                [revision],
                |row| row.get(0),
            )
            .map_err(db_error)?;
        let (kind, reason) = if outcome == Launch::TimedOut {
            (EventKind::TimedOut, "插件启动超时")
        } else {
            (EventKind::Failed, "插件启动失败")
        };
        Self::log_event(&tx, revision, kind, count >= 3)?;
        let message = if count >= 3 {
            tx.execute(
                "DELETE FROM plugin_activation WHERE revision=?1",
                [revision],
            )
            .map_err(db_error)?;
            "插件连续 3 次启动失败，已自动停用。可在插件中心重新启用或回滚。".into()
        } else {
            format!("{reason}（{count}/3），可从插件中心重试。")
        };
        tx.commit().map_err(db_error)?;
        Ok(Some(message))
    }

    #[cfg(test)]
    pub fn set_enabled(&self, id: &str, revision: &str, enabled: bool) -> Result<(), String> {
        self.activate_reviewed(id, revision, enabled, None)
    }

    pub fn activate_reviewed(
        &self,
        id: &str,
        revision: &str,
        enabled: bool,
        review: Option<&str>,
    ) -> Result<(), String> {
        let tx = rusqlite::Transaction::new_unchecked(&self.0, TransactionBehavior::Immediate)
            .map_err(db_error)?;
        let changed = if enabled {
            let package = self.checked_package(id, revision, false)?;
            self.allow_execution(&package)?;
            if let Some(scope) = review {
                if !self.granted(revision, scope, "@reviewed")? {
                    Self::record_review(&tx, revision, scope, &package.manifest, &package.manifest.capabilities)?;
                }
            }
            self.0.execute("INSERT OR REPLACE INTO plugin_activation SELECT id,revision,digest FROM packages WHERE id=?1 AND revision=?2 AND digest=?3", [id, revision, &package.digest])
        } else {
            self.0.execute("DELETE FROM plugin_activation WHERE id=?1 AND revision=?2", [id, revision])
        }.map_err(db_error)?;
        if changed != 1 {
            return Err(STALE.into());
        }
        Self::log_event(
            &tx,
            revision,
            if enabled {
                EventKind::Enabled
            } else {
                EventKind::Disabled
            },
            false,
        )?;
        tx.commit().map_err(db_error)
    }

    fn allow_execution(&self, package: &Package) -> Result<(), String> {
        super::online::check_install(&self.0, &package.manifest, None)?;
        if !package.runnable {
            return Err("不符合运行要求：需单个工作区视图、有效的独立 JS 模块及不超过 1 MiB 的脚本和样式；样例标识仅限原版".into());
        }
        Ok(())
    }

    pub fn authorized_package(&self, id: &str, revision: &str) -> Result<Package, String> {
        let package = self.preview_package(id, revision)?;
        if !self.0.query_row("SELECT EXISTS(SELECT 1 FROM plugin_activation WHERE id=?1 AND revision=?2 AND digest=?3)", [id, revision, &package.digest], |row| row.get::<_,bool>(0)).map_err(db_error)? {
            return Err("请先在插件中心启用此版本".into());
        }
        Ok(package)
    }

    pub fn preview_package(&self, id: &str, revision: &str) -> Result<Package, String> {
        let package = self.checked_package(id, revision, false)?;
        self.allow_execution(&package)?;
        Ok(package)
    }

    #[cfg(test)]
    pub fn authorize_open(&self, id: &str, revision: &str) -> Result<Manifest, String> {
        Ok(self.authorized_package(id, revision)?.manifest)
    }

    pub fn runtime_snapshot(
        &self,
        id: &str,
        revision: &str,
    ) -> Result<Arc<RuntimeSnapshot>, String> {
        let package = self.authorized_package(id, revision)?;
        let tx = rusqlite::Transaction::new_unchecked(&self.0, TransactionBehavior::Immediate)
            .map_err(db_error)?;
        let epoch = self.activation_epoch(revision)?;
        let installation = if package.manifest.private_storage() {
            Some(self.storage_identity(&package)?)
        } else {
            None
        };
        let snapshot = RuntimeSnapshot {
            temporary: false,
            manifest: package.manifest,
            digest: package.digest,
            revision: revision.to_owned(),
            epoch,
            installation,
        };
        self.check_snapshot(&snapshot)?;
        tx.commit().map_err(db_error)?;
        Ok(Arc::new(snapshot))
    }

    pub fn check_snapshot(&self, snapshot: &RuntimeSnapshot) -> Result<(), String> {
        let active: bool = self.0.query_row(
            "SELECT EXISTS(SELECT 1 FROM packages JOIN plugin_activation USING(id,revision,digest)
             JOIN plugin_runtime USING(revision) WHERE id=?1 AND revision=?2 AND digest=?3 AND epoch=?4)",
            params![snapshot.manifest.id, snapshot.revision, snapshot.digest, snapshot.epoch],
            |row| row.get(0),
        ).map_err(db_error)?;
        if !active {
            return Err("插件授权已变化，请重新打开".into());
        }
        super::online::check_install(&self.0, &snapshot.manifest, None)
    }

    fn storage_identity(&self, package: &Package) -> Result<String, String> {
        let origin = self.origin(&package.manifest.id, &package.digest)?;
        let source = PackageSource::identify(package, origin.as_ref());
        self.partition(&package.manifest, source, origin.as_ref(), &package.digest)
    }

    fn partition(
        &self,
        manifest: &Manifest,
        source: PackageSource,
        origin: Option<&ProjectLink>,
        digest: &str,
    ) -> Result<String, String> {
        let id = &manifest.id;
        self.0
            .execute(
                "INSERT OR IGNORE INTO plugin_identity VALUES (?1,?2)",
                params![id, Uuid::new_v4().to_string()],
            )
            .map_err(db_error)?;
        let installation: String = self
            .0
            .query_row(
                "SELECT installation FROM plugin_identity WHERE id=?1",
                [id],
                |row| row.get(0),
            )
            .map_err(db_error)?;
        let suffix = source.suffix(origin, digest, manifest.storage_version())?;
        Ok(format!("{installation}{suffix}"))
    }

    #[cfg(test)]
    pub fn storage(
        &self,
        revision: &str,
        scope: &str,
        request: &str,
    ) -> Result<Option<String>, String> {
        let id: String = self
            .0
            .query_row(
                "SELECT id FROM plugin_activation WHERE revision=?1",
                [revision],
                |row| row.get(0),
            )
            .optional()
            .map_err(db_error)?
            .ok_or(STALE)?;
        let snapshot = self.runtime_snapshot(&id, revision)?;
        self.storage_with_commit(&snapshot, scope, request, |tx| {
            tx.commit().map_err(db_error)
        })
    }

    pub fn storage_with_commit(
        &self,
        snapshot: &RuntimeSnapshot,
        scope: &str,
        request: &str,
        commit: impl FnOnce(rusqlite::Transaction<'_>) -> Result<(), String>,
    ) -> Result<Option<String>, String> {
        if !snapshot
            .manifest
            .capabilities
            .iter()
            .any(|name| name == "storage.private")
            || scope.is_empty()
            || request.len() > 400 * 1024
        {
            return Err("存储请求无效".into());
        }
        let operation: StorageRequest =
            serde_json::from_str(request).map_err(|_| "存储请求无效")?;
        let key = match &operation {
            StorageRequest::Get { key }
            | StorageRequest::Set { key, .. }
            | StorageRequest::Delete { key } => key,
        };
        if !super::package::valid_storage_key(key) {
            return Err("存储键无效".into());
        }
        let tx = rusqlite::Transaction::new_unchecked(&self.0, TransactionBehavior::Immediate)
            .map_err(db_error)?;
        self.check_snapshot(snapshot)?;
        let installation = snapshot
            .installation
            .as_deref()
            .ok_or("未授予私有存储权限")?;
        let result = match &operation {
            StorageRequest::Get { .. } => tx
                .query_row(
                    "SELECT value FROM plugin_data WHERE installation=?1 AND scope=?2 AND key=?3",
                    params![installation, scope, key],
                    |row| row.get(0),
                )
                .optional()
                .map_err(db_error)?,
            StorageRequest::Delete { .. } => {
                tx.execute(
                    "DELETE FROM plugin_data WHERE installation=?1 AND scope=?2 AND key=?3",
                    params![installation, scope, key],
                )
                .map_err(db_error)?;
                None
            }
            StorageRequest::Set { value, .. } => {
                if value.len() > 65536 {
                    return Err("单项不能超过 64 KiB".into());
                }
                let used: usize = tx.query_row("SELECT COALESCE(SUM(length(CAST(key AS BLOB))+length(CAST(value AS BLOB))),0) FROM plugin_data WHERE installation=?1 AND scope=?2 AND key<>?3", params![installation, scope, key], |row| row.get(0)).map_err(db_error)?;
                if used + key.len() + value.len() > STORAGE_QUOTA {
                    return Err("工作区插件存储超过 5 MiB".into());
                }
                tx.execute(
                    "INSERT OR REPLACE INTO plugin_data VALUES (?1,?2,?3,?4)",
                    params![installation, scope, key, value],
                )
                .map_err(db_error)?;
                None
            }
        };
        commit(tx)?;
        Ok(result)
    }

    #[cfg(test)]
    pub fn install(&mut self, package: &Package, expected: Option<&str>) -> Result<(), String> {
        self.install_checked(package, expected, None, None)
    }

    #[cfg(test)]
    pub fn install_checked(
        &mut self,
        package: &Package,
        expected: Option<&str>,
        sequence: Option<u64>,
        origin: Option<&ProjectLink>,
    ) -> Result<(), String> {
        self.install_reviewed(package, expected, sequence, origin, false)
    }

    #[cfg(test)]
    pub fn install_reviewed(
        &mut self,
        package: &Package,
        expected: Option<&str>,
        sequence: Option<u64>,
        origin: Option<&ProjectLink>,
        enable: bool,
    ) -> Result<(), String> {
        self.install_scoped(package, expected, sequence, origin, enable, None)
    }

    pub fn install_scoped(
        &mut self,
        package: &Package,
        expected: Option<&str>,
        sequence: Option<u64>,
        origin: Option<&ProjectLink>,
        enable: bool,
        review: Option<(String, Vec<String>)>,
    ) -> Result<(), String> {
        self.replace(
            package,
            expected,
            sequence,
            origin,
            Replacement::Install { enable, review },
        )
    }

    fn replace(
        &mut self,
        package: &Package,
        expected: Option<&str>,
        sequence: Option<u64>,
        origin: Option<&ProjectLink>,
        mode: Replacement,
    ) -> Result<(), String> {
        let rollback = matches!(mode, Replacement::Rollback);
        let tx = rusqlite::Transaction::new_unchecked(&self.0, TransactionBehavior::Immediate)
            .map_err(db_error)?;
        let id = &package.manifest.id;
        if origin.is_some() && !id.starts_with("local.generated.") {
            return Err("仅本机生成的插件可关联项目".into());
        }
        super::online::check_install(&tx, &package.manifest, sequence)?;
        let old = tx.query_row("SELECT revision,digest,manifest,previous_version,previous_digest FROM packages WHERE id=?1", [id], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?, row.get::<_, Option<String>>(3)?, row.get::<_, Option<String>>(4)?))
        }).optional().map_err(db_error)?;
        if expected != old.as_ref().map(|value| value.0.as_str()) {
            return Err(STALE.into());
        }
        let json = serde_json::to_string(&package.manifest).map_err(|_| "插件清单无法保存")?;
        let revision = Uuid::new_v4().to_string();
        let mut obsolete = self.folders(id)?;
        if let Some((old_revision, digest, manifest, previous, prior_digest)) = old {
            let old_link = self.origin(id, &digest)?;
            if rollback
                && (prior_digest.as_ref() != Some(&package.digest)
                    || previous.as_ref() != Some(&package.manifest.version))
            {
                return Err(STALE.into());
            }
            let current: Manifest =
                serde_json::from_str(&manifest).map_err(|_| "本地插件清单损坏")?;
            let current_package =
                self.checked_package(id, &old_revision, false)
                    .and_then(|checked| {
                        if checked.manifest != current {
                            return Err("本机插件清单与归档不一致".into());
                        }
                        Ok(checked)
                    });
            let damaged = current_package.is_err();
            let continuous = current_package.as_ref().is_ok_and(|prior| {
                PackageSource::identify(prior, old_link.as_ref()) != PackageSource::Zip
                    && prior.signer == package.signer
            });
            match current_package {
                Ok(current) => PackageSource::identify(&current, old_link.as_ref()).check_update(
                    old_link.as_ref(),
                    package,
                    origin,
                )?,
                Err(_) if rollback && old_link.as_ref() == origin => (),
                Err(error) => return Err(error),
            }
            if digest == package.digest {
                return Ok(());
            }
            if current.author != package.manifest.author {
                return Err("同一标识的作者发生变化，不允许覆盖".into());
            }
            if !rollback
                && !semver::Version::parse(&package.manifest.version)
                    .map_err(|_| STALE)?
                    .cmp_precedence(&semver::Version::parse(&current.version).map_err(|_| STALE)?)
                    .is_gt()
            {
                return Err("更新必须递增版本号，请使用回滚恢复旧版本".into());
            }
            if current.version == package.manifest.version
                || (previous.as_ref() == Some(&package.manifest.version)
                    && prior_digest.as_ref() != Some(&package.digest))
            {
                return Err("同版本内容不同，请更改版本号后重试".into());
            }
            if !rollback {
                self.migrate_storage(&tx, &current, package, origin)?;
            }
            Self::transfer_grants(&tx, &old_revision, &revision, &package.manifest, continuous)?;
            let folder = self.write_version(package, &revision)?;
            tx.execute("UPDATE packages SET previous_version=?1, previous_digest=digest, previous_folder=folder,
                revision=?2,manifest=?3,digest=?4,folder=?5 WHERE id=?6",
                params![current.version,revision,json,package.digest,folder,id]).map_err(db_error)?;
            if damaged {
                tx.execute("UPDATE packages SET previous_version=NULL,previous_digest=NULL,previous_folder=NULL WHERE id=?1", [id]).map_err(db_error)?;
            } else {
                obsolete.remove(0);
            }
        } else {
            let folder = self.write_version(package, &revision)?;
            tx.execute(
                "INSERT INTO packages(id,revision,manifest,digest,folder) VALUES (?1,?2,?3,?4,?5)",
                params![id, revision, json, package.digest, folder],
            )
            .map_err(db_error)?;
        }
        tx.execute("DELETE FROM plugin_origins WHERE id=?1 AND digest IS NOT (SELECT previous_digest FROM packages WHERE id=?1)", [id]).map_err(db_error)?;
        if let Some(link) = origin {
            tx.execute(
                "INSERT INTO plugin_origins(id,digest,agent,chat,recent) VALUES (?1,?2,?3,?4,?5)",
                params![id, package.digest, link.agent, link.chat, link.recent],
            )
            .map_err(db_error)?;
        }
        if let Replacement::Install {
            review: Some((scope, requested)),
            ..
        } = &mode
        {
            Self::record_review(&tx, &revision, scope, &package.manifest, requested)?;
        }
        if matches!(mode, Replacement::Install { enable: true, .. }) {
            self.allow_execution(package)?;
            tx.execute(
                "INSERT INTO plugin_activation(id,revision,digest) VALUES (?1,?2,?3)",
                params![id, revision, package.digest],
            )
            .map_err(db_error)?;
            Self::log_event(&tx, &revision, EventKind::Enabled, false)?;
        }
        tx.commit().map_err(db_error)?;
        self.discard(id, obsolete);
        Ok(())
    }

    fn checked_package(&self, id: &str, revision: &str, previous: bool) -> Result<Package, String> {
        #[cfg(test)]
        ARCHIVE_READS.with(|count| count.set(count.get() + 1));
        let sql = if previous {
            "SELECT previous_folder,previous_digest FROM packages WHERE id=?1 AND revision=?2 AND previous_folder IS NOT NULL"
        } else {
            "SELECT folder,digest FROM packages WHERE id=?1 AND revision=?2"
        };
        let (folder, digest) = self
            .0
            .query_row(sql, [id, revision], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .optional()
            .map_err(db_error)?
            .ok_or(STALE)?;
        let package = self.read_version(id, &folder)?;
        if package.manifest.id != id || package.digest != digest {
            return Err("本机插件内容校验失败".into());
        }
        Ok(package)
    }

    pub fn export(&self, id: &str, revision: &str) -> Result<Vec<u8>, String> {
        self.checked_package(id, revision, false)?.archive()
    }

    pub fn rollback(&mut self, id: &str, revision: &str) -> Result<(), String> {
        let package = self.checked_package(id, revision, true)?;
        let origin = self.origin(id, &package.digest)?;
        self.replace(
            &package,
            Some(revision),
            None,
            origin.as_ref(),
            Replacement::Rollback,
        )
    }

    #[cfg(test)]
    pub fn remove(&self, id: &str, revision: &str) -> Result<(), String> {
        self.uninstall(id, revision, true)
    }
}
