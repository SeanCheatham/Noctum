use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};

use noctum::coverage::{CoverageReport, CoverageState};
use noctum::ports::{ChatMessage, Completion, Inferencer, Measurement};

const SOURCE: &str = "pub fn work(xs: &[u8]) -> usize { xs.len() }\npub fn unused() {}\n";
const ADDED: &str = "#[cfg(test)]\nmod noctum_workloads {\n    use super::*;\n    #[test]\n    fn work_empty() {\n        assert_eq!(work(std::hint::black_box(&[])), 0);\n    }\n}\n";

#[test]
fn large_workload_prompt_keeps_the_target_and_full_result_check() {
    let source = format!("{}\n{}", SOURCE, "// context\n".repeat(2000));
    let messages = noctum::workload::messages("src/lib.rs", "work", &source, "Keep input fixed.");
    assert!(messages[0].content.contains("compare the complete result"));
    assert!(messages[1]
        .content
        .contains("pub fn work(xs: &[u8]) -> usize { xs.len() }"));
    assert!(messages[1].content.contains("Keep input fixed."));
    assert!(!messages[1].content.contains("pub fn unused"));
    assert!(messages[1].context[0].contains(&source));
}

#[test]
fn large_prompt_keeps_imports_module_names_and_fixture_code() {
    let source = format!("use crate::model::Input;\n{}\n#[cfg(test)] mod existing {{ fn fixture() -> Input {{ Input::new() }} }}\n{}",
        SOURCE, "// context\n".repeat(2000));
    let messages = noctum::workload::messages("src/lib.rs", "work", &source, "Keep input fixed.");
    let required = &messages[1].content;
    assert!(required.contains("use crate::model::Input;"));
    assert!(required.contains("Existing module names: existing"));
    assert!(required.contains("fn fixture() -> Input { Input::new() }"));
}

#[test]
fn draft_cannot_select_a_test_module_helper() {
    let source = "#[cfg(test)] mod helpers { fn work(xs: &[u8]) -> usize { xs.len() } }\n";
    let diff = noctum::workload::append_patch("src/lib.rs", source, ADDED).unwrap();
    assert!(
        noctum::workload::check_draft("src/lib.rs", "helpers::work", source, &diff)
            .unwrap_err()
            .to_string()
            .contains("production function")
    );
}

#[test]
fn boundary_cases_follow_selected_function_syntax() {
    use noctum::workload::BoundaryCases;
    assert_eq!(
        BoundaryCases::for_function(
            include_str!("../experiments/workload-model/fixtures/utf8.rs"),
            "tail_str"
        ),
        BoundaryCases {
            unicode_byte_limits: true,
            numeric_records: false
        }
    );
    assert_eq!(
        BoundaryCases::for_function(
            include_str!("../experiments/workload-model/fixtures/profile.rs"),
            "parse_dump"
        ),
        BoundaryCases {
            unicode_byte_limits: false,
            numeric_records: true
        }
    );
    let source = r#"
        fn selected(text: &str) {
            // text.is_char_boundary(1); field.parse::<u64>();
            let _ = "split_whitespace is_char_boundary parse::<u64>";
            fn unused(text: &str) { text.is_char_boundary(1); }
        }
        fn other(text: &str) { text.is_char_boundary(1); }
        fn words(text: &str) {
            for word in text.split_whitespace() { word.parse::<String>(); }
        }
    "#;
    assert_eq!(
        BoundaryCases::for_function(source, "selected"),
        BoundaryCases::default()
    );
    assert_eq!(
        BoundaryCases::for_function(source, "words"),
        BoundaryCases::default()
    );
    assert_eq!(
        BoundaryCases::for_function(source, "missing"),
        BoundaryCases::default()
    );
}

fn repository(root: &Path) {
    assert!(Command::new("git")
        .args(["init", "-q"])
        .current_dir(root)
        .status()
        .unwrap()
        .success());
    std::fs::create_dir(root.join("src")).unwrap();
    std::fs::write(root.join("src/lib.rs"), SOURCE).unwrap();
}

fn patch(added: &str) -> String {
    format!(
        "diff --git a/src/lib.rs b/src/lib.rs\n--- a/src/lib.rs\n+++ b/src/lib.rs\n@@ -1,2 +1,{} @@\n{}{}",
        2 + added.lines().count(),
        SOURCE.lines().map(|l| format!(" {l}\n")).collect::<String>(),
        added.lines().map(|l| format!("+{l}\n")).collect::<String>(),
    )
}

struct Model {
    calls: AtomicBool,
}

