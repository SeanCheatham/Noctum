//! Workload measurement records for the current source.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::time::Duration;

use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::analysis::FunctionReport;
use crate::ports::Measurement;
use crate::selector::FnSpan;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoverageState {
    #[default]
    Unknown,
    NoMeasuredExecution,
    InsufficientWork,
    UnstableMeasurement,
    Ready,
}

impl CoverageState {
    pub fn label(self) -> &'static str {
        match self {
            Self::Unknown => "Unknown",
            Self::NoMeasuredExecution => "No measured execution",
            Self::InsufficientWork => "Insufficient work",
            Self::UnstableMeasurement => "Unstable measurement",
            Self::Ready => "Ready",
        }
    }

    pub fn advice(self) -> &'static str {
        match self {
            Self::Unknown => "Measure the current source to get coverage records.",
            Self::NoMeasuredExecution => {
                "Add a workload that calls this function. Source mapping can miss inlined code."
            }
            Self::InsufficientWork => "Add a fixed workload with more runtime input.",
            Self::UnstableMeasurement => {
                "Check the workload and the guest runtime. Then measure again."
            }
            Self::Ready => {
                "The workload passed the measurement checks. Review its inputs and assertions."
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkloadEvidence {
    pub harness: String,
    pub test: String,
    pub state: CoverageState,
    pub instructions: u64,
    pub function_instructions: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FunctionCoverage {
    pub file: String,
    pub function: String,
    pub workloads: Vec<WorkloadEvidence>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CoverageReport {
    pub version: u32,
    pub source_hash: String,
    pub target: String,
    pub measurement_profile: String,
    pub min_instructions: u64,
    pub mapped_workloads: usize,
    pub functions: Vec<FunctionCoverage>,
}

impl CoverageReport {
    pub async fn new(root: &Path, target: &str, profile: &str, floor: u64) -> Result<Self> {
        let functions = crate::analysis::inventory(root, &[])
            .await?
            .into_iter()
            .map(|f| FunctionCoverage {
                file: f.file,
                function: f.function,
                workloads: Vec::new(),
            })
            .collect();
        Ok(Self {
            version: 1,
            source_hash: source_hash(root).await?,
            target: target.into(),
            measurement_profile: profile.into(),
            min_instructions: floor,
            mapped_workloads: 0,
            functions,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record(
        &mut self,
        root: &Path,
        spans: &HashMap<String, Vec<FnSpan>>,
        located: &HashMap<u64, crate::profile::LineHit>,
        measurement: &Measurement,
        harness: &str,
        test: &str,
        stable: bool,
    ) {
        let ranked = crate::profile::rank_with_floor(
            &measurement.dump,
            measurement.map_start,
            measurement.map_end,
            measurement.load_bias,
            |addr| located.get(&addr).cloned(),
            spans,
            root,
            &[],
            test,
            0.0,
        );
        if !ranked.mapped_function {
            return;
        }
        self.mapped_workloads += 1;
        let state = if !stable {
            CoverageState::UnstableMeasurement
        } else if measurement.total < self.min_instructions {
            CoverageState::InsufficientWork
        } else {
            CoverageState::Ready
        };
        for hot in ranked.functions {
            if let Some(function) = self
                .functions
                .iter_mut()
                .find(|f| f.file == hot.file && f.function == hot.name)
            {
                function.workloads.push(WorkloadEvidence {
                    harness: harness.into(),
                    test: test.into(),
                    state,
                    instructions: measurement.total,
                    function_instructions: hot.exclusive,
                });
            }
        }
    }

    pub fn apply(&self, functions: &mut [FunctionReport]) {
        let by_function: HashMap<_, _> = self
            .functions
            .iter()
            .rev()
            .map(|saved| ((saved.file.as_str(), saved.function.as_str()), saved))
            .collect();
        for function in functions {
            function.coverage = if self.mapped_workloads == 0 {
                CoverageState::Unknown
            } else {
                CoverageState::NoMeasuredExecution
            };
            if let Some(saved) =
                by_function.get(&(function.file.as_str(), function.function.as_str()))
            {
                function.workloads = saved.workloads.clone();
                // Prefer a usable workload. Keep all other results for review.
                for state in [
                    CoverageState::Ready,
                    CoverageState::InsufficientWork,
                    CoverageState::UnstableMeasurement,
                ] {
                    if saved.workloads.iter().any(|w| w.state == state) {
                        function.coverage = state;
                        break;
                    }
                }
            }
        }
    }
}

/// Include source, fixtures, and configuration. Do not create Git objects.
pub async fn source_hash(root: &Path) -> Result<String> {
    let result = crate::process::run(
        root,
        "git",
        &[
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
            "--exclude=/target/",
        ],
        &[],
        Duration::from_secs(30),
    )
    .await;
    ensure!(
        result.success,
        "cannot list workload inputs: {}",
        result.combined()
    );
    let root = root.canonicalize()?;
    let mut files = BTreeMap::new();
    for name in result.stdout.split('\0').filter(|s| !s.is_empty()) {
        if name.split('/').any(|p| matches!(p, "target" | ".git")) {
            continue;
        }
        let path = root.join(name);
        if !path.exists() && !path.is_symlink() {
            continue;
        }
        let resolved = path
            .canonicalize()
            .with_context(|| format!("read input {name}"))?;
        ensure!(
            resolved.starts_with(&root),
            "input {name} is outside the repository"
        );
        if resolved.is_file() {
            files.insert(name, crate::hashutil::sha256_file(&resolved)?);
        }
    }
    let mut hash = Sha256::new();
    for (name, digest) in files {
        hash.update((name.len() as u64).to_le_bytes());
        hash.update(name.as_bytes());
        hash.update(digest.as_bytes());
    }
    Ok(format!("{:x}", hash.finalize()))
}
