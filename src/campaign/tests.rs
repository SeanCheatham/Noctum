use super::*;
use crate::coverage::{FunctionCoverage, WorkloadEvidence};
use crate::ports::{ChatMessage, CheckOutput, Completion, MeasureRequest, Measurement};
use std::sync::atomic::{AtomicBool, AtomicUsize};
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
    coverage.functions[0].workloads[0].instructions = 500;
    let error = validate_evidence(
        std::slice::from_ref(&baseline),
        &coverage,
        &selected,
        &tests,
    )
    .unwrap_err();
    let failure = error.downcast_ref::<SmallWorkload>().unwrap();
    assert_eq!((failure.instructions, failure.minimum), (500, 10_000));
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
    let legacy: CampaignReport =
        serde_json::from_slice(&std::fs::read(root.path().join("report.json")).unwrap()).unwrap();
    assert!(legacy.phase_millis.is_empty());
    assert!(legacy.model_usage.is_none());
    report.phase_millis.insert("building".into(), 1500);
    report.model_usage = Some(ModelUsage {
        requests: 2,
        failed_requests: 1,
        requests_with_token_counts: 1,
        input_tokens: 25,
        output_tokens: 10,
        ..Default::default()
    });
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
    assert!(text.contains("building: 1.5 s"));
    assert!(text.contains("Model requests: 2 (1 failed or stopped)"));
    assert!(text.contains("Requests with token counts: 1 (25 input tokens, 10 output tokens)"));
    assert_eq!(saved["model_usage"]["failed_requests"], 1);
}

#[test]
fn workload_selection_addresses_coverage_gaps_before_ready_functions() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("src")).unwrap();
    std::fs::write(root.path().join("src/lib.rs"), "fn work() {}\n").unwrap();
    let editable = HashSet::from([root.path().join("src/lib.rs").canonicalize().unwrap()]);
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
        let selected = workload_candidates(root.path(), vec![ready, gap], &editable)
            .next()
            .unwrap();
        assert_eq!(selected.function, "work");
        assert_eq!(selected.coverage, state);
    }
    let mut ready = function();
    ready.coverage = CoverageState::Ready;
    assert!(workload_candidates(root.path(), vec![ready], &editable)
        .next()
        .is_none());

    let mut protected = function();
    protected.protected = true;
    let mut test = function();
    test.analysis.is_test = true;
    assert!(
        workload_candidates(root.path(), vec![protected, test], &editable)
            .next()
            .is_none()
    );
}

async fn git(root: &Path, args: &[&str]) -> String {
    let output = crate::process::run(root, "git", args, &[], Duration::from_secs(15)).await;
    assert!(output.success, "{}", output.combined());
    output.stdout.trim().into()
}

