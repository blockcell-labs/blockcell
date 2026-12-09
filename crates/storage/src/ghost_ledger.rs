use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use blockcell_core::{Error, Result};
use chrono::Utc;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

const REVIEW_RETRY_DELAYS_SECS: [i64; 2] = [60, 300];

pub struct RecordedGhostReview {
    pub run_id: String,
    pub dead_lettered: bool,
}

pub enum ReviewFailureKind {
    Retryable,
    Permanent,
}

#[derive(Clone)]
pub struct GhostLedger {
    pub(crate) inner: Arc<Mutex<Connection>>,
    #[allow(dead_code)]
    db_path: PathBuf,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GhostEpisodeSource {
    pub source_type: String,
    pub source_key: String,
    pub role: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct NewGhostEpisode {
    pub boundary_kind: String,
    pub subject_key: Option<String>,
    pub status: String,
    pub summary: String,
    #[serde(default)]
    pub metadata: Value,
    #[serde(default)]
    pub sources: Vec<GhostEpisodeSource>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GhostEpisodeRecord {
    pub id: String,
    pub boundary_kind: String,
    pub subject_key: Option<String>,
    pub status: String,
    pub summary: String,
    pub metadata: Value,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct NewGhostReviewRun {
    pub episode_id: String,
    pub reviewer: String,
    pub status: String,
    #[serde(default)]
    pub result: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GhostReviewRunRecord {
    pub id: String,
    pub episode_id: String,
    pub reviewer: String,
    pub status: String,
    pub result: Value,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GhostDeadLetterRecord {
    pub id: String,
    pub stage: String,
    pub ref_id: Option<String>,
    pub error_message: String,
    pub payload: Value,
    pub created_at: String,
}

impl GhostLedger {
    pub fn open(db_path: &Path) -> Result<Self> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| Error::Storage(format!("Failed to create ghost ledger dir: {}", e)))?;
        }

        let conn = Connection::open(db_path).map_err(map_sqlite_error)?;
        conn.execute_batch(
            "
            PRAGMA journal_mode=WAL;
            PRAGMA foreign_keys=ON;
            PRAGMA busy_timeout=5000;
            ",
        )
        .map_err(map_sqlite_error)?;

        let ledger = Self {
            inner: Arc::new(Mutex::new(conn)),
            db_path: db_path.to_path_buf(),
        };
        ledger.init_schema()?;
        ledger.migrate_schema()?;
        Ok(ledger)
    }

    pub fn insert_episode(&self, episode: NewGhostEpisode) -> Result<String> {
        let episode_id = Uuid::new_v4().to_string();
        let now = now_rfc3339();
        let metadata_json = encode_json(&episode.metadata)?;
        let mut conn = self.lock_conn()?;
        let tx = conn.transaction().map_err(map_sqlite_error)?;

        tx.execute(
            "
            INSERT INTO episodes (
                id, boundary_kind, subject_key, status, summary, metadata_json, created_at, updated_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
            ",
            params![
                episode_id,
                episode.boundary_kind,
                episode.subject_key,
                episode.status,
                episode.summary,
                metadata_json,
                now,
                now,
            ],
        )
        .map_err(map_sqlite_error)?;

        for source in episode.sources {
            tx.execute(
                "
                INSERT INTO episode_sources (
                    episode_id, source_type, source_key, role, created_at
                ) VALUES (?1, ?2, ?3, ?4, ?5)
                ",
                params![
                    episode_id,
                    source.source_type,
                    source.source_key,
                    source.role,
                    now,
                ],
            )
            .map_err(map_sqlite_error)?;
        }

        tx.commit().map_err(map_sqlite_error)?;
        Ok(episode_id)
    }

    pub fn get_episode(&self, episode_id: &str) -> Result<Option<GhostEpisodeRecord>> {
        self.read_episode(episode_id, decode_json)
    }

    pub fn get_episode_for_review(&self, episode_id: &str) -> Result<Option<GhostEpisodeRecord>> {
        self.read_episode(episode_id, |raw| Ok(review_metadata(episode_id, raw)))
    }

    fn read_episode(
        &self,
        episode_id: &str,
        decode: impl FnOnce(&str) -> Result<Value>,
    ) -> Result<Option<GhostEpisodeRecord>> {
        let conn = self.lock_conn()?;
        let row = conn
            .query_row(
                "
                SELECT id, boundary_kind, subject_key, status, summary, metadata_json, created_at, updated_at
                FROM episodes
                WHERE id = ?1
                ",
                params![episode_id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, Option<String>>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, String>(5)?,
                        row.get::<_, String>(6)?,
                        row.get::<_, String>(7)?,
                    ))
                },
            )
            .optional()
            .map_err(map_sqlite_error)?;

        row.map(
            |(
                id,
                boundary_kind,
                subject_key,
                status,
                summary,
                metadata_json,
                created_at,
                updated_at,
            )| {
                Ok(GhostEpisodeRecord {
                    id,
                    boundary_kind,
                    subject_key,
                    status,
                    summary,
                    metadata: decode(&metadata_json)?,
                    created_at,
                    updated_at,
                })
            },
        )
        .transpose()
    }

    pub fn merge_episode_metadata(&self, episode_id: &str, patch: &Value) -> Result<bool> {
        let Some(patch) = patch.as_object() else {
            return Err(Error::Storage(
                "Ghost episode metadata merge requires JSON objects".to_string(),
            ));
        };

        // The read-modify-write has to live in a single transaction: reading through
        // `get_episode` and writing in a second lock acquisition let a concurrent
        // writer's metadata be overwritten by our stale copy.
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_error)?;

        let existing: Option<String> = tx
            .query_row(
                "SELECT metadata_json FROM episodes WHERE id = ?1",
                params![episode_id],
                |row| row.get(0),
            )
            .optional()
            .map_err(map_sqlite_error)?;

        let Some(existing) = existing else {
            return Ok(false);
        };

        let mut metadata = decode_json(&existing)?;
        let Value::Object(metadata) = &mut metadata else {
            return Err(Error::Storage(
                "Ghost episode metadata merge requires JSON objects".to_string(),
            ));
        };
        for (key, value) in patch {
            metadata.insert(key.clone(), value.clone());
        }

        let encoded = encode_json(&Value::Object(metadata.clone()))?;
        let updated = tx
            .execute(
                "UPDATE episodes SET metadata_json = ?2, updated_at = ?3 WHERE id = ?1",
                params![episode_id, encoded, now_rfc3339()],
            )
            .map_err(map_sqlite_error)?;
        tx.commit().map_err(map_sqlite_error)?;
        Ok(updated == 1)
    }

    pub fn episode_count(&self) -> Result<usize> {
        let conn = self.lock_conn()?;
        let count = conn
            .query_row("SELECT COUNT(*) FROM episodes", [], |row| {
                row.get::<_, i64>(0)
            })
            .map_err(map_sqlite_error)?;
        Ok(count as usize)
    }

    pub fn episode_count_by_boundary_kind(&self, boundary_kind: &str) -> Result<usize> {
        let conn = self.lock_conn()?;
        let count = conn
            .query_row(
                "SELECT COUNT(*) FROM episodes WHERE boundary_kind = ?1",
                params![boundary_kind],
                |row| row.get::<_, i64>(0),
            )
            .map_err(map_sqlite_error)?;
        Ok(count as usize)
    }

    pub fn latest_episode_status(&self) -> Result<Option<String>> {
        self.latest_episode_field("status")
    }

    pub fn latest_boundary_kind(&self) -> Result<Option<String>> {
        self.latest_episode_field("boundary_kind")
    }

    pub fn latest_episode_status_by_boundary_kind(
        &self,
        boundary_kind: &str,
    ) -> Result<Option<String>> {
        let conn = self.lock_conn()?;
        conn.query_row(
            "
            SELECT status
            FROM episodes
            WHERE boundary_kind = ?1
            ORDER BY created_at DESC, id DESC
            LIMIT 1
            ",
            params![boundary_kind],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(map_sqlite_error)
    }

    pub fn latest_episode_by_boundary_kind(
        &self,
        boundary_kind: &str,
    ) -> Result<Option<GhostEpisodeRecord>> {
        let conn = self.lock_conn()?;
        let row = conn
            .query_row(
                "
                SELECT id, boundary_kind, subject_key, status, summary, metadata_json, created_at, updated_at
                FROM episodes
                WHERE boundary_kind = ?1
                ORDER BY created_at DESC, id DESC
                LIMIT 1
                ",
                params![boundary_kind],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, Option<String>>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, String>(5)?,
                        row.get::<_, String>(6)?,
                        row.get::<_, String>(7)?,
                    ))
                },
            )
            .optional()
            .map_err(map_sqlite_error)?;

