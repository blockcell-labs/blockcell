use super::*;
use std::time::{Duration, UNIX_EPOCH};
use tokio::sync::{broadcast, mpsc::error::TryRecvError};

struct Fixture {
    paths: Paths,
    config: Config,
}

impl Fixture {
    fn new() -> Self {
        let paths = Paths::with_base(
            std::env::temp_dir().join(format!("scheduled-ghost-{}", uuid::Uuid::new_v4())),
        );
        std::fs::create_dir(&paths.base).unwrap();
        let mut config = Config::default();
        config.default_timezone = Some("UTC".into());
        config.agents.ghost.enabled = true;
        Self { paths, config }
    }

    fn service(&self) -> (GhostMaintenanceService, mpsc::Receiver<InboundMessage>) {
        let (sender, receiver) = mpsc::channel(4);
        let config = GhostMaintenanceServiceConfig::from_config(&self.config);
        (
            GhostMaintenanceService::new(config, self.paths.clone(), sender),
            receiver,
        )
    }

    fn write_config(&self, revision: u64) {
        let path = self.paths.config_file();
        std::fs::write(&path, serde_json::to_vec(&self.config).unwrap()).unwrap();
        std::fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(revision * 60))
            .unwrap();
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.paths.base);
    }
}

#[tokio::test]
async fn scheduled_routine_enqueues_ghost_identity_without_model_override() {
    let fixture = Fixture::new();
    let (mut service, mut inbound) = fixture.service();
    service.run_routine().await.unwrap();

    let message = inbound.try_recv().unwrap();
    assert_eq!(message.channel, "ghost");
    assert_eq!(message.sender_id, "ghost");
    assert_eq!(message.account_id, None);
    let stamp = message.chat_id.strip_prefix("ghost_").unwrap();
    assert!(chrono::NaiveDateTime::parse_from_str(stamp, "%Y%m%d_%H%M%S").is_ok());
    assert_eq!(message.session_key(), format!("ghost:{}", message.chat_id));
    assert!(message.media.is_empty());
    assert_eq!(message.metadata["ghost"], true);
    assert_eq!(message.metadata["routine"], true);
    assert!(message.metadata.get("model").is_none());
    assert!(message.content.contains("memory_maintenance"));
    assert!(matches!(inbound.try_recv(), Err(TryRecvError::Empty)));
}

#[tokio::test]
async fn reload_never_recreates_missing_config_or_commits_invalid_backends() {
    let mut fixture = Fixture::new();
    let (mut service, _inbound) = fixture.service();
    let mut schedule =
        GhostMaintenanceService::parse_cron_schedule(&service.config.schedule).unwrap();
    let mut next = None;
    let mut tracker = GhostConfigReloadTracker::default();
    service
        .check_tick(&mut schedule, &mut next, &mut tracker)
        .await;
    assert!(!fixture.paths.config_file().exists());
    assert!(!tracker.loaded_once);
    fixture.config.agents.ghost.enabled = false;
    fixture.config.memory.store_backend = "unknown".into();
    fixture.write_config(1);
    service
        .check_tick(&mut schedule, &mut next, &mut tracker)
        .await;
    assert!(service.config.enabled);
    assert!(!tracker.loaded_once);
    fixture.config.memory.store_backend = Config::default().memory.store_backend;
    fixture.write_config(1);
    service
        .check_tick(&mut schedule, &mut next, &mut tracker)
        .await;
    assert!(!service.config.enabled);
    assert!(tracker.loaded_once);
}

#[tokio::test]
async fn due_tick_reloads_disable_then_enable_before_dispatch() {
    let mut fixture = Fixture::new();
    let (mut service, mut inbound) = fixture.service();
    let mut schedule =
        GhostMaintenanceService::parse_cron_schedule(&service.config.schedule).unwrap();
    let mut next = Some(chrono::DateTime::<Utc>::from(UNIX_EPOCH));
    let mut tracker = GhostConfigReloadTracker::default();

    fixture.config.agents.ghost.enabled = false;
    fixture.write_config(1);
    assert!(service
        .check_tick(&mut schedule, &mut next, &mut tracker)
        .await
        .is_none());
    assert!(matches!(inbound.try_recv(), Err(TryRecvError::Empty)));

    fixture.config.agents.ghost.enabled = true;
    fixture.config.agents.ghost.model = Some("scheduled-test-model".into());
    fixture.config.agents.ghost.auto_social = false;
    fixture.write_config(2);
    service
        .check_tick(&mut schedule, &mut next, &mut tracker)
        .await
        .unwrap()
        .unwrap();
    let message = inbound.try_recv().unwrap();
    assert_eq!(message.metadata["model"], "scheduled-test-model");
    assert!(!message.content.contains("community_hub"));
    assert!(matches!(inbound.try_recv(), Err(TryRecvError::Empty)));
}

#[tokio::test]
async fn reloaded_schedule_discards_old_due_tick() {
    let mut fixture = Fixture::new();
    let (mut service, mut inbound) = fixture.service();
    let mut schedule =
        GhostMaintenanceService::parse_cron_schedule(&service.config.schedule).unwrap();
    let mut next = Some(chrono::DateTime::<Utc>::from(UNIX_EPOCH));
    let mut tracker = GhostConfigReloadTracker::default();

    fixture.config.agents.ghost.schedule = "0 0 0 1 1 * 2000".into();
    fixture.write_config(1);
    assert!(service
        .check_tick(&mut schedule, &mut next, &mut tracker)
        .await
        .is_none());
    assert_eq!(next, None);
    assert!(matches!(inbound.try_recv(), Err(TryRecvError::Empty)));
}

#[tokio::test]
async fn idle_loop_shutdown_releases_sender_without_enqueuing() {
    let mut fixture = Fixture::new();
    fixture.config.agents.ghost.schedule = "0 0 0 1 1 * 2000".into();
    fixture.write_config(1);
    let (service, mut inbound) = fixture.service();
    let (shutdown, receiver) = broadcast::channel(1);
    let running = service.run_loop(receiver);
    tokio::pin!(running);
    assert!(futures::poll!(&mut running).is_pending());
    shutdown.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(5), running)
        .await
        .unwrap();
    assert!(matches!(
        inbound.try_recv(),
        Err(TryRecvError::Disconnected)
    ));
}
