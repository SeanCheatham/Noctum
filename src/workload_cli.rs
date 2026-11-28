//! Commands for workload coverage and test drafts.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use anyhow::{ensure, Context, Result};
use noctum::analysis::FunctionReport;
use noctum::config::Config;
use noctum::db::Database;

pub async fn coverage(
    config: &Config,
    root: &Path,
    results: Option<&Path>,
    functions: &mut [FunctionReport],
) -> Result<()> {
    let default = config.data_dir().join("perf.db");
    let path = results.unwrap_or(&default);
    if results.is_none() && !path.exists() {
        return Ok(());
    }
    let db = Database::open_read_only(path).await?;
    let Some(repo) = db
        .get_repository_by_path(root.to_str().context("repository path must be UTF-8")?)
        .await?
    else {
        eprintln!("No coverage records for this repository.");
        return Ok(());
    };
    let Some(run) = db.latest_run(repo.id).await? else {
        return Ok(());
    };
    let Some(report) = db.coverage_for_run(run.id).await? else {
        eprintln!("The latest run has no function coverage records. Measure the source again.");
        return Ok(());
    };
    if report.version != 1
        || report.source_hash != noctum::coverage::source_hash(root).await?
        || report.min_instructions != config.gate.min_insn_delta
        || report.target != noctum::MUSL_TARGET
    {
        eprintln!("Coverage records do not match the current source or measurement settings. Measure the source again.");
        return Ok(());
    }
    eprintln!(
        "Coverage from run {}. Target: {}. Counter profile: {}.",
        run.id, report.target, report.measurement_profile
    );
    eprintln!("Coverage applies to mapped execution in the selected workloads. It does not establish complete behavior coverage.");
    report.apply(functions);
    Ok(())
}

pub async fn create(
    config: &Config,
    repo: &Path,
    file: &str,
    function: &str,
    instructions: &str,
    output: &Path,
) -> Result<()> {
    ensure!(!output.exists(), "the draft directory already exists");
    let root = super::devex::repository_root(repo).await?;
    let data = config.data_dir();
    let runtime = data.join("runtime");
    std::fs::create_dir_all(&runtime)?;
    let lease = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(runtime.join("pass.lock"))?;
    lease
        .try_lock()
        .map_err(|_| anyhow::anyhow!("a run or workload request is already active"))?;
    noctum::lockfile::verify_model(&data, config.model.quant)?;
    let inferencer = noctum::model::LlamaManager {
        data_dir: data.clone(),
        quant: config.model.quant,
    };
    let cancel = Arc::new(AtomicBool::new(false));
    let signal_cancel = cancel.clone();
    let signal = tokio::spawn(async move {
        if tokio::signal::ctrl_c().await.is_ok() {
            signal_cancel.store(true, Ordering::SeqCst);
        }
    });
    eprintln!("Create a workload draft for {file}::{function}.");
    let prepared = async {
        noctum::runtime::prepare_image(&data).await?;
        std::fs::create_dir_all(data.join("scratch"))?;
        let stage = tempfile::tempdir_in(data.join("scratch"))?;
        let source = stage.path().join("source");
        noctum::worktree::snapshot(&root, &source).await?;
        let result = async {
            let repo = if source.join("noctum.toml").exists() {
                noctum::repo_config::RepoConfig::load(&source)?
            } else {
                Default::default()
            };
            let session =
                noctum::runtime::ContainerSession::start(&data, std::slice::from_ref(&root))
                    .await?;
            let execution = noctum::runtime::Execution::Container(session.clone());
            let result = async {
                execution.ensure_target(&source).await?;
                let package = noctum::builder::resolve_package_with(
                    &execution,
                    &source,
                    repo.package.as_deref(),
                )
                .await?;
                let mut args: Vec<String> = [
                    "check",
                    "--release",
                    "--message-format=json",
                    "--target",
                    execution.target().triple(),
                    "-p",
                    &package.name,
                ]
                .into_iter()
                .map(str::to_owned)
                .collect();
                args.extend(noctum::builder::feature_args(&repo));
                let check = execution
                    .run(
                        &source,
                        "cargo",
                        &args,
                        &noctum::process::bench_env(),
                        std::time::Duration::from_secs(repo.timeout_seconds),
                    )
                    .await;
                ensure!(
                    check.success,
                    "the source failed the compiler check: {}",
                    check.combined()
                );
                let semantic =
                    noctum::semantic::context(&execution, &source, file, function, &repo).await?;
                let report = noctum::static_tools::prepare(&execution, &source, &repo).await?;
                Ok::<_, anyhow::Error>((report, semantic))
            }
            .await;
            let stopped = session.stop().await;
            match result {
                Ok(value) => {
                    stopped?;
                    Ok(value)
                }
                Err(error) => Err(error),
            }
        }
        .await;
        let cleanup = noctum::worktree::remove(&root, &source).await;
        match result {
            Ok(value) => {
                cleanup?;
                Ok(value)
            }
            Err(error) => Err(error),
        }
    }
    .await;
    let (static_report, semantic) = match prepared {
        Ok(value) => value,
        Err(error) => {
            signal.abort();
            return Err(error);
        }
    };
    let mut instructions = instructions.to_owned();
    if let Some(report) = &static_report {
        instructions.push_str(&report.prompt(file, 1, usize::MAX));
    }
    let inferencer = noctum::semantic::WithContext {
        inner: &inferencer,
        report: semantic.as_ref(),
    };
    let result = noctum::workload::create(
        &root,
        file,
        function,
        &instructions,
        output,
        &inferencer,
        &cancel,
    )
    .await;
    signal.abort();
    if output.exists() {
        if let Some(report) = &static_report {
            noctum::evidence::write_json(&output.join("static.json"), report)?;
        }
        if let Some(report) = &semantic {
            noctum::evidence::write_json(&output.join("semantic.json"), report)?;
        }
    }
    result?;
    println!(
        "Draft saved to {}. Review workload.patch and review.txt before application.",
        output.display()
    );
    Ok(())
}
