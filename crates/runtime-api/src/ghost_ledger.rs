//! Runtime Ghost persistence contracts. SQL and lease transactions live in storage.
use blockcell_core::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::sync::Arc;

pub struct RecordedGhostReview {
    pub run_id: String,
    pub dead_lettered: bool,
}

pub enum ReviewFailureKind {
    Retryable,
    Permanent,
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

pub type GhostLedgerHandle = Arc<dyn GhostLedgerOps>;

pub trait GhostLedgerOps: Send + Sync {
    fn insert_episode(&self, episode: NewGhostEpisode) -> Result<String>;
    fn merge_episode_metadata(&self, id: &str, patch: &Value) -> Result<bool>;
    fn get_episode_for_review(&self, id: &str) -> Result<Option<GhostEpisodeRecord>>;
    fn cleanup_expired_leases(&self) -> Result<usize>;
    fn claim_reviewable_episodes(
        &self,
        limit: usize,
        owner: &str,
        lease_secs: i64,
    ) -> Result<Vec<GhostEpisodeRecord>>;
    fn heartbeat_review_lease(&self, id: &str, owner: &str, lease_secs: i64) -> Result<bool>;
    fn insert_review_run_if_review_owned(
        &self,
        run: NewGhostReviewRun,
        owner: Option<&str>,
        status: &str,
    ) -> Result<Option<String>>;
    fn record_failed_review_if_owned(
        &self,
        run: NewGhostReviewRun,
        owner: Option<&str>,
        kind: ReviewFailureKind,
    ) -> Result<Option<RecordedGhostReview>>;
}
