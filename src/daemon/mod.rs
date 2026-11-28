//! Window, manual trigger, and stop. One pass per repository per window.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Result;
use chrono::Local;
use tokio::sync::{mpsc, RwLock};

use crate::config::Config;
use crate::db::Database;
use crate::orchestrator::RunOptions;

#[derive(Clone)]
pub struct DaemonHandle {
    stop: Arc<AtomicBool>,
    campaign: Arc<CampaignControl>,
    trigger: mpsc::Sender<Option<PathBuf>>,
}

impl DaemonHandle {
    pub fn request_stop(&self) {
        let _active = self.campaign.active.lock().unwrap();
        self.stop.store(true, Ordering::SeqCst);
        self.campaign.cancel.store(true, Ordering::SeqCst);
    }

    pub fn cancel_campaign(&self) {
        let active = self.campaign.active.lock().unwrap();
        if *active {
            self.campaign.cancel.store(true, Ordering::SeqCst);
        }
    }

    pub fn campaign_active(&self) -> bool {
        *self.campaign.active.lock().unwrap()
    }

    pub fn trigger(&self, repo: Option<PathBuf>) -> Result<()> {
        if !self.campaign.begin(&self.stop) {
            anyhow::bail!("a campaign is active or the daemon is stopping");
        }
        if self.trigger.try_send(repo).is_err() {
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
    trigger: mpsc::Receiver<Option<PathBuf>>,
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
                if ran_window.as_deref() != Some(key.as_str()) && self.campaign.begin(&self.stop) {
                    self.pass(false, None).await;
                    ran_window = Some(key);
                }
            }
            let interval = Duration::from_secs(config.schedule.check_interval_seconds.max(1));
            tokio::select! {
                _ = tokio::time::sleep(interval) => {}
                Some(repo) = self.trigger.recv() => {
                    self.pass(true, repo).await;
                }
                _ = wait_stop(&self.stop) => break,
            }
        }
        let _ = self.db.set_daemon("idle", "idle", None).await;
    }

    async fn pass(&self, ignore_window: bool, only_repo: Option<PathBuf>) {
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
            campaign_report: None,
            retry: false,
        };
        if !self.campaign.cancel.load(Ordering::SeqCst) {
            if let Err(err) = crate::runtime::run_pass(self.db.clone(), config, opts).await {
                tracing::error!("night pass failed: {err}");
            }
        }
        self.campaign.finish();
    }
}

async fn wait_stop(stop: &AtomicBool) {
    while !stop.load(Ordering::SeqCst) {
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

#[derive(Default)]
struct CampaignControl {
    active: Mutex<bool>,
    cancel: Arc<AtomicBool>,
}

impl CampaignControl {
    fn begin(&self, stop: &AtomicBool) -> bool {
        let mut active = self.active.lock().unwrap();
        if *active || stop.load(Ordering::SeqCst) {
            return false;
        }
        self.cancel.store(false, Ordering::SeqCst);
        *active = true;
        true
    }

    fn finish(&self) {
        *self.active.lock().unwrap() = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn cancelled_campaign_does_not_stop_the_daemon() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::new(&dir.path().join("perf.db")).await.unwrap();
        let (mut daemon, handle) = Daemon::new(db, Arc::new(RwLock::new(Config::default())));
        handle.cancel_campaign();
        handle.trigger(None).unwrap();
        assert!(!daemon.campaign.cancel.load(Ordering::SeqCst));
        assert!(handle.campaign_active());
        assert!(handle.trigger(None).is_err());
        handle.cancel_campaign();
        assert!(daemon.campaign.cancel.load(Ordering::SeqCst));
        assert!(!daemon.stop.load(Ordering::SeqCst));
        daemon.trigger.recv().await.unwrap();
        daemon.pass(true, None).await;
        assert!(!handle.campaign_active());
        handle.trigger(None).unwrap();
        assert!(!daemon.campaign.cancel.load(Ordering::SeqCst));
        handle.request_stop();
        assert!(daemon.campaign.cancel.load(Ordering::SeqCst));
        daemon.campaign.finish();
        assert!(handle.trigger(None).is_err());
    }
}