        row.map(
            |(
                id,
                boundary_kind,
                subject_key,
                status,
                summary,
                metadata_json,
                created_at,
                updated_at,
            )| {
                Ok(GhostEpisodeRecord {
                    id,
                    boundary_kind,
                    subject_key,
                    status,
                    summary,
                    metadata: decode_json(&metadata_json)?,
                    created_at,
                    updated_at,
                })
            },
        )
        .transpose()
    }

    pub fn list_episode_sources(&self, episode_id: &str) -> Result<Vec<GhostEpisodeSource>> {
        let conn = self.lock_conn()?;
        let mut stmt = conn
            .prepare(
                "
                SELECT source_type, source_key, role
                FROM episode_sources
                WHERE episode_id = ?1
                ORDER BY id ASC
                ",
            )
            .map_err(map_sqlite_error)?;
        let rows = stmt
            .query_map(params![episode_id], |row| {
                Ok(GhostEpisodeSource {
                    source_type: row.get(0)?,
                    source_key: row.get(1)?,
                    role: row.get(2)?,
                })
            })
            .map_err(map_sqlite_error)?;

        rows.collect::<std::result::Result<Vec<_>, _>>()
            .map_err(map_sqlite_error)
    }

    pub fn update_episode_status(&self, episode_id: &str, status: &str) -> Result<()> {
        let now = now_rfc3339();
        let conn = self.lock_conn()?;
        conn.execute(
            "
            UPDATE episodes
            SET status = ?2, updated_at = ?3
            WHERE id = ?1
            ",
            params![episode_id, status, now],
        )
        .map_err(map_sqlite_error)?;
        Ok(())
    }

    /// Update episode status only if the caller still owns the review lease.
    /// Returns false if ownership check fails (lease lost or stolen by another worker).
    pub fn update_episode_status_if_review_owned(
        &self,
        episode_id: &str,
        worker_id: &str,
        status: &str,
    ) -> Result<bool> {
        let now = now_rfc3339();
        let conn = self.lock_conn()?;
        let affected = conn
            .execute(
                "
                UPDATE episodes
                SET status = ?2, updated_at = ?3
                WHERE id = ?1 AND review_owner = ?4
                ",
                params![episode_id, status, now, worker_id],
            )
            .map_err(map_sqlite_error)?;
        Ok(affected == 1)
    }

    /// Claim reviewable episodes with lease semantics.
    ///
    /// 为每个 claim 的 episode 设置 review_owner 和 review_lease_until，
    /// 防止长耗时 review 被另一个 worker 当成 stale 重复 claim。
    ///
    /// Claim 条件：
    /// - status IN ('pending_review', 'review_failed')
    /// - status = 'reviewing' 且 review_lease_until < now（lease 过期）
    ///
    /// 注意：不再使用 updated_at < 10分钟 作为 stale 判断，
    /// 因为合法但耗时的 review 可能超过 10 分钟。
    /// 现在通过 review_lease_until 判断：只要 lease 未过期，
    /// 其他 worker 就不会 claim 这个 episode。
    pub fn claim_reviewable_episodes(
        &self,
        limit: usize,
        worker_id: &str,
        lease_duration_secs: i64,
    ) -> Result<Vec<GhostEpisodeRecord>> {
        if limit == 0 {
            return Ok(Vec::new());
        }

        let now = now_rfc3339();
        let lease_until =
            (Utc::now() + chrono::Duration::seconds(lease_duration_secs)).to_rfc3339();
        let mut conn = self.lock_conn()?;
        // Immediate: SELECT-then-UPDATE under a Deferred transaction can fail
        // with SQLITE_BUSY_SNAPSHOT when another connection (heartbeat) commits
        // between the snapshot and the claim update.
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_error)?;
        let rows = {
            let mut stmt = tx
                .prepare(
                    "
                    SELECT id, boundary_kind, subject_key, status, summary, metadata_json, created_at, updated_at
                    FROM episodes
                    WHERE status = 'pending_review'
                       OR (status = 'review_failed' AND (review_retry_at IS NULL OR review_retry_at <= ?3))
                       OR (status = 'reviewing' AND (review_lease_until IS NULL OR review_lease_until < ?2))
                    ORDER BY created_at ASC, id ASC
                    LIMIT ?1
                    ",
                )
                .map_err(map_sqlite_error)?;
            let rows = stmt
                .query_map(params![limit as i64, now, Utc::now().timestamp()], |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, Option<String>>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, String>(5)?,
                        row.get::<_, String>(6)?,
                        row.get::<_, String>(7)?,
                    ))
                })
                .map_err(map_sqlite_error)?;
            rows.collect::<std::result::Result<Vec<_>, _>>()
                .map_err(map_sqlite_error)?
        };

        let mut claimed = Vec::new();
        for (
            id,
            boundary_kind,
            subject_key,
            _status,
            summary,
            metadata_json,
            created_at,
            _updated_at,
        ) in rows
        {
            // 原子化 claim：设置 status='reviewing' + review_owner + review_lease_until
            let affected = tx.execute(
                "
                UPDATE episodes
                SET status = 'reviewing', updated_at = ?3,
                    review_owner = ?4, review_lease_until = ?5, review_retry_at = NULL
                WHERE id = ?1 AND (
                    status IN ('pending_review', 'review_failed')
                    OR (status = 'reviewing' AND (review_lease_until IS NULL OR review_lease_until < ?2))
                )
                ",
                params![id, now, now, worker_id, lease_until],
            ).map_err(map_sqlite_error)?;
            // 只有真正赢得 UPDATE 竞争的才放入返回列表
            if affected == 1 {
                let metadata = review_metadata(&id, &metadata_json);
                claimed.push(GhostEpisodeRecord {
                    id,
                    boundary_kind,
                    subject_key,
                    status: "reviewing".to_string(),
                    summary,
                    metadata,
                    created_at,
                    updated_at: now.clone(),
                });
            }
        }

        tx.commit().map_err(map_sqlite_error)?;
        Ok(claimed)
    }

    /// 延长 review lease，防止长耗时 review 被当成 stale 重新 claim。
    ///
    /// review loop 执行期间应定期调用此方法 heartbeat 延长 lease。
    pub fn heartbeat_review_lease(
        &self,
        episode_id: &str,
        worker_id: &str,
        lease_duration_secs: i64,
    ) -> Result<bool> {
        let now = now_rfc3339();
        let lease_until =
            (Utc::now() + chrono::Duration::seconds(lease_duration_secs)).to_rfc3339();
        let conn = self.lock_conn()?;
        let affected = conn
            .execute(
                "UPDATE episodes
                 SET updated_at = ?1, review_lease_until = ?2
                 WHERE id = ?3 AND review_owner = ?4",
                params![now, lease_until, episode_id, worker_id],
            )
            .map_err(map_sqlite_error)?;
        Ok(affected == 1)
    }

    /// 释放 review lease（review 完成或失败后调用）。
    pub fn release_review_lease(&self, episode_id: &str, worker_id: &str) -> Result<bool> {
        let now = now_rfc3339();
        let conn = self.lock_conn()?;
        let affected = conn
            .execute(
                "UPDATE episodes
                 SET review_owner = NULL, review_lease_until = NULL, updated_at = ?1
                 WHERE id = ?2 AND review_owner = ?3",
                params![now, episode_id, worker_id],
            )
            .map_err(map_sqlite_error)?;
        Ok(affected == 1)
    }

    /// 清理过期的 review lease：释放资源并将 episode 状态回退为 review_failed。
    ///
    /// 当 review worker 因超时/崩溃未能正常释放 lease 时，
    /// 此方法将 episode 的 review_owner 和 review_lease_until 清空，
    /// 并将状态从 'reviewing' 回退为 'review_failed'，
    /// 使 episode 可被其他 worker 重新 claim。
    pub fn cleanup_expired_leases(&self) -> Result<usize> {
        let now = now_rfc3339();
        let conn = self.lock_conn()?;
        let affected = conn
            .execute(
                "UPDATE episodes
                 SET status = 'review_failed', review_owner = NULL, review_lease_until = NULL, updated_at = ?1
                 WHERE status = 'reviewing' AND (review_lease_until IS NULL OR review_lease_until < ?2)",
                params![now, now],
            )
            .map_err(map_sqlite_error)?;
        Ok(affected)
    }

    pub fn insert_review_run(&self, run: NewGhostReviewRun) -> Result<String> {
        let run_id = Uuid::new_v4().to_string();
        let now = now_rfc3339();
        let result_json = encode_json(&run.result)?;
        let conn = self.lock_conn()?;

        conn.execute(
            "
            INSERT INTO review_runs (
                id, episode_id, reviewer, status, result_json, created_at, updated_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
            ",
            params![
                run_id,
                run.episode_id,
                run.reviewer,
                run.status,
                result_json,
                now,
                now,
            ],
        )
        .map_err(map_sqlite_error)?;

        Ok(run_id)
    }

    /// Insert a review_run and update episode status in one transaction,
    /// but only if the caller still owns the review lease.
    ///
    /// Uses `Immediate` transaction + UPDATE-first pattern to prevent TOCTOU:
    /// 1. UPDATE episodes WHERE id=? AND review_owner=? (locks the row)
    /// 2. If affected rows == 0, lease was lost → return None
    /// 3. INSERT review_run
    /// 4. COMMIT
    ///
    /// Returns `Ok(Some(run_id))` on success, `Ok(None)` if the owner check
    /// fails (lease lost), and `Err` on storage errors.
    /// When `review_worker_id` is `None`, skips the owner check (unconditional insert).
    pub fn insert_review_run_if_review_owned(
        &self,
        run: NewGhostReviewRun,
        review_worker_id: Option<&str>,
        episode_status: &str,
    ) -> Result<Option<String>> {
        Ok(self
            .finish_review_if_owned(run, review_worker_id, episode_status)?
            .map(|record| record.run_id))
    }

    pub fn record_failed_review_if_owned(
        &self,
        run: NewGhostReviewRun,
        owner: Option<&str>,
        kind: ReviewFailureKind,
    ) -> Result<Option<RecordedGhostReview>> {
        self.finish_review_if_owned(
            run,
            owner,
            match kind {
                ReviewFailureKind::Retryable => "review_failed",
                ReviewFailureKind::Permanent => "dead_letter",
            },
        )
    }

    fn finish_review_if_owned(
        &self,
        run: NewGhostReviewRun,
        owner: Option<&str>,
        episode_status: &str,
    ) -> Result<Option<RecordedGhostReview>> {
        let run_id = Uuid::new_v4().to_string();
        let now = Utc::now();
        let timestamp = now.to_rfc3339();
        let result_json = encode_json(&run.result)?;
        let mut conn = self.lock_conn()?;
        let tx = conn
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(map_sqlite_error)?;
        let mut status = episode_status;
        let mut retry_at = None;
        if status == "review_failed" {
            let previous: usize = tx
                .query_row(
                    "SELECT COUNT(*) FROM review_runs WHERE episode_id = ?1 AND status = 'failed'",
                    [&run.episode_id],
                    |row| row.get(0),
                )
                .map_err(map_sqlite_error)?;
            if let Some(delay) = REVIEW_RETRY_DELAYS_SECS.get(previous) {
                retry_at = Some(now.timestamp() + delay);
            } else {
                status = "dead_letter";
            }
        }
        let affected = tx
            .execute(
                "UPDATE episodes SET status = ?2, updated_at = ?3, review_retry_at = ?4,
             review_owner = NULL, review_lease_until = NULL
             WHERE id = ?1 AND (?5 IS NULL OR review_owner = ?5)",
                params![run.episode_id, status, timestamp, retry_at, owner],
            )
            .map_err(map_sqlite_error)?;
        if affected == 0 {
            if owner.is_none() {
                return Err(Error::NotFound(format!(
                    "Ghost episode not found: {}",
                    run.episode_id
                )));
            }
            return Ok(None);
        }
        tx.execute(
            "INSERT INTO review_runs (id, episode_id, reviewer, status, result_json, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
            params![run_id, run.episode_id, run.reviewer, run.status, result_json, timestamp],
        ).map_err(map_sqlite_error)?;
        let dead_lettered = status == "dead_letter";
        if dead_lettered {
            tx.execute(
                "INSERT INTO dead_letters (id, stage, ref_id, error_message, payload_json, created_at)
                 VALUES (?1, 'background_review', ?2, ?3, ?4, ?5)",
                params![Uuid::new_v4().to_string(), run.episode_id,
                    run.result["error"].as_str().unwrap_or("Ghost review failed"), result_json, timestamp],
            ).map_err(map_sqlite_error)?;
        }
        tx.commit().map_err(map_sqlite_error)?;
        Ok(Some(RecordedGhostReview {
            run_id,
            dead_lettered,
        }))
    }

    pub fn get_review_run(&self, run_id: &str) -> Result<Option<GhostReviewRunRecord>> {
        let conn = self.lock_conn()?;
        let row = conn
            .query_row(
                "
                SELECT id, episode_id, reviewer, status, result_json, created_at, updated_at
                FROM review_runs
                WHERE id = ?1
                ",
                params![run_id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, String>(5)?,
                        row.get::<_, String>(6)?,
                    ))
                },
            )
            .optional()
            .map_err(map_sqlite_error)?;

        row.map(
            |(id, episode_id, reviewer, status, result_json, created_at, updated_at)| {
                Ok(GhostReviewRunRecord {
                    id,
                    episode_id,
                    reviewer,
                    status,
                    result: decode_json(&result_json)?,
                    created_at,
                    updated_at,
                })
            },
        )
        .transpose()
    }

    pub fn review_run_count(&self) -> Result<usize> {
        let conn = self.lock_conn()?;
        let count = conn
            .query_row("SELECT COUNT(*) FROM review_runs", [], |row| {
                row.get::<_, i64>(0)
            })
            .map_err(map_sqlite_error)?;
        Ok(count as usize)
    }

    pub fn latest_review_run_status(&self) -> Result<Option<String>> {
        let conn = self.lock_conn()?;
        conn.query_row(
            "
            SELECT status
            FROM review_runs
            ORDER BY created_at DESC, id DESC
            LIMIT 1
            ",
            [],
            |row| row.get::<_, String>(0),
        )
        .optional()
        .map_err(map_sqlite_error)
    }

    pub fn save_checkpoint(
        &self,
        episode_id: &str,
        checkpoint_key: &str,
        payload: Value,
    ) -> Result<()> {
        let now = now_rfc3339();
        let payload_json = encode_json(&payload)?;
        let conn = self.lock_conn()?;
        conn.execute(
            "
            INSERT INTO review_checkpoints (
                episode_id, checkpoint_key, payload_json, updated_at
            ) VALUES (?1, ?2, ?3, ?4)
            ON CONFLICT(episode_id, checkpoint_key)
            DO UPDATE SET payload_json = excluded.payload_json, updated_at = excluded.updated_at
            ",
            params![episode_id, checkpoint_key, payload_json, now],
        )
        .map_err(map_sqlite_error)?;
        Ok(())
    }

    pub fn load_checkpoint(&self, episode_id: &str, checkpoint_key: &str) -> Result<Option<Value>> {
        let conn = self.lock_conn()?;
        let payload_json = conn
            .query_row(
                "
                SELECT payload_json
                FROM review_checkpoints
                WHERE episode_id = ?1 AND checkpoint_key = ?2
                ",
                params![episode_id, checkpoint_key],
                |row| row.get::<_, String>(0),
            )
            .optional()
            .map_err(map_sqlite_error)?;

        payload_json.map(|value| decode_json(&value)).transpose()
    }

    pub fn insert_dead_letter(
        &self,
        stage: &str,
        ref_id: Option<&str>,
        payload: Value,
        error_message: &str,
    ) -> Result<String> {
        let dead_letter_id = Uuid::new_v4().to_string();
        let now = now_rfc3339();
        let payload_json = encode_json(&payload)?;
        let conn = self.lock_conn()?;
        conn.execute(
            "
            INSERT INTO dead_letters (
                id, stage, ref_id, error_message, payload_json, created_at
            ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
            ",
            params![
                dead_letter_id,
                stage,
                ref_id,
                error_message,
                payload_json,
                now,
            ],
        )
        .map_err(map_sqlite_error)?;
        Ok(dead_letter_id)
    }

    pub fn get_dead_letter(&self, dead_letter_id: &str) -> Result<Option<GhostDeadLetterRecord>> {
        let conn = self.lock_conn()?;
        let row = conn
            .query_row(
                "
                SELECT id, stage, ref_id, error_message, payload_json, created_at
                FROM dead_letters
                WHERE id = ?1
                ",
                params![dead_letter_id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, Option<String>>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                        row.get::<_, String>(5)?,
                    ))
                },
            )
            .optional()
            .map_err(map_sqlite_error)?;

        row.map(
            |(id, stage, ref_id, error_message, payload_json, created_at)| {
                Ok(GhostDeadLetterRecord {
                    id,
                    stage,
                    ref_id,
                    error_message,
                    payload: decode_json(&payload_json)?,
                    created_at,
                })
            },
        )
        .transpose()
    }

    pub fn dead_letter_count(&self) -> Result<usize> {
        let conn = self.lock_conn()?;
        let count = conn
            .query_row("SELECT COUNT(*) FROM dead_letters", [], |row| {
                row.get::<_, i64>(0)
            })
            .map_err(map_sqlite_error)?;
        Ok(count as usize)
    }

    fn init_schema(&self) -> Result<()> {
        let conn = self.lock_conn()?;
        conn.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS episodes (
                id TEXT PRIMARY KEY,
                boundary_kind TEXT NOT NULL,
                subject_key TEXT,
                status TEXT NOT NULL,
                summary TEXT NOT NULL,
                metadata_json TEXT NOT NULL,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                review_owner TEXT,
                review_lease_until TEXT,
                review_retry_at INTEGER
            );

            CREATE INDEX IF NOT EXISTS idx_ghost_episodes_status ON episodes(status);
            CREATE INDEX IF NOT EXISTS idx_ghost_episodes_boundary ON episodes(boundary_kind);
            CREATE INDEX IF NOT EXISTS idx_ghost_episodes_subject ON episodes(subject_key);

            CREATE TABLE IF NOT EXISTS episode_sources (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                episode_id TEXT NOT NULL,
                source_type TEXT NOT NULL,
                source_key TEXT NOT NULL,
                role TEXT NOT NULL,
                created_at TEXT NOT NULL,
                FOREIGN KEY (episode_id) REFERENCES episodes(id) ON DELETE CASCADE
            );

            CREATE INDEX IF NOT EXISTS idx_ghost_episode_sources_episode_id ON episode_sources(episode_id);

            CREATE TABLE IF NOT EXISTS review_runs (
                id TEXT PRIMARY KEY,
                episode_id TEXT NOT NULL,
                reviewer TEXT NOT NULL,
                status TEXT NOT NULL,
                result_json TEXT NOT NULL,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                FOREIGN KEY (episode_id) REFERENCES episodes(id) ON DELETE CASCADE
            );

            CREATE INDEX IF NOT EXISTS idx_ghost_review_runs_episode_id ON review_runs(episode_id);
            CREATE INDEX IF NOT EXISTS idx_ghost_review_runs_status ON review_runs(status);

            CREATE TABLE IF NOT EXISTS review_checkpoints (
                episode_id TEXT NOT NULL,
                checkpoint_key TEXT NOT NULL,
                payload_json TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                PRIMARY KEY (episode_id, checkpoint_key),
                FOREIGN KEY (episode_id) REFERENCES episodes(id) ON DELETE CASCADE
            );

            CREATE TABLE IF NOT EXISTS dead_letters (
                id TEXT PRIMARY KEY,
                stage TEXT NOT NULL,
                ref_id TEXT,
                error_message TEXT NOT NULL,
                payload_json TEXT NOT NULL,
                created_at TEXT NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_ghost_dead_letters_stage ON dead_letters(stage);
            CREATE INDEX IF NOT EXISTS idx_ghost_dead_letters_ref_id ON dead_letters(ref_id);
            ",
        )
        .map_err(map_sqlite_error)?;
        Ok(())
    }

    /// 为已有数据库添加新列（review lease 语义）
    fn migrate_schema(&self) -> Result<()> {
        let conn = self.lock_conn()?;
        // 用 PRAGMA table_info 判定列存在性，替代错误文案嗅探
        //（"duplicate column name" 依赖 rusqlite/SQLite 的错误字符串，脆弱且
        //  会把其他 ALTER 失败误判为已迁移）。
        let existing: std::collections::HashSet<String> = conn
            .prepare("PRAGMA table_info(episodes)")
            .and_then(|mut stmt| {
                stmt.query_map([], |row| row.get::<_, String>(1))
                    .map(|rows| rows.filter_map(|r| r.ok()).collect())
            })
            .map_err(map_sqlite_error)?;
        for (column, col_sql) in [
            (
                "review_retry_at",
                "ALTER TABLE episodes ADD COLUMN review_retry_at INTEGER",
            ),
            (
                "review_owner",
                "ALTER TABLE episodes ADD COLUMN review_owner TEXT",
            ),
            (
                "review_lease_until",
                "ALTER TABLE episodes ADD COLUMN review_lease_until TEXT",
            ),
        ] {
            if existing.contains(column) {
                continue;
            }
            if let Err(error) = conn.execute_batch(col_sql) {
                let already_added: bool = conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM pragma_table_info('episodes') WHERE name = ?1)",
                    [column], |row| row.get(0),
                ).map_err(map_sqlite_error)?;
                if !already_added {
                    return Err(map_sqlite_error(error));
                }
            }
        }
        Ok(())
    }

    fn lock_conn(&self) -> Result<std::sync::MutexGuard<'_, Connection>> {
        match self.inner.lock() {
            Ok(guard) => Ok(guard),
            Err(poisoned) => {
                // Recover from mutex poisoning: the Connection is still valid,
                // we just need to regain access. into_inner() gives us the
                // Connection regardless of poison state.
                tracing::warn!("ghost ledger mutex was poisoned, recovering");
                Ok(poisoned.into_inner())
            }
        }
    }

    fn latest_episode_field(&self, field: &str) -> Result<Option<String>> {
        // Whitelist allowed field names to prevent SQL injection
        let column = match field {
            "status" => "status",
            "boundary_kind" => "boundary_kind",
            _ => {
                return Err(Error::Storage(format!(
                    "Invalid field name for latest_episode_field: {}",
                    field
                )))
            }
        };
        let conn = self.lock_conn()?;
        let sql = format!(
            "SELECT {} FROM episodes ORDER BY created_at DESC, id DESC LIMIT 1",
            column
        );
        conn.query_row(&sql, [], |row| row.get::<_, String>(0))
            .optional()
            .map_err(map_sqlite_error)
    }
}

