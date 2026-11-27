//! Run workload and optimization checks until a stop is requested.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::Duration;

use anyhow::{bail, ensure, Context, Result};
use serde::Serialize;

use crate::analysis::FunctionReport;
use crate::coverage::{CoverageReport, CoverageState};
use crate::db::{Repository, TestBaseline, Trial};
use crate::orchestrator::{Night, RunOptions};
use crate::ports::{HostCheck, Inferencer, Measurer};
use crate::repo_config::RepoConfig;
use crate::{analysis, builder, selector, workload, worktree};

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

#[derive(Debug, Serialize)]
pub struct CampaignReport {
    pub repository: PathBuf,
    pub base_commit: String,
    pub started_at: String,
    pub duration_seconds: u64,
    pub status: String,
    pub error: Option<String>,
    pub passes: Vec<OptimizationPass>,
    pub workloads: Vec<WorkloadAttempt>,
}

#[derive(Debug, Serialize)]
pub struct OptimizationPass {
    pub run_id: i64,
    pub measurement_only: bool,
    pub status: String,
    pub error: Option<String>,
    pub baselines: Vec<TestBaseline>,
    pub trials: Vec<Trial>,
    pub commits: Vec<String>,
}

#[derive(Debug, Serialize)]
pub struct WorkloadAttempt {
    pub file: String,
    pub function: String,
    pub status: String,
    pub reason: Option<String>,
    pub commit: Option<String>,
    pub run_id: Option<i64>,
    pub tests: Vec<String>,
}

impl CampaignReport {
    pub fn new(repository: PathBuf, base_commit: String, duration: Duration) -> Self {
        Self {
            repository,
            base_commit,
            started_at: chrono::Utc::now().to_rfc3339(),
            duration_seconds: duration.as_secs(),
            status: "running".into(),
            error: None,
            passes: Vec::new(),
            workloads: Vec::new(),
        }
    }

    pub fn save(&self, directory: &Path) -> Result<()> {
        let mut text = format!("Automatic campaign\nRepository: {}\nBase commit: {}\nStarted: {}\nTime limit: {} seconds\nStatus: {}\n", self.repository.display(), self.base_commit, self.started_at, self.duration_seconds, self.status);
        if let Some(error) = &self.error {
            writeln!(text, "Error: {error}")?;
        }
        text.push_str("\nReview workload inputs and expected results before application.\nAccepted commits depend on the base commit.\nApply commits in the order shown.\n\n");
        // Workload validation runs establish the order of dependent commits.
        let mut commits = Vec::new();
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
            commits.extend(pass.commits.iter().map(|sha| (pass.run_id, sha)));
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
            if let (Some(run), Some(commit)) = (workload.run_id, &workload.commit) {
                commits.push((run, commit));
            }
        }
        commits.sort_by_key(|(run, _)| *run);
        text.push_str("\nAccepted commits:\n");
        for (_, commit) in commits {
            writeln!(text, "git show {commit}\ngit cherry-pick {commit}")?;
        }
        for (name, bytes) in [
            ("report.json", serde_json::to_vec_pretty(self)?),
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
    let mut attempted = BTreeSet::new();
    let mut measure_first = true;
    while !options.stop.load(Ordering::SeqCst) {
        let config = RepoConfig::load(&dest)?;
        let base = worktree::head_sha(&dest).await?;
        let mut measurement = RunOptions::manual(options.stop.clone());
        measurement.measurement_only = true;
        let pass_options = if measure_first { &measurement } else { options };
        tracing::info!(
            "{}",
            if measure_first {
                "Measure workload coverage"
            } else {
                "Check optimization candidates"
            }
        );
        let previous = night.db.latest_run(repo.id).await?.map(|run| run.id);
        let pass_result = night
            .run_worktree(repo, pass_options, &dest, &config, &base)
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
        report.passes.push(OptimizationPass {
            run_id,
            measurement_only: measure_first,
            status: run.status,
            error: run.error,
            baselines: night.db.baselines_for_run(run_id).await?,
            trials,
            commits,
        });
        report.save(directory)?;
        pass_result?;
        if options.stop.load(Ordering::SeqCst) {
            break;
        }
        if changed {
            measure_first = true;
            continue;
        }
        let mut functions = analysis::inventory(&dest, &config.protected_paths).await?;
        if let Some(coverage) = night.db.coverage_for_run(run_id).await? {
            coverage.apply(&mut functions);
        }
        let selected = select_workload(&dest, functions, &attempted);
        let Some(function) = selected else {
            if measure_first {
                measure_first = false;
                continue;
            }
            if had_trials {
                continue;
            }
            report.status = "exhausted".into();
            return Ok(());
        };
        attempted.insert((function.file.clone(), function.function.clone()));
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
        }
        report.workloads.push(attempt);
        report.save(directory)?;
        measure_first = true;
    }
    report.status = "stopped".into();
    Ok(())
}

fn select_workload(
    root: &Path,
    mut functions: Vec<FunctionReport>,
    attempted: &BTreeSet<(String, String)>,
) -> Option<FunctionReport> {
    functions.sort_by_key(|function| {
        (
            std::cmp::Reverse(function.analysis.memory_sites() + function.analysis.max_loop_depth),
            function.file.clone(),
            function.line_start,
        )
    });
    functions.into_iter().find(|function| {
        function.coverage != CoverageState::Ready
            && !function.protected
            && !function.analysis.is_test
            && !attempted.contains(&(function.file.clone(), function.function.clone()))
            && std::fs::metadata(root.join(&function.file)).is_ok_and(|meta| meta.len() < 39_000)
    })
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
    tracing::info!(file = %function.file, function = %function.function, "Create a workload");
    night.execution.suspend_for_inference().await?;
    workload::create(dest, &function.file, &function.function,
        "Create a fixed performance workload and exact behavior tests. The campaign will check and accept the workload without prior user review. Use a new module name. Keep runtime inputs and loop counts fixed. Select enough work to exceed the instruction floor. State sources for expected results and limits for morning review.",
        output, &night.inferencer, &options.stop).await?;
    ensure!(
        !options.stop.load(Ordering::SeqCst),
        "campaign stop requested"
    );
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
        let run_id = night
            .run_worktree(repo, &measure, &stage, &validation, &provisional)
            .await?;
        attempt.run_id = Some(run_id);
        let baselines = night.db.baselines_for_run(run_id).await?;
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

fn validate_evidence(
    baselines: &[TestBaseline],
    coverage: &CoverageReport,
    function: &FunctionReport,
    tests: &[String],
) -> Result<()> {
    for test in tests {
        let id = selector::parse_test_id(test);
        ensure!(
            baselines
                .iter()
                .any(|baseline| baseline.test_name == id.name
                    && id.harness.as_deref() == Some(&baseline.harness)
                    && matches!(baseline.status.as_str(), "measured" | "skipped_small")),
            "new test {test} did not pass both measurement runs"
        );
    }
    let mapped = coverage
        .functions
        .iter()
        .find(|saved| saved.file == function.file && saved.function == function.function);
    ensure!(mapped.is_some_and(|saved| saved.workloads.iter().any(|workload| {
        workload.state == CoverageState::Ready && workload.function_instructions > 0
            && tests.contains(&format!("{}::{}", workload.harness, workload.test))
    })), "the new workload did not produce stable measured execution of the selected function above the instruction floor");
    Ok(())
}
