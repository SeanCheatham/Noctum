//! Compiler hints and checks for the declared minimum Rust version.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::{builder, diagnostics, repo_config::RepoConfig, runtime::Execution};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Report {
    pub source_hash: String,
    pub target: String,
    pub rustc: String,
    pub minimum_rust_version: Option<String>,
    pub package: String,
    pub arguments: Vec<String>,
    pub success: bool,
    pub messages: Vec<Value>,
    pub output: String,
    pub evidence: PathBuf,
}

impl Report {
    pub fn prompt(&self, file: &str, first: usize, last: usize) -> String {
        format!("\nDeclared minimum Rust version: {}. Keep all new APIs compatible with this version.\nCompiler and Clippy hints for the selected function:\n{}\nHints do not establish a performance improvement. Existing version violations remain in the saved report.\nStatic analysis evidence: {}\n",
            self.minimum_rust_version.as_deref().unwrap_or("not declared"),
            diagnostics::prompt(&self.messages, file, first, last), self.evidence.display())
    }
}

fn baseline_path(data: &Path, root: &Path, repo: &RepoConfig, head: &str) -> Result<PathBuf> {
    let key = serde_json::to_vec(&(root.canonicalize()?, repo, head, "static-v1"))?;
    Ok(data
        .join("analysis/baselines")
        .join(format!("{}.json", crate::hashutil::sha256_bytes(&key))))
}

pub async fn prepare(
    execution: &Execution,
    root: &Path,
    repo: &RepoConfig,
) -> Result<Option<Report>> {
    let Some(data) = execution.data_dir() else {
        return Ok(None);
    };
    let report = collect(execution, root, repo, data).await?;
    let head = crate::worktree::head_sha(root).await?;
    crate::evidence::write_json(&baseline_path(data, root, repo, &head)?, &report)?;
    Ok(Some(report))
}

pub async fn check(
    execution: &Execution,
    root: &Path,
    repo: &RepoConfig,
) -> Result<Option<Report>> {
    let Some(data) = execution.data_dir() else {
        return Ok(None);
    };
    let path = baseline_path(data, root, repo, &crate::worktree::head_sha(root).await?)?;
    let before: Report = serde_json::from_slice(
        &std::fs::read(&path)
            .with_context(|| format!("static baseline is missing: {}", path.display()))?,
    )?;
    let after = collect(execution, root, repo, data).await?;
    if before.rustc != after.rustc
        || before.target != after.target
        || before.minimum_rust_version != after.minimum_rust_version
    {
        bail!("static analysis configuration changed; repeat the baseline check");
    }
    if has_new_msrv(&before.messages, &after.messages) {
        bail!(
            "the proposal adds an API above the minimum Rust version. Evidence: {}\n{}",
            after.evidence.display(),
            after.output
        );
    }
    Ok(Some(after))
}