fn now_rfc3339() -> String {
    Utc::now().to_rfc3339()
}

fn encode_json(value: &Value) -> Result<String> {
    serde_json::to_string(value)
        .map_err(|e| Error::Storage(format!("Ghost ledger json encode error: {}", e)))
}

fn decode_json(value: &str) -> Result<Value> {
    serde_json::from_str(value)
        .map_err(|e| Error::Storage(format!("Ghost ledger json decode error: {}", e)))
}

fn review_metadata(episode_id: &str, raw: &str) -> Value {
    decode_json(raw).unwrap_or_else(|error| {
        tracing::warn!(episode_id, %error, "Invalid episode JSON; passing an invalid snapshot to the reviewer for quarantine");
        Value::Null
    })
}

fn map_sqlite_error(error: rusqlite::Error) -> Error {
    Error::Storage(format!("Ghost ledger sqlite error: {}", error))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::path::PathBuf;
    use tempfile::TempDir;

    fn test_db() -> (TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("ghost_ledger.sqlite");
        (dir, db)
    }

    #[test]
    fn ghost_review_backoff_survives_reopen_and_allows_next_episode() {
        let (_dir, db) = test_db();
        let ledger = GhostLedger::open(&db).unwrap();
        let id = ledger.insert_episode(sample_episode()).unwrap();
        ledger.claim_reviewable_episodes(1, "worker", 600).unwrap();
        let failure = NewGhostReviewRun {
            episode_id: id.clone(),
            reviewer: "test".into(),
            status: "failed".into(),
            result: json!({"error":"temporary"}),
        };
        ledger
            .insert_review_run_if_review_owned(failure, Some("worker"), "review_failed")
            .unwrap()
            .unwrap();
        let next = ledger.insert_episode(sample_episode()).unwrap();
        drop(ledger);
        let ledger = GhostLedger::open(&db).unwrap();
        let ready = ledger.claim_reviewable_episodes(8, "other", 600).unwrap();
        assert_eq!(
            ready.iter().map(|episode| &episode.id).collect::<Vec<_>>(),
            vec![&next]
        );
    }

    #[test]
    fn ghost_unreadable_metadata_does_not_block_claiming_healthy_rows() {
        let (_dir, db) = test_db();
        let ledger = GhostLedger::open(&db).unwrap();
        let broken = ledger.insert_episode(sample_episode()).unwrap();
        let healthy = ledger.insert_episode(sample_episode()).unwrap();
        ledger
            .lock_conn()
            .unwrap()
            .execute(
                "UPDATE episodes SET metadata_json = '{' WHERE id = ?1",
                [&broken],
            )
            .unwrap();
        let claimed = ledger.claim_reviewable_episodes(2, "worker", 600).unwrap();
        assert!(claimed
            .iter()
            .any(|episode| episode.id == broken && episode.metadata.is_null()));
        assert!(claimed
            .iter()
            .any(|episode| episode.id == healthy && episode.metadata.is_object()));
    }

    #[test]
    fn ghost_retry_limit_and_dead_letter_respect_lease_owner() {
        let (_dir, db) = test_db();
        let ledger = GhostLedger::open(&db).unwrap();
        let id = ledger.insert_episode(sample_episode()).unwrap();
        let failure = NewGhostReviewRun {
            episode_id: id.clone(),
            reviewer: "test".into(),
            status: "failed".into(),
            result: json!({"error":"temporary"}),
        };
        for attempt in 1..=3 {
            assert_eq!(
                ledger
                    .claim_reviewable_episodes(1, "worker", 600)
                    .unwrap()
                    .len(),
                1
            );
            assert!(ledger
                .record_failed_review_if_owned(
                    failure.clone(),
                    Some("stale"),
                    ReviewFailureKind::Permanent
                )
                .unwrap()
                .is_none());
            assert_eq!(ledger.dead_letter_count().unwrap(), 0);
            let record = ledger
                .record_failed_review_if_owned(
                    failure.clone(),
                    Some("worker"),
                    ReviewFailureKind::Retryable,
                )
                .unwrap()
                .unwrap();
            assert_eq!(record.dead_lettered, attempt == 3);
            assert!(ledger
                .claim_reviewable_episodes(1, "early", 600)
                .unwrap()
                .is_empty());
            ledger
                .lock_conn()
                .unwrap()
                .execute(
                    "UPDATE episodes SET review_retry_at = 0 WHERE id = ?1",
                    [&id],
                )
                .unwrap();
        }
        assert_eq!(ledger.review_run_count().unwrap(), 3);
        assert_eq!(ledger.dead_letter_count().unwrap(), 1);
        assert!(ledger
            .claim_reviewable_episodes(1, "later", 600)
            .unwrap()
            .is_empty());
    }

    fn sample_episode() -> NewGhostEpisode {
        NewGhostEpisode {
            boundary_kind: "turn_end".to_string(),
            subject_key: Some("user:alice".to_string()),
            status: "pending_review".to_string(),
            summary: "User corrected the preferred deploy flow".to_string(),
            metadata: json!({
                "channel": "cli",
                "session_id": "sess-1",
            }),
            sources: vec![
                GhostEpisodeSource {
                    source_type: "session".to_string(),
                    source_key: "sess-1".to_string(),
                    role: "primary".to_string(),
                },
                GhostEpisodeSource {
                    source_type: "message".to_string(),
                    source_key: "msg-2".to_string(),
                    role: "evidence".to_string(),
                },
            ],
        }
    }

    #[test]
    fn ghost_ledger_schema_creation_and_episode_status_update_work() {
        let (_dir, db) = test_db();
        let ledger = GhostLedger::open(&db).unwrap();

        let episode_id = ledger.insert_episode(sample_episode()).unwrap();
        let episode = ledger.get_episode(&episode_id).unwrap().unwrap();
        assert_eq!(episode.status, "pending_review");
        assert_eq!(episode.boundary_kind, "turn_end");
        assert_eq!(episode.subject_key.as_deref(), Some("user:alice"));

        let sources = ledger.list_episode_sources(&episode_id).unwrap();
        assert_eq!(sources.len(), 2);
        assert_eq!(sources[0].source_type, "session");

        ledger
            .update_episode_status(&episode_id, "reviewed")
            .unwrap();
        let updated = ledger.get_episode(&episode_id).unwrap().unwrap();
        assert_eq!(updated.status, "reviewed");
    }

    #[test]
    fn ghost_ledger_review_checkpoint_round_trip_works() {
        let (_dir, db) = test_db();
        let ledger = GhostLedger::open(&db).unwrap();
        let episode_id = ledger.insert_episode(sample_episode()).unwrap();

        let run_id = ledger
            .insert_review_run(NewGhostReviewRun {
                episode_id: episode_id.clone(),
                reviewer: "ghost-review".to_string(),
                status: "completed".to_string(),
                result: json!({
                    "facts": 1,
                    "methods": 1,
                }),
            })
            .unwrap();
        let run = ledger.get_review_run(&run_id).unwrap().unwrap();
        assert_eq!(run.episode_id, episode_id);
        assert_eq!(run.status, "completed");

        ledger
            .save_checkpoint(&episode_id, "review_json", json!({"ok": true}))
            .unwrap();
        let checkpoint = ledger
            .load_checkpoint(&episode_id, "review_json")
            .unwrap()
            .unwrap();
        assert_eq!(checkpoint["ok"], true);
    }

    #[test]
    fn ghost_ledger_dead_letters_are_persisted() {
        let (_dir, db) = test_db();
        let ledger = GhostLedger::open(&db).unwrap();

        let dead_letter_id = ledger
            .insert_dead_letter(
                "background_review",
                Some("episode-123"),
                json!({"target": "memory_bridge"}),
                "bridge unavailable",
            )
            .unwrap();

        let dead_letter = ledger.get_dead_letter(&dead_letter_id).unwrap().unwrap();
        assert_eq!(dead_letter.stage, "background_review");
        assert_eq!(dead_letter.ref_id.as_deref(), Some("episode-123"));
        assert_eq!(dead_letter.error_message, "bridge unavailable");
    }

    #[test]
    fn ghost_ledger_can_count_boundary_kinds() {
        let (_dir, db) = test_db();
        let ledger = GhostLedger::open(&db).unwrap();

        ledger.insert_episode(sample_episode()).unwrap();

        let mut rotated_episode = sample_episode();
        rotated_episode.boundary_kind = "session_rotate".to_string();
        rotated_episode.summary = "Previous session rotated before switching chats".to_string();
        ledger.insert_episode(rotated_episode).unwrap();

        assert_eq!(
            ledger
                .episode_count_by_boundary_kind("session_rotate")
                .unwrap(),
            1
        );
    }

    #[test]
    fn ghost_ledger_claims_reviewable_pending_and_failed_episodes() {
        let (_dir, db) = test_db();
        let ledger = GhostLedger::open(&db).unwrap();

        let pending_id = ledger.insert_episode(sample_episode()).unwrap();
        ledger
            .update_episode_status(&pending_id, "pending_review")
            .unwrap();

        let failed_id = ledger.insert_episode(sample_episode()).unwrap();
        ledger
            .update_episode_status(&failed_id, "review_failed")
            .unwrap();

        let claimed = ledger
            .claim_reviewable_episodes(10, "test-worker", 600)
            .unwrap();
        let claimed_ids = claimed
            .iter()
            .map(|episode| episode.id.as_str())
            .collect::<Vec<_>>();

        assert_eq!(claimed_ids, vec![pending_id.as_str(), failed_id.as_str()]);
        // After the fix, claim_reviewable_episodes returns records with
        // the post-claim status ("reviewing"), not the pre-claim status.
        assert!(claimed
            .iter()
            .all(|episode| { episode.status == "reviewing" }));
        assert_eq!(
            ledger.get_episode(&pending_id).unwrap().unwrap().status,
            "reviewing"
        );
        assert_eq!(
            ledger.get_episode(&failed_id).unwrap().unwrap().status,
            "reviewing"
        );
    }

    /// 测试：cleanup_expired_leases 释放过期 lease 并将状态回退为 review_failed
    #[test]
    fn ghost_ledger_cleanup_expired_leases() {
        let (_dir, db) = test_db();
        let ledger = GhostLedger::open(&db).unwrap();

        let episode_id = ledger.insert_episode(sample_episode()).unwrap();
        ledger
            .update_episode_status(&episode_id, "pending_review")
            .unwrap();

        // Claim episode with a very short lease (1 second)
        let claimed = ledger
            .claim_reviewable_episodes(10, "test-worker", 1)
            .unwrap();
        assert_eq!(claimed.len(), 1);
        assert_eq!(
            ledger.get_episode(&episode_id).unwrap().unwrap().status,
            "reviewing"
        );

        // 等待 lease 过期
        std::thread::sleep(std::time::Duration::from_millis(1100));

        // 清理过期 lease
        let cleaned = ledger.cleanup_expired_leases().unwrap();
        assert_eq!(cleaned, 1);

        // episode 状态应回退为 review_failed
        let episode = ledger.get_episode(&episode_id).unwrap().unwrap();
        assert_eq!(episode.status, "review_failed");

        // 清理后应可被重新 claim
        let reclaimed = ledger
            .claim_reviewable_episodes(10, "new-worker", 600)
            .unwrap();
        assert_eq!(reclaimed.len(), 1);
    }

    #[test]
    fn merge_episode_metadata_merges_and_preserves_existing_keys() {
        let (_dir, db) = test_db();
        let ledger = GhostLedger::open(&db).unwrap();
        let episode_id = ledger.insert_episode(sample_episode()).unwrap();

        // 单次 merge：新增键合并、已有键覆盖、未触及键保留
        assert!(ledger
            .merge_episode_metadata(
                &episode_id,
                &json!({"channel": "ws", "review_note": "first"})
            )
            .unwrap());
        let episode = ledger.get_episode(&episode_id).unwrap().unwrap();
        assert_eq!(episode.metadata["channel"], json!("ws"));
        assert_eq!(episode.metadata["review_note"], json!("first"));
        assert_eq!(episode.metadata["session_id"], json!("sess-1"));

        // 第二次 merge 不清空前次的合并结果
        assert!(ledger
            .merge_episode_metadata(&episode_id, &json!({"tag": "v2"}))
            .unwrap());
        let episode = ledger.get_episode(&episode_id).unwrap().unwrap();
        assert_eq!(episode.metadata["review_note"], json!("first"));
        assert_eq!(episode.metadata["tag"], json!("v2"));

        // 不存在的 episode → Ok(false)，不报错也不创建
        assert!(!ledger
            .merge_episode_metadata("missing", &json!({"k": "v"}))
            .unwrap());

        // 非对象 patch 被拒绝
        assert!(ledger
            .merge_episode_metadata(&episode_id, &json!(["not", "object"]))
            .is_err());
    }

    #[test]
    fn migrate_schema_is_idempotent_and_column_aware() {
        let (_dir, db) = test_db();
        let ledger = GhostLedger::open(&db).unwrap();
        // 重复 open 触发重复迁移——列已存在时必须按 table_info 跳过而非
        // 依赖 "duplicate column name" 错误文案
        drop(ledger);
        GhostLedger::open(&db).unwrap();

        // 手动构造缺列的旧库：建表只含原列，再 open 触发迁移补列
        let (_dir2, db2) = test_db();
        let conn = rusqlite::Connection::open(&db2).unwrap();
        conn.execute_batch(
            "CREATE TABLE episodes (
                id TEXT PRIMARY KEY,
                boundary_kind TEXT NOT NULL,
                subject_key TEXT,
                status TEXT NOT NULL,
                summary TEXT NOT NULL,
                metadata_json TEXT NOT NULL,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            )",
        )
        .unwrap();
        drop(conn);
        let ledger = GhostLedger::open(&db2).unwrap();
        // 迁移后 lease 列可用：claim 需要 review_owner/review_lease_until
        ledger.insert_episode(sample_episode()).unwrap();
        let claimed = ledger
            .claim_reviewable_episodes(1, "w", 600)
            .expect("claim after migration");
        assert_eq!(claimed.len(), 1);
    }
}
