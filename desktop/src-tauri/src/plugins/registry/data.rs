use super::{
    db_error, Installed, Manifest, Package, PackageSource, ProjectLink, Registry, STALE,
    STORAGE_QUOTA,
};
use rusqlite::{params, OptionalExtension, Transaction, TransactionBehavior};
use serde::Serialize;
use std::collections::HashMap;

#[derive(Serialize)]
pub(in crate::plugins) struct Retained {
    #[serde(rename = "storageVersion")]
    pub storage_version: u32,
    pub token: String,
    pub id: String,
    pub name: String,
    pub source: PackageSource,
    pub bytes: u64,
    pub saved: i64,
    pub digest: Option<String>,
    pub revision: Option<String>,
    pub occupied: bool,
    #[serde(skip)]
    partition: String,
    #[serde(skip)]
    author: String,
}

impl PackageSource {
    pub(super) fn suffix(
        self,
        origin: Option<&ProjectLink>,
        digest: &str,
        version: u32,
    ) -> Result<String, String> {
        let prefix = if version == 1 {
            String::new()
        } else {
            format!(":schema:{version}")
        };
        match self {
            Self::Official | Self::Bundled => Ok(prefix),
            Self::Project => Ok(prefix
                + &format!(
                    ":project:{}",
                    serde_json::to_string(origin.ok_or(STALE)?).map_err(|_| STALE)?
                )),
            Self::Zip => Ok(format!("{prefix}:zip:{digest}")),
            Self::Unknown => Err(STALE.into()),
        }
    }
}

impl Retained {
    fn matches(
        &self,
        manifest: &Manifest,
        source: PackageSource,
        origin: Option<&ProjectLink>,
        digest: &str,
    ) -> bool {
        self.id == manifest.id
            && self.author == manifest.author
            && self.source == source
            && manifest.private_storage()
            && source
                .suffix(origin, digest, manifest.storage_version())
                .is_ok_and(|suffix| self.partition.get(36..) == Some(suffix.as_str()))
    }

    pub fn bind(&mut self, installed: &[Installed]) {
        self.revision = installed
            .iter()
            .find(|item| {
                item.runnable
                    && self.matches(
                        &item.manifest,
                        item.source,
                        item.origin.as_ref(),
                        &item.digest,
                    )
            })
            .map(|item| item.revision.clone());
    }
}

