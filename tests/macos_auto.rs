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

struct FixedModel(Arc<AtomicUsize>);
impl Inferencer for FixedModel {
    async fn complete(
        &self,
        messages: &[ChatMessage],
        _: &AtomicBool,
    ) -> anyhow::Result<Completion> {
        let call = self.0.fetch_add(1, Ordering::SeqCst);
        anyhow::ensure!(call < 2, "no further model request is expected");
        if messages[0].content.contains("Create Rust workload tests") {
            Ok(Completion {
                summary: "The sum from zero through 9999 is 49,995,000.".into(),
                diff: "#[cfg(test)] mod automatic { use super::*; #[test] fn fixed_sum() { for _ in 0..4 { let n = std::hint::black_box(10_000); assert_eq!(std::hint::black_box(sum(n)), 49_995_000); } } }".into(),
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

#[tokio::test]
#[ignore = "requires the container worker; uses fixed model responses"]
async fn campaign_accepts_a_workload_then_a_measured_optimization() {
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
    config.guest.memory_mb = 512;
    let session = ContainerSession::start(&data, std::slice::from_ref(&root))
        .await
        .unwrap();
    let execution = Execution::Container(session.clone());
    let calls = Arc::new(AtomicUsize::new(0));
    let night = Night::new(
        db,
        config,
        RuntimeMeasurer::Container(session.clone()),
        FixedModel(calls.clone()),
        RuntimeHost(execution.clone()),
    )
    .with_execution(execution);
    let options = RunOptions::manual(Arc::new(AtomicBool::new(false)));
    let output = sandbox.path().join("campaign");
    std::fs::create_dir(&output).unwrap();
    let mut report = CampaignReport::new(root.clone(), head.clone(), Duration::from_secs(300));
    let result = tokio::time::timeout(
        Duration::from_secs(300),
        campaign::run(&night, &repo, &options, &output, &mut report),
    )
    .await;
    session.stop().await.unwrap();
    result.unwrap().unwrap();
    assert_eq!(report.status, "exhausted");
    assert!(report.passes[0].measurement_only);
    let first_optimization = report
        .passes
        .iter()
        .find(|pass| !pass.measurement_only)
        .unwrap();
    assert!(report.workloads[0].run_id.unwrap() < first_optimization.run_id);
    assert!(report
        .passes
        .iter()
        .filter(|pass| pass.measurement_only)
        .all(|pass| pass.trials.is_empty()));
    assert_eq!(calls.load(Ordering::SeqCst), 2);
    assert_eq!(report.workloads.len(), 1, "{:?}", report.workloads);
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