struct DraftModel(Arc<AtomicUsize>);
impl Inferencer for DraftModel {
    async fn complete(
        &self,
        messages: &[ChatMessage],
        _: &AtomicBool,
        _output: &std::path::Path,
    ) -> Result<Completion> {
        let call = self.0.fetch_add(1, Ordering::SeqCst);
        assert!(call < 2);
        if call == 1 {
            assert!(messages[1].content.contains("test failed"));
            assert!(messages[1].content.contains("Failed draft:"));
            assert!(messages[1].content.contains("Do not weaken the tests"));
        }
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
    let requests = Arc::new(AtomicUsize::new(0));
    let night = Night::new(
        db,
        config,
        NoMeasure,
        DraftModel(requests.clone()),
        FailedCheck,
    )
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
    assert_eq!(requests.load(Ordering::SeqCst), 2);
    assert!(output.join("added.rs").exists());
    assert!(output.join("repair/added.rs").exists());
    assert_eq!(
        std::fs::read_to_string(output.join("repair/check.txt")).unwrap(),
        "test failed"
    );
}

#[test]
fn workload_selection_uses_test_harness_sources_with_custom_module_paths() {
    let root = tempfile::tempdir().unwrap();
    for directory in ["src", "custom", "examples"] {
        std::fs::create_dir(root.path().join(directory)).unwrap();
    }
    std::fs::write(
        root.path().join("src/lib.rs"),
        "#[path = \"../custom/work.rs\"] mod work;\n",
    )
    .unwrap();
    std::fs::write(root.path().join("custom/work.rs"), "fn work() {}\n").unwrap();
    std::fs::write(root.path().join("examples/demo.rs"), "fn main() {}\n").unwrap();
    let target = |kind: &str, source: &str| builder::CargoTarget {
        name: kind.into(),
        kind: kind.into(),
        src_path: root.path().join(source),
        harness: true,
        test_enabled: true,
    };
    let package = builder::ResolvedPackage {
        rust_version: None,
        name: "fixture".into(),
        manifest: root.path().join("Cargo.toml"),
        manifest_dir: root.path().into(),
        workspace_root: root.path().into(),
        targets: vec![
            target("lib", "src/lib.rs"),
            target("example", "examples/demo.rs"),
        ],
        uses_criterion: false,
    };
    let files = editable_workload_files(&package);
    assert!(selector::discover_harness(&root.path().join("src/lib.rs")).is_empty());
    let mut editable = function();
    editable.file = "custom/work.rs".into();
    let mut example = function();
    example.file = "examples/demo.rs".into();
    example.analysis.max_loop_depth = 100;
    let chosen = workload_candidates(root.path(), vec![example, editable], &files)
        .next()
        .unwrap();
    assert_eq!(chosen.file, "custom/work.rs");
}

#[tokio::test]
async fn summary_keeps_accepted_work_after_coverage_and_active_passes() {
    let dir = tempfile::tempdir().unwrap();
    let db = crate::db::Database::new(&dir.path().join("results.db"))
        .await
        .unwrap();
    db.run_migrations().await.unwrap();
    let repo = db
        .add_repository(dir.path().to_str().unwrap(), "fixture")
        .await
        .unwrap();
    let optimization = db.insert_run(repo, "base", None, "ok", None).await.unwrap();
    let candidate = db
        .insert_candidate(
            optimization,
            "test",
            "lib",
            0,
            "work",
            "src/lib.rs",
            1,
            2,
            100,
            1.0,
            "blob",
        )
        .await
        .unwrap();
    for index in 0..6 {
        let trial = db
            .insert_trial(
                candidate,
                if index == 0 { "accepted" } else { "rejected" },
                None,
                Some("Reduce work."),
                Some("patch"),
                Some(100),
                Some(80),
                Some(0.2),
                true,
                true,
                None,
            )
            .await
            .unwrap();
        if index == 0 {
            db.insert_commit(trial, "optimization").await.unwrap();
        }
    }
    let mut report =
        CampaignReport::new(dir.path().into(), "base".into(), Duration::from_secs(7200));
    report.passes.push(OptimizationPass {
        run_id: optimization,
        measurement_only: false,
        status: "ok".into(),
        error: None,
        baselines: Vec::new(),
        trials: db.trials_for_run(optimization).await.unwrap(),
        commits: vec!["optimization".into()],
    });
    for index in 0..3 {
        let run = db
            .insert_run(repo, "workload", None, "ok", None)
            .await
            .unwrap();
        report.workloads.push(WorkloadAttempt {
            file: "src/lib.rs".into(),
            function: "work".into(),
            status: "accepted".into(),
            reason: None,
            commit: Some(format!("workload-{index}")),
            run_id: Some(run),
            tests: Vec::new(),
        });
    }
    let coverage = db
        .insert_run(repo, "latest", None, "ok", None)
        .await
        .unwrap();
    report.passes.push(OptimizationPass {
        run_id: coverage,
        measurement_only: true,
        status: "ok".into(),
        error: None,
        baselines: Vec::new(),
        trials: Vec::new(),
        commits: Vec::new(),
    });
    let output = dir.path().join("campaigns/auto-fixture");
    std::fs::create_dir_all(&output).unwrap();
    report.save(&output).unwrap();
    let text = std::fs::read_to_string(output.join("report.txt")).unwrap();
    assert!(text.contains("Accepted changes: 1\nAccepted workloads: 3\nModel trials: 6\n"));
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(output.join("report.json")).unwrap()).unwrap();
    assert_eq!(saved["summary"]["accepted_changes"], 1);
    let unrelated = dir.path().join("campaigns/unrelated");
    std::fs::create_dir_all(&unrelated).unwrap();
    std::fs::write(
        unrelated.join("report.json"),
        serde_json::json!({"repository": dir.path(), "passes": [{"run_id": -1}]}).to_string(),
    )
    .unwrap();
    let scope = review_scope(&db, dir.path(), dir.path(), coverage)
        .await
        .unwrap();
    assert_eq!(scope.trials.len(), 6);
    assert_eq!(scope.campaign.unwrap().summary().accepted_workloads, 3);
    let active = db
        .insert_run(repo, "active", None, "ok", None)
        .await
        .unwrap();
    register_run(&output, active, true).unwrap();
    let scope = review_scope(&db, dir.path(), dir.path(), active)
        .await
        .unwrap();
    assert_eq!(scope.campaign.unwrap().summary().accepted_changes, 1);
    let manual = db
        .insert_run(repo, "manual", None, "ok", None)
        .await
        .unwrap();
    let scope = review_scope(&db, dir.path(), dir.path(), manual)
        .await
        .unwrap();
    assert!(scope.campaign.is_none());
    assert!(scope.trials.is_empty());
}