impl Inferencer for Model {
    async fn complete(
        &self,
        messages: &[ChatMessage],
        _: &AtomicBool,
        _output: &std::path::Path,
    ) -> anyhow::Result<Completion> {
        self.calls.store(true, Ordering::SeqCst);
        assert!(messages[1].content.contains(SOURCE));
        assert!(messages[1].content.contains("An empty input returns zero."));
        Ok(Completion {
            summary: "Check an empty input. The user supplied the expected result.".into(),
            diff: ADDED.into(),
        })
    }
}

#[tokio::test]
async fn draft_keeps_source_and_requires_review() {
    let temp = tempfile::tempdir().unwrap();
    let output = tempfile::tempdir().unwrap();
    repository(temp.path());
    let model = Model {
        calls: AtomicBool::new(false),
    };
    let before = noctum::coverage::source_hash(temp.path()).await.unwrap();
    let draft = output.path().join("draft");
    noctum::workload::create(
        temp.path(),
        "src/lib.rs",
        "work",
        "An empty input returns zero.",
        &draft,
        &model,
        &AtomicBool::new(false),
    )
    .await
    .unwrap();
    assert!(model.calls.load(Ordering::SeqCst));
    assert_eq!(
        before,
        noctum::coverage::source_hash(temp.path()).await.unwrap()
    );
    assert_eq!(
        std::fs::read_to_string(draft.join("workload.patch")).unwrap(),
        noctum::workload::append_patch("src/lib.rs", SOURCE, ADDED).unwrap()
    );
    let notes = std::fs::read_to_string(draft.join("review.txt")).unwrap();
    assert!(notes.contains("has not been built or measured"));
    assert!(notes.contains("work_empty"));
    assert!(notes.contains("Case checklist"));
    assert!(noctum::workload::create(
        temp.path(),
        "src/lib.rs",
        "work",
        "",
        &draft,
        &model,
        &AtomicBool::new(false)
    )
    .await
    .is_err());
}

#[test]
fn draft_rejects_existing_code_changes_and_unsupported_tests() {
    assert_eq!(
        noctum::workload::check_draft("src/lib.rs", "work", SOURCE, &patch(ADDED)).unwrap(),
        vec!["work_empty"]
    );
    let changed = patch(ADDED).replace(
        " pub fn unused() {}",
        "-pub fn unused() {}\n+pub fn unused() { panic!(); }",
    );
    assert!(noctum::workload::check_draft("src/lib.rs", "work", SOURCE, &changed).is_err());
    for added in [
        ADDED.replace("#[cfg(test)]", "#[cfg(any())]"),
        ADDED.replace("#[test]", "#[test]\n#[ignore]"),
        ADDED.replace(
            "assert_eq!(work(std::hint::black_box(&[])), 0);",
            "unsafe { work(&[]); }",
        ),
        ADDED.replace("work(std::hint", "other(std::hint"),
        "pub fn replacement() {}\n".into(),
    ] {
        assert!(
            noctum::workload::check_draft("src/lib.rs", "work", SOURCE, &patch(&added)).is_err(),
            "{added}"
        );
    }
    assert!(noctum::workload::check_draft(
        "src/lib.rs",
        "work",
        SOURCE,
        &format!("old mode 100644\nnew mode 100755\n{}", patch(ADDED))
    )
    .is_err());
}

#[tokio::test]
async fn constructed_patches_apply_with_and_without_a_final_newline() {
    for source in [SOURCE.to_string(), SOURCE.trim_end().to_string()] {
        let temp = tempfile::tempdir().unwrap();
        repository(temp.path());
        std::fs::write(temp.path().join("src/lib.rs"), &source).unwrap();
        let diff = noctum::workload::append_patch("src/lib.rs", &source, ADDED).unwrap();
        noctum::workload::check_draft("src/lib.rs", "work", &source, &diff).unwrap();
        noctum::worktree::apply(temp.path(), &diff, false)
            .await
            .unwrap();
        let patched = std::fs::read_to_string(temp.path().join("src/lib.rs")).unwrap();
        assert!(patched.starts_with(&source));
        assert!(patched.ends_with(ADDED));
    }
}

#[tokio::test]
async fn protected_functions_do_not_request_the_model() {
    let temp = tempfile::tempdir().unwrap();
    let output = tempfile::tempdir().unwrap();
    repository(temp.path());
    std::fs::write(
        temp.path().join("noctum.toml"),
        "protected_paths = ['src/**']\n",
    )
    .unwrap();
    let model = Model {
        calls: AtomicBool::new(false),
    };
    assert!(noctum::workload::create(
        temp.path(),
        "src/lib.rs",
        "work",
        "",
        &output.path().join("draft"),
        &model,
        &AtomicBool::new(false)
    )
    .await
    .is_err());
    assert!(!model.calls.load(Ordering::SeqCst));
}

