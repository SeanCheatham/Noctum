//! Window, manual trigger, and stop. One pass per repository per window.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use chrono::Local;
use tokio::sync::{mpsc, RwLock};

use crate::config::Config;
use crate::db::Database;
use crate::orchestrator::RunOptions;

pub enum RunLimit {
    OnePass,
    UntilStopped,
    Until(tokio::time::Instant),
}

struct ManualCampaign {
    repository: Option<PathBuf>,
    limit: RunLimit,
}

#[derive(Clone)]
pub struct DaemonHandle {
    stop: Arc<AtomicBool>,
    campaign: Arc<CampaignControl>,
    trigger: mpsc::Sender<ManualCampaign>,
}

impl DaemonHandle {
    pub fn request_stop(&self) {
        let _active = self.campaign.active.lock().unwrap();
        self.stop.store(true, Ordering::SeqCst);
        self.campaign.cancel.store(true, Ordering::SeqCst);
    }

    pub fn cancel_campaign(&self) {
        let active = self.campaign.active.lock().unwrap();
        if active.is_some() {
            self.campaign.cancel.store(true, Ordering::SeqCst);
        }
    }

    pub fn campaign_active(&self) -> bool {
        self.campaign.active.lock().unwrap().is_some()
    }

    pub fn activity(&self) -> Option<CampaignActivityBody> {
        let active = self.campaign.active.lock().unwrap();
        active.as_ref().map(|activity| CampaignActivityBody {
            started_at: activity.started_at.clone(),
            elapsed_seconds: activity.clock.elapsed().as_secs(),
            stop_requested: self.campaign.cancel.load(Ordering::SeqCst),
            repository_path: activity.repository_path.clone(),
        })
    }

    pub fn trigger(&self, repo: Option<PathBuf>) -> Result<()> {
        self.trigger_campaign(repo, RunLimit::OnePass)
    }

    pub fn trigger_campaign(&self, repo: Option<PathBuf>, limit: RunLimit) -> Result<()> {
        if !self.campaign.begin(&self.stop, repo.clone()) {
            anyhow::bail!("a campaign is active or the daemon is stopping");
        }
        if self
            .trigger
            .try_send(ManualCampaign {
                repository: repo,
                limit,
            })
            .is_err()
        {
            self.campaign.finish();
            anyhow::bail!("the daemon cannot start a campaign");
        }
        Ok(())
    }
}

pub struct Daemon {
    db: Database,
    config: Arc<RwLock<Config>>,
    stop: Arc<AtomicBool>,
    campaign: Arc<CampaignControl>,
    trigger: mpsc::Receiver<ManualCampaign>,
}

impl Daemon {
    pub fn new(db: Database, config: Arc<RwLock<Config>>) -> (Self, DaemonHandle) {
        let (tx, rx) = mpsc::channel(1);
        let stop = Arc::new(AtomicBool::new(false));
        let campaign = Arc::new(CampaignControl::default());
        let handle = DaemonHandle {
            stop: stop.clone(),
            campaign: campaign.clone(),
            trigger: tx,
        };
        (
            Self {
                db,
                config,
                stop,
                campaign,
                trigger: rx,
            },
            handle,
        )
    }

    pub async fn run(mut self) {
        let mut ran_window = None;
        loop {
            if self.stop.load(Ordering::SeqCst) {
                break;
            }
            let config = self.config.read().await.clone();
            if config.schedule.is_in_window() {
                let key = config.schedule.window_key_at(Local::now());
                if ran_window.as_deref() != Some(key.as_str())
                    && self.campaign.begin(&self.stop, None)
                {
                    self.run_campaign(false, None, RunLimit::OnePass).await;
                    ran_window = Some(key);
                }
            }
            let interval = Duration::from_secs(config.schedule.check_interval_seconds.max(1));
            tokio::select! {
                _ = tokio::time::sleep(interval) => {}
                Some(request) = self.trigger.recv() => {
                    self.run_campaign(true, request.repository, request.limit).await;
                }
                _ = wait_stop(&self.stop) => break,
            }
        }
        let _ = self.db.set_daemon("idle", "idle", None).await;
    }

    async fn run_campaign(&self, ignore_window: bool, repo: Option<PathBuf>, limit: RunLimit) {
        let passes = async {
            while !self.campaign.cancel.load(Ordering::SeqCst) {
                if let Err(err) = self.pass(ignore_window, repo.clone()).await {
                    tracing::error!("night pass failed: {err}");
                    break;
                }
                if matches!(limit, RunLimit::OnePass) {
                    break;
                }
                tokio::select! {
                    _ = wait_stop(&self.campaign.cancel) => break,
                    _ = tokio::time::sleep(Duration::from_secs(1)) => {}
                }
            }
        };
        tokio::pin!(passes);
        if let RunLimit::Until(deadline) = limit {
            tokio::select! {
                biased;
                _ = tokio::time::sleep_until(deadline) => {
                    self.campaign.cancel.store(true, Ordering::SeqCst);
                    passes.await;
                }
                _ = &mut passes => {}
            }
        } else {
            passes.await;
        }
        self.campaign.finish();
    }

