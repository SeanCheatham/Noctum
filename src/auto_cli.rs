//! Run an automatic campaign and save its review records.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{ensure, Context, Result};
use noctum::campaign::{self, CampaignReport};
use noctum::config::Config;
use noctum::orchestrator::{Night, RunOptions};
use noctum::runtime::{self, ContainerSession, Execution, RuntimeHost, RuntimeMeasurer};

use super::run_cli::CommandLog;

pub async fn run(
    mut config: Config,
    path: &Path,
    duration: Duration,
    log: CommandLog,
) -> Result<()> {
    let root = super::devex::repository_root(path).await?;
    noctum::repo_config::RepoConfig::load(&root)?;
    let data = config.data_dir();
    std::fs::create_dir_all(data.join("runtime"))?;
    let data = data.canonicalize()?;
    ensure!(
        !data.starts_with(&root),
        "campaign data must be outside the source repository"
    );
    config.data_dir = Some(data.clone());
    let lease = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(data.join("runtime/pass.lock"))?;
    lease
        .try_lock()
        .context("a run or workload request is already active")?;
    let db = super::open_db(&config).await?;
    let repo = db
        .get_repository_by_path(root.to_str().context("repository path must be UTF-8")?)
        .await?
        .context("repository is not registered; run noctum init")?;
    ensure!(repo.enabled, "repository is disabled");
    let committed = noctum::process::run(
        &root,
        "git",
        &["cat-file", "-e", "HEAD:noctum.toml"],
        &[],
        Duration::from_secs(15),
    )
    .await;
    ensure!(
        committed.success,
        "commit noctum.toml before an automatic campaign"
    );
    let directory = data.join("campaigns").join(format!(
        "auto-{}-{}",
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or_default(),
        std::process::id()
    ));
    std::fs::create_dir_all(&directory)?;
    let mut report = CampaignReport::new(
        root.clone(),
        noctum::worktree::head_sha(&root).await?,
        duration,
    );
    report.save(&directory)?;
    eprintln!(
        "Log: {}\nReview: {}",
        log.path.display(),
        directory.join("report.txt").display()
    );
    log.event("Start automatic workload and optimization checks")?;
    let stop = Arc::new(AtomicBool::new(false));
    let reason = Arc::new(Mutex::new("stopped"));
    let timer_stop = stop.clone();
    let timer_reason = reason.clone();
    let timer_log = log.clone();
    let timer = tokio::spawn(async move {
        let reason = stop_reason(duration).await;
        *timer_reason.lock().unwrap() = reason;
        timer_stop.store(true, Ordering::SeqCst);
        let _ = timer_log.event("Stop requested. Wait for cleanup.");
    });
    let phase_db = db.clone();
    let phase_log = log.clone();
    let phases = tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(1));
        let mut previous = String::new();
        let mut updated = std::time::Instant::now();
        loop {
            interval.tick().await;
            let Ok(state) = phase_db.get_daemon().await else {
                continue;
            };
            let message = format!("{}: {}", state.phase, state.detail.unwrap_or_default());
            if state.status == "running"
                && (message != previous || updated.elapsed() >= Duration::from_secs(30))
            {
                let _ = phase_log.event(&message);
                previous = message;
                updated = std::time::Instant::now();
            }
        }
    });
    let result = async {
        db.set_daemon("running", "preparing", Some("Prepare automatic campaign"))
            .await?;
        let prepare = async {
            if noctum::lockfile::verify_model(&data, config.model.quant).is_err() {
                noctum::model::pull(&data, config.model.quant).await?;
            }
            runtime::prepare_image(&data).await
        };
        tokio::select! {
            result = prepare => result?,
            _ = runtime::wait_cancel(&stop) => { report.status = "stopped".into(); return Ok(()); },
        }
        let common = noctum::process::run(
            &root,
            "git",
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
            &[],
            Duration::from_secs(15),
        )
        .await;
        ensure!(
            common.success,
            "cannot find the Git data directory: {}",
            common.combined()
        );
        let paths = vec![
            root.clone(),
            Path::new(common.stdout.trim()).canonicalize()?,
        ];
        let session = tokio::select! {
            result = ContainerSession::start(&data, &paths) => result?,
            _ = runtime::wait_cancel(&stop) => { report.status = "stopped".into(); return Ok(()); },
        };
        let execution = Execution::Container(session.clone());
        let mut campaign_config = config.clone();
        campaign_config.optimization.selection = noctum::optimization::Selection::Sweep;
        let night = Night::new(
            db.clone(),
            campaign_config,
            RuntimeMeasurer::Container(session.clone()),
            noctum::model::LlamaManager::new(&data, config.model.quant),
            RuntimeHost(execution.clone()),
        )
        .with_execution(execution);
        let options = RunOptions::manual(stop.clone());
        let result = campaign::run(&night, &repo, &options, &directory, &mut report).await;
        let cleanup = session.stop().await;
        result.and(cleanup)
    }
    .await;
    timer.abort();
    phases.abort();
    if let Err(error) = &result {
        report.status = "error".into();
        report.error = Some(format!("{error:#}"));
    } else if report.status == "stopped" {
        report.status = reason.lock().unwrap().to_string();
    }
    report.save(&directory)?;
    db.set_daemon("idle", "idle", None).await?;
    log.event(&format!(
        "Campaign {}. Review {}",
        report.status,
        directory.join("report.txt").display()
    ))?;
    println!(
        "Campaign: {}\n{}Review: {}",
        report.status,
        report.summary_text(),
        directory.join("report.txt").display()
    );
    result
}

async fn stop_reason(duration: Duration) -> &'static str {
    tokio::select! {
        _ = tokio::time::sleep(duration) => "time_limit",
        _ = tokio::signal::ctrl_c() => "cancelled",
    }
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn campaign_stops_at_the_time_limit() {
        let reason = super::stop_reason(std::time::Duration::from_millis(5)).await;
        assert_eq!(reason, "time_limit");
    }
}
