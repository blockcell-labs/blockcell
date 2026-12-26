use crate::job::{CronJob, JobSchedule, JobStatus, ScheduleKind};
use blockcell_core::cron::CronRepository;
pub use blockcell_core::cron::JobStore;
use blockcell_core::file_store::{atomic_write, ExclusiveFileLock};
use blockcell_core::message_receipt::{
    cancel_message_receipt, register_message_receipt, MESSAGE_RECEIPT_ID,
};
use blockcell_core::system_event::{DeliveryPolicy, EventPriority, SystemEvent};
use blockcell_core::{InboundMessage, Paths, Result};
use blockcell_runtime_api::EventEmitterHandle;
use chrono_tz::Tz;
use futures::{stream::FuturesUnordered, StreamExt};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use tokio::sync::{mpsc, Mutex, RwLock};
use tracing::{debug, error, info};
mod history;
pub use history::RunRecord;

fn execution_timeout(job: &CronJob) -> std::time::Duration {
    if job.policy.timeout_minutes == 15 {
        CRON_EXECUTION_TIMEOUT
    } else {
        std::time::Duration::from_secs(u64::from(job.policy.timeout_minutes) * 60)
    }
}

fn execution_lock(paths: &Paths, id: &str) -> std::io::Result<ExclusiveFileLock> {
    use std::hash::{Hash, Hasher};
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    id.hash(&mut hash);
    let path = paths
        .cron_dir()
        .join(format!("flight-{:04x}.lock", hash.finish() % 4096));
    ExclusiveFileLock::try_acquire(&path)
}

struct Flight {
    started_at_ms: i64,
    generation: String,
    cancel: tokio::sync::watch::Sender<bool>,
    manual: bool,
}

type Flights = Arc<StdMutex<std::collections::HashMap<String, Flight>>>;
struct FlightLease {
    interruption: Option<JobStatus>,
    flights: Flights,
    id: String,
    generation: String,
    receipt_id: Option<String>,
    settled: Arc<tokio::sync::Notify>,
    observation: Option<blockcell_core::message_receipt::ReceiptObservation>,
    acknowledged: bool,
    unknown_snapshots: Arc<StdMutex<std::collections::HashMap<String, serde_json::Value>>>,
    job_snapshot: serde_json::Value,
    reservation: Option<(Paths, String)>,
    execution_lock: Option<ExclusiveFileLock>,
    pending_cleanup: Arc<AtomicUsize>,
}
impl Drop for FlightLease {
    fn drop(&mut self) {
        // Revoke while holding the receipt registry lock before classifying
        // ownership. No new claim may slip between a false observation and
        // revocation. The retained observer remains readable after cleanup.
        let cancellation = self
            .receipt_id
            .as_deref()
            .and_then(blockcell_core::message_receipt::cancel_message_receipt_with_ack);
        // A cancellation acknowledgement proves the old future stopped. It
        // does not prove that no side effect preceded cancellation. The durable
        // reservation already protects restart; this snapshot protects retries
        // by the same live service, even after the receipt registry was cleared.
        let claimed = self
            .observation
            .as_ref()
            .is_some_and(|state| state.was_claimed());
        if let Some((paths, token)) = self.reservation.take() {
            if claimed || self.acknowledged {
                self.unknown_snapshots
                    .lock()
                    .unwrap()
                    .insert(self.id.clone(), self.job_snapshot.clone());
            } else {
                let id = self.id.clone();
                let pending = self.pending_cleanup.clone();
                let settled = self.settled.clone();
                pending.fetch_add(1, Ordering::SeqCst);
                tokio::spawn(async move {
                    if let Err(error) = clear_execution(paths, id, token).await {
                        error!(%error, "Failed to release unclaimed cron reservation");
                    }
                    pending.fetch_sub(1, Ordering::SeqCst);
                    settled.notify_waiters();
                });
            }
        }
        let execution_lock = self.execution_lock.take();
        let flights = self.flights.clone();
        let id = self.id.clone();
        let generation = self.generation.clone();
        let settled = self.settled.clone();
        let release = move || {
            drop(execution_lock);
            let mut flights = flights.lock().unwrap();
            if flights
                .get(&id)
                .is_some_and(|flight| flight.generation == generation)
            {
                flights.remove(&id);
            }
            settled.notify_waiters();
        };
        if let Some(cancellation) = cancellation.filter(|ack| !ack.is_finished()) {
            // The runtime still owns the turn. Keep this job reserved while it
            // observes cancellation, even if the tick future was aborted.
            tokio::spawn(async move {
                cancellation.wait().await;
                release();
            });
        } else {
            release();
        }
    }
}

#[cfg(not(test))]
const CRON_EXECUTION_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15 * 60);
// Keep the test budget well above the 500 ms `add_job` assertions below: with
// a 500 ms receipt timeout on both sides, a slow disk could let the tick time
// out before the test completes the receipt (flaky on loaded machines).
#[cfg(test)]
const CRON_EXECUTION_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

#[cfg(test)]
mod lifecycle_tests;

type PendingJob = (CronJob, FlightLease, tokio::sync::watch::Receiver<bool>);

#[derive(Serialize, Deserialize)]
struct ExecutionReservation {
    owner: String,
    job: CronJob,
}

fn read_execution_reservations(
    path: &std::path::Path,
) -> Result<std::collections::HashMap<String, ExecutionReservation>> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Default::default()),
        Err(error) => Err(error.into()),
    }
}

async fn clear_execution(paths: Paths, id: String, token: String) -> Result<()> {
    crate::blocking::run_blocking(move || {
        let _activity = blockcell_core::host_activity::HostActivityGuard::shared(&paths)?;
        let path = paths.cron_dir().join("executions.json");
        let _lock = ExclusiveFileLock::acquire(&paths.cron_dir().join("executions.json.lock"))?;
        let mut executions = read_execution_reservations(&path)?;
        if executions
            .get(&id)
            .is_some_and(|previous| previous.owner == token)
        {
            executions.remove(&id);
            atomic_write(&path, &serde_json::to_vec(&executions)?)?;
        }
        Ok(())
    })
    .await
}

#[derive(Clone)]
pub struct CronService {
    paths: Paths,
    jobs: Arc<RwLock<Vec<CronJob>>>,
    inbound_tx: mpsc::Sender<InboundMessage>,
    agent_id: Option<String>,
    event_emitter: Arc<StdMutex<Option<EventEmitterHandle>>>,
    /// Serializes each in-process read/modify/write transaction.
    operation_lock: Arc<Mutex<()>>,
    in_flight: Flights,
    stopping: Arc<std::sync::atomic::AtomicBool>,
    flight_settled: Arc<tokio::sync::Notify>,
    pending_cleanup: Arc<AtomicUsize>,
    /// Independent of process IDs so a reconstructed service cannot silently
    /// replay an execution whose runtime acknowledgement was lost.
    execution_owner: String,
    unknown_snapshots: Arc<StdMutex<std::collections::HashMap<String, serde_json::Value>>>,
    /// Tick interval in seconds for checking due jobs.
    tick_interval_secs: u64,
    /// Default timezone for jobs without a specified timezone or with invalid timezone.
    default_timezone: Option<Tz>,
}

fn apply_route_agent_id(metadata: &mut serde_json::Value, agent_id: Option<&str>) {
    if let Some(agent_id) = agent_id.map(str::trim).filter(|id| !id.is_empty()) {
        if !metadata.is_object() {
            *metadata = serde_json::json!({});
        }
        if let Some(obj) = metadata.as_object_mut() {
            obj.insert("route_agent_id".to_string(), serde_json::json!(agent_id));
        }
    }
}

/// Parse a timezone string (e.g., "Asia/Shanghai") into a Tz.
/// Returns None and logs a warning if the timezone string is invalid.
fn parse_timezone(tz_str: &str) -> Option<Tz> {
    match tz_str.parse::<Tz>() {
        Ok(tz) => Some(tz),
        Err(e) => {
            tracing::warn!(tz = %tz_str, error = %e, "Invalid timezone string");
            None
        }
    }
}

impl CronService {
    /// Create a new CronService with default tick interval (1 second).
    pub fn new(paths: Paths, inbound_tx: mpsc::Sender<InboundMessage>) -> Self {
        Self::new_with_options(paths, inbound_tx, None, None, None)
    }

    /// Create a new CronService with optional agent_id (uses default tick interval).
    pub fn new_with_agent(
        paths: Paths,
        inbound_tx: mpsc::Sender<InboundMessage>,
        agent_id: Option<String>,
    ) -> Self {
        Self::new_with_options(paths, inbound_tx, agent_id, None, None)
    }

    /// Create a new CronService with all options.
    pub fn new_with_options(
        paths: Paths,
        inbound_tx: mpsc::Sender<InboundMessage>,
        agent_id: Option<String>,
        tick_interval_secs: Option<u64>,
        default_timezone: Option<&str>,
    ) -> Self {
        // Parse default timezone string to Tz
        let default_tz = default_timezone.and_then(|tz_str| match tz_str.parse::<Tz>() {
            Ok(tz) => {
                tracing::info!(default_timezone = %tz_str, "CronService using default timezone");
                Some(tz)
            }
            Err(e) => {
                tracing::warn!(
                    default_timezone = %tz_str,
                    error = %e,
                    "Invalid default timezone string, falling back to UTC"
                );
                None
            }
        });

        Self {
            paths,
            jobs: Arc::new(RwLock::new(Vec::new())),
            inbound_tx,
            agent_id: agent_id
                .map(|id| id.trim().to_string())
                .filter(|id| !id.is_empty()),
            event_emitter: Arc::new(StdMutex::new(None)),
            operation_lock: Arc::new(Mutex::new(())),
            in_flight: Arc::new(StdMutex::new(std::collections::HashMap::new())),
            stopping: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            flight_settled: Arc::new(tokio::sync::Notify::new()),
            pending_cleanup: Arc::new(AtomicUsize::new(0)),
            execution_owner: uuid::Uuid::new_v4().to_string(),
            unknown_snapshots: Arc::new(StdMutex::new(std::collections::HashMap::new())),
            tick_interval_secs: tick_interval_secs.unwrap_or(1),
            default_timezone: default_tz,
        }
    }

