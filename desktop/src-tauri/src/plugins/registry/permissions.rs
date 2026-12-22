use super::{db_error, Installed, Manifest, Registry, RuntimeSnapshot, STALE};
use rusqlite::{params, OptionalExtension, Transaction};

impl Manifest {
    pub fn external(&self) -> impl Iterator<Item = &String> {
        self.capabilities.iter().filter(|name| {
            *name == "llm.chat"
                || name.starts_with("http.request:")
                || name.starts_with("mcp.call:")
        })
    }
}

impl Registry {
    pub fn session_tool(
        &self,
        snapshot: &RuntimeSnapshot,
        scope: &str,
        capability: &str,
        instance: &str,
    ) -> Result<Option<String>, String> {
        if !snapshot.temporary || !self.granted(&snapshot.revision, scope, capability)? {
            return Ok(None);
        }
        self.0
            .query_row(
                "SELECT version FROM session_tools WHERE scope=? AND capability=? AND instance=?",
                params![scope, capability, instance],
                |row| row.get(0),
            )
            .optional()
            .map_err(db_error)
    }

    pub fn allow_session_tool(
        &self,
        snapshot: &RuntimeSnapshot,
        scope: &str,
        capability: &str,
        instance: &str,
        version: &str,
    ) -> Result<(), String> {
        self.check_snapshot(snapshot)?;
        if !snapshot.temporary
            || !capability.starts_with("mcp.call:")
            || instance.is_empty()
            || version.is_empty()
            || !self.granted(&snapshot.revision, scope, capability)?
        {
            return Err(STALE.into());
        }
        self.0
            .execute(
                "INSERT OR REPLACE INTO session_tools VALUES(?,?,?,?)",
                params![scope, capability, instance, version],
            )
            .map_err(db_error)?;
        Ok(())
    }

    pub fn granted(&self, revision: &str, scope: &str, capability: &str) -> Result<bool, String> {
        self.0.query_row("SELECT EXISTS(SELECT 1 FROM sdk_grants WHERE revision=? AND scope=? AND capability=?)",
            params![revision,scope,capability], |row| row.get(0)).map_err(db_error)
    }

    pub fn scoped_list(&self, scope: Option<&str>) -> Result<Vec<Installed>, String> {
        let mut packages = self.list()?;
        if let Some(scope) = scope {
            let mut query = self.0.prepare("SELECT capability FROM sdk_grants WHERE revision=? AND scope=? ORDER BY capability").map_err(db_error)?;
            for item in &mut packages {
                let rows = query
                    .query_map(params![item.revision, scope], |row| row.get::<_, String>(0))
                    .map_err(db_error)?;
                for row in rows {
                    let name = row.map_err(db_error)?;
                    if name == "@reviewed" {
                        item.reviewed = true;
                    } else if item.manifest.external().any(|entry| entry == &name) {
                        item.grants.push(name);
                    }
                }
            }
        }
        Ok(packages)
    }

    pub(super) fn record_review(
        tx: &Transaction<'_>,
        revision: &str,
        scope: &str,
        manifest: &Manifest,
        requested: &[String],
    ) -> Result<(), String> {
        if scope.is_empty() {
            return Err(STALE.into());
        }
        for name in manifest
            .external()
            .filter(|entry| requested.contains(entry))
            .map(String::as_str)
            .chain(["@reviewed"])
        {
            tx.execute(
                "INSERT OR IGNORE INTO sdk_grants VALUES(?,?,?)",
                params![revision, scope, name],
            )
            .map_err(db_error)?;
        }
        Ok(())
    }

    pub(super) fn transfer_grants(
        tx: &Transaction<'_>,
        old: &str,
        next: &str,
        manifest: &Manifest,
        continuous: bool,
    ) -> Result<(), String> {
        if continuous {
            for name in manifest.external().map(String::as_str).chain(["@reviewed"]) {
                tx.execute("INSERT INTO sdk_grants SELECT ?,scope,capability FROM sdk_grants WHERE revision=? AND capability=?",params![next,old,name]).map_err(db_error)?;
            }
        }
        tx.execute("DELETE FROM sdk_grants WHERE revision=?", [old])
            .map_err(db_error)?;
        Ok(())
    }

    pub fn change_grants(
        &self,
        id: &str,
        revision: &str,
        scope: &str,
        keys: &[String],
        allow: bool,
        epoch: Option<&str>,
    ) -> Result<(), String> {
        let tx = self.0.unchecked_transaction().map_err(db_error)?;
        let package = self.checked_package(id, revision, false)?;
        if scope.is_empty()
            || keys
                .iter()
                .any(|key| !package.manifest.external().any(|entry| entry == key))
            || allow && keys.is_empty()
        {
            return Err("未声明该权限".into());
        }
        if let Some(expected) = epoch {
            if self.activation_epoch(revision)? != expected {
                return Err(STALE.into());
            }
        }
        if !allow {
            tx.execute(
                "UPDATE plugin_runtime SET epoch=hex(randomblob(16)) WHERE revision=?",
                [revision],
            )
            .map_err(db_error)?;
            if keys.is_empty() {
                tx.execute(
                    "DELETE FROM sdk_grants WHERE revision=? AND scope=?",
                    params![revision, scope],
                )
                .map_err(db_error)?;
            }
            for name in keys {
                tx.execute(
                    "DELETE FROM sdk_grants WHERE revision=? AND scope=? AND capability=?",
                    params![revision, scope, name],
                )
                .map_err(db_error)?;
            }
        }
        Self::record_review(
            &tx,
            revision,
            scope,
            &package.manifest,
            if allow { keys } else { &[] },
        )?;
        tx.commit().map_err(db_error)
    }
}
