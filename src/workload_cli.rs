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
        data_dir: data,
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
    let result = noctum::workload::create(
        &root,
        file,
        function,
        instructions,
        output,
        &inferencer,
        &cancel,
    )
    .await;
    signal.abort();
    result?;
    println!(
        "Draft saved to {}. Review workload.patch and review.txt before application.",
        output.display()
    );
    Ok(())
}
