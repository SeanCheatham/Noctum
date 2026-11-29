use super::*;
use crate::optimization::{Goal, MemoryStats, Selection};

struct NoModel;
impl Inferencer for NoModel {
    async fn complete(
        &self,
        _: &[crate::ports::ChatMessage],
        _: &AtomicBool,
        _output: &std::path::Path,
    ) -> Result<Completion> {
        bail!("no model request is expected")
    }
}
struct NoMeasure;
impl Measurer for NoMeasure {
    async fn measure(&self, _: &MeasureRequest) -> Result<Measurement> {
        bail!("no measurement request is expected")
    }
}
struct NoHost;
impl HostCheck for NoHost {
    async fn run(&self, _: &Path, _: &RepoConfig, _: &str) -> Result<CheckOutput> {
        bail!("no package check is expected")
    }
}

#[tokio::test]
async fn memory_acceptance_saves_evidence_and_rejection_restores_source() {
    const ORIGINAL: &str = "pub fn hot(xs: &[u8]) -> Vec<u8> { let temporary = xs.to_vec(); temporary.clone() }\n#[test]\nfn selected() { assert_eq!(hot(&[1, 2]), vec![1, 2]); }\n";
    let root = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    std::fs::create_dir(root.path().join("src")).unwrap();
    std::fs::write(root.path().join("src/lib.rs"), ORIGINAL).unwrap();
    for args in [
        vec!["init", "-q"],
        vec!["add", "."],
        vec![
            "-c",
            "user.name=Test",
            "-c",
            "user.email=test@example.com",
            "commit",
            "-qm",
            "Add test",
        ],
    ] {
        assert!(
            crate::process::run(root.path(), "git", &args, &[], Duration::from_secs(10))
                .await
                .success
        );
    }
    let base = worktree::head_sha(root.path()).await.unwrap();
    let db = Database::new(&data.path().join("perf.db")).await.unwrap();
    db.run_migrations().await.unwrap();
    let repo = db
        .add_repository(root.path().to_str().unwrap(), "fixture")
        .await
        .unwrap();
    let run = db.insert_run(repo, &base, None, "ok", None).await.unwrap();
    let mut config = Config {
        data_dir: Some(data.path().into()),
        ..Default::default()
    };
    config.optimization.goal = Goal::Memory;
    config.optimization.selection = Selection::Sweep;
    let mut night = Night::new(db.clone(), config, NoMeasure, NoModel, NoHost)
        .with_execution(crate::runtime::Execution::Local);
    let hot = selector::function_spans(ORIGINAL).remove(0);
    let mut pick = Pick {
        saved_proposal: false,
        hot: HotFunction {
            name: hot.path,
            file: "src/lib.rs".into(),
            line_start: 1,
            line_end: 1,
            exclusive: 1000,
            share: 0.1,
            source: hot.source,
            is_test: false,
        },
        test_name: "selected".into(),
        harness: "unittests src/lib.rs".into(),
        blob: "blob".into(),
        search_key: "key".into(),
        analysis: analysis::FunctionAnalysis::default(),
        candidate_id: 0,
    };
    pick.analysis = analysis::analyze(&pick.hot.source, 1);
    night
        .store_candidates(run, root.path(), std::slice::from_mut(&mut pick))
        .await
        .unwrap();
    let saved_source = db
        .candidate_source(pick.candidate_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(saved_source, ("blob".into(), ORIGINAL.into()));
    db.set_candidate_blob(pick.candidate_id, "new-blob")
        .await
        .unwrap();
    assert_eq!(
        db.candidate_source(pick.candidate_id)
            .await
            .unwrap()
            .unwrap(),
        saved_source
    );
    let measurement = Measurement {
        memory: Some(MemoryStats {
            allocations: 10,
            allocated_bytes: 1000,
        }),
        total: 20_000,
        stdout: b"ok".to_vec(),
        stderr: Vec::new(),
        exit_code: 0,
        wall_ms: 0,
        dump: profile::ProfileDump {
            total: 20_000,
            blocks: Vec::new(),
            error: None,
        },
        map_start: 0,
        map_end: u64::MAX,
        load_bias: 0,
        serial_log: String::new(),
    };
    let test = ScoredTest {
        baseline: measurement.clone(),
        eligible: true,
        identity: LinkedTest {
            discovered: selector::discover_harness(&root.path().join("src/lib.rs")).remove(0),
            logical: pick.harness.clone(),
            executable: root.path().join("unused"),
            working_directory: root.path().into(),
            score_name: "selected".into(),
            guest_args: Vec::new(),
            bench: None,
        },
    };
    let key = night
        .search_key(
            root.path(),
            &RepoConfig::default(),
            &pick.hot,
            &test,
            &workload_hash(root.path(), std::slice::from_ref(&test)).unwrap(),
            None,
        )
        .unwrap();
    let original_floor = night.config.gate.min_insn_delta;
    night.config.gate.min_insn_delta += 1;
    assert_ne!(
        key,
        night
            .search_key(
                root.path(),
                &RepoConfig::default(),
                &pick.hot,
                &test,
                &workload_hash(root.path(), std::slice::from_ref(&test)).unwrap(),
                None,
            )
            .unwrap()
    );
    night.config.gate.min_insn_delta = original_floor;
    let mut contexts = [
        ScoredTest {
            identity: test.identity.clone(),
            baseline: test.baseline.clone(),
            eligible: true,
        },
        ScoredTest {
            identity: LinkedTest {
                score_name: "other".into(),
                ..test.identity.clone()
            },
            baseline: test.baseline.clone(),
            eligible: false,
        },
    ];
    let full_key = night
        .search_key(
            root.path(),
            &RepoConfig::default(),
            &pick.hot,
            &test,
            &workload_hash(root.path(), &contexts).unwrap(),
            None,
        )
        .unwrap();
    assert_ne!(key, full_key);
    contexts.reverse();
    assert_eq!(
        full_key,
        night
            .search_key(
                root.path(),
                &RepoConfig::default(),
                &pick.hot,
                &test,
                &workload_hash(root.path(), &contexts).unwrap(),
                None,
            )
            .unwrap()
    );
    contexts[0].baseline.total += 1;
    assert_ne!(
        full_key,
        night
            .search_key(
                root.path(),
                &RepoConfig::default(),
                &pick.hot,
                &test,
                &workload_hash(root.path(), &contexts).unwrap(),
                None,
            )
            .unwrap()
    );
    let mut changed_config = RepoConfig::default();
    changed_config.features.push("other".into());
    assert_ne!(
        key,
        night
            .search_key(
                root.path(),
                &changed_config,
                &pick.hot,
                &test,
                &workload_hash(root.path(), std::slice::from_ref(&test)).unwrap(),
                None,
            )
            .unwrap()
    );
    let replacement = ORIGINAL.replace(
        "let temporary = xs.to_vec(); temporary.clone()",
        "xs.to_vec()",
    );
    std::fs::write(root.path().join("src/lib.rs"), &replacement).unwrap();
    let diff = crate::process::run(root.path(), "git", &["diff"], &[], Duration::from_secs(10))
        .await
        .stdout;
    let mut candidate = measurement;
    candidate.memory = Some(MemoryStats {
        allocations: 5,
        allocated_bytes: 500,
    });
    candidate.total = 10_000;
    assert!(matches!(
        night
            .finish_measurement(
                root.path(),
                &RepoConfig::default(),
                &test,
                &pick,
                &base,
                "Remove the copy.",
                &diff,
                Pair::Match(candidate.clone()),
                RegressionFlow::Passed("Other stable workloads checked: 1 of 1.".into())
            )
            .await
            .unwrap(),
        TrialFlow::Accepted
    ));
    let accepted = db.trials_for_run(run).await.unwrap();
    assert_eq!(accepted[0].status, "accepted");
    assert!(accepted[0].tool_output.as_ref().unwrap().contains("1 of 1"));
    assert!(accepted[0]
        .memory_after_json
        .as_ref()
        .unwrap()
        .contains("500"));
    assert!(accepted[0].analysis_json.as_ref().unwrap().contains("copy"));
    assert!(db.commit_for_trial(accepted[0].id).await.unwrap().is_some());
    assert_ne!(worktree::head_sha(root.path()).await.unwrap(), base);
    let current = worktree::head_sha(root.path()).await.unwrap();
    std::fs::write(root.path().join("src/lib.rs"), ORIGINAL).unwrap();
    assert!(matches!(
        night
            .finish_measurement(
                root.path(),
                &RepoConfig::default(),
                &test,
                &pick,
                &current,
                "Reject this change.",
                &diff,
                Pair::Mismatch(Box::new(test.baseline.clone())),
                RegressionFlow::Passed(String::new())
            )
            .await
            .unwrap(),
        TrialFlow::Next
    ));
    assert_eq!(
        std::fs::read_to_string(root.path().join("src/lib.rs")).unwrap(),
        replacement
    );
    assert_eq!(db.trials_for_run(run).await.unwrap()[1].status, "rejected");
    for regression in [
        RegressionFlow::Rejected(
            "Workload regression: h :: other: instruction increase exceeds limit".into(),
        ),
        RegressionFlow::Stop,
    ] {
        std::fs::write(root.path().join("src/lib.rs"), ORIGINAL).unwrap();
        let flow = night
            .finish_measurement(
                root.path(),
                &RepoConfig::default(),
                &test,
                &pick,
                &current,
                "Keep the other workload unchanged.",
                &diff,
                Pair::Match(candidate.clone()),
                regression,
            )
            .await
            .unwrap();
        assert!(matches!(flow, TrialFlow::Next | TrialFlow::Stop));
        assert_eq!(worktree::head_sha(root.path()).await.unwrap(), current);
        assert_eq!(
            std::fs::read_to_string(root.path().join("src/lib.rs")).unwrap(),
            replacement
        );
    }
    let results = db.trials_for_run(run).await.unwrap();
    assert_eq!(results.len(), 3);
    assert!(results[2]
        .reason
        .as_ref()
        .unwrap()
        .contains("Workload regression"));
    assert!(db.commit_for_trial(results[2].id).await.unwrap().is_none());
    let other = ScoredTest {
        identity: LinkedTest {
            score_name: "other".into(),
            ..test.identity.clone()
        },
        baseline: test.baseline.clone(),
        eligible: false,
    };
    let stopped = RunOptions::manual(Arc::new(AtomicBool::new(true)));
    let evidence = data.path().join("guard-check");
    assert!(matches!(
        night
            .guard_workloads(
                &stopped,
                root.path(),
                &RepoConfig::default(),
                std::slice::from_ref(&other),
                &pick,
                &evidence
            )
            .await
            .unwrap(),
        RegressionFlow::Stop
    ));
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(evidence.join("regressions.json")).unwrap()).unwrap();
    assert_eq!(saved["complete"], false);
    assert_eq!(saved["workloads"][0]["status"], "pending");
    let running = RunOptions::manual(Arc::new(AtomicBool::new(false)));
    assert!(matches!(
        night
            .guard_workloads(
                &running,
                root.path(),
                &RepoConfig::default(),
                &[],
                &pick,
                &evidence
            )
            .await
            .unwrap(),
        RegressionFlow::Passed(_)
    ));
    assert!(matches!(
        night
            .guard_workloads(
                &running,
                root.path(),
                &RepoConfig::default(),
                &[other],
                &pick,
                &evidence
            )
            .await
            .unwrap(),
        RegressionFlow::Rejected(_)
    ));
    let saved: serde_json::Value =
        serde_json::from_slice(&std::fs::read(evidence.join("regressions.json")).unwrap()).unwrap();
    assert_eq!(saved["workloads"][0]["status"], "failed");
    assert_eq!(worktree::head_sha(root.path()).await.unwrap(), current);
    night.config.general.author_name.clear();
    std::fs::write(root.path().join("src/lib.rs"), ORIGINAL).unwrap();
    assert!(night
        .finish_measurement(
            root.path(),
            &RepoConfig::default(),
            &test,
            &pick,
            &current,
            "Keep the proposal after a commit failure.",
            &diff,
            Pair::Match(candidate),
            RegressionFlow::Passed("Other workloads passed.".into()),
        )
        .await
        .is_err());
    assert_eq!(db.trials_for_run(run).await.unwrap().len(), 3);
    assert_eq!(worktree::head_sha(root.path()).await.unwrap(), current);
    assert_eq!(
        std::fs::read_to_string(root.path().join("src/lib.rs")).unwrap(),
        replacement
    );
}
