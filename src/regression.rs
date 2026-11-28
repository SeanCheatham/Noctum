//! Check other measured workloads before a change is committed.

use crate::optimization::{Goal, MemoryStats, OptimizationConfig};
use crate::ports::{comparable_stdout, Measurement};
use serde::Serialize;

pub fn check(
    before: &Measurement,
    after: &Measurement,
    config: &OptimizationConfig,
) -> Option<&'static str> {
    if after.exit_code != 0 || after.dump.error.is_some() || after.total == 0 {
        return Some("guest measurement failed");
    }
    if comparable_stdout(&before.stdout) != comparable_stdout(&after.stdout) {
        return Some("stdout mismatch");
    }
    if before.stderr != after.stderr {
        return Some("stderr mismatch");
    }
    let cpu_limit = if config.goal == Goal::Cpu {
        0.0
    } else {
        config.max_cpu_increase_ratio
    };
    if !crate::gate::within_limit(before.total, after.total, cpu_limit) {
        return Some("instruction increase exceeds limit");
    }
    if config.measures_memory() {
        let (Some(before), Some(after)) = (before.memory, after.memory) else {
            return Some("missing memory measurement");
        };
        if !crate::gate::within_limit(
            before.allocations,
            after.allocations,
            config.max_memory_increase_ratio,
        ) || !crate::gate::within_limit(
            before.allocated_bytes,
            after.allocated_bytes,
            config.max_memory_increase_ratio,
        ) {
            return Some("memory increase exceeds limit");
        }
    }
    None
}

#[derive(Serialize)]
pub struct Observation {
    instructions: u64,
    memory: Option<MemoryStats>,
    exit_code: i32,
    stdout_sha256: String,
    comparable_stdout_sha256: String,
    stderr_sha256: String,
}

impl From<&Measurement> for Observation {
    fn from(measurement: &Measurement) -> Self {
        Self {
            instructions: measurement.total,
            memory: measurement.memory,
            exit_code: measurement.exit_code,
            stdout_sha256: crate::hashutil::sha256_bytes(&measurement.stdout),
            comparable_stdout_sha256: crate::hashutil::sha256_bytes(&comparable_stdout(
                &measurement.stdout,
            )),
            stderr_sha256: crate::hashutil::sha256_bytes(&measurement.stderr),
        }
    }
}

#[derive(Serialize)]
pub struct WorkloadCheck {
    pub harness: String,
    pub test_name: String,
    pub before: Observation,
    pub after: Option<Observation>,
    pub status: String,
    pub reason: Option<String>,
}

#[derive(Default, Serialize)]
pub struct Report {
    pub complete: bool,
    pub workloads: Vec<WorkloadCheck>,
}

impl Report {
    pub fn save(&self, directory: &std::path::Path) -> anyhow::Result<()> {
        crate::evidence::write_json(&directory.join("regressions.json"), self)
    }

    pub fn summary(&self, directory: &std::path::Path) -> String {
        if self.workloads.is_empty() {
            return format!("No other stable workloads were available. Only the selected workload was checked.\nEvidence: {}", directory.join("regressions.json").display());
        }
        let passed = self
            .workloads
            .iter()
            .filter(|item| item.status == "passed")
            .count();
        format!(
            "Other stable workloads checked: {passed} of {}.\nEvidence: {}",
            self.workloads.len(),
            directory.join("regressions.json").display()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Measurement {
        Measurement {
            total: 1000,
            memory: Some(MemoryStats {
                allocations: 10,
                allocated_bytes: 1000,
            }),
            stdout: b"ok\n".to_vec(),
            stderr: vec![],
            exit_code: 0,
            wall_ms: 0,
            dump: crate::profile::ProfileDump {
                total: 1000,
                blocks: vec![],
                error: None,
            },
            map_start: 0,
            map_end: u64::MAX,
            load_bias: 0,
            serial_log: String::new(),
        }
    }

    #[test]
    fn unchanged_workloads_pass_without_an_improvement_floor() {
        let before = sample();
        assert_eq!(
            check(&before, &before, &OptimizationConfig::default()),
            None
        );
        let mut after = before.clone();
        after.total += 1;
        assert_eq!(
            check(&before, &after, &OptimizationConfig::default()),
            Some("instruction increase exceeds limit")
        );
        after.total = before.total - 1;
        after.stdout = b"different\n".to_vec();
        assert_eq!(
            check(&before, &after, &OptimizationConfig::default()),
            Some("stdout mismatch")
        );
        after.stdout = before.stdout.clone();
        after.stderr = b"error".to_vec();
        assert_eq!(
            check(&before, &after, &OptimizationConfig::default()),
            Some("stderr mismatch")
        );
        after.stderr.clear();
        after.exit_code = 1;
        assert_eq!(
            check(&before, &after, &OptimizationConfig::default()),
            Some("guest measurement failed")
        );
        after.exit_code = 0;
        after.total = 0;
        assert_eq!(
            check(&before, &after, &OptimizationConfig::default()),
            Some("guest measurement failed")
        );
    }

    #[test]
    fn memory_goals_check_each_resource_and_zero_baselines() {
        let config = OptimizationConfig {
            goal: Goal::Memory,
            max_cpu_increase_ratio: 0.01,
            max_memory_increase_ratio: 0.1,
            ..Default::default()
        };
        let mut before = sample();
        let mut after = before.clone();
        after.total = 1010;
        after.memory = Some(MemoryStats {
            allocations: 11,
            allocated_bytes: 1100,
        });
        assert_eq!(check(&before, &after, &config), None);
        after.memory.as_mut().unwrap().allocated_bytes = 1101;
        assert_eq!(
            check(&before, &after, &config),
            Some("memory increase exceeds limit")
        );
        after.memory = None;
        assert_eq!(
            check(&before, &after, &config),
            Some("missing memory measurement")
        );
        after.memory = before.memory;
        after.total = 1011;
        assert_eq!(
            check(&before, &after, &config),
            Some("instruction increase exceeds limit")
        );
        before.memory.as_mut().unwrap().allocations = 0;
        after.total = before.total;
        assert_eq!(
            check(&before, &after, &config),
            Some("memory increase exceeds limit")
        );
    }

    #[test]
    fn libtest_timing_is_ignored_but_application_output_is_kept() {
        let mut before = sample();
        let mut after = sample();
        before.stdout = b"test result: ok. finished in 0.01s\n".to_vec();
        after.stdout = b"test result: ok. finished in 0.02s\n".to_vec();
        assert_eq!(check(&before, &after, &OptimizationConfig::default()), None);
    }

    #[test]
    fn evidence_keeps_incomplete_checks_and_resource_counts() {
        let directory = tempfile::tempdir().unwrap();
        let report = Report {
            complete: false,
            workloads: vec![WorkloadCheck {
                harness: "h".into(),
                test_name: "t".into(),
                before: (&sample()).into(),
                after: None,
                status: "checking".into(),
                reason: None,
            }],
        };
        report.save(directory.path()).unwrap();
        let saved: serde_json::Value = serde_json::from_slice(
            &std::fs::read(directory.path().join("regressions.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(saved["complete"], false);
        assert_eq!(saved["workloads"][0]["before"]["instructions"], 1000);
        assert!(saved["workloads"][0]["after"].is_null());
    }
}
