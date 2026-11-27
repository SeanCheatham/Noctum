use super::*;
use crate::coverage::{FunctionCoverage, WorkloadEvidence};
use crate::ports::{ChatMessage, CheckOutput, Completion, MeasureRequest, Measurement};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

#[test]
fn durations_reject_zero_overflow_and_invalid_text() {
    assert_eq!(parse_duration("8h").unwrap(), Duration::from_secs(28_800));
    assert_eq!(parse_duration("30m").unwrap(), Duration::from_secs(1800));
    assert_eq!(parse_duration("60s").unwrap(), Duration::from_secs(60));
    for value in [
        "",
        "0s",
        "8",
        "-1h",
        "1.5h",
        "1💤",
        "18446744073709551615h",
        "8761h",
    ] {
        assert!(parse_duration(value).is_err(), "{value}");
    }
}

fn function() -> FunctionReport {
    FunctionReport {
        file: "src/lib.rs".into(),
        function: "work".into(),
        line_start: 1,
        line_end: 1,
        protected: false,
        analysis: Default::default(),
        coverage: CoverageState::Unknown,
        workloads: Vec::new(),
    }
}

#[tokio::test]
async fn workload_acceptance_needs_every_new_test_and_target_execution() {
    let root = tempfile::tempdir().unwrap();
    git(root.path(), &["init", "-q"]).await;
    let selected = function();
    let name = "unittests src/lib.rs::generated::fixed".to_string();
    let mut coverage = CoverageReport::new(root.path(), crate::MUSL_TARGET, "test", 10_000)
        .await
        .unwrap();
    coverage.functions.push(FunctionCoverage {
        file: selected.file.clone(),
        function: selected.function.clone(),
        workloads: vec![WorkloadEvidence {
            harness: "unittests src/lib.rs".into(),
            test: "generated::fixed".into(),
            state: CoverageState::Ready,
            instructions: 20_000,
            function_instructions: 10_000,
        }],
    });
    let mut baseline = TestBaseline {
        id: 1,
        run_id: 1,
        harness: "unittests src/lib.rs".into(),
        test_name: "generated::fixed".into(),
        status: "measured".into(),
        insn_count: Some(20_000),
        stdout_sha256: None,
        binary_sha256: None,
        wall_ms: None,
        reason: None,
        memory_json: None,
    };
    let tests = vec![name];
    assert!(validate_evidence(
        std::slice::from_ref(&baseline),
        &coverage,
        &selected,
        &tests
    )
    .is_ok());
    for status in ["skipped_nondet", "skipped_fail", "skipped_env"] {
        baseline.status = status.into();
        assert!(validate_evidence(
            std::slice::from_ref(&baseline),
            &coverage,
            &selected,
            &tests
        )
        .is_err());
    }
    baseline.status = "measured".into();
    assert!(validate_evidence(&[], &coverage, &selected, &tests).is_err());
    coverage.functions[0].workloads[0].state = CoverageState::InsufficientWork;
    assert!(validate_evidence(
        std::slice::from_ref(&baseline),
        &coverage,
        &selected,
        &tests
    )
    .is_err());
    coverage.functions[0].workloads[0].state = CoverageState::Ready;
    coverage.functions[0].workloads[0].test = "old_workload".into();
    assert!(validate_evidence(
        std::slice::from_ref(&baseline),
        &coverage,
        &selected,
        &tests
    )
    .is_err());
    coverage.functions[0].workloads[0].test = "generated::fixed".into();
    coverage.functions[0].workloads[0].function_instructions = 0;
    assert!(validate_evidence(
        std::slice::from_ref(&baseline),
        &coverage,
        &selected,
        &tests
    )
    .is_err());
}

#[test]
fn explicit_test_selection_keeps_existing_tests_and_features() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("noctum.toml");
    std::fs::write(
        &path,
        "tests=['original']\nfeatures=['small']\nprotected_paths=['tests/*']\n",
    )
    .unwrap();
    let names = vec!["unittests src/lib.rs::generated::fixed".into()];
    add_test_selection(root.path(), &names).unwrap();
    add_test_selection(root.path(), &names).unwrap();
    let config = RepoConfig::load(root.path()).unwrap();
    assert_eq!(config.tests, vec!["original", names[0].as_str()]);
    assert_eq!(config.features, vec!["small"]);
    assert_eq!(config.protected_paths, vec!["tests/*"]);
    std::fs::write(&path, "tests=[]\n").unwrap();
    add_test_selection(root.path(), &names).unwrap();
    assert!(RepoConfig::load(root.path()).unwrap().tests.is_empty());
}

#[test]
fn morning_report_keeps_commit_order_across_workloads_and_passes() {
    let root = tempfile::tempdir().unwrap();
    let mut report = CampaignReport::new(
        PathBuf::from("repo"),
        "base".into(),
        Duration::from_secs(10),
    );
    report.passes.push(OptimizationPass {
        run_id: 1,
        measurement_only: false,
        status: "ok".into(),
        error: None,
        baselines: Vec::new(),
        trials: Vec::new(),
        commits: vec!["first".into()],
    });
    report.passes.push(OptimizationPass {
        run_id: 3,
        measurement_only: false,
        status: "ok".into(),
        error: None,
        baselines: Vec::new(),
        trials: Vec::new(),
        commits: vec!["third".into(), "fourth".into()],
    });
    report.workloads.push(WorkloadAttempt {
        file: "src/lib.rs".into(),
        function: "work".into(),
        status: "accepted".into(),
        reason: None,
        commit: Some("second".into()),
        run_id: Some(2),
        tests: Vec::new(),
    });
    report.save(root.path()).unwrap();
    report.status = "time_limit".into();
    report.save(root.path()).unwrap();
    let text = std::fs::read_to_string(root.path().join("report.txt")).unwrap();
    let commits: Vec<_> = text
        .lines()
        .filter(|line| line.starts_with("git cherry-pick "))
        .collect();
    assert_eq!(
        commits,
        vec![
            "git cherry-pick first",
            "git cherry-pick second",
            "git cherry-pick third",
            "git cherry-pick fourth"
        ]
    );
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(root.path().join("report.json")).unwrap()).unwrap();
    assert_eq!(saved["status"], "time_limit");
}