    async fn pass(&self, ignore_window: bool, only_repo: Option<PathBuf>) -> Result<()> {
        let config = self.config.read().await.clone();
        let opts = RunOptions {
            ignore_window,
            stop: self.campaign.cancel.clone(),
            asset_error: None,
            only_repo,
            test: None,
            max_attempts: None,
            measurement_only: false,
            require_all_tests: false,
            required_workloads: Vec::new(),
            deferred_functions: Default::default(),
            campaign_report: None,
            retry: false,
        };
        crate::runtime::run_pass(self.db.clone(), config, opts).await
    }
}

async fn wait_stop(stop: &AtomicBool) {
    while !stop.load(Ordering::SeqCst) {
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

#[derive(Default)]
struct CampaignControl {
    active: Mutex<Option<CampaignActivity>>,
    cancel: Arc<AtomicBool>,
}

struct CampaignActivity {
    started_at: String,
    clock: Instant,
    repository_path: Option<PathBuf>,
}

#[derive(serde::Serialize)]
pub struct CampaignActivityBody {
    pub started_at: String,
    pub elapsed_seconds: u64,
    pub stop_requested: bool,
    pub repository_path: Option<PathBuf>,
}

impl CampaignControl {
    fn begin(&self, stop: &AtomicBool, repository_path: Option<PathBuf>) -> bool {
        let mut active = self.active.lock().unwrap();
        if active.is_some() || stop.load(Ordering::SeqCst) {
            return false;
        }
        self.cancel.store(false, Ordering::SeqCst);
        *active = Some(CampaignActivity {
            started_at: chrono::Utc::now().to_rfc3339(),
            clock: Instant::now(),
            repository_path,
        });
        true
    }

    fn finish(&self) {
        *self.active.lock().unwrap() = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn repeated_passes_stop_at_the_deadline_or_on_request() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::new(&dir.path().join("perf.db")).await.unwrap();
        db.run_migrations().await.unwrap();
        let config = Config {
            data_dir: Some(dir.path().into()),
            ..Config::default()
        };
        let (daemon, handle) = Daemon::new(db, Arc::new(RwLock::new(config)));

        let deadline = tokio::time::Instant::now() + Duration::from_millis(50);
        assert!(daemon.campaign.begin(&daemon.stop, None));
        tokio::time::timeout(
            Duration::from_secs(5),
            daemon.run_campaign(true, None, RunLimit::Until(deadline)),
        )
        .await
        .unwrap();
        assert!(tokio::time::Instant::now() >= deadline);
        assert!(daemon.campaign.cancel.load(Ordering::SeqCst));
        assert!(!handle.campaign_active());

        assert!(daemon.campaign.begin(&daemon.stop, None));
        let campaign = daemon.run_campaign(true, None, RunLimit::UntilStopped);
        tokio::pin!(campaign);
        assert!(
            tokio::time::timeout(Duration::from_millis(100), &mut campaign)
                .await
                .is_err()
        );
        assert!(!handle.activity().unwrap().stop_requested);
        handle.cancel_campaign();
        tokio::time::timeout(Duration::from_secs(5), campaign)
            .await
            .unwrap();
        assert!(!handle.campaign_active());
    }

    #[tokio::test]
    async fn cancelled_campaign_does_not_stop_the_daemon() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::new(&dir.path().join("perf.db")).await.unwrap();
        let (mut daemon, handle) = Daemon::new(db, Arc::new(RwLock::new(Config::default())));
        handle.cancel_campaign();
        handle.trigger(Some("/repo".into())).unwrap();
        assert!(!daemon.campaign.cancel.load(Ordering::SeqCst));
        assert!(handle.campaign_active());
        daemon
            .campaign
            .active
            .lock()
            .unwrap()
            .as_mut()
            .unwrap()
            .clock = Instant::now() - Duration::from_secs(65);
        let activity = handle.activity().unwrap();
        assert_eq!(activity.repository_path, Some("/repo".into()));
        assert!(!activity.started_at.is_empty());
        assert!(activity.elapsed_seconds >= 65);
        assert!(!activity.stop_requested);
        assert!(handle.trigger(None).is_err());
        handle.cancel_campaign();
        assert!(handle.activity().unwrap().stop_requested);
        assert!(daemon.campaign.cancel.load(Ordering::SeqCst));
        assert!(!daemon.stop.load(Ordering::SeqCst));
        daemon.trigger.recv().await.unwrap();
        daemon.run_campaign(true, None, RunLimit::OnePass).await;
        assert!(!handle.campaign_active());
        assert!(handle.activity().is_none());
        handle.trigger(None).unwrap();
        assert!(handle.activity().unwrap().repository_path.is_none());
        assert!(!handle.activity().unwrap().stop_requested);
        assert!(!daemon.campaign.cancel.load(Ordering::SeqCst));
        handle.request_stop();
        assert!(daemon.campaign.cancel.load(Ordering::SeqCst));
        daemon.campaign.finish();
        assert!(handle.trigger(None).is_err());
    }
}