pub async fn collect(
    execution: &Execution,
    root: &Path,
    repo: &RepoConfig,
    data: &Path,
) -> Result<Report> {
    let version = execution
        .run(root, "rustc", &["-Vv"], &[], Duration::from_secs(30))
        .await;
    if !version.success {
        bail!("cannot read the compiler version: {}", version.combined());
    }
    let package = builder::resolve_package_with(execution, root, repo.package.as_deref()).await?;
    let lock = package.workspace_root.join("Cargo.lock");
    if !lock.is_file() {
        let output = execution
            .run(
                root,
                "cargo",
                &[
                    "generate-lockfile",
                    "--manifest-path",
                    package
                        .manifest
                        .to_str()
                        .context("manifest path is not UTF-8")?,
                ],
                &[],
                Duration::from_secs(repo.timeout_seconds),
            )
            .await;
        if !output.success {
            bail!(
                "cannot prepare the analysis lock file: {}",
                output.combined()
            );
        }
    }
    let source_hash = crate::coverage::source_hash(root).await?;
    let key = crate::hashutil::sha256_bytes(&serde_json::to_vec(&json!({
        "version": 1, "root": root.canonicalize()?, "source": source_hash,
        "repository": repo, "target": execution.target().triple(), "rustc": version.stdout,
        "cargo_lock": crate::hashutil::sha256_file(&lock)?,
    }))?);
    let evidence = data.join("analysis/snapshots").join(format!("{key}.json"));
    if evidence.is_file() {
        let cached: Report = serde_json::from_slice(&std::fs::read(&evidence)?)?;
        if cached.success {
            return Ok(cached);
        }
    }
    let mut arguments: Vec<String> = [
        "clippy",
        "--locked",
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
    // Check production targets. Workload tests can use a newer test toolchain.
    if package.targets.iter().any(|target| target.kind == "lib") {
        arguments.push("--lib".into());
    }
    if package.targets.iter().any(|target| target.kind == "bin") {
        arguments.push("--bins".into());
    }
    arguments.extend(builder::feature_args(repo));
    arguments.extend(
        [
            "--",
            "--cap-lints=warn",
            "-W",
            "clippy::perf",
            "-W",
            "clippy::complexity",
            "--force-warn",
            "clippy::incompatible_msrv",
        ]
        .into_iter()
        .map(str::to_owned),
    );
    let result = execution
        .run(
            root,
            "cargo",
            &arguments,
            &crate::process::bench_env(),
            Duration::from_secs(repo.timeout_seconds),
        )
        .await;
    let report = Report {
        source_hash,
        target: execution.target().triple().into(),
        rustc: version.stdout,
        minimum_rust_version: package.rust_version,
        package: package.name,
        arguments,
        success: result.success && !result.timed_out,
        messages: diagnostics::messages(&result.stdout),
        output: builder::cargo_diagnostics(&result),
        evidence,
    };
    crate::evidence::write_json(&report.evidence, &report)?;
    if !report.success {
        bail!(
            "static analysis failed. Install Clippy for the repository toolchain. Evidence: {}\n{}",
            report.evidence.display(),
            report.output
        );
    }
    Ok(report)
}

pub fn has_new_msrv(before: &[Value], after: &[Value]) -> bool {
    fn counts(messages: &[Value]) -> BTreeMap<String, usize> {
        let mut counts = BTreeMap::new();
        for message in messages
            .iter()
            .filter(|message| diagnostics::lint(message) == Some("clippy::incompatible_msrv"))
        {
            let diagnostic = diagnostics::diagnostic(message);
            let spans: Vec<_> = diagnostic["spans"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|span| span["is_primary"] == true)
                .map(|span| {
                    let text: Vec<String> = span["text"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|line| {
                            line["text"]
                                .as_str()
                                .unwrap_or("")
                                .chars()
                                .skip(
                                    line["highlight_start"]
                                        .as_u64()
                                        .unwrap_or(1)
                                        .saturating_sub(1)
                                        as usize,
                                )
                                .take(
                                    line["highlight_end"].as_u64().unwrap_or(1).saturating_sub(
                                        line["highlight_start"].as_u64().unwrap_or(1),
                                    ) as usize,
                                )
                                .collect()
                        })
                        .collect();
                    json!([span["file_name"], text])
                })
                .collect();
            let key = json!([diagnostic["message"], spans]).to_string();
            *counts.entry(key).or_insert(0) += 1;
        }
        counts
    }
    let before = counts(before);
    counts(after)
        .iter()
        .any(|(key, count)| *count > before.get(key).copied().unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn clippy_detects_new_api_violations_even_with_a_local_allow() {
        let root = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("src")).unwrap();
        std::fs::write(root.path().join("Cargo.toml"), "[package]\nname='msrv-fixture'\nversion='0.1.0'\nedition='2021'\nrust-version='1.65'\n").unwrap();
        std::fs::write(root.path().join(".gitignore"), "/target/\n").unwrap();
        std::fs::write(
            root.path().join("src/lib.rs"),
            "pub fn value() -> usize { 1 }\n",
        )
        .unwrap();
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
        assert!(!root.path().join("Cargo.lock").exists());
        let before = collect(
            &Execution::Local,
            root.path(),
            &RepoConfig::default(),
            data.path(),
        )
        .await
        .unwrap();
        assert!(root.path().join("Cargo.lock").is_file());
        std::fs::write(root.path().join("src/lib.rs"), "#[allow(clippy::incompatible_msrv)]\npub fn value() -> usize { static CELL: std::sync::OnceLock<usize> = std::sync::OnceLock::new(); *CELL.get_or_init(|| 1) }\n").unwrap();
        let after = collect(
            &Execution::Local,
            root.path(),
            &RepoConfig::default(),
            data.path(),
        )
        .await
        .unwrap();
        assert!(
            has_new_msrv(&before.messages, &after.messages),
            "{}",
            after.output
        );
        assert!(!has_new_msrv(&after.messages, &after.messages));
        assert_eq!(after.minimum_rust_version.as_deref(), Some("1.65"));
        assert!(after.evidence.is_file());
        let mut shifted = after.messages.clone();
        for message in &mut shifted {
            if let Some(spans) = message["message"]["spans"].as_array_mut() {
                for span in spans {
                    span["line_start"] = json!(100);
                    span["line_end"] = json!(100);
                }
            }
        }
        assert!(!has_new_msrv(&after.messages, &shifted));
        let warning = after
            .messages
            .iter()
            .find(|message| diagnostics::lint(message) == Some("clippy::incompatible_msrv"))
            .unwrap()
            .clone();
        shifted.push(warning);
        assert!(has_new_msrv(&after.messages, &shifted));
    }
}
