//! Run workload and optimization checks until a stop is requested.

pub mod automatic;

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::Duration;

use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};

use crate::analysis::FunctionReport;
use crate::coverage::{CoverageReport, CoverageState};
use crate::db::{Repository, TestBaseline, Trial};
use crate::orchestrator::{Night, RunOptions};
use crate::ports::{HostCheck, Inferencer, Measurer};
use crate::repo_config::RepoConfig;
use crate::{analysis, builder, selector, workload, worktree};

const WORKLOADS_BEFORE_OPTIMIZATION: usize = 3;

pub fn parse_duration(value: &str) -> Result<Duration, String> {
    let (number, scale) = [("s", 1), ("m", 60), ("h", 3600)]
        .into_iter()
        .find_map(|(unit, scale)| value.strip_suffix(unit).map(|number| (number, scale)))
        .ok_or("use a duration such as 8h, 30m, or 60s")?;
    let seconds = number
        .parse::<u64>()
        .ok()
        .and_then(|n| n.checked_mul(scale));
    match seconds {
        Some(seconds) if seconds > 0 && seconds <= 365 * 24 * 3600 => {
            Ok(Duration::from_secs(seconds))
        }
        _ => Err("duration must be from one second to 365 days".into()),
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct CampaignReport {
    pub repository: PathBuf,
    pub base_commit: String,
    pub started_at: String,
    pub duration_seconds: u64,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub phase_millis: BTreeMap<String, u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_usage: Option<ModelUsage>,
    pub status: String,
    pub error: Option<String>,
    pub passes: Vec<OptimizationPass>,
    pub workloads: Vec<WorkloadAttempt>,
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelUsage {
    pub requests: u64,
    pub failed_requests: u64,
    pub elapsed_ms: u64,
    pub server_starts: u64,
    pub startup_ms: u64,
    pub requests_with_server_timings: u64,
    pub prompt_ms: f64,
    pub generation_ms: f64,
    pub requests_with_token_counts: u64,
    pub input_tokens: u64,
    pub output_tokens: u64,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct OptimizationPass {
    pub run_id: i64,
    pub measurement_only: bool,
    pub status: String,
    pub error: Option<String>,
    pub baselines: Vec<TestBaseline>,
    pub trials: Vec<Trial>,
    pub commits: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct WorkloadAttempt {
    pub file: String,
    pub function: String,
    pub status: String,
    pub reason: Option<String>,
    pub commit: Option<String>,
    pub run_id: Option<i64>,
    pub tests: Vec<String>,
}

#[derive(Debug, Serialize, Default)]
pub struct CampaignSummary {
    pub accepted_changes: usize,
    pub accepted_workloads: usize,
    pub model_trials: usize,
    pub workload_attempts: usize,
    pub trial_outcomes: BTreeMap<String, usize>,
}

pub struct ReviewScope {
    pub campaign: Option<CampaignReport>,
    pub trials: Vec<Trial>,
    pub run_ids: Vec<i64>,
}

pub async fn review_scope(
    db: &crate::db::Database,
    data: &Path,
    repository: &Path,
    run_id: i64,
) -> Result<ReviewScope> {
    let root = data.join("campaigns");
    let mut campaign: Option<CampaignReport> = None;
    if root.exists() {
        for entry in std::fs::read_dir(root)? {
            let path = entry?.path().join("report.json");
            if !path.is_file() {
                continue;
            }
            let json: serde_json::Value = serde_json::from_slice(&std::fs::read(&path)?)
                .with_context(|| format!("read {}", path.display()))?;
            let contains_pass = json["passes"].as_array().is_some_and(|passes| {
                passes
                    .iter()
                    .any(|pass| pass["run_id"].as_i64() == Some(run_id))
            });
            let contains_workload = json["workloads"].as_array().is_some_and(|workloads| {
                workloads
                    .iter()
                    .any(|workload| workload["run_id"].as_i64() == Some(run_id))
            });
            let same_repository = json["repository"]
                .as_str()
                .is_some_and(|path| worktree::same_path(Path::new(path), repository));
            if (contains_pass || contains_workload) && same_repository {
                campaign = Some(
                    serde_json::from_value(json)
                        .with_context(|| format!("read {}", path.display()))?,
                );
                break;
            }
        }
    }
    let mut run_ids: Vec<_> = campaign
        .as_ref()
        .map(|report| report.passes.iter().map(|pass| pass.run_id).collect())
        .unwrap_or_else(|| vec![run_id]);
    run_ids.sort_unstable();
    run_ids.dedup();
    let mut trials = Vec::new();
    for id in &run_ids {
        trials.extend(db.trials_for_run(*id).await?);
    }
    if let Some(report) = &mut campaign {
        for pass in &mut report.passes {
            pass.trials = db.trials_for_run(pass.run_id).await?;
            pass.commits.clear();
            for trial in pass
                .trials
                .iter()
                .filter(|trial| trial.status == "accepted")
            {
                if let Some(sha) = db.commit_for_trial(trial.id).await? {
                    pass.commits.push(sha);
                }
            }
        }
    }
    Ok(ReviewScope {
        campaign,
        trials,
        run_ids,
    })
}

pub fn register_run(directory: &Path, run_id: i64, measurement_only: bool) -> Result<()> {
    let mut report: CampaignReport =
        serde_json::from_slice(&std::fs::read(directory.join("report.json"))?)?;
    if !report.passes.iter().any(|pass| pass.run_id == run_id) {
        report.passes.push(OptimizationPass {
            run_id,
            measurement_only,
            status: "running".into(),
            error: None,
            baselines: Vec::new(),
            trials: Vec::new(),
            commits: Vec::new(),
        });
        report.save(directory)?;
    }
    Ok(())
}

impl CampaignReport {
    pub fn new(repository: PathBuf, base_commit: String, duration: Duration) -> Self {
        Self {
            repository,
            base_commit,
            started_at: chrono::Utc::now().to_rfc3339(),
            duration_seconds: duration.as_secs(),
            phase_millis: BTreeMap::new(),
            model_usage: None,
            status: "running".into(),
            error: None,
            passes: Vec::new(),
            workloads: Vec::new(),
        }
    }

    pub fn accepted_commits(&self) -> Vec<String> {
        let mut commits: Vec<_> = self
            .passes
            .iter()
            .flat_map(|pass| {
                pass.commits
                    .iter()
                    .map(move |sha| (pass.run_id, sha.clone()))
            })
            .collect();
        commits.extend(
            self.workloads
                .iter()
                .filter_map(|workload| Some((workload.run_id?, workload.commit.clone()?))),
        );
        commits.sort_by_key(|(run, _)| *run);
        commits.into_iter().map(|(_, sha)| sha).collect()
    }

    pub fn summary(&self) -> CampaignSummary {
        let mut outcomes = BTreeMap::new();
        for trial in self.passes.iter().flat_map(|pass| &pass.trials) {
            *outcomes.entry(trial.status.clone()).or_default() += 1;
        }
        CampaignSummary {
            accepted_changes: outcomes.get("accepted").copied().unwrap_or(0),
            trial_outcomes: outcomes,
            accepted_workloads: self
                .workloads
                .iter()
                .filter(|workload| workload.status == "accepted")
                .count(),
            model_trials: self.passes.iter().map(|pass| pass.trials.len()).sum(),
            workload_attempts: self.workloads.len(),
        }
    }

    pub fn summary_text(&self) -> String {
        let summary = self.summary();
        let mut text = format!("Accepted changes: {}\nAccepted workloads: {}\nModel trials: {}\nWorkload attempts: {}\n", summary.accepted_changes, summary.accepted_workloads, summary.model_trials, summary.workload_attempts);
        for (status, count) in &summary.trial_outcomes {
            text.push_str(&format!("Trials ({status}): {count}\n"));
        }
        if let Some(model) = &self.model_usage {
            text.push_str(&format!(
                "Model requests: {} ({} failed or stopped)\n",
                model.requests, model.failed_requests
            ));
            text.push_str(&format!(
                "Model request time: {:.1} s\n",
                model.elapsed_ms as f64 / 1000.0
            ));
            text.push_str(&format!(
                "Time to start {} model servers: {:.1} s\n",
                model.server_starts,
                model.startup_ms as f64 / 1000.0
            ));
            text.push_str(&format!(
                "Requests with server times: {} ({:.1} s to process input, {:.1} s to generate output)\n",
                model.requests_with_server_timings, model.prompt_ms / 1000.0, model.generation_ms / 1000.0
            ));
            text.push_str(&format!(
                "Requests with token counts: {} ({} input tokens, {} output tokens)\n",
                model.requests_with_token_counts, model.input_tokens, model.output_tokens
            ));
        }
        if !self.phase_millis.is_empty() {
            text.push_str("\nApproximate time by campaign phase\n");
            for (phase, millis) in &self.phase_millis {
                text.push_str(&format!("  {phase}: {:.1} s\n", *millis as f64 / 1000.0));
            }
        }
        text
    }

    pub fn save(&self, directory: &Path) -> Result<()> {
        let mut text = format!("Automatic campaign\nRepository: {}\nBase commit: {}\nStarted: {}\nTime limit: {} seconds\nStatus: {}\n", self.repository.display(), self.base_commit, self.started_at, self.duration_seconds, self.status);
        text.push_str(&self.summary_text());
        if let Some(error) = &self.error {
            writeln!(text, "Error: {error}")?;
        }
        text.push_str("\nReview workload inputs and expected results before application.\nAccepted commits depend on the base commit.\nApply commits in the order shown.\nModel requests are saved under inference/ in the data directory.\nSaved proposals are under proposals/. Incomplete trials include evidence paths.\n\n");
        for pass in &self.passes {
            writeln!(
                text,
                "{} run {} ({}): {} model trials",
                if pass.measurement_only {
                    "Coverage"
                } else {
                    "Optimization"
                },
                pass.run_id,
                pass.status,
                pass.trials.len()
            )?;
            if let Some(error) = &pass.error {
                writeln!(text, "  {error}")?;
            }
            for baseline in &pass.baselines {
                writeln!(
                    text,
                    "  {} :: {}: {}{}",
                    baseline.harness,
                    baseline.test_name,
                    baseline.status,
                    baseline
                        .reason
                        .as_ref()
                        .map(|reason| format!(" ({reason})"))
                        .unwrap_or_default()
                )?;
            }
            for trial in &pass.trials {
                writeln!(
                    text,
                    "  {}: {} ({})",
                    trial.symbol,
                    trial.status,
                    trial.reason.as_deref().unwrap_or("checks passed")
                )?;
                if trial.status == "accepted" {
                    writeln!(text, "  File: {}", trial.file)?;
                    writeln!(text, "  Workload: {} :: {}", trial.harness, trial.test_name)?;
                    writeln!(
                        text,
                        "  Instructions: {} -> {}",
                        trial
                            .baseline_count
                            .map(|count| count.to_string())
                            .unwrap_or_else(|| "unknown".into()),
                        trial
                            .insn_count
                            .map(|count| count.to_string())
                            .unwrap_or_else(|| "unknown".into())
                    )?;
                    if trial.memory_before_json.is_some() {
                        writeln!(
                            text,
                            "  Memory: {} -> {}",
                            crate::optimization::memory_text(trial.memory_before_json.as_deref()),
                            crate::optimization::memory_text(trial.memory_after_json.as_deref())
                        )?;
                    }
                }
            }
        }
        for workload in &self.workloads {
            writeln!(
                text,
                "\nWorkload {}::{}: {}",
                workload.file, workload.function, workload.status
            )?;
            if let Some(reason) = &workload.reason {
                writeln!(text, "  {reason}")?;
            }
        }
        text.push_str("\nAccepted commits:\n");
        for commit in self.accepted_commits() {
            writeln!(text, "git show {commit}\ngit cherry-pick {commit}")?;
        }
        let mut json = serde_json::to_value(self)?;
        json["summary"] = serde_json::to_value(self.summary())?;
        for (name, bytes) in [
            ("report.json", serde_json::to_vec_pretty(&json)?),
            ("report.txt", text.into_bytes()),
        ] {
            let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
            std::io::Write::write_all(&mut temporary, &bytes)?;
            temporary.persist(directory.join(name))?;
        }
        Ok(())
    }
}

pub async fn run<M: Measurer, I: Inferencer, H: HostCheck>(
    night: &Night<M, I, H>,
    repo: &Repository,
    options: &RunOptions,
    directory: &Path,
    report: &mut CampaignReport,
) -> Result<()> {
    if options.stop.load(Ordering::SeqCst) {
        report.status = "stopped".into();
        return Ok(());
    }
    let mut campaign_options = options.clone();
    campaign_options.campaign_report = Some(directory.to_owned());
    campaign_options.require_all_tests = true;
    let options = &campaign_options;
    let root = Path::new(&repo.path);
    let dest = night
        .config
        .data_dir()
        .join("worktrees")
        .join(repo.id.to_string());
    let head = worktree::head_sha(root).await?;
    if let worktree::PerfSync::Conflict(detail) = worktree::sync_perf(root, &head, &dest).await? {
        bail!("cannot prepare the campaign: {detail}");
    }
    report.base_commit = worktree::head_sha(&dest).await?;
    report.save(directory)?;
    night.execution.ensure_target(&dest).await?;
    let config = RepoConfig::load(&dest)?;
    let package =
        builder::resolve_package_with(&night.execution, &dest, config.package.as_deref()).await?;
    let editable_files = editable_workload_files(&package);
    let mut attempted = BTreeSet::new();
    let mut required_workloads = BTreeSet::new();
    let mut error_passes: BTreeMap<(String, String), usize> = BTreeMap::new();
    let mut error_base = String::new();
    while !options.stop.load(Ordering::SeqCst) {
        let config = RepoConfig::load(&dest)?;
        let base = worktree::head_sha(&dest).await?;
        let mut pass_options = options.clone();
        if base != error_base {
            error_passes.clear();
            error_base.clone_from(&base);
        }
        pass_options.deferred_functions.extend(
            error_passes
                .iter()
                .filter(|(_, count)| **count >= 2)
                .map(|(function, _)| function.clone()),
        );
        pass_options.required_workloads = required_workloads.iter().cloned().collect();
        tracing::info!("Measure workloads and check optimization candidates");
        let previous = night.db.latest_run(repo.id).await?.map(|run| run.id);
        let pass_result = night
            .run_worktree(repo, &pass_options, &dest, &config, &base)
            .await;
        let latest = night.db.latest_run(repo.id).await?;
        let Some(run) = latest.filter(|run| Some(run.id) != previous) else {
            pass_result?;
            bail!("the optimization pass has no run record");
        };
        let run_id = run.id;
        let trials = night.db.trials_for_run(run_id).await?;
        let mut commits = Vec::new();
        for trial in trials.iter().filter(|trial| trial.status == "accepted") {
            if let Some(commit) = night.db.commit_for_trial(trial.id).await? {
                commits.push(commit);
            }
        }
        let changed = !commits.is_empty();
        let had_trials = !trials.is_empty();
        for trial in trials.iter().filter(|trial| trial.status == "error") {
            let count = error_passes
                .entry((trial.file.clone(), trial.symbol.clone()))
                .or_default();
            *count += 1;
            if *count == 2 {
                tracing::warn!(file = %trial.file, function = %trial.symbol, "Defer function after two trial errors on this commit");
            }
        }
        let baselines = night.db.baselines_for_run(run_id).await?;
        required_workloads.extend(
            baselines
                .iter()
                .filter(|test| matches!(test.status.as_str(), "measured" | "skipped_small"))
                .map(|test| format!("{}::{}", test.harness, test.test_name)),
        );
        report.passes.push(OptimizationPass {
            run_id,
            measurement_only: pass_options.measurement_only,
            status: run.status,
            error: run.error,
            baselines,
            trials,
            commits,
        });
        report.save(directory)?;
        pass_result?;
        if options.stop.load(Ordering::SeqCst) {
            break;
        }
        if changed {
            continue;
        }
        let mut functions = analysis::inventory(&dest, &config.protected_paths).await?;
        if let Some(coverage) = night.db.coverage_for_run(run_id).await? {
            coverage.apply(&mut functions);
        }
        let mut workload_attempts = 0;
        for function in workload_candidates(&dest, functions, &editable_files) {
            if options.stop.load(Ordering::SeqCst) {
                break;
            }
            if !attempted.insert((function.file.clone(), function.function.clone())) {
                continue;
            }
            let output = directory.join(format!("workload-{}", report.workloads.len() + 1));
            let mut attempt = WorkloadAttempt {
                file: function.file.clone(),
                function: function.function.clone(),
                status: "rejected".into(),
                reason: None,
                commit: None,
                run_id: None,
                tests: Vec::new(),
            };
            let result = add_workload(
                night,
                repo,
                options,
                &dest,
                &config,
                &function,
                &output,
                &mut attempt,
            )
            .await;
            if let Err(error) = result {
                tracing::warn!(file = %function.file, function = %function.function, "workload rejected: {error:#}");
                attempt.reason = Some(format!("{error:#}"));
                if options.stop.load(Ordering::SeqCst) {
                    attempt.status = "incomplete".into();
                }
            }
            let accepted = attempt.status == "accepted";
            if accepted {
                required_workloads.extend(attempt.tests.iter().cloned());
            }
            report.workloads.push(attempt);
            report.save(directory)?;
            workload_attempts += 1;
            if accepted || workload_attempts >= WORKLOADS_BEFORE_OPTIMIZATION {
                break;
            }
        }
        if workload_attempts == 0 && !had_trials && !options.stop.load(Ordering::SeqCst) {
            report.status = "exhausted".into();
            return Ok(());
        }
    }
    report.status = "stopped".into();
    Ok(())
}

fn workload_candidates<'a>(
    root: &'a Path,
    mut functions: Vec<FunctionReport>,
    editable_files: &'a HashSet<PathBuf>,
) -> impl Iterator<Item = FunctionReport> + 'a {
    functions.sort_by_key(|function| {
        (
            std::cmp::Reverse(function.analysis.memory_sites() + function.analysis.max_loop_depth),
            function.file.clone(),
            function.line_start,
        )
    });
    functions.into_iter().filter(move |function| {
        function.coverage != CoverageState::Ready
            && !function.protected
            && !function.analysis.is_test
            && root
                .join(&function.file)
                .canonicalize()
                .is_ok_and(|file| editable_files.contains(&file))
            && std::fs::metadata(root.join(&function.file)).is_ok_and(|meta| meta.len() < 39_000)
    })
}

fn editable_workload_files(package: &builder::ResolvedPackage) -> HashSet<PathBuf> {
    package
        .targets
        .iter()
        .filter(|target| {
            target.harness
                && target.test_enabled
                && matches!(target.kind.as_str(), "lib" | "bin" | "test")
        })
        .flat_map(|target| selector::harness_source_files(&target.src_path))
        .collect()
}

async fn add_workload<M: Measurer, I: Inferencer, H: HostCheck>(
    night: &Night<M, I, H>,
    repo: &Repository,
    options: &RunOptions,
    dest: &Path,
    config: &RepoConfig,
    function: &FunctionReport,
    output: &Path,
    attempt: &mut WorkloadAttempt,
) -> Result<()> {
    let instructions = format!("The minimum is {} guest instructions for the full workload. Create a fixed performance workload and exact behavior tests. The campaign will check and accept the workload without prior user review. Use a new module name. Keep runtime inputs and loop counts fixed. Select enough work to exceed the instruction floor. State sources for expected results and limits for morning review.", night.config.gate.min_insn_delta);
    let result = add_workload_once(
        night,
        repo,
        options,
        dest,
        config,
        function,
        output,
        attempt,
        &instructions,
    )
    .await;
    let Err(error) = result else {
        return Ok(());
    };
    let too_small = error.is::<SmallWorkload>();
    let repairable = too_small
        || output.join("draft-error.txt").exists()
        || error.to_string() == "the workload failed the package test check";
    if options.stop.load(Ordering::SeqCst) || !output.join("added.rs").exists() || !repairable {
        return Err(error);
    }
    let added = std::fs::read_to_string(output.join("added.rs"))?;
    let check = std::fs::read_to_string(output.join("check.txt")).unwrap_or_default();
    let correction = if too_small {
        "Increase the fixed loop count for the measured workload. Keep all inputs, expected results, and assertions."
    } else {
        "Keep test inputs, expected results, assertions, and loop bounds. Correct the build or draft errors."
    };
    let repair = format!("{instructions}\nReplace the failed draft below. Use the original production source as the base. Return a complete new test module. {correction} Do not weaken the tests.\nFailed draft:\n{added}\nFailure:\n{error:#}\nTool output:\n{}", crate::hashutil::repair_output(&check));
    tracing::info!(file = %function.file, function = %function.function, "Repair a workload");
    attempt.tests.clear();
    attempt.run_id = None;
    add_workload_once(
        night,
        repo,
        options,
        dest,
        config,
        function,
        &output.join("repair"),
        attempt,
        &repair,
    )
    .await
}

async fn add_workload_once<M: Measurer, I: Inferencer, H: HostCheck>(
    night: &Night<M, I, H>,
    repo: &Repository,
    options: &RunOptions,
    dest: &Path,
    config: &RepoConfig,
    function: &FunctionReport,
    output: &Path,
    attempt: &mut WorkloadAttempt,
    instructions: &str,
) -> Result<()> {
    tracing::info!(file = %function.file, function = %function.function, "Create a workload");
    night.phase("analyzing", &function.function).await;
    let static_report = crate::static_tools::prepare(&night.execution, dest, config).await?;
    let semantic = crate::semantic::context(
        &night.execution,
        dest,
        &function.file,
        &function.function,
        config,
    )
    .await?;
    let mut instructions = instructions.to_owned();
    if let Some(report) = &static_report {
        instructions.push_str(&report.prompt(
            &function.file,
            function.line_start,
            function.line_end,
        ));
    }
    let inferencer = crate::semantic::WithContext {
        inner: &night.inferencer,
        report: semantic.as_ref(),
    };
    night.execution.suspend_for_inference().await?;
    night.phase("inferring", &function.function).await;
    let created = workload::create(
        dest,
        &function.file,
        &function.function,
        &instructions,
        output,
        &inferencer,
        &options.stop,
    )
    .await;
    if output.exists() {
        if let Some(report) = &static_report {
            crate::evidence::write_json(&output.join("static.json"), report)?;
        }
        if let Some(report) = &semantic {
            crate::evidence::write_json(&output.join("semantic.json"), report)?;
        }
    }
    created?;
    ensure!(
        !options.stop.load(Ordering::SeqCst),
        "campaign stop requested"
    );
    night.phase("checking", &function.function).await;
    let stage = night
        .config
        .data_dir()
        .join("worktrees")
        .join(format!("auto-{}-draft", repo.id));
    worktree::snapshot(dest, &stage).await?;
    let result = async {
        let diff = std::fs::read_to_string(output.join("workload.patch"))?;
        let source = std::fs::read_to_string(stage.join(&function.file))?;
        let names = workload::check_draft(&function.file, &function.function, &source, &diff)?;
        let previous_tests: BTreeSet<_> = selector::classify_source(&source)
            .into_iter()
            .map(|test| test.file_fn_path)
            .collect();
        worktree::apply(&stage, &diff, false).await?;
        let package =
            builder::resolve_package_with(&night.execution, &stage, config.package.as_deref())
                .await?;
        let mut tests = BTreeSet::new();
        for target in package.targets.iter().filter(|target| {
            target.harness
                && target.test_enabled
                && matches!(target.kind.as_str(), "lib" | "bin" | "test")
        }) {
            let harness =
                selector::logical_harness(&package.workspace_root, &target.src_path, &target.kind);
            for test in selector::discover_harness(&target.src_path) {
                if worktree::same_path(&test.file, &stage.join(&function.file))
                    && !previous_tests.contains(&test.file_fn_path)
                    && names
                        .iter()
                        .any(|name| test.fn_path.rsplit("::").next() == Some(name))
                {
                    tests.insert(format!("{harness}::{}", test.fn_path));
                }
            }
        }
        ensure!(
            !tests.is_empty(),
            "the workload has no editable test target"
        );
        attempt.tests = tests.into_iter().collect();
        let mut validation = config.clone();
        validation.tests = attempt.tests.clone();
        validation.benches.clear();
        crate::static_tools::prepare(&night.execution, &stage, config).await?;
        let check = night.host.run(&stage, config, &package.name).await?;
        std::fs::write(output.join("check.txt"), &check.output)?;
        ensure!(
            check.success && !check.timed_out,
            "the workload failed the package test check"
        );
        ensure!(
            !options.stop.load(Ordering::SeqCst),
            "campaign stop requested"
        );
        let provisional = worktree::commit_current(
            &stage,
            std::slice::from_ref(&function.file),
            "Check an automatic workload",
            &night.config.general.author_name,
            &night.config.general.author_email,
        )
        .await?;
        let mut measure = RunOptions::manual(options.stop.clone());
        measure.measurement_only = true;
        measure.campaign_report = options.campaign_report.clone();
        measure.require_all_tests = true;
        let run_id = night
            .run_worktree(repo, &measure, &stage, &validation, &provisional)
            .await?;
        attempt.run_id = Some(run_id);
        let baselines = night.db.baselines_for_run(run_id).await?;
        ensure!(
            !options.stop.load(Ordering::SeqCst),
            "campaign stop requested"
        );
        let coverage = night
            .db
            .coverage_for_run(run_id)
            .await?
            .context("workload coverage is missing")?;
        std::fs::write(
            output.join("coverage.json"),
            serde_json::to_vec_pretty(&coverage)?,
        )?;
        validate_evidence(&baselines, &coverage, function, &attempt.tests)?;
        ensure!(
            !options.stop.load(Ordering::SeqCst),
            "campaign stop requested"
        );
        let base = worktree::head_sha(dest).await?;
        worktree::apply(dest, &diff, false).await?;
        let accepted = async {
            add_test_selection(dest, &attempt.tests)?;
            worktree::commit(
                dest,
                &[function.file.clone(), "noctum.toml".into()],
                &format!("Add an automatic workload for {}", function.function),
                &night.config.general.author_name,
                &night.config.general.author_email,
            )
            .await
        }
        .await;
        match accepted {
            Ok(commit) => {
                attempt.commit = Some(commit);
                attempt.status = "accepted".into();
                Ok(())
            }
            Err(error) => {
                worktree::reset_hard(dest, &base).await?;
                worktree::clean(dest, &config.clean_paths).await?;
                Err(error)
            }
        }
    }
    .await;
    let cleanup = worktree::remove(dest, &stage).await;
    result.and(cleanup)
}

fn add_test_selection(root: &Path, tests: &[String]) -> Result<()> {
    let path = root.join("noctum.toml");
    let mut value: toml::Value = toml::from_str(&std::fs::read_to_string(&path)?)?;
    let table = value
        .as_table_mut()
        .context("repository configuration must be a table")?;
    let selected = table
        .entry("tests")
        .or_insert_with(|| toml::Value::Array(Vec::new()));
    let selected = selected.as_array_mut().context("tests must be an array")?;
    // An empty selection means all tests. Keep that meaning.
    if !selected.is_empty() {
        for test in tests {
            let value = toml::Value::String(test.clone());
            if !selected.contains(&value) {
                selected.push(value);
            }
        }
    }
    std::fs::write(path, toml::to_string_pretty(&value)?)?;
    Ok(())
}

#[cfg(test)]
mod tests;

#[derive(Debug)]
struct SmallWorkload {
    test: String,
    instructions: u64,
    minimum: u64,
}

impl std::fmt::Display for SmallWorkload {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "The selected function ran in {}. The test used {} instructions. The minimum is {}.",
            self.test, self.instructions, self.minimum
        )
    }
}

impl std::error::Error for SmallWorkload {}

fn validate_evidence(
    baselines: &[TestBaseline],
    coverage: &CoverageReport,
    function: &FunctionReport,
    tests: &[String],
) -> Result<()> {
    for test in tests {
        let id = selector::parse_test_id(test);
        let baseline = baselines
            .iter()
            .find(|baseline| {
                baseline.test_name == id.name && id.harness.as_deref() == Some(&baseline.harness)
            })
            .with_context(|| format!("new test {test} has no measurement result"))?;
        ensure!(
            matches!(baseline.status.as_str(), "measured" | "skipped_small"),
            "new test {test} failed measurement: {} ({})",
            baseline.status,
            baseline.reason.as_deref().unwrap_or("no failure details")
        );
    }
    let mapped = coverage
        .functions
        .iter()
        .find(|saved| saved.file == function.file && saved.function == function.function);
    let workloads = mapped
        .into_iter()
        .flat_map(|saved| &saved.workloads)
        .filter(|workload| {
            workload.function_instructions > 0
                && tests.contains(&format!("{}::{}", workload.harness, workload.test))
        });
    let mut largest = None;
    for workload in workloads {
        if workload.state == CoverageState::Ready {
            return Ok(());
        }
        if workload.state == CoverageState::InsufficientWork
            && largest.is_none_or(|count: &crate::coverage::WorkloadEvidence| {
                count.instructions < workload.instructions
            })
        {
            largest = Some(workload);
        }
    }
    if let Some(workload) = largest {
        return Err(SmallWorkload {
            test: format!("{}::{}", workload.harness, workload.test),
            instructions: workload.instructions,
            minimum: coverage.min_instructions,
        }
        .into());
    }
    bail!(
        "No stable measurement mapped instructions to {} in the new tests.",
        function.function
    )
}
