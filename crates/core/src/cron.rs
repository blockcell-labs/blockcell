use crate::file_store::{atomic_write, ExclusiveFileLock};
use crate::{Error, Paths, Result};
use serde::{Deserialize, Serialize};

pub mod inbox;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CronJob {
    pub id: String,
    pub name: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub schedule: JobSchedule,
    #[serde(default)]
    pub policy: ExecutionPolicy,
    pub payload: JobPayload,
    #[serde(default)]
    pub state: JobState,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    #[serde(default)]
    pub delete_after_run: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExecutionPolicy {
    pub timeout_minutes: u8,
    pub max_retries: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fixed_delay_minutes: Option<u8>,
}

impl Default for ExecutionPolicy {
    fn default() -> Self {
        Self {
            timeout_minutes: 15,
            max_retries: 4,
            fixed_delay_minutes: None,
        }
    }
}

impl ExecutionPolicy {
    pub fn validate(&self) -> Result<()> {
        if !matches!(self.timeout_minutes, 1 | 3 | 5 | 10 | 15 | 30 | 60)
            || self.max_retries > 5
            || self
                .fixed_delay_minutes
                .is_some_and(|delay| !(1..=60).contains(&delay))
        {
            return Err(Error::Validation(
                "请检查超时时间、重试次数和重试间隔".into(),
            ));
        }
        Ok(())
    }
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobSchedule {
    pub kind: ScheduleKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub every_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expr: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tz: Option<String>,
    /// For Every jobs: if true, execute immediately on first tick instead of waiting one cycle.
    /// Default: false (wait for first complete cycle).
    #[serde(default)]
    pub run_immediately: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScheduleKind {
    At,
    Every,
    Cron,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JobPayload {
    #[serde(default = "default_payload_kind")]
    pub kind: String,
    pub message: String,
    #[serde(default)]
    pub deliver: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channel: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    /// Source channel account used for delivery; absent for legacy jobs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    /// For kind="script": detected skill file kind metadata ("rhai" | "python" | "markdown").
    /// Currently stored for bookkeeping/UI only; runtime dispatch still routes through
    /// the unified skill entry instead of branching on this field.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub script_kind: Option<String>,
    /// For kind="script": the skill directory name (e.g. "stock_monitor")
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "skillName")]
    pub skill_name: Option<String>,
}

fn default_payload_kind() -> String {
    "reminder".to_string()
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct JobState {
    #[serde(default)]
    pub consecutive_failures: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_run_at_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_run_at_ms: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_status: Option<JobStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum JobStatus {
    Ok,
    Cancelled,
    #[serde(rename = "timedOut")]
    TimedOut,
    #[serde(rename = "deliveryFailed")]
    DeliveryFailed,
    Error,
    Skipped,
}

#[derive(Debug, Default, Deserialize)]
pub struct ScheduleInput {
    pub at_ms: Option<i64>,
    pub delay_seconds: Option<i64>,
    pub every_seconds: Option<i64>,
    pub cron_expr: Option<String>,
    pub tz: Option<String>,
    #[serde(default)]
    pub run_immediately: bool,
}

impl ScheduleInput {
    pub fn build(self, now_ms: i64, default_timezone: Option<&str>) -> Result<JobSchedule> {
        let fields = [
            self.at_ms.is_some(),
            self.delay_seconds.is_some(),
            self.every_seconds.is_some(),
            self.cron_expr.is_some(),
        ];
        if fields.into_iter().filter(|present| *present).count() != 1 {
            return Err(Error::Validation(
                "Specify exactly one of at_ms, delay_seconds, every_seconds or cron_expr".into(),
            ));
        }
        let millis = |seconds: i64, field: &str| {
            if seconds <= 0 {
                return Err(Error::Validation(format!(
                    "{field} must be a positive integer"
                )));
            }
            seconds
                .checked_mul(1000)
                .ok_or_else(|| Error::Validation(format!("{field} is too large")))
        };
        let mut schedule = JobSchedule {
            kind: ScheduleKind::At,
            at_ms: self.at_ms,
            every_ms: None,
            expr: self.cron_expr,
            tz: self.tz,
            run_immediately: self.run_immediately,
        };
        if let Some(delay) = self.delay_seconds {
            schedule.at_ms = Some(
                now_ms
                    .checked_add(millis(delay, "delay_seconds")?)
                    .ok_or_else(|| {
                        Error::Validation("delay_seconds produces an invalid timestamp".into())
                    })?,
            );
        } else if let Some(every) = self.every_seconds {
            schedule.kind = ScheduleKind::Every;
            schedule.every_ms = Some(millis(every, "every_seconds")?);
        } else if schedule.expr.is_some() {
            schedule.kind = ScheduleKind::Cron;
            schedule.tz = schedule.tz.or_else(|| default_timezone.map(str::to_owned));
        } else if self.at_ms.is_some_and(|time| time < 1_000_000_000_000) {
            return Err(Error::Validation(
                "at_ms must be a Unix timestamp in milliseconds, not seconds".into(),
            ));
        }
        schedule.validate_shape(now_ms)?;
        Ok(schedule)
    }
}

impl JobSchedule {
    fn validate_shape(&self, now_ms: i64) -> Result<()> {
        let valid = match self.kind {
            ScheduleKind::At => {
                self.at_ms.is_some_and(|time| {
                    time > 0 && chrono::DateTime::from_timestamp_millis(time).is_some()
                }) && self.every_ms.is_none()
                    && self.expr.is_none()
                    && self.tz.is_none()
                    && !self.run_immediately
            }
            ScheduleKind::Every => {
                self.every_ms
                    .is_some_and(|interval| interval > 0 && now_ms.checked_add(interval).is_some())
                    && self.at_ms.is_none()
                    && self.expr.is_none()
                    && self.tz.is_none()
            }
            ScheduleKind::Cron => {
                self.expr.is_some()
                    && self.at_ms.is_none()
                    && self.every_ms.is_none()
                    && !self.run_immediately
            }
        };
        if !valid {
            return Err(Error::Validation(
                "Invalid or conflicting cron schedule fields".into(),
            ));
        }
        if let Some(zone) = &self.tz {
            zone.parse::<chrono_tz::Tz>()
                .map_err(|_| Error::Validation(format!("Invalid timezone '{zone}'")))?;
        }
        Ok(())
    }

    pub fn validate<Expression: std::str::FromStr>(&self, now_ms: i64) -> Result<()> {
        self.validate_shape(now_ms)?;
        if let Some(expr) = &self.expr {
            expr.parse::<Expression>()
                .map_err(|_| Error::Validation(format!("Invalid cron expression '{expr}'")))?;
        }
        Ok(())
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct JobStore {
    pub version: u32,
    pub jobs: Vec<CronJob>,
}

impl Default for JobStore {
    fn default() -> Self {
        Self {
            version: 1,
            jobs: Vec::new(),
        }
    }
}

pub struct CronRepository {
    _lock: ExclusiveFileLock,
    path: std::path::PathBuf,
    pub store: JobStore,
}

impl CronRepository {
    pub fn read(paths: &Paths) -> Result<JobStore> {
        let store: JobStore = match std::fs::read(paths.cron_jobs_file()) {
            Ok(bytes) => serde_json::from_slice(&bytes)?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => JobStore::default(),
            Err(error) => return Err(error.into()),
        };
        let mut ids = std::collections::HashSet::new();
        if store.version != 1
            || store
                .jobs
                .iter()
                .any(|job| job.id.trim().is_empty() || !ids.insert(&job.id))
        {
            return Err(Error::Validation(
                "Invalid cron store version or duplicate/empty job ID".into(),
            ));
        }
        Ok(store)
    }

    pub fn begin(paths: &Paths) -> Result<Self> {
        let lock = ExclusiveFileLock::acquire(&paths.cron_jobs_lock_file())?;
        Ok(Self {
            _lock: lock,
            path: paths.cron_jobs_file(),
            store: Self::read(paths)?,
        })
    }

    pub fn resolve_prefix(&self, prefix: &str) -> Result<Option<usize>> {
        if prefix.trim().is_empty() {
            return Err(Error::Validation("Empty cron job ID".into()));
        }
        let mut matches = self
            .store
            .jobs
            .iter()
            .enumerate()
            .filter(|(_, job)| job.id.starts_with(prefix));
        let index = matches.next().map(|(index, _)| index);
        if matches.next().is_some() {
            return Err(Error::Validation(format!("Multiple jobs match '{prefix}'")));
        }
        Ok(index)
    }

    pub fn upsert<Expression: std::str::FromStr>(&mut self, mut job: CronJob) -> Result<()> {
        job.policy.validate()?;
        if job.id.trim().is_empty() {
            return Err(Error::Validation("Empty cron job ID".into()));
        }
        job.schedule
            .validate::<Expression>(chrono::Utc::now().timestamp_millis())?;
        if let Some(existing) = self
            .store
            .jobs
            .iter_mut()
            .find(|existing| existing.id == job.id)
        {
            job.updated_at_ms = job
                .updated_at_ms
                .max(existing.updated_at_ms.saturating_add(1));
            *existing = job;
        } else {
            self.store.jobs.push(job);
        }
        Ok(())
    }

    pub fn persist(&self) -> Result<()> {
        atomic_write(&self.path, &serde_json::to_vec_pretty(&self.store)?)?;
        Ok(())
    }
}
