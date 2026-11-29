//! Run an automatic campaign and save its review records.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{ensure, Context, Result};
use noctum::campaign::{self, CampaignReport};
use noctum::config::Config;
use noctum::orchestrator::{Night, RunOptions};
use noctum::ports::{ChatMessage, Completion, Inferencer};
use noctum::runtime::{self, ContainerSession, Execution, RuntimeHost, RuntimeMeasurer};

use super::run_cli::CommandLog;

struct CampaignModel<I> {
    inner: I,
    usage: Arc<Mutex<campaign::ModelUsage>>,
}

impl<I: Inferencer> Inferencer for CampaignModel<I> {
    async fn complete(
        &self,
        messages: &[ChatMessage],
        cancel: &AtomicBool,
        output: &Path,
    ) -> Result<Completion> {
        let start = std::time::Instant::now();
        let result = self.inner.complete(messages, cancel, output).await;
        let elapsed = start.elapsed();
        let read = |name| -> Option<serde_json::Value> {
            serde_json::from_slice(&std::fs::read(output.join(name)).ok()?).ok()
        };
        let timing = read("timing.json");
        let response = read("response.json");
        let mut usage = self.usage.lock().unwrap();
        usage.requests += 1;
        usage.failed_requests += u64::from(result.is_err());
        usage.elapsed_ms += elapsed.as_millis() as u64;
        if let Some(ms) = timing.and_then(|record| record["startup_ms"].as_u64()) {
            usage.server_starts += 1;
            usage.startup_ms += ms;
        }
        if let Some((prompt, generation)) = response.as_ref().and_then(|record| {
            Some((
                record["timings"]["prompt_ms"].as_f64()?,
                record["timings"]["predicted_ms"].as_f64()?,
            ))
        }) {
            usage.requests_with_server_timings += 1;
            usage.prompt_ms += prompt;
            usage.generation_ms += generation;
        }
        if let Some(counts) = response.and_then(|record| {
            Some((
                record["usage"]["prompt_tokens"].as_u64()?,
                record["usage"]["completion_tokens"].as_u64()?,
            ))
        }) {
            usage.requests_with_token_counts += 1;
            usage.input_tokens += counts.0;
            usage.output_tokens += counts.1;
        }
        result
    }
}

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
    #[cfg(target_os = "macos")]
    let _power_assertion = tokio::process::Command::new("/usr/bin/caffeinate")
        .args(["-s", "-w", &std::process::id().to_string()])
        .kill_on_drop(true)
        .spawn()
        .inspect_err(|error| tracing::warn!(%error, "Could not prevent system sleep on AC power"))
        .ok();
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
    let (finish_phases, mut finished) = tokio::sync::oneshot::channel::<()>();
    let phases = tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(1));
        let mut previous = String::new();
        let mut updated = std::time::Instant::now();
        let mut totals = std::collections::BTreeMap::new();
        let mut phase = String::from("preparing");
        let mut sampled = std::time::Instant::now();
        loop {
            let done = tokio::select! {
                _ = &mut finished => true,
                _ = interval.tick() => false,
            };
            let now = std::time::Instant::now();
            *totals.entry(phase.clone()).or_insert(0u64) += (now - sampled).as_millis() as u64;
            sampled = now;
            if done {
                return totals;
            }
            let Ok(state) = phase_db.get_daemon().await else {
                continue;
            };
            phase = if state.status == "running" {
                state.phase.clone()
            } else {
                "between_phases".into()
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
    let usage = Arc::new(Mutex::new(campaign::ModelUsage::default()));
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
            CampaignModel {
                inner: noctum::model::LlamaManager::new(&data, config.model.quant),
                usage: usage.clone(),
            },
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
    let _ = finish_phases.send(());
    report.phase_millis = phases.await?;
    report.model_usage = Some(usage.lock().unwrap().clone());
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
    use super::*;

    struct TestModel;

    impl Inferencer for TestModel {
        async fn complete(
            &self,
            _: &[ChatMessage],
            cancel: &AtomicBool,
            output: &Path,
        ) -> Result<Completion> {
            ensure!(!cancel.load(Ordering::SeqCst), "cancelled");
            std::fs::write(output.join("timing.json"), r#"{"startup_ms":20}"#)?;
            std::fs::write(
                output.join("response.json"),
                r#"{"usage":{"prompt_tokens":45,"completion_tokens":32},"timings":{"prompt_ms":150.0,"predicted_ms":400.5}}"#,
            )?;
            Ok(Completion {
                summary: "Test".into(),
                diff: "patch".into(),
            })
        }
    }

    #[tokio::test]
    async fn campaign_counts_failed_requests_and_known_token_counts() {
        let model = CampaignModel {
            inner: TestModel,
            usage: Default::default(),
        };
        let success = tempfile::tempdir().unwrap();
        let failure = tempfile::tempdir().unwrap();
        model
            .complete(&[], &AtomicBool::new(false), success.path())
            .await
            .unwrap();
        assert!(model
            .complete(&[], &AtomicBool::new(true), failure.path())
            .await
            .is_err());
        let usage = model.usage.lock().unwrap();
        assert_eq!((usage.requests, usage.failed_requests), (2, 1));
        assert_eq!((usage.server_starts, usage.startup_ms), (1, 20));
        assert_eq!(usage.requests_with_server_timings, 1);
        assert_eq!((usage.prompt_ms, usage.generation_ms), (150.0, 400.5));
        assert_eq!(usage.requests_with_token_counts, 1);
        assert_eq!((usage.input_tokens, usage.output_tokens), (45, 32));
    }

    #[tokio::test]
    async fn campaign_stops_at_the_time_limit() {
        let reason = super::stop_reason(std::time::Duration::from_millis(5)).await;
        assert_eq!(reason, "time_limit");
    }
}