#[test]
fn workload_selection_addresses_coverage_gaps_before_ready_functions() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("src")).unwrap();
    std::fs::write(root.path().join("src/lib.rs"), "fn work() {}\n").unwrap();
    for state in [
        CoverageState::Unknown,
        CoverageState::NoMeasuredExecution,
        CoverageState::InsufficientWork,
        CoverageState::UnstableMeasurement,
    ] {
        let mut ready = function();
        ready.function = "ready".into();
        ready.coverage = CoverageState::Ready;
        ready.analysis.max_loop_depth = 100;
        let mut gap = function();
        gap.coverage = state;
        let selected = select_workload(root.path(), vec![ready, gap], &BTreeSet::new()).unwrap();
        assert_eq!(selected.function, "work");
        assert_eq!(selected.coverage, state);
    }
    let mut ready = function();
    ready.coverage = CoverageState::Ready;
    assert!(select_workload(root.path(), vec![ready], &BTreeSet::new()).is_none());
    let attempted = BTreeSet::from([("src/lib.rs".into(), "work".into())]);
    assert!(select_workload(root.path(), vec![function()], &attempted).is_none());
    let mut protected = function();
    protected.protected = true;
    let mut test = function();
    test.analysis.is_test = true;
    assert!(select_workload(root.path(), vec![protected, test], &BTreeSet::new()).is_none());
}

async fn git(root: &Path, args: &[&str]) -> String {
    let output = crate::process::run(root, "git", args, &[], Duration::from_secs(15)).await;
    assert!(output.success, "{}", output.combined());
    output.stdout.trim().into()
}

struct DraftModel;
impl Inferencer for DraftModel {
    async fn complete(&self, _: &[ChatMessage], _: &AtomicBool) -> Result<Completion> {
        Ok(Completion { summary: "Check a fixed input.".into(), diff: "#[cfg(test)] mod generated { use super::*; #[test] fn fixed() { assert_eq!(work(std::hint::black_box(1)), 2); } }".into() })
    }
}
struct NoMeasure;
impl Measurer for NoMeasure {
    async fn measure(&self, _: &MeasureRequest) -> Result<Measurement> {
        bail!("measurement must not run")
    }
}
struct FailedCheck;
impl HostCheck for FailedCheck {
    async fn run(&self, _: &Path, _: &RepoConfig, _: &str) -> Result<CheckOutput> {
        Ok(CheckOutput {
            success: false,
            timed_out: false,
            output: "test failed".into(),
        })
    }
}

#[tokio::test]
async fn failed_workload_check_keeps_source_and_branch_and_removes_the_stage() {
    let root = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("src")).unwrap();
    std::fs::write(
        root.path().join("src/lib.rs"),
        "pub fn work(value: u8) -> u8 { value + 1 }\n",
    )
    .unwrap();
    std::fs::write(
        root.path().join("Cargo.toml"),
        "[package]\nname='auto-fixture'\nversion='0.1.0'\nedition='2021'\n",
    )
    .unwrap();
    std::fs::write(root.path().join("noctum.toml"), "tests=['original']\n").unwrap();
    git(root.path(), &["init", "-q"]).await;
    git(root.path(), &["add", "."]).await;
    git(
        root.path(),
        &[
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@localhost",
            "commit",
            "-qm",
            "Add fixture",
        ],
    )
    .await;
    let head = worktree::head_sha(root.path()).await.unwrap();
    let db = crate::db::Database::new(&data.path().join("results.db"))
        .await
        .unwrap();
    db.run_migrations().await.unwrap();
    let id = db
        .add_repository(root.path().to_str().unwrap(), "fixture")
        .await
        .unwrap();
    let repo = db.get_repository(id).await.unwrap().unwrap();
    let config = crate::config::Config {
        data_dir: Some(data.path().into()),
        ..Default::default()
    };
    let night = Night::new(db, config, NoMeasure, DraftModel, FailedCheck)
        .with_execution(crate::runtime::Execution::Local);
    let options = RunOptions::manual(Arc::new(AtomicBool::new(false)));
    let selected = function();
    let mut attempt = WorkloadAttempt {
        file: selected.file.clone(),
        function: selected.function.clone(),
        status: "rejected".into(),
        reason: None,
        commit: None,
        run_id: None,
        tests: Vec::new(),
    };
    let output = data.path().join("draft");
    let result = add_workload(
        &night,
        &repo,
        &options,
        root.path(),
        &RepoConfig::load(root.path()).unwrap(),
        &selected,
        &output,
        &mut attempt,
    )
    .await;
    let error = result.unwrap_err();
    assert!(
        error.to_string().contains("failed the package test check"),
        "{error:#}"
    );
    assert_eq!(
        std::fs::read_to_string(output.join("check.txt")).unwrap(),
        "test failed"
    );
    assert_eq!(worktree::head_sha(root.path()).await.unwrap(), head);
    assert!(worktree::status_porcelain(root.path())
        .await
        .unwrap()
        .is_empty());
    assert_eq!(
        git(root.path(), &["branch", "--list", "noctum/perf"]).await,
        ""
    );
    assert!(!data
        .path()
        .join(format!("worktrees/auto-{id}-draft"))
        .exists());
    assert!(attempt.commit.is_none());
}
