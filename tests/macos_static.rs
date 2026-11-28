#![cfg(target_os = "macos")]

use std::path::Path;
use std::time::Duration;

use noctum::ports::HostCheck;
use noctum::repo_config::RepoConfig;
use noctum::runtime::{ContainerSession, Execution, RuntimeHost};

async fn git(root: &Path, args: &[&str]) {
    let result = noctum::process::run(root, "git", args, &[], Duration::from_secs(30)).await;
    assert!(result.success, "{}", result.combined());
}

#[tokio::test]
#[ignore = "requires the container worker and analysis components"]
async fn worker_resolves_feature_types_and_rejects_new_msrv_violations() {
    let data = std::path::PathBuf::from(std::env::var_os("NOCTUM_TEST_RUNTIME_DATA").unwrap())
        .canonicalize()
        .unwrap();
    noctum::runtime::prepare_image(&data).await.unwrap();
    std::fs::create_dir_all(data.join("worktrees")).unwrap();
    let root = tempfile::tempdir_in(data.join("worktrees")).unwrap();
    let root = root.path().canonicalize().unwrap();
    std::fs::create_dir_all(root.join("member/src")).unwrap();
    std::fs::write(
        root.join("Cargo.toml"),
        "[workspace]\nmembers=['member']\nresolver='2'\n[workspace.package]\nrust-version='1.65'\n",
    )
    .unwrap();
    std::fs::write(root.join("member/Cargo.toml"), "[package]\nname='tools-fixture'\nversion='0.1.0'\nedition='2021'\nrust-version.workspace=true\n[features]\nwide=[]\n").unwrap();
    std::fs::write(root.join(".gitignore"), "/target/\n").unwrap();
    let source = "mod model; use model::Record as Input; pub fn value(input: &Input) -> u64 { u64::from(input.value) }\n";
    std::fs::write(root.join("member/src/lib.rs"), source).unwrap();
    std::fs::write(root.join("member/src/model.rs"), "#[cfg(feature=\"wide\")] pub struct Record { pub value: u64 }\n#[cfg(not(feature=\"wide\"))] pub struct Record { pub value: u8 }\n").unwrap();
    git(&root, &["init", "-q"]).await;
    git(&root, &["add", "."]).await;
    git(
        &root,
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
    let repo = RepoConfig {
        package: Some("tools-fixture".into()),
        features: vec!["wide".into()],
        no_default_features: true,
        ..Default::default()
    };
    let session = ContainerSession::start(&data, &[]).await.unwrap();
    let execution = Execution::Container(session.clone());
    let result: anyhow::Result<()> = async {
        let before = noctum::static_tools::prepare(&execution, &root, &repo).await?.unwrap();
        assert_eq!(before.minimum_rust_version.as_deref(), Some("1.65"));
        assert!(before.evidence.is_file());
        let semantic = noctum::semantic::context(&execution, &root, "member/src/lib.rs", "value", &repo).await?.unwrap();
        assert!(semantic.symbols.iter().any(|symbol| symbol.source.contains("pub value: u64")), "{semantic:?}");
        assert!(!semantic.symbols.iter().any(|symbol| symbol.source.contains("pub value: u8")));
        std::fs::write(root.join("member/src/lib.rs"), "mod model; use model::Record as Input; pub fn value(input: &Input) -> u64 { static CELL: std::sync::OnceLock<u64> = std::sync::OnceLock::new(); *CELL.get_or_init(|| u64::from(input.value)) }\n")?;
        let check = RuntimeHost(execution.clone()).run(&root, &repo, "tools-fixture").await?;
        assert!(!check.success, "{}", check.output);
        assert!(check.output.contains("above the minimum Rust version"), "{}", check.output);
        assert!(check.output.contains("Cargo diagnostics:"));
        Ok(())
    }.await;
    session.stop().await.unwrap();
    result.unwrap();
}
