use super::{db_error, Installed, Registry, STALE};
use rusqlite::{params, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(in crate::plugins) enum EventKind {
    Ready,
    Unavailable,
    TimedOut,
    Failed,
    Exited,
    SearchUnavailable,
    WindowUnavailable,
    Enabled,
    Disabled,
}

#[derive(Serialize)]
pub(in crate::plugins) struct Event {
    at: i64,
    kind: EventKind,
    stopped: bool,
}

impl Installed {
    pub fn diagnostic_report(&self) -> Result<Vec<u8>, String> {
        serde_json::to_vec_pretty(&serde_json::json!({
            "format": "blockcell.plugin.diagnostics.v1",
            "desktopVersion": env!("CARGO_PKG_VERSION"),
            "platform": std::env::consts::OS,
            "pluginId": self.manifest.id,
            "version": self.manifest.version,
            "source": self.source,
            "runnable": self.runnable,
            "enabled": self.enabled,
            "failures": self.failures,
            "exits": self.exits,
            "events": self.events,
        }))
        .map_err(|_| "诊断报告生成失败".into())
    }
}

impl Registry {
    pub(super) fn events(&self, revision: &str) -> Result<Vec<Event>, String> {
        let mut query = self.0.prepare_cached("SELECT at,kind,stopped FROM plugin_events WHERE revision=?1 ORDER BY seq DESC LIMIT 20").map_err(db_error)?;
        let rows = query
            .query_map([revision], |row| {
                let raw: String = row.get(1)?;
                let at = row.get(0)?;
                let stopped = row.get(2)?;
                Ok(serde_json::from_str(&raw)
                    .ok()
                    .map(|kind| Event { at, kind, stopped }))
            })
            .map_err(db_error)?;
        rows.filter_map(Result::transpose)
            .collect::<Result<_, _>>()
            .map_err(db_error)
    }

    pub(super) fn log_event(
        tx: &Transaction<'_>,
        revision: &str,
        kind: EventKind,
        stopped: bool,
    ) -> Result<(), String> {
        let code = serde_json::to_string(&kind).map_err(|_| "诊断状态无效")?;
        tx.execute(
            "INSERT INTO plugin_events(revision,at,kind,stopped) VALUES(?1,unixepoch(),?2,?3)",
            params![revision, code, stopped],
        )
        .map_err(db_error)?;
        tx.execute("DELETE FROM plugin_events WHERE revision=?1 AND seq < (SELECT seq FROM plugin_events WHERE revision=?1 ORDER BY seq DESC LIMIT 1 OFFSET 19)",[revision]).map_err(db_error)?;
        Ok(())
    }

    pub(super) fn runtime_tx(
        &self,
        revision: &str,
        epoch: &str,
    ) -> Result<Transaction<'_>, String> {
        let tx = Transaction::new_unchecked(&self.0, TransactionBehavior::Immediate)
            .map_err(db_error)?;
        if self.activation_epoch(revision)? != epoch {
            return Err(STALE.into());
        }
        Ok(tx)
    }

    pub fn record_preparation_error(
        &self,
        revision: &str,
        epoch: &str,
        kind: EventKind,
    ) -> Result<(), String> {
        let tx = self.runtime_tx(revision, epoch)?;
        Self::log_event(&tx, revision, kind, false)?;
        tx.commit().map_err(db_error)
    }

    pub fn clear_diagnostics(&self, id: &str, revision: &str) -> Result<(), String> {
        let tx = Transaction::new_unchecked(&self.0, TransactionBehavior::Immediate)
            .map_err(db_error)?;
        let found = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM packages WHERE id=?1 AND revision=?2)",
                [id, revision],
                |row| row.get::<_, bool>(0),
            )
            .map_err(db_error)?;
        if !found {
            return Err(STALE.into());
        }
        tx.execute("DELETE FROM plugin_events WHERE revision=?1", [revision])
            .map_err(db_error)?;
        tx.commit().map_err(db_error)
    }
}
