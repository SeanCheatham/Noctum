#![cfg(target_os = "macos")]

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use noctum::campaign::{self, CampaignReport};
use noctum::config::Config;
use noctum::db::Database;
use noctum::orchestrator::{Night, RunOptions};
use noctum::ports::{ChatMessage, Completion, Inferencer};
use noctum::runtime::{ContainerSession, Execution, RuntimeHost, RuntimeMeasurer};

const ORIGINAL: &str = "pub fn sum(n: u64) -> u64 { let mut total = 0u64; for i in 0..n { total = std::hint::black_box(total.wrapping_add(i)); } total }";
const REPLACEMENT: &str = "pub fn sum(n: u64) -> u64 { let (a, b) = if n % 2 == 0 { (n / 2, n.wrapping_sub(1)) } else { (n, (n - 1) / 2) }; a.wrapping_mul(b) }";

struct FixedModel(Arc<AtomicUsize>, usize);
impl Inferencer for FixedModel {
    async fn complete(
        &self,
        messages: &[ChatMessage],
        _: &AtomicBool,
        _output: &std::path::Path,
    ) -> anyhow::Result<Completion> {
        let call = self.0.fetch_add(1, Ordering::SeqCst);
        anyhow::ensure!(call < 2, "no further model request is expected");
        anyhow::ensure!(
            messages[1]
                .content
                .contains("Declared minimum Rust version:"),
            "static analysis context is missing"
        );
        anyhow::ensure!(
            messages[1]
                .content
                .contains("Resolved definitions and types from rust-analyzer")
                || messages[1]
                    .context
                    .iter()
                    .any(|context| context
                        .contains("Resolved definitions and types from rust-analyzer")),
            "resolved context is missing"
        );
        if messages[0].content.contains("Create Rust workload tests") {
            Ok(Completion {
                summary: "The sum from zero through 9999 is 49,995,000.".into(),
                diff: format!("#[cfg(test)] mod automatic {{ use super::*; {} }}", (0..self.1).map(|i| format!("#[test] fn fixed_sum_{i}() {{ for _ in 0..{loops} {{ let n = std::hint::black_box(10_000); assert_eq!(std::hint::black_box(sum(n)), 49_995_000); }} }}", loops = i + 4)).collect::<Vec<_>>().join(" ")),

            })
        } else {
            anyhow::ensure!(
                messages[1].content.contains("Hot function: sum\n"),
                "the wrong function was selected"
            );
            Ok(Completion {
                summary: "Use the arithmetic sum with wrapping multiplication.".into(),
                diff: format!("diff --git a/src/lib.rs b/src/lib.rs\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1,2 +1,2 @@\n-{ORIGINAL}\n+{REPLACEMENT}\n #[test] fn small() {{ assert_eq!(sum(2), 1); }}\n"),
            })
        }
    }
}

async fn git(root: &Path, args: &[&str]) -> String {
    let output = noctum::process::run(root, "git", args, &[], Duration::from_secs(15)).await;
    assert!(output.success, "{}", output.combined());
    output.stdout.trim().into()
}

struct StopAfterOptimizationCheck {
    host: RuntimeHost,
    stop: Arc<AtomicBool>,
    armed: AtomicBool,
}

impl noctum::ports::HostCheck for StopAfterOptimizationCheck {
    async fn run(
        &self,
        root: &Path,
        config: &noctum::repo_config::RepoConfig,
        package: &str,
    ) -> anyhow::Result<noctum::ports::CheckOutput> {
        let check = self.host.run(root, config, package).await?;
        if check.success
            && std::fs::read_to_string(root.join("src/lib.rs"))?.contains(REPLACEMENT)
            && self.armed.swap(false, Ordering::SeqCst)
        {
            self.stop.store(true, Ordering::SeqCst);
        }
        Ok(check)
    }
}

#[tokio::test]
#[ignore = "requires the container worker; uses fixed model responses"]
async fn campaign_accepts_a_workload_then_a_measured_optimization() {
    campaign_fixture(false).await;
}

#[tokio::test]
#[ignore = "requires the container worker; checks stop and resume"]
async fn campaign_resumes_a_saved_proposal_with_new_checks() {
    campaign_fixture(true).await;
}