fn measurement(total: u64) -> Measurement {
    Measurement {
        total,
        memory: None,
        stdout: Vec::new(),
        stderr: Vec::new(),
        exit_code: 0,
        wall_ms: 1,
        dump: noctum::profile::ProfileDump {
            total,
            blocks: vec![(0x100, 5)],
            error: None,
        },
        map_start: 0x100,
        map_end: 0x200,
        load_bias: 0,
        serial_log: String::new(),
    }
}

#[tokio::test]
async fn coverage_uses_all_mapped_functions_and_keeps_each_workload_result() {
    let temp = tempfile::tempdir().unwrap();
    repository(temp.path());
    let mut report = CoverageReport::new(temp.path(), noctum::MUSL_TARGET, "test-profile", 10_000)
        .await
        .unwrap();
    let mut functions = noctum::analysis::inventory(temp.path(), &[]).await.unwrap();
    report.apply(&mut functions);
    assert_eq!(functions[0].coverage, CoverageState::Unknown);
    let spans = noctum::analysis::collect_spans(temp.path()).await.unwrap();
    let located = [(
        0x100,
        noctum::profile::LineHit {
            file: "src/lib.rs".into(),
            line: 1,
        },
    )]
    .into_iter()
    .collect();
    for (total, stable, state) in [
        (20_000, false, CoverageState::UnstableMeasurement),
        (100, true, CoverageState::InsufficientWork),
        (20_000, true, CoverageState::Ready),
    ] {
        report.record(
            temp.path(),
            &spans,
            &located,
            &measurement(total),
            "lib",
            "test",
            stable,
        );
        report.apply(&mut functions);
        assert_eq!(functions[0].coverage, state);
        assert_eq!(functions[1].coverage, CoverageState::NoMeasuredExecution);
    }
    assert_eq!(functions[0].workloads.len(), 3);
    assert_eq!(functions[0].workloads[2].function_instructions, 5);
}

#[tokio::test]
async fn analyze_reads_saved_coverage_and_rejects_changed_inputs() {
    let temp = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    repository(temp.path());
    let root = temp.path().canonicalize().unwrap();
    let results = data.path().join("results.db");
    let config = data.path().join("config.toml");
    std::fs::write(
        &config,
        format!("data_dir = {:?}\n", data.path().join("unused")),
    )
    .unwrap();
    let db = noctum::db::Database::new(&results).await.unwrap();
    db.run_migrations().await.unwrap();
    let repo = db
        .add_repository(root.to_str().unwrap(), "test")
        .await
        .unwrap();
    let run = db.insert_run(repo, "test", None, "ok", None).await.unwrap();
    let mut report = CoverageReport::new(&root, noctum::MUSL_TARGET, "test-profile", 10_000)
        .await
        .unwrap();
    let spans = noctum::analysis::collect_spans(&root).await.unwrap();
    let located = [(
        0x100,
        noctum::profile::LineHit {
            file: "src/lib.rs".into(),
            line: 1,
        },
    )]
    .into_iter()
    .collect();
    report.record(
        &root,
        &spans,
        &located,
        &measurement(20_000),
        "lib",
        "test",
        true,
    );
    db.save_coverage(run, &report).await.unwrap();
    let analyze = || {
        let result = Command::new(env!("CARGO_BIN_EXE_noctum"))
            .arg("--config")
            .arg(&config)
            .args(["analyze", "--repo"])
            .arg(&root)
            .arg("--results")
            .arg(&results)
            .arg("--json")
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        serde_json::from_slice::<serde_json::Value>(&result.stdout).unwrap()
    };
    assert_eq!(analyze()[0]["coverage"], "ready");
    assert!(!data.path().join("unused").exists());
    std::fs::write(root.join("fixture.txt"), "new workload input").unwrap();
    assert_eq!(analyze()[0]["coverage"], "unknown");
}

#[test]
fn workload_uses_the_shared_run_lock_before_model_setup() {
    let temp = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    repository(temp.path());
    let runtime = data.path().join("runtime");
    std::fs::create_dir(&runtime).unwrap();
    let lease = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(runtime.join("pass.lock"))
        .unwrap();
    lease.try_lock().unwrap();
    let config = data.path().join("config.toml");
    std::fs::write(&config, format!("data_dir = {:?}\n", data.path())).unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_noctum"))
        .arg("--config")
        .arg(config)
        .args(["workload", "--repo"])
        .arg(temp.path())
        .args(["--file", "src/lib.rs", "--function", "work", "--output"])
        .arg(data.path().join("draft"))
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("already active"));
    assert!(!data.path().join("models").exists());
}