impl Registry {
    pub(super) fn migrate_storage(
        &self,
        tx: &Transaction<'_>,
        current: &Manifest,
        package: &Package,
        origin: Option<&ProjectLink>,
    ) -> Result<(), String> {
        let next = &package.manifest;
        let source = PackageSource::identify(package, origin);
        if source == PackageSource::Zip {
            return Ok(());
        }
        let Some(rules) = next.migration_from(current)? else {
            return Ok(());
        };
        let old = self.partition(current, source, origin, &package.digest)?;
        let new = self.partition(next, source, origin, &package.digest)?;
        if tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM plugin_data WHERE installation=?1)",
                [&new],
                |row| row.get::<_, bool>(0),
            )
            .map_err(db_error)?
        {
            return Err(
                "目标数据版本已有记录，不能覆盖。请使用回滚切回原版本，或先卸载并保留数据。".into(),
            );
        }
        tx.execute("INSERT INTO plugin_data(installation,scope,key,value) SELECT ?1,scope,key,value FROM plugin_data WHERE installation=?2", [&new,&old]).map_err(db_error)?;
        for rename in rules {
            tx.execute(
                "UPDATE plugin_data SET key=?1 WHERE installation=?2 AND key=?3",
                params![rename.to, new, rename.from],
            )
            .map_err(|error| {
                if error.sqlite_error_code() == Some(rusqlite::ErrorCode::ConstraintViolation) {
                    "数据迁移出现同名键，已取消更新并保留原数据".into()
                } else {
                    db_error(error)
                }
            })?;
        }
        if tx.query_row("SELECT EXISTS(SELECT 1 FROM plugin_data WHERE installation=?1 GROUP BY scope HAVING SUM(length(CAST(key AS BLOB))+length(CAST(value AS BLOB))) > ?2)",params![new, STORAGE_QUOTA], |row| row.get::<_,bool>(0)).map_err(db_error)? {
            return Err("迁移后工作区数据超过 5 MiB，已取消更新".into());
        }
        Ok(())
    }

    pub(super) fn installed_usage(&self) -> Result<HashMap<String, u64>, String> {
        let mut query = self.0.prepare("SELECT id,SUM(bytes) FROM plugin_usage JOIN plugin_identity ON base=plugin_identity.installation GROUP BY id").map_err(db_error)?;
        let rows = query
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .map_err(db_error)?;
        rows.collect::<Result<_, _>>().map_err(db_error)
    }

    pub fn retained(&self) -> Result<Vec<Retained>, String> {
        let mut query = self
            .0
            .prepare(
                "SELECT token,id,name,source,bytes,saved,partition,author,
                EXISTS(SELECT 1 FROM plugin_data WHERE installation=(
                    SELECT installation FROM plugin_identity WHERE id=retained.id
                ) || substr(retained.partition,37))
             FROM plugin_retained AS retained JOIN plugin_usage ON partition=installation
             ORDER BY saved DESC,token",
            )
            .map_err(db_error)?;
        let rows = query
            .query_map([], |row| {
                let partition: String = row.get(6)?;
                let suffix = partition.get(36..).unwrap_or_default();
                let (storage_version, suffix) = match suffix.strip_prefix(":schema:") {
                    Some(rest) => {
                        let end = rest.find(':').unwrap_or(rest.len());
                        (rest[..end].parse().unwrap_or(0), &rest[end..])
                    }
                    None => (1, suffix),
                };
                let source = serde_json::from_str(&row.get::<_, String>(3)?)
                    .unwrap_or(PackageSource::Unknown);
                Ok(Retained {
                    storage_version,
                    token: row.get(0)?,
                    id: row.get(1)?,
                    name: row.get(2)?,
                    source,
                    bytes: row.get(4)?,
                    saved: row.get(5)?,
                    digest: suffix.strip_prefix(":zip:").map(str::to_owned),
                    partition,
                    author: row.get(7)?,
                    revision: None,
                    occupied: row.get(8)?,
                })
            })
            .map_err(db_error)?;
        rows.collect::<Result<_, _>>().map_err(db_error)
    }

    fn data_tx(&self, id: &str, revision: &str) -> Result<Transaction<'_>, String> {
        let tx = Transaction::new_unchecked(&self.0, TransactionBehavior::Immediate)
            .map_err(db_error)?;
        tx.query_row(
            "SELECT 1 FROM packages WHERE id=?1 AND revision=?2",
            [id, revision],
            |_| Ok(()),
        )
        .optional()
        .map_err(db_error)?
        .ok_or(STALE)?;
        tx.execute("DELETE FROM plugin_activation WHERE id=?1", [id])
            .map_err(db_error)?;
        Ok(tx)
    }

    fn delete_installed(tx: &Transaction<'_>, id: &str) -> Result<(), String> {
        tx.execute("DELETE FROM plugin_data WHERE substr(installation,1,36)=(SELECT installation FROM plugin_identity WHERE id=?1)", [id]).map_err(db_error)?;
        Ok(())
    }

    pub fn clear_data(&self, id: &str, revision: &str) -> Result<(), String> {
        let tx = self.data_tx(id, revision)?;
        Self::delete_installed(&tx, id)?;
        tx.commit().map_err(db_error)
    }

    pub fn uninstall(&self, id: &str, revision: &str, keep: bool) -> Result<(), String> {
        let tx = self.data_tx(id, revision)?;
        let folders = self.folders(id)?;
        if keep {
            let json: String = tx
                .query_row("SELECT manifest FROM packages WHERE id=?1", [id], |row| {
                    row.get(0)
                })
                .map_err(db_error)?;
            let manifest: Manifest = serde_json::from_str(&json).map_err(|_| STALE)?;
            let source = match self.checked_package(id, revision, false) {
                Ok(package) if package.manifest == manifest => {
                    PackageSource::identify(&package, self.origin(id, &package.digest)?.as_ref())
                }
                _ => PackageSource::Unknown,
            };
            tx.execute("INSERT INTO plugin_retained(token,partition,id,name,author,source,saved)
                SELECT hex(randomblob(16)),plugin_usage.installation,?1,?2,?3,?4,unixepoch() FROM plugin_usage JOIN plugin_identity ON base=plugin_identity.installation WHERE id=?1",
                params![id,manifest.name,manifest.author,serde_json::to_string(&source).map_err(|_| STALE)?]).map_err(db_error)?;
        } else {
            Self::delete_installed(&tx, id)?;
        }
        tx.execute(
            "DELETE FROM packages WHERE id=?1 AND revision=?2",
            [id, revision],
        )
        .map_err(db_error)?;
        tx.commit().map_err(db_error)?;
        self.discard(id, folders);
        Ok(())
    }

    pub fn restore_data(&self, id: &str, revision: &str, token: &str) -> Result<(), String> {
        let tx = self.data_tx(id, revision)?;
        let record = self
            .retained()?
            .into_iter()
            .find(|entry| entry.token == token)
            .ok_or(STALE)?;
        let package = self.preview_package(id, revision)?;
        let origin = self.origin(id, &package.digest)?;
        let source = PackageSource::identify(&package, origin.as_ref());
        if !record.matches(&package.manifest, source, origin.as_ref(), &package.digest) {
            return Err("插件来源不匹配，不能恢复数据".into());
        }
        let destination = self.storage_identity(&package)?;
        if tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM plugin_data WHERE installation=?1)",
                [&destination],
                |row| row.get::<_, bool>(0),
            )
            .map_err(db_error)?
        {
            return Err(
                "当前版本已有数据，不能覆盖。请先卸载并保留现有数据，或确认不需要后清空。".into(),
            );
        }
        tx.execute(
            "UPDATE plugin_data SET installation=?1 WHERE installation=?2",
            [destination, record.partition],
        )
        .map_err(db_error)?;
        tx.execute("DELETE FROM plugin_retained WHERE token=?1", [token])
            .map_err(db_error)?;
        tx.commit().map_err(db_error)
    }

    pub fn discard_data(&self, token: &str) -> Result<(), String> {
        let tx = Transaction::new_unchecked(&self.0, TransactionBehavior::Immediate)
            .map_err(db_error)?;
        tx.execute("DELETE FROM plugin_data WHERE installation=(SELECT partition FROM plugin_retained WHERE token=?1)",[token]).map_err(db_error)?;
        if tx
            .execute("DELETE FROM plugin_retained WHERE token=?1", [token])
            .map_err(db_error)?
            != 1
        {
            return Err(STALE.into());
        }
        tx.commit().map_err(db_error)
    }

    pub fn legacy_bytes(&self) -> Result<u64, String> {
        self.0.query_row("SELECT COALESCE(SUM(bytes),0) FROM plugin_usage WHERE base NOT IN (SELECT installation FROM plugin_identity) AND installation NOT IN (SELECT partition FROM plugin_retained)",[],|row|row.get(0)).map_err(db_error)
    }

    pub fn clean_legacy(&self) -> Result<(), String> {
        self.0.execute("DELETE FROM plugin_data WHERE substr(installation,1,36) NOT IN (SELECT installation FROM plugin_identity) AND installation NOT IN (SELECT partition FROM plugin_retained)",[]).map_err(db_error)?;
        Ok(())
    }
}