async fn campaign_fixture(resume: bool) {
    let data = std::path::PathBuf::from(std::env::var_os("NOCTUM_TEST_RUNTIME_DATA").unwrap())
        .canonicalize()
        .unwrap();
    noctum::runtime::prepare_image(&data).await.unwrap();
    std::fs::create_dir_all(data.join("worktrees")).unwrap();
    let sandbox = tempfile::tempdir_in(data.join("worktrees")).unwrap();
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("repository");
    std::fs::create_dir_all(root.join("src")).unwrap();
    let root = root.canonicalize().unwrap();
    std::fs::write(
        root.join("Cargo.toml"),
        "[package]\nname='auto-fixture'\nversion='0.1.0'\nedition='2021'\n",
    )
    .unwrap();
    std::fs::write(root.join(".gitignore"), "/target/\n").unwrap();
    std::fs::write(root.join("noctum.toml"), "tests=['small']\n").unwrap();
    std::fs::write(
        root.join("src/lib.rs"),
        format!("{ORIGINAL}\n#[test] fn small() {{ assert_eq!(sum(2), 1); }}\n"),
    )
    .unwrap();
    git(&root, &["init", "-q"]).await;
    git(&root, &["config", "user.name", "Test"]).await;
    git(&root, &["config", "user.email", "test@localhost"]).await;
    git(&root, &["add", "."]).await;
    git(&root, &["commit", "-qm", "Add fixture"]).await;
    let head = noctum::worktree::head_sha(&root).await.unwrap();
    let db = Database::new(&temp.path().join("results.db"))
        .await
        .unwrap();
    db.run_migrations().await.unwrap();
    let id = db
        .add_repository(root.to_str().unwrap(), "auto fixture")
        .await
        .unwrap();
    let repo = db.get_repository(id).await.unwrap().unwrap();
    let mut config = Config {
        data_dir: Some(sandbox.path().into()),
        ..Default::default()
    };
    config.optimization.selection = noctum::optimization::Selection::Sweep;
    config.gate.max_candidates = 1;
    config.gate.max_tests = 1;
    config.guest.memory_mb = 512;
    let session = ContainerSession::start(&data, std::slice::from_ref(&root))
        .await
        .unwrap();
    let execution = Execution::Container(session.clone());
    let calls = Arc::new(AtomicUsize::new(0));
    let workload_count = if resume { 1 } else { 5 };
    let stop = Arc::new(AtomicBool::new(false));
    let night = Night::new(
        db,
        config,
        RuntimeMeasurer::Container(session.clone()),
        FixedModel(calls.clone(), workload_count),
        StopAfterOptimizationCheck {
            host: RuntimeHost(execution.clone()),
            stop: stop.clone(),
            armed: AtomicBool::new(resume),
        },
    )
    .with_execution(execution);
    let options = RunOptions::manual(stop.clone());
    let output = sandbox.path().join("campaign");
    std::fs::create_dir(&output).unwrap();
    let mut report = CampaignReport::new(root.clone(), head.clone(), Duration::from_secs(600));
    let result = tokio::time::timeout(
        Duration::from_secs(600),
        campaign::run(&night, &repo, &options, &output, &mut report),
    )
    .await;
    result.unwrap().unwrap();
    if resume {
        assert_eq!(report.status, "stopped");
        let interrupted: Vec<_> = report
            .passes
            .iter()
            .flat_map(|pass| &pass.trials)
            .filter(|trial| trial.status == "incomplete")
            .collect();
        assert_eq!(interrupted.len(), 1);
        assert!(interrupted[0]
            .unified_diff
            .as_ref()
            .unwrap()
            .contains(REPLACEMENT));
        assert!(interrupted[0]
            .tool_output
            .as_ref()
            .is_some_and(|output| output.contains("test result:")));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        stop.store(false, Ordering::SeqCst);
        let resumed_output = sandbox.path().join("resumed");
        std::fs::create_dir(&resumed_output).unwrap();
        let mut resumed = CampaignReport::new(root.clone(), head.clone(), Duration::from_secs(600));
        let history = night.db.clone();
        let stop_after_accept = stop.clone();
        let repo_id = repo.id;
        let first_run = history.latest_run(repo_id).await.unwrap().unwrap().id;
        let monitor = tokio::spawn(async move {
            loop {
                if let Some(latest) = history.latest_run(repo_id).await.unwrap() {
                    for run in first_run..=latest.id {
                        if history.accepted_delta(run).await.unwrap() > 0 {
                            stop_after_accept.store(true, Ordering::SeqCst);
                            return;
                        }
                    }
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        });
        let result = tokio::time::timeout(
            Duration::from_secs(600),
            campaign::run(&night, &repo, &options, &resumed_output, &mut resumed),
        )
        .await;
        monitor.abort();
        result.unwrap().unwrap();
        assert!(resumed.workloads.is_empty(), "{resumed:?}");
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert!(resumed
            .passes
            .iter()
            .flat_map(|pass| &pass.trials)
            .any(|trial| trial.status == "accepted"));
        report.passes.extend(resumed.passes);
        report.status = resumed.status;
    }
    session.stop().await.unwrap();
    assert_eq!(report.status, if resume { "stopped" } else { "exhausted" });
    assert!(!report.passes[0].measurement_only);
    assert!(report.passes[0].trials.is_empty());
    let first_optimization = report
        .passes
        .iter()
        .find(|pass| !pass.trials.is_empty())
        .unwrap_or_else(|| panic!("{report:?}"));
    assert!(report.workloads[0].run_id.unwrap() < first_optimization.run_id);
    let optimization_baselines = night
        .db
        .baselines_for_run(first_optimization.run_id)
        .await
        .unwrap();
    assert_eq!(optimization_baselines.len(), workload_count + 1);
    assert!(optimization_baselines
        .iter()
        .any(|test| test.test_name == "small"));
    for index in 0..workload_count {
        assert!(optimization_baselines
            .iter()
            .any(|test| test.test_name == format!("automatic::fixed_sum_{index}")));
    }

    assert!(report
        .passes
        .iter()
        .filter(|pass| pass.measurement_only)
        .all(|pass| pass.trials.is_empty()));
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(report.workloads.len(), 1, "{:?}", report.workloads);
    let draft_baselines = night
        .db
        .baselines_for_run(report.workloads[0].run_id.unwrap())
        .await
        .unwrap();
    assert_eq!(draft_baselines.len(), workload_count);
    assert!(
        draft_baselines
            .iter()
            .all(|baseline| baseline.status == "measured"),
        "{draft_baselines:?}"
    );
    assert_eq!(
        report.workloads[0].status, "accepted",
        "{:?}",
        report.workloads
    );
    assert!(
        report
            .passes
            .iter()
            .flat_map(|pass| &pass.trials)
            .any(|trial| trial.status == "accepted"),
        "{report:?}"
    );
    let accepted = report
        .passes
        .iter()
        .flat_map(|pass| &pass.trials)
        .find(|trial| trial.status == "accepted")
        .unwrap();
    assert!(accepted.tool_output.as_ref().unwrap().contains(&format!(
        "Other stable workloads checked: {workload_count} of {workload_count}."
    )));
    assert_eq!(noctum::worktree::head_sha(&root).await.unwrap(), head);
    assert!(git(&root, &["status", "--porcelain"]).await.is_empty());
    assert!(git(&root, &["show", "noctum/perf:src/lib.rs"])
        .await
        .contains(REPLACEMENT));
    assert!(git(&root, &["show", "noctum/perf:noctum.toml"])
        .await
        .contains("automatic::fixed_sum"));
    assert!(!git(&root, &["show", "noctum/perf:Cargo.toml"])
        .await
        .contains("noctum-fence"));
    println!("Accepted workload and optimization: {report:?}");
}

struct RejectCoverage {
    stop: Arc<AtomicBool>,
    workloads: AtomicUsize,
    repairs: AtomicUsize,
    optimizations: AtomicUsize,
    context_line: String,
}

impl Inferencer for RejectCoverage {
    async fn complete(
        &self,
        messages: &[ChatMessage],
        _: &AtomicBool,
        _output: &std::path::Path,
    ) -> anyhow::Result<Completion> {
        if messages[0].content.contains("Create Rust workload tests") {
            if messages[1].content.contains("Failed draft:") {
                self.repairs.fetch_add(1, Ordering::SeqCst);
            } else {
                let index = self.workloads.fetch_add(1, Ordering::SeqCst);
                if index == 3 {
                    self.stop.store(true, Ordering::SeqCst);
                    anyhow::ensure!(
                        self.optimizations.load(Ordering::SeqCst) == 1,
                        "optimization must run before the fourth workload attempt"
                    );
                    anyhow::bail!("Stop after the optimization check.");
                }
                anyhow::ensure!(index < 3, "too many workload requests");
            }
            Ok(Completion {
                summary: "Reject this draft because it does not call the selected function.".into(),
                diff: "#[cfg(test)] mod rejected { #[test] fn wrong() { assert!(true); } }".into(),
            })
        } else {
            anyhow::ensure!(
                self.workloads.load(Ordering::SeqCst) == 0,
                "optimize the measured function before requesting workloads"
            );
            anyhow::ensure!(
                self.optimizations.fetch_add(1, Ordering::SeqCst) == 0,
                "only one optimization request is expected"
            );
            anyhow::ensure!(
                messages[1].content.contains("Hot function: sum\n"),
                "the measured function must be selected"
            );
            Ok(Completion {
                summary: "Use the arithmetic sum.".into(),
                diff: format!("diff --git a/src/lib.rs b/src/lib.rs\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1,2 +1,2 @@\n-{}\n+{}\n {}\n", ORIGINAL, REPLACEMENT, self.context_line),
            })
        }
    }
}

#[tokio::test]
#[ignore = "requires the container worker; uses fixed model responses"]
async fn rejected_workloads_do_not_prevent_optimization_of_covered_code() {
    let data = std::path::PathBuf::from(std::env::var_os("NOCTUM_TEST_RUNTIME_DATA").unwrap())
        .canonicalize()
        .unwrap();
    noctum::runtime::prepare_image(&data).await.unwrap();
    std::fs::create_dir_all(data.join("worktrees")).unwrap();
    let sandbox = tempfile::tempdir_in(data.join("worktrees")).unwrap();
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("repository");
    std::fs::create_dir_all(root.join("src")).unwrap();
    let root = root.canonicalize().unwrap();
    std::fs::write(
        root.join("Cargo.toml"),
        "[package]\nname='bounded-fixture'\nversion='0.1.0'\nedition='2021'\n",
    )
    .unwrap();
    std::fs::write(root.join(".gitignore"), "/target/\n").unwrap();
    std::fs::write(root.join("noctum.toml"), "tests=['covered']\n").unwrap();
    let covered = "#[test] fn covered() { for _ in 0..4 { assert_eq!(sum(std::hint::black_box(10_000)), 49_995_000); } }";
    let mut source = format!("{ORIGINAL}\n{covered}\n");
    for name in ["gap_a", "gap_b", "gap_c", "gap_d"] {
        source.push_str(&format!("pub fn {name}(n: u64) -> u64 {{ let mut total = 0; for i in 0..n {{ total = std::hint::black_box(total + i); }} total }}\n"));
    }
    std::fs::write(root.join("src/lib.rs"), source).unwrap();
    git(&root, &["init", "-q"]).await;
    git(&root, &["config", "user.name", "Test"]).await;
    git(&root, &["config", "user.email", "test@localhost"]).await;
    git(&root, &["add", "."]).await;
    git(&root, &["commit", "-qm", "Add fixture"]).await;
    let head = noctum::worktree::head_sha(&root).await.unwrap();
    let db = Database::new(&temp.path().join("results.db"))
        .await
        .unwrap();
    db.run_migrations().await.unwrap();
    let id = db
        .add_repository(root.to_str().unwrap(), "bounded fixture")
        .await
        .unwrap();
    let repo = db.get_repository(id).await.unwrap().unwrap();
    let mut config = Config {
        data_dir: Some(sandbox.path().into()),
        ..Default::default()
    };
    config.optimization.selection = noctum::optimization::Selection::Sweep;
    config.gate.max_candidates = 1;
    config.guest.memory_mb = 512;
    let session = ContainerSession::start(&data, std::slice::from_ref(&root))
        .await
        .unwrap();
    let execution = Execution::Container(session.clone());
    let stop = Arc::new(AtomicBool::new(false));
    let night = Night::new(
        db,
        config,
        RuntimeMeasurer::Container(session.clone()),
        RejectCoverage {
            stop: stop.clone(),
            workloads: AtomicUsize::new(0),
            repairs: AtomicUsize::new(0),
            optimizations: AtomicUsize::new(0),
            context_line: covered.into(),
        },
        RuntimeHost(execution.clone()),
    )
    .with_execution(execution);
    let options = RunOptions::manual(stop);
    let output = sandbox.path().join("campaign");
    std::fs::create_dir(&output).unwrap();
    let mut report = CampaignReport::new(root.clone(), head.clone(), Duration::from_secs(500));
    let result = tokio::time::timeout(
        Duration::from_secs(500),
        campaign::run(&night, &repo, &options, &output, &mut report),
    )
    .await;
    session.stop().await.unwrap();
    result.unwrap().unwrap();
    assert_eq!(night.inferencer.workloads.load(Ordering::SeqCst), 4);
    assert_eq!(night.inferencer.repairs.load(Ordering::SeqCst), 3);
    assert_eq!(
        night.inferencer.optimizations.load(Ordering::SeqCst),
        1,
        "{report:?}"
    );
    assert!(report.workloads[..3]
        .iter()
        .all(|workload| workload.status == "rejected"));
    assert!(
        report
            .passes
            .iter()
            .flat_map(|pass| &pass.trials)
            .any(|trial| trial.status == "accepted"),
        "{report:?}"
    );
    assert_eq!(noctum::worktree::head_sha(&root).await.unwrap(), head);
    assert!(git(&root, &["status", "--porcelain"]).await.is_empty());
}
