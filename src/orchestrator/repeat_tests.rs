use super::*;
use std::sync::atomic::AtomicUsize;

struct RepeatedMeasurements {
    calls: AtomicUsize,
    mismatch: Option<usize>,
}

impl Measurer for RepeatedMeasurements {
    async fn measure(&self, _: &MeasureRequest) -> Result<Measurement> {
        let call = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        let total = if self.mismatch == Some(call) {
            1001
        } else {
            1000
        };
        Ok(Measurement {
            total,
            memory: None,
            stdout: b"ok\n".to_vec(),
            stderr: vec![],
            exit_code: 0,
            wall_ms: 0,
            dump: profile::ProfileDump {
                total,
                blocks: vec![],
                error: None,
            },
            map_start: 0,
            map_end: u64::MAX,
            load_bias: 0,
            serial_log: String::new(),
        })
    }
}

struct Unused;
impl Inferencer for Unused {
    async fn complete(
        &self,
        _: &[crate::ports::ChatMessage],
        _: &AtomicBool,
        _: &Path,
    ) -> Result<Completion> {
        bail!("no model request is expected")
    }
}
impl HostCheck for Unused {
    async fn run(&self, _: &Path, _: &RepoConfig, _: &str) -> Result<CheckOutput> {
        bail!("no package check is expected")
    }
}

#[tokio::test]
async fn repeat_count_is_used_and_a_late_disagreement_is_rejected() {
    let root = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let source = root.path().join("test.rs");
    std::fs::write(&source, "#[test]\nfn selected() {}\n").unwrap();
    let test = LinkedTest {
        discovered: selector::discover_harness(&source).remove(0),
        logical: "h".into(),
        executable: root.path().join("unused"),
        working_directory: root.path().into(),
        score_name: "selected".into(),
        guest_args: vec![],
        bench: None,
    };
    let db = Database::new(&data.path().join("perf.db")).await.unwrap();
    for (repeats, mismatch, expected) in [(1, None, 2), (4, None, 4), (4, Some(3), 3)] {
        let mut config = Config {
            data_dir: Some(data.path().into()),
            ..Default::default()
        };
        config.gate.measure_repeats = repeats;
        let night = Night::new(
            db.clone(),
            config,
            RepeatedMeasurements {
                calls: AtomicUsize::new(0),
                mismatch,
            },
            Unused,
            Unused,
        );
        let result = night
            .measure_pair(root.path(), &RepoConfig::default(), &test)
            .await
            .unwrap();
        assert_eq!(night.measurer.calls.load(Ordering::SeqCst), expected);
        if mismatch.is_some() {
            assert!(matches!(result, Pair::Mismatch(_)));
        } else {
            assert!(matches!(result, Pair::Match(_)));
        }
    }
}

#[tokio::test]
async fn complete_measurement_keeps_small_workloads_and_rejects_missing_required_work() {
    let root = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    assert!(
        crate::process::run(
            root.path(),
            "git",
            &["init", "-q"],
            &[],
            Duration::from_secs(10)
        )
        .await
        .success
    );
    let source = root.path().join("test.rs");
    std::fs::write(&source, "#[test] fn original() {}\n#[test] fn added() {}\n").unwrap();
    let tests: Vec<_> = selector::discover_harness(&source)
        .into_iter()
        .map(|test| LinkedTest {
            score_name: test.fn_path.clone(),
            discovered: test,
            logical: "h".into(),
            executable: std::env::current_exe().unwrap(),
            working_directory: root.path().into(),
            guest_args: vec![],
            bench: None,
        })
        .collect();
    let db = Database::new(&data.path().join("perf.db")).await.unwrap();
    db.run_migrations().await.unwrap();
    let repo = db
        .add_repository(root.path().to_str().unwrap(), "fixture")
        .await
        .unwrap();
    let mut config = Config {
        data_dir: Some(data.path().into()),
        ..Default::default()
    };
    config.gate.max_tests = 1;
    config.gate.min_insn_delta = 1000;
    let mut night = Night::new(
        db,
        config,
        RepeatedMeasurements {
            calls: AtomicUsize::new(0),
            mismatch: None,
        },
        Unused,
        Unused,
    );
    let built = BuildSet {
        tests,
        bench_skips: Vec::new(),
    };
    let required = vec!["h::original".into(), "h::added".into()];
    for (all_tests, floor, expected) in [(false, 1000, 1), (true, 1000, 2), (true, 10_000, 2)] {
        night.config.gate.min_insn_delta = floor;
        let run = night
            .db
            .insert_run(repo, "source", None, "ok", None)
            .await
            .unwrap();
        let mut coverage =
            crate::coverage::CoverageReport::new(root.path(), crate::MUSL_TARGET, "test", floor)
                .await
                .unwrap();
        let mut options = RunOptions::manual(Arc::new(AtomicBool::new(false)));
        options.require_all_tests = all_tests;
        let measured = night
            .baseline(
                run,
                root.path(),
                &RepoConfig::default(),
                &built,
                &options,
                &mut coverage,
            )
            .await
            .unwrap();
        assert_eq!(measured.len(), expected);
        assert_eq!(
            require_stable_workloads(&required, &measured).is_ok(),
            all_tests
        );
        if floor > 1000 {
            assert!(measured.iter().all(|test| !test.eligible));
        }
        let missing = vec!["h::removed".into()];
        assert!(require_stable_workloads(&missing, &measured).is_err());
    }
}