    pub fn set_event_emitter(&self, emitter: EventEmitterHandle) {
        let mut slot = self
            .event_emitter
            .lock()
            .expect("cron service event emitter lock poisoned");
        *slot = Some(emitter);
    }

    pub async fn load(&self) -> Result<()> {
        let _operation_guard = self.operation_lock.lock().await;
        let paths = self.paths.clone();
        let store = crate::blocking::run_blocking(move || CronRepository::read(&paths)).await?;
        *self.jobs.write().await = store.jobs;
        Ok(())
    }

    async fn mutate<Output: Send + 'static>(
        &self,
        change: impl FnOnce(&mut CronRepository) -> Result<(Output, Option<String>)> + Send + 'static,
    ) -> Result<Output> {
        let _operation_guard = self.operation_lock.lock().await;
        let paths = self.paths.clone();
        let (output, changed, jobs) = crate::blocking::run_blocking(move || {
            let mut repository = CronRepository::begin(&paths)?;
            let (output, changed) = change(&mut repository)?;
            if changed.is_some() {
                repository.persist()?;
            }
            Ok((output, changed, repository.store.jobs))
        })
        .await?;
        if let Some(id) = changed {
            self.cancel_in_flight(&id);
            self.unknown_snapshots.lock().unwrap().remove(&id);
        }
        *self.jobs.write().await = jobs;
        Ok(output)
    }

    pub async fn add_job(&self, job: CronJob) -> Result<()> {
        self.mutate(move |repository| {
            let id = job.id.clone();
            repository.upsert::<cron::Schedule>(job)?;
            Ok(((), Some(id)))
        })
        .await
    }

    pub async fn create_job(&self, mut job: CronJob) -> Result<()> {
        let now = chrono::Utc::now().timestamp_millis();
        job.schedule.validate::<cron::Schedule>(now)?;
        let zone = job
            .schedule
            .tz
            .as_deref()
            .and_then(parse_timezone)
            .or(self.default_timezone);
        if self.calculate_next_run(&mut job, now, zone.as_ref()) {
            job.state.next_run_at_ms = Some(now);
        }
        if job.state.next_run_at_ms.is_none() {
            return Err(blockcell_core::Error::Validation(
                "规则没有未来的触发时间".into(),
            ));
        }
        self.add_job(job).await
    }

    pub async fn remove_job(&self, id: &str) -> Result<bool> {
        let id = id.to_owned();
        self.mutate(move |repository| {
            let jobs = &mut repository.store.jobs;
            let before = jobs.len();
            jobs.retain(|job| job.id != id);
            let removed = jobs.len() != before;
            Ok((removed, removed.then_some(id)))
        })
        .await
    }

    pub async fn list_jobs(&self) -> Vec<CronJob> {
        self.jobs.read().await.clone()
    }

    pub async fn edit_job(
        &self,
        id: &str,
        expected_updated_at_ms: i64,
        name: String,
        message: String,
        schedule: Option<JobSchedule>,
    ) -> Result<bool> {
        self.edit_with_policy(id, expected_updated_at_ms, name, message, schedule, None)
            .await
    }

    pub async fn edit_with_policy(
        &self,
        id: &str,
        expected_updated_at_ms: i64,
        name: String,
        message: String,
        schedule: Option<JobSchedule>,
        policy: Option<blockcell_core::cron::ExecutionPolicy>,
    ) -> Result<bool> {
        let id = id.to_owned();
        let service = self.clone();
        self.mutate(move |repository| {
            let Some(job) = repository.store.jobs.iter_mut().find(|job| job.id == id) else {
                return Ok((false, None));
            };
            let _lock = execution_lock(&service.paths, &id).map_err(|error| {
                if error.kind() == std::io::ErrorKind::WouldBlock {
                    blockcell_core::Error::Validation("任务正在运行，完成后再编辑".into())
                } else {
                    error.into()
                }
            })?;
            if job.updated_at_ms != expected_updated_at_ms {
                return Err(blockcell_core::Error::Validation(
                    "任务已被修改，请刷新后重新编辑".into(),
                ));
            }
            if Self::requires_review(job) {
                return Err(blockcell_core::Error::Validation(
                    "请先核实上次执行结果并重新启用".into(),
                ));
            }
            if name.trim().is_empty() || message.trim().is_empty() {
                return Err(blockcell_core::Error::Validation(
                    "名称和内容不能为空".into(),
                ));
            }
            let now = chrono::Utc::now().timestamp_millis();
            if let Some(mut schedule) = schedule {
                if schedule.kind == ScheduleKind::Cron && schedule.tz.is_none() {
                    schedule.tz = job.schedule.tz.clone();
                }
                schedule.validate::<cron::Schedule>(now)?;
                if schedule.at_ms.is_some_and(|time| time <= now) {
                    return Err(blockcell_core::Error::Validation(
                        "请选择未来的执行时间".into(),
                    ));
                }
                if schedule != job.schedule {
                    job.schedule = schedule;
                    job.state = Default::default();
                    let timezone = job
                        .schedule
                        .tz
                        .as_deref()
                        .and_then(parse_timezone)
                        .or(service.default_timezone);
                    if service.calculate_next_run(job, now, timezone.as_ref()) {
                        job.state.next_run_at_ms = Some(now);
                    }
                    if job.state.next_run_at_ms.is_none() {
                        return Err(blockcell_core::Error::Validation(
                            "规则没有未来的触发时间".into(),
                        ));
                    }
                }
            }
            if let Some(policy) = policy {
                policy.validate()?;
                if job.enabled && job.state.consecutive_failures > policy.max_retries {
                    job.enabled = false;
                    job.state.next_run_at_ms = None;
                }
                job.policy = policy;
            }
            job.name = name.trim().into();
            job.payload.message = message;
            job.updated_at_ms = now.max(job.updated_at_ms.saturating_add(1));
            Ok((true, Some(id)))
        })
        .await
    }

    pub async fn update_job_enabled(
        &self,
        id_prefix: &str,
        enabled: bool,
    ) -> Result<Option<String>> {
        let prefix = id_prefix.to_owned();
        self.mutate(move |repository| {
            let Some(index) = repository.resolve_prefix(&prefix)? else {
                return Ok((None, None));
            };
            let job = &mut repository.store.jobs[index];
            let now = chrono::Utc::now().timestamp_millis();
            if enabled {
                job.policy.validate()?;
                job.schedule.validate::<cron::Schedule>(now)?;
                if !job.enabled {
                    job.state.consecutive_failures = 0;
                    if Self::requires_review(job) {
                        job.state.last_error = None;
                        job.state.last_status = None;
                    }
                }
            }
            job.enabled = enabled;
            job.updated_at_ms = now.max(job.updated_at_ms.saturating_add(1));
            Ok((Some(job.name.clone()), Some(job.id.clone())))
        })
        .await
    }

    fn cancel_in_flight(&self, id: &str) {
        if let Some(flight) = self.in_flight.lock().unwrap().get(id) {
            let _ = flight.cancel.send(true);
        }
    }

    pub fn active_run(&self, id: &str) -> Option<(String, i64, bool)> {
        let flights = self.in_flight.lock().unwrap();
        let flight = flights.get(id)?;
        let cancelling = *flight.cancel.borrow();
        Some((flight.generation.clone(), flight.started_at_ms, cancelling))
    }

    pub fn cancel_run(&self, id: &str, run_id: &str) -> bool {
        let flights = self.in_flight.lock().unwrap();
        flights
            .get(id)
            .is_some_and(|flight| flight.generation == run_id && flight.cancel.send(true).is_ok())
    }

    pub async fn retry_now(&self, id: &str, expected_next: i64) -> Result<()> {
        let id = id.to_owned();
        let paths = self.paths.clone();
        self.mutate(move |repository| {
            let _lock = execution_lock(&paths, &id)?;
            let now = chrono::Utc::now().timestamp_millis();
            let job = repository
                .store
                .jobs
                .iter_mut()
                .find(|job| {
                    job.id == id
                        && job.enabled
                        && job.state.consecutive_failures > 0
                        && matches!(
                            job.state.last_status,
                            Some(JobStatus::Error | JobStatus::TimedOut)
                        )
                        && job.state.next_run_at_ms == Some(expected_next)
                        && expected_next > now
                })
                .ok_or_else(|| {
                    blockcell_core::Error::Validation("重试计划已变化，请刷新任务".into())
                })?;
            job.state.next_run_at_ms = Some(now);
            job.updated_at_ms = now.max(job.updated_at_ms.saturating_add(1));
            Ok(((), Some(id)))
        })
        .await
    }

    pub fn is_running(&self, id: &str) -> bool {
        self.in_flight.lock().unwrap().contains_key(id)
    }

    pub fn requires_review(job: &CronJob) -> bool {
        !job.enabled
            && job.state.last_error.as_deref().is_some_and(|error| {
                error.starts_with("Previous cron execution has an unknown outcome")
                    || error.starts_with("Cron execution has an unknown outcome")
            })
    }

    fn schedule_due(&self, job: &mut CronJob, now_ms: i64, state_changed: &mut bool) -> bool {
        if !job.enabled {
            return false;
        }

        // Guard: skip one-time (At) jobs that have already fired
        if job.schedule.kind == ScheduleKind::At && job.state.last_run_at_ms.is_some() {
            job.enabled = false;
            *state_changed = true;
            return false;
        }

        if let Err(error) = job
            .policy
            .validate()
            .and_then(|_| job.schedule.validate::<cron::Schedule>(now_ms))
        {
            job.enabled = false;
            job.state.last_status = Some(JobStatus::Error);
            job.state.last_error = Some(error.to_string());
            *state_changed = true;
            return false;
        }
        let tz = job
            .schedule
            .tz
            .as_deref()
            .and_then(parse_timezone)
            .or(self.default_timezone);
        let previous_next_run = job.state.next_run_at_ms;
        let should_run = match &job.state.next_run_at_ms {
            Some(next) => *next <= now_ms,
            None => self.calculate_next_run(job, now_ms, tz.as_ref()),
        };
        if job.state.next_run_at_ms != previous_next_run {
            *state_changed = true;
        }

        if !should_run {
            return false;
        }
        if previous_next_run.is_none() && job.schedule.kind == ScheduleKind::Every {
            job.state.next_run_at_ms = Some(now_ms);
        }
        true
    }

    fn prepare_tick(
        &self,
        now_ms: i64,
        manual_id: Option<&str>,
    ) -> Result<(Vec<CronJob>, Vec<PendingJob>)> {
        let snapshot = CronRepository::read(&self.paths)?;
        if manual_id.is_none()
            && snapshot.jobs.iter().all(|job| {
                !job.enabled || job.state.next_run_at_ms.is_some_and(|next| next > now_ms)
            })
        {
            return Ok((snapshot.jobs, Vec::new()));
        }
        let _activity = blockcell_core::host_activity::HostActivityGuard::shared(&self.paths)?;
        let mut repository = CronRepository::begin(&self.paths)?;
        let jobs = &mut repository.store.jobs;
        let mut jobs_to_run = Vec::new();
        let mut state_changed = false;

        jobs.sort_by_key(|job| job.state.next_run_at_ms.unwrap_or(i64::MAX));
        for job in jobs.iter_mut() {
            if self.is_running(&job.id) {
                if manual_id == Some(&job.id) {
                    return Err(blockcell_core::Error::Other(
                        "任务正在运行，请勿重复提交".into(),
                    ));
                }
                continue;
            }
            if let Some(id) = manual_id {
                if job.id != id {
                    continue;
                }
                job.policy.validate()?;
                if Self::requires_review(job) {
                    return Err(blockcell_core::Error::Other(
                        "上次执行结果未知，请核实后重新启用任务".into(),
                    ));
                }
            } else if !self.schedule_due(job, now_ms, &mut state_changed) {
                continue;
            }
            {
                let flights = self.in_flight.lock().unwrap();
                if flights.len() >= 8 {
                    continue;
                }
            }
            let execution_lock = match execution_lock(&self.paths, &job.id) {
                Ok(lock) => lock,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => continue,
                Err(error) => return Err(error.into()),
            };
            let generation = uuid::Uuid::new_v4().to_string();
            let (cancel, receiver) = tokio::sync::watch::channel(false);
            let lease = FlightLease {
                interruption: None,
                flights: self.in_flight.clone(),
                id: job.id.clone(),
                generation: generation.clone(),
                receipt_id: None,
                settled: self.flight_settled.clone(),
                observation: None,
                acknowledged: false,
                unknown_snapshots: self.unknown_snapshots.clone(),
                job_snapshot: serde_json::to_value(&*job)?,
                reservation: None,
                execution_lock: Some(execution_lock),
                pending_cleanup: self.pending_cleanup.clone(),
            };
            self.in_flight.lock().unwrap().insert(
                job.id.clone(),
                Flight {
                    started_at_ms: now_ms,
                    generation,
                    cancel,
                    manual: manual_id.is_some(),
                },
            );
            jobs_to_run.push((job.clone(), lease, receiver));
        }
        if state_changed {
            repository.persist()?;
        }
        if !jobs_to_run.is_empty() {
            let path = self.paths.cron_dir().join("executions.json");
            let _lock =
                ExclusiveFileLock::acquire(&self.paths.cron_dir().join("executions.json.lock"))?;
            let mut executions = read_execution_reservations(&path)?;
            let mut quarantined = false;
            jobs_to_run.retain_mut(|(original, lease, _)| {
                let previous_unknown = executions.get(&original.id).is_some_and(|previous| {
                    previous.job == *original && previous.owner.split(':').next() != Some(self.execution_owner.as_str())
                });
                if previous_unknown || self.unknown_snapshots.lock().unwrap().get(&original.id) == Some(&lease.job_snapshot) {
                    if let Some(job) = repository.store.jobs.iter_mut().find(|job| job.id == original.id) {
                        job.enabled = false;
                        job.state.last_status = Some(JobStatus::Error);
                        job.state.last_error = Some("Previous cron execution has an unknown outcome; explicitly modify or re-enable this job before retrying".into());
                        quarantined = true;
                    }
                    return false;
                }
                let token = format!("{}:{}", self.execution_owner, lease.generation);
                executions.insert(original.id.clone(), ExecutionReservation { owner: token.clone(), job: original.clone() });
                lease.reservation = Some((self.paths.clone(), token));
                true
            });
            if quarantined {
                repository.persist()?;
            }
            if !jobs_to_run.is_empty() {
                atomic_write(&path, &serde_json::to_vec(&executions)?)?;
            }
        }
        Ok((repository.store.jobs, jobs_to_run))
    }

    async fn prepare(&self, now_ms: i64, manual_id: Option<String>) -> Result<Vec<PendingJob>> {
        let operation_guard = self.operation_lock.clone().lock_owned().await;
        if self.stopping.load(Ordering::SeqCst) {
            return Err(blockcell_core::Error::Other("调度器正在关闭".into()));
        }
        let service = self.clone();
        let (sender, receiver) = tokio::sync::oneshot::channel();
        let requested = manual_id.clone();
        crate::blocking::run_blocking(move || {
            let prepared = service.prepare_tick(now_ms, requested.as_deref())?;
            let _ = sender.send((prepared, operation_guard));
            Ok(())
        })
        .await?;
        let ((jobs, jobs_to_run), operation_guard) = receiver
            .await
            .map_err(|_| blockcell_core::Error::Other("Cron preparation dropped".into()))?;
        for (id, flight) in self.in_flight.lock().unwrap().iter() {
            if !jobs
                .iter()
                .any(|job| (job.enabled || flight.manual) && job.id == *id)
            {
                let _ = flight.cancel.send(true);
            }
        }
        let rejected = manual_id
            .is_some_and(|id| jobs_to_run.is_empty() && jobs.iter().any(|job| job.id == id));
        *self.jobs.write().await = jobs;
        if rejected {
            return Err(blockcell_core::Error::Other(
                "调度器繁忙或上次结果未知，请刷新查看".into(),
            ));
        }
        // Release the operation lock first: delivery can block for minutes.
        drop(operation_guard);
        Ok(jobs_to_run)
    }

    pub async fn trigger(&self, id: &str) -> Result<Option<String>> {
        let now_ms = chrono::Utc::now().timestamp_millis();
        let jobs = self.prepare(now_ms, Some(id.to_owned())).await?;
        let Some((_, lease, _)) = jobs.first() else {
            return Ok(None);
        };
        let run_id = lease.generation.clone();
        let service = self.clone();
        tokio::spawn(async move {
            if let Err(error) = service.execute_pending(jobs, now_ms, true).await {
                error!(%error, "Manual cron settlement failed");
            }
        });
        Ok(Some(run_id))
    }

    pub async fn run_tick(&self) -> Result<()> {
        let now_ms = chrono::Utc::now().timestamp_millis();
        let jobs = self.prepare(now_ms, None).await?;
        self.execute_pending(jobs, now_ms, false).await
    }

    async fn execute_pending(
        &self,
        jobs_to_run: Vec<PendingJob>,
        now_ms: i64,
        manual: bool,
    ) -> Result<()> {
        let inbound_tx = self.inbound_tx.clone();
        let event_emitter = self.event_emitter.clone();
        let agent_id = self.agent_id.clone();
        let mut pending = FuturesUnordered::new();
        for (job, mut lease, cancel) in jobs_to_run {
            let tx = inbound_tx.clone();
            let emitter = event_emitter.clone();
            let agent = agent_id.clone();
            pending.push(async move {
                let started_at_ms = chrono::Utc::now().timestamp_millis();
                let started = std::time::Instant::now();
                let result = Self::execute_job_cancellable(
                    &job,
                    tx,
                    emitter,
                    agent,
                    Some(cancel),
                    Some(&mut lease),
                    manual,
                )
                .await;
                (
                    job,
                    result,
                    lease,
                    started_at_ms,
                    started.elapsed().as_millis() as u64,
                )
            });
        }
        // Commit each acknowledged job immediately; a slow sibling must not
        // retain completed leases or delay its persisted completion.
        while let Some((original, delivery, mut lease, started_at_ms, duration_ms)) =
            pending.next().await
        {
            let outcome_unknown = !lease.acknowledged
                && lease
                    .observation
                    .as_ref()
                    .is_some_and(|state| state.was_claimed());
            let _operation_guard = self.operation_lock.lock().await;
            let mut updated = original.clone();
            let job = &mut updated;
            let mut delete = false;
            let execution = match delivery {
                Ok(()) => Ok(None),
                Err(error)
                    if lease.acknowledged
                        && error.starts_with(blockcell_core::message_receipt::DELIVERY_FAILED) =>
                {
                    Ok(Some(error))
                }
                Err(error) => Err(error),
            };
            let cancelled = lease.interruption == Some(JobStatus::Cancelled);
            let mut record = RunRecord {
                retry_number: if manual {
                    0
                } else {
                    original.state.consecutive_failures
                },
                next_retry_at_ms: None,
                id: lease.generation.clone(),
                job_id: original.id.clone(),
                manual,
                scheduled_at_ms: if manual {
                    None
                } else {
                    original.state.next_run_at_ms
                },
                output: if lease.acknowledged
                    && execution.is_ok()
                    && !original.payload.deliver
                    && original.payload.channel.is_none()
                    && matches!(original.payload.kind.as_str(), "agent" | "script")
                {
                    lease
                        .observation
                        .as_ref()
                        .and_then(|state| state.take_output())
                } else {
                    None
                },
                started_at_ms,
                duration_ms,
                status: match &execution {
                    Ok(None) => JobStatus::Ok,
                    Ok(Some(_)) => JobStatus::DeliveryFailed,
                    Err(_) => lease.interruption.clone().unwrap_or(JobStatus::Error),
                },
                error: match &execution {
                    Ok(None) => None,
                    _ if outcome_unknown => {
                        Some("执行结果未知，已暂停自动执行，请核实后再启用".into())
                    }
                    _ if cancelled => None,
                    _ if lease.interruption == Some(JobStatus::TimedOut) => {
                        Some("等待执行完成超时".into())
                    }
                    Ok(Some(error)) | Err(error) => Some(
                        error
                            .trim_start_matches(blockcell_core::message_receipt::DELIVERY_FAILED)
                            .chars()
                            .take(512)
                            .collect(),
                    ),
                },
            };
            let execution = if cancelled && !outcome_unknown {
                Ok(None)
            } else {
                execution
            };
            match execution {
                _ if manual && !outcome_unknown => {}
                Ok(delivery_error) => {
                    if !cancelled {
                        job.state.last_run_at_ms = Some(now_ms);
                    }
                    job.state.last_status = Some(record.status.clone());
                    job.state.last_error = delivery_error;
                    match job.schedule.kind {
                        ScheduleKind::At => {
                            job.state.next_run_at_ms = None;
                            job.enabled = false;
                        }
                        ScheduleKind::Every => {
                            if let Some(every_ms) = job.schedule.every_ms {
                                let finished = chrono::Utc::now().timestamp_millis().max(now_ms);
                                let due = original.state.next_run_at_ms.unwrap_or(now_ms);
                                let elapsed = finished.saturating_sub(due);
                                job.state.next_run_at_ms =
                                    finished.checked_add(every_ms - elapsed.rem_euclid(every_ms));
                            }
                        }
                        ScheduleKind::Cron => {
                            let tz = job
                                .schedule
                                .tz
                                .as_deref()
                                .and_then(parse_timezone)
                                .or(self.default_timezone);
                            if let Some(expr) = &job.schedule.expr {
                                job.state.next_run_at_ms =
                                    self.calculate_next_cron_run_ms(expr, tz.as_ref());
                            }
                        }
                    }
                    if job.delete_after_run && !cancelled {
                        delete = job.state.last_error.is_none();
                        job.enabled = false;
                        job.state.next_run_at_ms = None;
                    }
                }
                Err(error) => {
                    job.state.last_status = Some(record.status.clone());
                    job.state.last_error = Some(if outcome_unknown {
                        format!("Cron execution has an unknown outcome: {error}; explicitly modify or re-enable before retrying")
                    } else {
                        error
                    });
                    if outcome_unknown {
                        job.enabled = false;
                        job.state.next_run_at_ms = None;
                    } else if !manual && job.schedule.kind != ScheduleKind::At {
                        match job.schedule.kind {
                            ScheduleKind::Every => {
                                job.state.next_run_at_ms = job
                                    .schedule
                                    .every_ms
                                    .and_then(|every_ms| now_ms.checked_add(every_ms));
                            }
                            ScheduleKind::Cron => {
                                let tz = job
                                    .schedule
                                    .tz
                                    .as_deref()
                                    .and_then(parse_timezone)
                                    .or(self.default_timezone);
                                if let Some(expr) = &job.schedule.expr {
                                    job.state.next_run_at_ms =
                                        self.calculate_next_cron_run_ms(expr, tz.as_ref());
                                }
                            }
                            ScheduleKind::At => {}
                        }
                    }
                }
            }
            if !manual && !outcome_unknown && !cancelled {
                self.apply_failure_policy(job, chrono::Utc::now().timestamp_millis());
                if job.enabled && job.state.consecutive_failures > 0 {
                    record.next_retry_at_ms = job.state.next_run_at_ms;
                }
            }
            let paths = self.paths.clone();
            let jobs = crate::blocking::run_blocking(move || {
                let mut repository = CronRepository::begin(&paths)?;
                if let Some(index) = repository
                    .store
                    .jobs
                    .iter()
                    .position(|job| *job == original)
                {
                    if delete {
                        repository.store.jobs.remove(index);
                        repository.persist()?;
                    } else if updated != original {
                        repository.store.jobs[index] = updated;
                        repository.persist()?;
                    }
                } else if outcome_unknown {
                    if let Some(current) = repository.store.jobs.iter_mut().find(|job| {
                        job.id == original.id && job.created_at_ms == original.created_at_ms
                    }) {
                        current.enabled = false;
                        current.state = updated.state;
                        repository.persist()?;
                    }
                }
                let jobs = std::mem::take(&mut repository.store.jobs);
                drop(repository);
                if let Err(error) = history::append(&paths, record) {
                    error!(%error, "Failed to store cron history");
                }
                Ok(jobs)
            })
            .await?;
            *self.jobs.write().await = jobs;
            if let Some((paths, token)) = lease.reservation.take() {
                if !outcome_unknown {
                    clear_execution(paths, lease.id.clone(), token).await?;
                }
            }
        }
        Ok(())
    }

    fn apply_failure_policy(&self, job: &mut CronJob, finished: i64) {
        if matches!(
            job.state.last_status,
            Some(JobStatus::Ok | JobStatus::DeliveryFailed)
        ) {
            job.state.consecutive_failures = 0;
            return;
        }
        if !job.enabled {
            return;
        }
        let count = job.state.consecutive_failures.saturating_add(1);
        job.state.consecutive_failures = count;
        if count > job.policy.max_retries {
            job.enabled = false;
            job.state.next_run_at_ms = None;
            return;
        }
        let minutes = job
            .policy
            .fixed_delay_minutes
            .map(i64::from)
            .unwrap_or_else(|| 1_i64 << (count - 1));
        let earliest = finished.saturating_add(60_000 * minutes);
        job.state.next_run_at_ms = match job.schedule.kind {
            ScheduleKind::At => Some(earliest),
            ScheduleKind::Every => job.schedule.every_ms.and_then(|interval| {
                let next = job.state.next_run_at_ms?;
                let delta = earliest.saturating_sub(next).max(0);
                let steps = delta / interval + i64::from(delta % interval != 0);
                next.checked_add(steps.checked_mul(interval)?)
            }),
            ScheduleKind::Cron => {
                let timezone = job
                    .schedule
                    .tz
                    .as_deref()
                    .and_then(parse_timezone)
                    .or(self.default_timezone);
                job.schedule.expr.as_deref().and_then(|expr| {
                    let schedule = expr.parse::<cron::Schedule>().ok()?;
                    let after = chrono::DateTime::from_timestamp_millis(earliest - 1)?;
                    let zone = timezone.unwrap_or(chrono_tz::UTC);
                    schedule
                        .after(&after.with_timezone(&zone))
                        .next()
                        .map(|time| time.timestamp_millis())
                })
            }
        };
    }

    /// Internal execute function that can be called from spawned tasks
    async fn execute_job_internal(
        job: &CronJob,
        inbound_tx: mpsc::Sender<InboundMessage>,
        event_emitter: Arc<StdMutex<Option<EventEmitterHandle>>>,
        agent_id: Option<String>,
    ) -> std::result::Result<(), String> {
        Self::execute_job_cancellable(job, inbound_tx, event_emitter, agent_id, None, None, false)
            .await
    }

    async fn execute_job_cancellable(
        job: &CronJob,
        inbound_tx: mpsc::Sender<InboundMessage>,
        event_emitter: Arc<StdMutex<Option<EventEmitterHandle>>>,
        agent_id: Option<String>,
        mut cancel: Option<tokio::sync::watch::Receiver<bool>>,
        mut lease: Option<&mut FlightLease>,
        manual: bool,
    ) -> std::result::Result<(), String> {
        debug!(job_id = %job.id, job_name = %job.name, kind = %job.payload.kind, "Executing cron job");

        // Emit start event
        if let Some(emitter) = event_emitter.lock().ok().and_then(|e| e.clone()) {
            let mut event = SystemEvent::new_main_session(
                "cron.job_started",
                "cron",
                EventPriority::Normal,
                "定时任务开始执行",
                format!("定时任务 {} 已开始执行", job.name),
            );
            event.delivery = DeliveryPolicy::default();
            event.details = serde_json::json!({
                "job_id": job.id.clone(),
                "job_name": job.name.clone(),
                "payload_kind": job.payload.kind.clone(),
                "deliver": job.payload.deliver,
                "deliver_channel": job.payload.channel.clone(),
                "deliver_to": job.payload.to.clone(),
            });
            emitter.emit(event);
        }

        let (content, metadata) = match job.payload.kind.as_str() {
            "reminder" => {
                let content = job.payload.message.clone();
                let metadata = serde_json::json!({
                    "job_id": job.id,
                    "job_name": job.name,
                    "reminder": true,
                    "reminder_message": job.payload.message,
                    "deliver": job.payload.deliver,
                    "deliver_channel": job.payload.channel,
                    "deliver_to": job.payload.to,
                });
                (content, metadata)
            }
            "script" => {
                let skill_name = job.payload.skill_name.as_deref().unwrap_or("unknown");
                let content = job.payload.message.clone();
                let metadata = serde_json::json!({
                    "job_id": job.id,
                    "job_name": job.name,
                    "skill_name": skill_name,
                    "forced_skill_name": skill_name,
                    "skill_run_mode": "cron",
                    "deliver": job.payload.deliver,
                    "deliver_channel": job.payload.channel,
                    "deliver_to": job.payload.to,
                });
                (content, metadata)
            }
            "agent" => {
                let content = job.payload.message.clone();
                let metadata = serde_json::json!({
                    "job_id": job.id,
                    "job_name": job.name,
                    "cron_agent": true,
                    "deliver": job.payload.deliver,
                    "deliver_channel": job.payload.channel,
                    "deliver_to": job.payload.to,
                });
                (content, metadata)
            }
            _ => {
                error!(job_id = %job.id, kind = %job.payload.kind, "Unknown cron payload kind");
                return Err(format!("unknown cron payload kind: {}", job.payload.kind));
            }
        };

        let (msg_channel, msg_chat_id) = ("cron".to_string(), job.id.clone());

        let mut metadata = metadata;
        if manual {
            metadata["manual_trigger"] = true.into();
        }
        if let Some(account_id) = &job.payload.account_id {
            metadata["deliver_account_id"] = serde_json::json!(account_id);
        }
        apply_route_agent_id(&mut metadata, agent_id.as_deref());
        let (receipt_id, receipt_rx) = register_message_receipt();
        if let Some(lease) = lease.as_deref_mut() {
            lease.receipt_id = Some(receipt_id.clone());
            lease.observation =
                blockcell_core::message_receipt::observe_message_receipt(&receipt_id);
        }
        let _receipt_guard =
            blockcell_core::message_receipt::MessageReceiptGuard(receipt_id.clone());
        if let Some(metadata) = metadata.as_object_mut() {
            metadata.insert(
                MESSAGE_RECEIPT_ID.to_string(),
                serde_json::Value::String(receipt_id.clone()),
            );
        }

        let msg = InboundMessage {
            channel: msg_channel,
            account_id: job.payload.account_id.clone(),
            sender_id: "cron".to_string(),
            chat_id: msg_chat_id,
            content,
            media: vec![],
            metadata,
            timestamp_ms: chrono::Utc::now().timestamp_millis(),
        };

        let timeout = execution_timeout(job);
        let deadline = tokio::time::Instant::now() + timeout;
        let cancelled = async {
            if let Some(cancel) = &mut cancel {
                if !*cancel.borrow() {
                    let _ = cancel.changed().await;
                }
            } else {
                std::future::pending::<()>().await;
            }
        };
        tokio::pin!(cancelled);
        let snapshot = lease
            .as_ref()
            .and_then(|lease| lease.reservation.as_ref())
            .map(|(paths, _)| (paths.clone(), job.clone()));
        let enqueue = async {
            let permit = inbound_tx
                .reserve()
                .await
                .map_err(|error| error.to_string())?;
            if let Some((paths, original)) = snapshot {
                let current = crate::blocking::run_blocking(move || {
                    Ok(CronRepository::read(&paths)?.jobs.contains(&original))
                })
                .await
                .map_err(|error| error.to_string())?;
                if !current {
                    return Err("cron execution changed before enqueue".to_string());
                }
            }
            Ok((permit, msg))
        };
        let queued = tokio::select! {
            biased;
            _ = &mut cancelled => {
                if let Some(lease) = lease.as_deref_mut() { lease.interruption = Some(JobStatus::Cancelled); }
                Err("cron execution cancelled before enqueue".to_string())
            },
            _ = tokio::time::sleep_until(deadline) => {
                if let Some(lease) = lease.as_deref_mut() { lease.interruption = Some(JobStatus::TimedOut); }
                Err("cron enqueue timed out".to_string())
            },
            result = enqueue => result.map(|(permit, msg)| permit.send(msg)),
        };
        if let Err(e) = queued {
            cancel_message_receipt(&receipt_id);
            if lease
                .as_ref()
                .is_some_and(|flight| flight.interruption == Some(JobStatus::Cancelled))
            {
                return Err(e);
            }
            error!(error = %e, "Failed to send cron job message");

            // Emit failure event
            if let Some(emitter) = event_emitter.lock().ok().and_then(|e| e.clone()) {
                let mut event = SystemEvent::new_main_session(
                    "cron.job_failed",
                    "cron",
                    EventPriority::Critical,
                    "定时任务派发失败",
                    format!("定时任务 {} 派发失败：{}", job.name, e),
                );
                event.delivery = DeliveryPolicy::critical();
                event.details = serde_json::json!({
                    "job_id": job.id.clone(),
                    "job_name": job.name.clone(),
                    "error": e.to_string(),
                });
                emitter.emit(event);
            }
            return Err(e.to_string());
        }

        let completion = tokio::select! {
            biased;
            completion = tokio::time::timeout_at(deadline, receipt_rx) => match completion {
                Ok(Ok(result)) => {
                    // This is an explicit runtime result, including a known
                    // failure. Revocation/drop/timeout must never set this bit.
                    if let Some(lease) = lease.as_deref_mut() { lease.acknowledged = true; }
                    result
                },
                Ok(Err(_)) => Err("agent runtime dropped the cron completion receipt".into()),
                Err(_) => {
                    if let Some(lease) = lease.as_deref_mut() { lease.interruption = Some(JobStatus::TimedOut); }
                    blockcell_core::message_receipt::cancel_message_receipt_and_wait(&receipt_id).await;
                    Err(format!("agent runtime did not complete cron job within {} seconds", timeout.as_secs_f64()))
                }
            },
            _ = &mut cancelled => {
                if let Some(lease) = lease.as_deref_mut() { lease.interruption = Some(JobStatus::Cancelled); }
                blockcell_core::message_receipt::cancel_message_receipt_and_wait(&receipt_id).await;
                return Err("cron execution cancelled".into());
            }
        };

        match completion {
            Ok(()) => {
                if let Some(emitter) = event_emitter.lock().ok().and_then(|e| e.clone()) {
                    let mut event = SystemEvent::new_main_session(
                        "cron.job_completed",
                        "cron",
                        EventPriority::Normal,
                        "定时任务执行完成",
                        format!("定时任务 {} 已执行完成", job.name),
                    );
                    event.delivery = DeliveryPolicy::default();
                    event.details = serde_json::json!({
                        "job_id": job.id.clone(),
                        "job_name": job.name.clone(),
                    });
                    emitter.emit(event);
                }
                Ok(())
            }
            Err(error) => {
                if let Some(emitter) = event_emitter.lock().ok().and_then(|e| e.clone()) {
                    let delivery_failed =
                        error.starts_with(blockcell_core::message_receipt::DELIVERY_FAILED);
                    let mut event = SystemEvent::new_main_session(
                        if delivery_failed {
                            "cron.delivery_failed"
                        } else {
                            "cron.job_failed"
                        },
                        "cron",
                        EventPriority::Critical,
                        if delivery_failed {
                            "定时任务投递失败"
                        } else {
                            "定时任务执行失败"
                        },
                        format!("定时任务 {}：{}", job.name, error),
                    );
                    event.delivery = DeliveryPolicy::critical();
                    event.details = serde_json::json!({
                        "job_id": job.id.clone(),
                        "job_name": job.name.clone(),
                        "error": error.clone(),
                    });
                    emitter.emit(event);
                }
                Err(error)
            }
        }
    }

    /// Execute a cron job (wrapper for testing and internal use)
    #[allow(dead_code)]
    async fn execute_job(&self, job: &CronJob) {
        let _ = Self::execute_job_internal(
            job,
            self.inbound_tx.clone(),
            self.event_emitter.clone(),
            self.agent_id.clone(),
        )
        .await;
    }

    /// Calculate the next cron run time with timezone support.
    /// Returns the next run time as milliseconds since epoch.
    fn calculate_next_cron_run_ms(&self, expr: &str, tz: Option<&Tz>) -> Option<i64> {
        match expr.parse::<cron::Schedule>() {
            Ok(schedule) => match tz {
                Some(tz_ref) => schedule
                    .upcoming(*tz_ref)
                    .next()
                    .map(|dt| dt.timestamp_millis()),
                None => schedule
                    .upcoming(chrono::Utc)
                    .next()
                    .map(|dt| dt.timestamp_millis()),
            },
            Err(e) => {
                tracing::error!(expr = %expr, error = %e, "Invalid cron expression");
                None
            }
        }
    }

    fn calculate_next_run(&self, job: &mut CronJob, now_ms: i64, tz: Option<&Tz>) -> bool {
        match job.schedule.kind {
            ScheduleKind::At => {
                if let Some(at_ms) = job.schedule.at_ms {
                    job.state.next_run_at_ms = Some(at_ms);
                    at_ms <= now_ms
                } else {
                    false
                }
            }
            ScheduleKind::Every => {
                if let Some(every_ms) = job.schedule.every_ms {
                    // Set next_run_at_ms for the NEXT scheduled run (after potential immediate execution).
                    // This is stored now so that after immediate execution, the next run time is already set.
                    // run_immediately controls whether THIS tick should trigger execution:
                    // - true: return true to trigger immediate execution, next_run_at_ms is already set for next cycle
                    // - false: return false, job will wait until next_run_at_ms
                    job.state.next_run_at_ms = now_ms.checked_add(every_ms);
                    job.schedule.run_immediately
                } else {
                    false
                }
            }
            ScheduleKind::Cron => {
                if let Some(expr) = &job.schedule.expr {
                    if let Some(next_ms) = self.calculate_next_cron_run_ms(expr, tz) {
                        job.state.next_run_at_ms = Some(next_ms);
                        debug!(
                            job_id = %job.id,
                            next_run_ms = next_ms,
                            tz = job.schedule.tz.as_deref().unwrap_or("UTC"),
                            "Cron job initialized, waiting for first scheduled time"
                        );
                    }
                }
                false
            }
        }
    }

    pub async fn run_loop(self: Arc<Self>, mut shutdown: tokio::sync::broadcast::Receiver<()>) {
        info!(
            tick_interval_secs = self.tick_interval_secs,
            "CronService started"
        );

        // Use configurable tick interval
        let mut interval =
            tokio::time::interval(tokio::time::Duration::from_secs(self.tick_interval_secs));

        // Skip accumulated ticks when the service was paused/blocked
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        // Skip the first immediate tick (tokio interval returns immediately on first tick)
        interval.tick().await;

        let mut ticks = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                result = ticks.join_next(), if !ticks.is_empty() => {
                    match result {
                        Some(Ok(Err(error))) => error!(%error, "Cron tick failed"),
                        Some(Err(error)) => error!(%error, "Cron tick task failed"),
                        _ => {}
                    }
                },
                _ = interval.tick() => {
                    let service = self.clone();
                    ticks.spawn(async move { service.run_tick().await });
                }
                _ = shutdown.recv() => {
                    info!("CronService shutting down");
                    self.stopping.store(true, Ordering::SeqCst);
                    ticks.abort_all();
                    while ticks.join_next().await.is_some() {}
                    drop(self.operation_lock.lock().await);
                    for flight in self.in_flight.lock().unwrap().values() {
                        let _ = flight.cancel.send(true);
                    }
                    // Aborted ticks may have handed active receipts to lease
                    // cleanup tasks. Shutdown acknowledges their exit as well.
                    loop {
                        let settled = self.flight_settled.notified();
                        if self.in_flight.lock().unwrap().is_empty() && self.pending_cleanup.load(Ordering::SeqCst) == 0 { break; }
                        settled.await;
                    }

                    break;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn r2_cron_accounts_survive_reload_and_every_payload_dispatch() {
        struct TestDirectory(std::path::PathBuf);
        impl Drop for TestDirectory {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let dir = TestDirectory(
            std::env::temp_dir().join(format!("blockcell-cron-accounts-{}", uuid::Uuid::new_v4())),
        );
        let paths = Paths::with_base(dir.0.clone());
        let (tx, mut rx) = mpsc::channel(16);
        let mut expected = std::collections::HashMap::new();
        {
            let service = CronService::new(paths.clone(), tx.clone());
            for kind in ["reminder", "agent", "script"] {
                for account in [Some("bot-a"), Some("bot-b"), None] {
                    let id = format!("{kind}-{}", account.unwrap_or("legacy"));
                    let mut value = serde_json::to_value(test_job()).unwrap();
                    value["id"] = serde_json::json!(id);
                    value["payload"]["kind"] = serde_json::json!(kind);
                    value["payload"]["channel"] = serde_json::json!("telegram");
                    value["payload"]["to"] = serde_json::json!("same-chat");
                    if let Some(account) = account {
                        value["payload"]["accountId"] = serde_json::json!(account);
                    }
                    service
                        .add_job(serde_json::from_value(value).unwrap())
                        .await
                        .unwrap();
                    expected.insert(id, account);
                }
            }
        }
        let reloaded = CronService::new(paths, tx.clone());
        reloaded.load().await.unwrap();
        let jobs = reloaded.list_jobs().await;
        assert_eq!(jobs.len(), 9);
        for job in jobs {
            let account = expected[&job.id];
            let persisted = serde_json::to_value(&job).unwrap();
            assert_eq!(
                persisted["payload"]
                    .get("accountId")
                    .and_then(|v| v.as_str()),
                account
            );
            let execute = CronService::execute_job_internal(
                &job,
                tx.clone(),
                Arc::new(StdMutex::new(None)),
                None,
            );
            let receive = async {
                let message = rx.recv().await.unwrap();
                complete_cron_message(&message, Ok(()));
                message
            };
            let (result, message) = tokio::join!(execute, receive);
            assert!(result.is_ok());
            assert_eq!(message.account_id.as_deref(), account);
            assert_eq!(message.metadata["deliver_account_id"].as_str(), account);
        }
    }
    use chrono::{Datelike, TimeZone, Timelike, Utc};

    #[derive(Clone, Default)]
    struct RecordingEmitter {
        events: Arc<StdMutex<Vec<SystemEvent>>>,
    }

    impl RecordingEmitter {
        fn handle(&self) -> EventEmitterHandle {
            Arc::new(self.clone())
        }

        fn kinds(&self) -> Vec<String> {
            self.events
                .lock()
                .expect("recording emitter lock poisoned")
                .iter()
                .map(|event| event.kind.clone())
                .collect()
        }

        fn priorities(&self) -> Vec<EventPriority> {
            self.events
                .lock()
                .expect("recording emitter lock poisoned")
                .iter()
                .map(|event| event.priority)
                .collect()
        }
    }

    impl blockcell_runtime_api::SystemEventEmitter for RecordingEmitter {
        fn emit(&self, event: SystemEvent) {
            self.events
                .lock()
                .expect("recording emitter lock poisoned")
                .push(event);
        }
    }

    fn test_job() -> CronJob {
        let now_ms = Utc::now().timestamp_millis();
        CronJob {
            id: "job-1".to_string(),
            name: "daily sync".to_string(),
            enabled: true,
            schedule: crate::job::JobSchedule {
                kind: ScheduleKind::Every,
                at_ms: None,
                every_ms: Some(60_000),
                expr: None,
                tz: None,
                run_immediately: false,
            },
            payload: crate::job::JobPayload {
                kind: "reminder".to_string(),
                message: "sync status".to_string(),
                deliver: false,
                channel: None,
                to: None,
                account_id: None,
                script_kind: None,
                skill_name: None,
            },
            state: crate::job::JobState::default(),
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
            delete_after_run: false,
            policy: Default::default(),
        }
    }

    fn test_agent_job() -> CronJob {
        let now_ms = Utc::now().timestamp_millis();
        CronJob {
            id: "job-agent-1".to_string(),
            name: "news digest".to_string(),
            enabled: true,
            schedule: crate::job::JobSchedule {
                kind: ScheduleKind::Every,
                at_ms: None,
                every_ms: Some(60_000),
                expr: None,
                tz: None,
                run_immediately: false,
            },
            payload: crate::job::JobPayload {
                kind: "agent".to_string(),
                message: "请搜索美国伊朗最新新闻并整理摘要".to_string(),
                deliver: true,
                channel: Some("telegram".to_string()),
                to: Some("12345".to_string()),
                account_id: None,
                script_kind: None,
                skill_name: None,
            },
            state: crate::job::JobState::default(),
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
            delete_after_run: false,
            policy: Default::default(),
        }
    }

    fn test_due_at_job() -> CronJob {
        let now_ms = Utc::now().timestamp_millis();
        CronJob {
            id: "job-due-at-1".to_string(),
            name: "bedtime reminder".to_string(),
            enabled: true,
            schedule: crate::job::JobSchedule {
                kind: ScheduleKind::At,
                at_ms: Some(now_ms - 1_000),
                every_ms: None,
                expr: None,
                tz: None,
                run_immediately: false,
            },
            payload: crate::job::JobPayload {
                kind: "reminder".to_string(),
                message: "time to sleep".to_string(),
                deliver: true,
                channel: Some("ws".to_string()),
                to: Some("ws:test-reminder".to_string()),
                account_id: None,
                script_kind: None,
                skill_name: None,
            },
            state: crate::job::JobState::default(),
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
            delete_after_run: true,
            policy: Default::default(),
        }
    }

    fn complete_cron_message(message: &InboundMessage, result: std::result::Result<(), String>) {
        let receipt_id = message.metadata[MESSAGE_RECEIPT_ID]
            .as_str()
            .expect("cron completion receipt id");
        assert!(blockcell_core::message_receipt::complete_message_receipt(
            receipt_id, result
        ));
    }

    #[test]
    fn test_apply_route_agent_id_inserts_metadata() {
        let mut metadata = serde_json::json!({"job_id":"1"});
        apply_route_agent_id(&mut metadata, Some("ops"));
        assert_eq!(
            metadata.get("route_agent_id").and_then(|v| v.as_str()),
            Some("ops")
        );
    }

    #[test]
    fn test_apply_route_agent_id_skips_empty_agent() {
        let mut metadata = serde_json::json!({"job_id":"1"});
        apply_route_agent_id(&mut metadata, Some("   "));
        assert!(metadata.get("route_agent_id").is_none());
    }

    #[tokio::test]
    async fn test_cron_event_execute_job_emits_started_and_completed() {
        let paths = Paths::with_base(
            std::env::temp_dir().join(format!("blockcell-cron-service-{}", uuid::Uuid::new_v4())),
        );
        let (tx, mut rx) = mpsc::channel(1);
        let service = CronService::new(paths, tx);
        let emitter = RecordingEmitter::default();
        service.set_event_emitter(emitter.handle());

        let job = test_job();
        let execution = service.execute_job(&job);
        let receive = async {
            let message = rx.recv().await.expect("receive cron inbound message");
            complete_cron_message(&message, Ok(()));
            message
        };
        let (_, message) = tokio::join!(execution, receive);
        assert_eq!(message.sender_id, "cron");
        assert_eq!(
            emitter.kinds(),
            vec![
                "cron.job_started".to_string(),
                "cron.job_completed".to_string(),
            ]
        );
    }

    #[tokio::test]
    async fn test_cron_job_waits_for_runtime_completion_receipt() {
        let (tx, mut rx) = mpsc::channel(1);
        let job = test_job();
        let event_emitter = Arc::new(StdMutex::new(None));
        let execution = tokio::spawn(async move {
            CronService::execute_job_internal(&job, tx, event_emitter, None).await
        });

        let message = rx.recv().await.expect("receive cron message");
        assert!(
            !execution.is_finished(),
            "enqueue alone must not complete the job"
        );
        let receipt_id = message.metadata[blockcell_core::message_receipt::MESSAGE_RECEIPT_ID]
            .as_str()
            .expect("completion receipt id");
        assert!(blockcell_core::message_receipt::complete_message_receipt(
            receipt_id,
            Ok(())
        ));

        assert!(execution.await.unwrap().is_ok());
    }

    #[tokio::test]
    async fn test_cron_event_execute_job_emits_failed_on_send_error() {
        let paths = Paths::with_base(
            std::env::temp_dir().join(format!("blockcell-cron-service-{}", uuid::Uuid::new_v4())),
        );
        let (tx, rx) = mpsc::channel(1);
        drop(rx);
        let service = CronService::new(paths, tx);
        let emitter = RecordingEmitter::default();
        service.set_event_emitter(emitter.handle());

        service.execute_job(&test_job()).await;

        assert_eq!(
            emitter.kinds(),
            vec![
                "cron.job_started".to_string(),
                "cron.job_failed".to_string(),
            ]
        );
        assert_eq!(
            emitter.priorities().last().copied(),
            Some(EventPriority::Critical)
        );
    }

    #[tokio::test]
    async fn test_execute_agent_job_sends_plain_cron_message_without_fast_path_flags() {
        let paths = Paths::with_base(
            std::env::temp_dir().join(format!("blockcell-cron-service-{}", uuid::Uuid::new_v4())),
        );
        let (tx, mut rx) = mpsc::channel(1);
        let service = CronService::new(paths, tx);

        let job = test_agent_job();
        let execution = service.execute_job(&job);
        let receive = async {
            let message = rx.recv().await.expect("receive cron inbound message");
            complete_cron_message(&message, Ok(()));
            message
        };
        let (_, message) = tokio::join!(execution, receive);
        assert_eq!(message.channel, "cron");
        assert_eq!(message.content, "请搜索美国伊朗最新新闻并整理摘要");
        assert_eq!(
            message.metadata.get("cron_agent").and_then(|v| v.as_bool()),
            Some(true)
        );
        assert!(message.metadata.get("reminder").is_none());
        assert!(message.metadata.get("skill_script").is_none());
    }

    #[tokio::test]
    async fn test_run_tick_executes_due_at_job_loaded_from_disk() {
        let paths = Paths::with_base(
            std::env::temp_dir().join(format!("blockcell-cron-service-{}", uuid::Uuid::new_v4())),
        );
        tokio::fs::create_dir_all(paths.cron_dir())
            .await
            .expect("create cron dir");
        let store = JobStore {
            version: 1,
            jobs: vec![test_due_at_job()],
        };
        let content = serde_json::to_string_pretty(&store).expect("serialize cron store");
        tokio::fs::write(paths.cron_jobs_file(), content)
            .await
            .expect("write cron store");

        let (tx, mut rx) = mpsc::channel(1);
        let service = CronService::new(paths, tx);

        let tick = service.run_tick();
        let receive = async {
            let message = rx.recv().await.expect("receive cron inbound message");
            complete_cron_message(&message, Ok(()));
            message
        };
        let (tick_result, message) = tokio::join!(tick, receive);
        tick_result.expect("run tick");
        assert_eq!(message.content, "time to sleep");
        assert_eq!(
            message.metadata.get("reminder").and_then(|v| v.as_bool()),
            Some(true)
        );
    }

    #[tokio::test]
    async fn test_run_tick_does_not_readd_delete_after_run_job_from_disk() {
        let paths = Paths::with_base(
            std::env::temp_dir().join(format!("blockcell-cron-service-{}", uuid::Uuid::new_v4())),
        );
        tokio::fs::create_dir_all(paths.cron_dir())
            .await
            .expect("create cron dir");
        let store = JobStore {
            version: 1,
            jobs: vec![test_due_at_job()],
        };
        let content = serde_json::to_string_pretty(&store).expect("serialize cron store");
        tokio::fs::write(paths.cron_jobs_file(), content)
            .await
            .expect("write cron store");

        let (tx, mut rx) = mpsc::channel(4);
        let service = CronService::new(paths.clone(), tx);

        let first_tick = service.run_tick();
        let receive = async {
            let message = rx.recv().await.expect("receive first cron inbound message");
            complete_cron_message(&message, Ok(()));
            message
        };
        let (first_result, first) = tokio::join!(first_tick, receive);
        first_result.expect("run first tick");
        assert_eq!(first.content, "time to sleep");

        service.run_tick().await.expect("run second tick");
        let second = tokio::time::timeout(tokio::time::Duration::from_millis(200), rx.recv()).await;
        assert!(
            second.is_err(),
            "delete_after_run job should not fire twice"
        );

        let saved = tokio::fs::read_to_string(paths.cron_jobs_file())
            .await
            .expect("read saved cron store");
        let saved: JobStore = serde_json::from_str(&saved).expect("parse saved cron store");
        assert!(
            saved.jobs.is_empty(),
            "delete_after_run job should be removed from disk"
        );
    }

    #[tokio::test]
    async fn test_run_tick_releases_operation_lock_during_job_delivery() {
        let paths = Paths::with_base(
            std::env::temp_dir().join(format!("blockcell-cron-service-{}", uuid::Uuid::new_v4())),
        );
        tokio::fs::create_dir_all(paths.cron_dir())
            .await
            .expect("create cron dir");
        let store = JobStore {
            version: 1,
            jobs: vec![test_due_at_job()],
        };
        tokio::fs::write(
            paths.cron_jobs_file(),
            serde_json::to_string_pretty(&store).expect("serialize cron store"),
        )
        .await
        .expect("write cron store");

        let (tx, mut rx) = mpsc::channel(2);
        let service = Arc::new(CronService::new(paths, tx));

        // Start a tick. It delivers the due job and then blocks waiting for the
        // runtime completion receipt (in production up to 15 min).
        let tick = tokio::spawn({
            let service = service.clone();
            async move { service.run_tick().await }
        });

        // Receipt is now pending: the tick is parked inside `execute_job_internal`.
        let message = rx.recv().await.expect("receive cron inbound message");

        // A concurrent write must not wait on the in-flight delivery.
        let added = tokio::time::timeout(
            tokio::time::Duration::from_millis(500),
            service.add_job(test_job()),
        )
        .await;
        assert!(
            added.is_ok(),
            "add_job blocked on an in-flight tick delivery: run_tick must not hold operation_lock while awaiting the receipt"
        );
        added.expect("timeout arm").expect("add_job");

        complete_cron_message(&message, Ok(()));
        tick.await.expect("join tick task").expect("run tick");
    }

    #[tokio::test]
    async fn test_failed_due_at_runtime_execution_remains_retryable_and_records_error() {
        let paths = Paths::with_base(
            std::env::temp_dir().join(format!("blockcell-cron-service-{}", uuid::Uuid::new_v4())),
        );
        tokio::fs::create_dir_all(paths.cron_dir())
            .await
            .expect("create cron dir");
        let store = JobStore {
            version: 1,
            jobs: vec![test_due_at_job()],
        };
        tokio::fs::write(
            paths.cron_jobs_file(),
            serde_json::to_string_pretty(&store).unwrap(),
        )
        .await
        .expect("write cron store");
        let (tx, mut rx) = mpsc::channel(1);
        let service = CronService::new(paths.clone(), tx);

        let tick = service.run_tick();
        let fail_runtime = async {
            let message = rx.recv().await.expect("receive cron message");
            complete_cron_message(&message, Err("provider failed".to_string()));
        };
        let (tick_result, ()) = tokio::join!(tick, fail_runtime);
        tick_result.expect("run failed runtime tick");

        let saved: JobStore = serde_json::from_str(
            &tokio::fs::read_to_string(paths.cron_jobs_file())
                .await
                .expect("read saved store"),
        )
        .expect("parse saved store");
        assert_eq!(saved.jobs.len(), 1, "failed one-shot must not be deleted");
        assert!(saved.jobs[0].enabled, "failed one-shot must remain enabled");
        assert_eq!(
            saved.jobs[0].state.last_status,
            Some(crate::job::JobStatus::Error)
        );
        assert!(saved.jobs[0].state.last_error.is_some());
        assert!(saved.jobs[0].state.last_run_at_ms.is_none());
    }

    #[tokio::test]
    async fn test_concurrent_adds_preserve_both_jobs() {
        let paths = Paths::with_base(
            std::env::temp_dir().join(format!("blockcell-cron-service-{}", uuid::Uuid::new_v4())),
        );
        let (tx, _rx) = mpsc::channel(1);
        let service = Arc::new(CronService::new(paths.clone(), tx));
        let mut first = test_job();
        first.id = "first".to_string();
        let mut second = test_job();
        second.id = "second".to_string();

        let first_service = service.clone();
        let second_service = service.clone();
        let (first_result, second_result) =
            tokio::join!(first_service.add_job(first), second_service.add_job(second));
        first_result.expect("add first job");
        second_result.expect("add second job");

        let saved: JobStore = serde_json::from_str(
            &tokio::fs::read_to_string(paths.cron_jobs_file())
                .await
                .expect("read cron store"),
        )
        .expect("parse cron store");
        let ids: std::collections::HashSet<_> = saved.jobs.into_iter().map(|job| job.id).collect();
        assert_eq!(
            ids,
            std::collections::HashSet::from(["first".to_string(), "second".to_string()])
        );
    }

    // ── Schedule computation (Every / At / Cron, timezone, DST) ────────────

    fn job_with_schedule(schedule: crate::job::JobSchedule) -> CronJob {
        let now_ms = Utc::now().timestamp_millis();
        CronJob {
            id: "job-schedule".to_string(),
            name: "schedule test".to_string(),
            enabled: true,
            schedule,
            payload: crate::job::JobPayload {
                kind: "reminder".to_string(),
                message: "tick".to_string(),
                deliver: false,
                channel: None,
                to: None,
                account_id: None,
                script_kind: None,
                skill_name: None,
            },
            state: crate::job::JobState::default(),
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
            delete_after_run: false,
            policy: Default::default(),
        }
    }

    fn at_schedule(at_ms: Option<i64>) -> crate::job::JobSchedule {
        crate::job::JobSchedule {
            kind: ScheduleKind::At,
            at_ms,
            every_ms: None,
            expr: None,
            tz: None,
            run_immediately: false,
        }
    }

    fn every_schedule(every_ms: Option<i64>, run_immediately: bool) -> crate::job::JobSchedule {
        crate::job::JobSchedule {
            kind: ScheduleKind::Every,
            at_ms: None,
            every_ms,
            expr: None,
            tz: None,
            run_immediately,
        }
    }

    fn cron_schedule(expr: &str) -> crate::job::JobSchedule {
        crate::job::JobSchedule {
            kind: ScheduleKind::Cron,
            at_ms: None,
            every_ms: None,
            expr: Some(expr.to_string()),
            tz: None,
            run_immediately: false,
        }
    }

    fn schedule_service() -> CronService {
        let (tx, _rx) = mpsc::channel(1);
        let base =
            std::env::temp_dir().join(format!("blockcell-cron-sched-{}", uuid::Uuid::new_v4()));
        CronService::new(Paths::with_base(base), tx)
    }

    #[test]
    fn at_job_in_the_past_is_due_and_keeps_its_deadline() {
        let service = schedule_service();
        let now_ms = Utc::now().timestamp_millis();
        let mut job = job_with_schedule(at_schedule(Some(now_ms - 1_000)));

        assert!(service.calculate_next_run(&mut job, now_ms, None));
        assert_eq!(job.state.next_run_at_ms, Some(now_ms - 1_000));
    }

    #[test]
    fn at_job_in_the_future_is_not_due_yet() {
        let service = schedule_service();
        let now_ms = Utc::now().timestamp_millis();
        let mut job = job_with_schedule(at_schedule(Some(now_ms + 60_000)));

        assert!(!service.calculate_next_run(&mut job, now_ms, None));
        assert_eq!(job.state.next_run_at_ms, Some(now_ms + 60_000));
    }

    #[test]
    fn at_job_without_a_deadline_never_runs() {
        let service = schedule_service();
        let now_ms = Utc::now().timestamp_millis();
        let mut job = job_with_schedule(at_schedule(None));

        assert!(!service.calculate_next_run(&mut job, now_ms, None));
        assert!(job.state.next_run_at_ms.is_none());
    }

    #[test]
    fn every_job_honours_run_immediately_and_advances_the_clock() {
        let service = schedule_service();
        let now_ms = Utc::now().timestamp_millis();

        let mut immediate = job_with_schedule(every_schedule(Some(60_000), true));
        assert!(service.calculate_next_run(&mut immediate, now_ms, None));
        assert_eq!(immediate.state.next_run_at_ms, Some(now_ms + 60_000));

        let mut deferred = job_with_schedule(every_schedule(Some(60_000), false));
        assert!(!service.calculate_next_run(&mut deferred, now_ms, None));
        assert_eq!(deferred.state.next_run_at_ms, Some(now_ms + 60_000));
    }

    #[test]
    fn every_job_without_an_interval_never_runs() {
        let service = schedule_service();
        let now_ms = Utc::now().timestamp_millis();
        let mut job = job_with_schedule(every_schedule(None, true));

        assert!(!service.calculate_next_run(&mut job, now_ms, None));
        assert!(job.state.next_run_at_ms.is_none());
    }

    #[test]
    fn cron_job_waits_for_its_first_scheduled_time() {
        let service = schedule_service();
        let now_ms = Utc::now().timestamp_millis();
        let mut job = job_with_schedule(cron_schedule("0 0 9 * * *"));

        assert!(!service.calculate_next_run(&mut job, now_ms, None));

        let next_ms = job
            .state
            .next_run_at_ms
            .expect("next run must be scheduled");
        assert!(next_ms > now_ms, "cron jobs wait for the next occurrence");
        let utc = Utc.timestamp_millis_opt(next_ms).unwrap();
        assert_eq!((utc.hour(), utc.minute(), utc.second()), (9, 0, 0));
    }

    #[test]
    fn cron_expression_is_evaluated_in_the_configured_timezone() {
        let service = schedule_service();
        let shanghai = parse_timezone("Asia/Shanghai").unwrap();

        let next_ms = service
            .calculate_next_cron_run_ms("0 0 9 * * *", Some(&shanghai))
            .expect("next 09:00 in Shanghai");

        let local = shanghai.timestamp_millis_opt(next_ms).unwrap();
        assert_eq!((local.hour(), local.minute(), local.second()), (9, 0, 0));

        // 09:00 in UTC+8 is 01:00 UTC, so the timezone really drove the result.
        let utc = Utc.timestamp_millis_opt(next_ms).unwrap();
        assert_eq!(utc.hour(), 1);
    }

    #[test]
    fn cron_schedule_tracks_dst_transitions_in_an_observing_zone() {
        let service = schedule_service();
        let new_york = parse_timezone("America/New_York").unwrap();

        let next_ms = service
            .calculate_next_cron_run_ms("0 0 12 * * *", Some(&new_york))
            .expect("next noon in New York");

        // Noon is never skipped by DST, so it must stay local noon.
        let local = new_york.timestamp_millis_opt(next_ms).unwrap();
        assert_eq!((local.hour(), local.minute()), (12, 0));

        // New York is UTC-4 (EDT) or UTC-5 (EST) depending on the date.
        let utc = Utc.timestamp_millis_opt(next_ms).unwrap();
        assert!(
            matches!(utc.hour(), 16 | 17),
            "expected 16:00 or 17:00 UTC, got {}:00",
            utc.hour()
        );
    }

    #[test]
    fn cron_expression_with_year_field_is_honoured() {
        let service = schedule_service();
        let utc = parse_timezone("UTC").unwrap();

        // 7-field form: sec min hour dom month dow year.
        let next_ms = service
            .calculate_next_cron_run_ms("0 0 9 * * * 2027", Some(&utc))
            .expect("7-field expression with an explicit year must schedule");

        let local = utc.timestamp_millis_opt(next_ms).unwrap();
        assert_eq!(local.year(), 2027);
        assert_eq!((local.hour(), local.minute()), (9, 0));
    }

    #[test]
    fn cron_schedule_at_a_skipped_dst_hour_stays_consistent() {
        let service = schedule_service();
        let new_york = parse_timezone("America/New_York").unwrap();

        // 02:30 does not exist on the spring-forward day. Whatever the resolver
        // does, it must still produce a real instant at :30 — never a crash, a
        // silent drift to an unrelated hour, or a `None` for a valid expression.
        let next_ms = service
            .calculate_next_cron_run_ms("0 30 2 * * *", Some(&new_york))
            .expect("02:30 schedule must resolve even across a DST gap");

        let local = new_york.timestamp_millis_opt(next_ms).unwrap();
        assert_eq!(local.minute(), 30);
        assert!(
            matches!(local.hour(), 2 | 3),
            "expected 02:30 or the 03:30 fallback on the gap day, got {:02}:30",
            local.hour()
        );
    }

    #[test]
    fn invalid_cron_expression_yields_no_schedule() {
        let service = schedule_service();

        assert!(service
            .calculate_next_cron_run_ms("not a cron expression", None)
            .is_none());
        assert!(service.calculate_next_cron_run_ms("", None).is_none());
    }

    #[test]
    fn parse_timezone_accepts_iana_names_and_rejects_unknown_zones() {
        assert!(parse_timezone("UTC").is_some());
        assert!(parse_timezone("Asia/Shanghai").is_some());
        assert!(parse_timezone("America/New_York").is_some());
        assert!(parse_timezone("Not/AZone").is_none());
        assert!(parse_timezone("").is_none());
    }
}
