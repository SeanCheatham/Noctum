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
