//! Save Cargo diagnostics without discarding spans or suggestions.

use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CargoReport {
    pub directory: PathBuf,
    pub arguments: Vec<String>,
    pub success: bool,
    pub timed_out: bool,
    pub messages: Vec<Value>,
    pub stderr: String,
}

pub fn messages(stdout: &str) -> Vec<Value> {
    stdout
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|message| message["reason"] == "compiler-message")
        .collect()
}

pub fn save(
    directory: &Path,
    cwd: &Path,
    args: &[String],
    output: &crate::process::CmdOutput,
) -> Result<PathBuf> {
    let directory = crate::evidence::request_directory(directory)?;
    let path = directory.join("cargo.json");
    crate::evidence::write_json(
        &path,
        &CargoReport {
            directory: cwd.into(),
            arguments: args.to_vec(),
            success: output.success,
            timed_out: output.timed_out,
            messages: messages(&output.stdout),
            stderr: output.stderr.clone(),
        },
    )?;
    Ok(path)
}

pub fn diagnostic(message: &Value) -> &Value {
    &message["message"]
}

pub fn lint(message: &Value) -> Option<&str> {
    diagnostic(message)["code"]["code"].as_str()
}

pub fn prompt(messages: &[Value], file: &str, first: usize, last: usize) -> String {
    let mut text = String::new();
    for message in messages {
        let diagnostic = diagnostic(message);
        let relevant = diagnostic["spans"].as_array().is_some_and(|spans| {
            spans.iter().any(|span| {
                span["is_primary"] == true
                    && span["file_name"]
                        .as_str()
                        .is_some_and(|name| name == file || name.ends_with(&format!("/{file}")))
                    && span["line_start"].as_u64().unwrap_or(0) <= last as u64
                    && span["line_end"].as_u64().unwrap_or(0) >= first as u64
            })
        });
        if relevant {
            let line = format!(
                "- {}: {}\n",
                lint(message).unwrap_or("compiler"),
                diagnostic["message"].as_str().unwrap_or("")
            );
            if text.len() + line.len() > 6000 {
                break;
            }
            text.push_str(&line);
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn evidence_keeps_spans_suggestions_and_non_json_test_output() {
        let message = json!({"reason":"compiler-message","package_id":"test","message":{"level":"warning","code":{"code":"clippy::needless_collect"},"message":"Remove the extra collection.","spans":[{"file_name":"src/lib.rs","is_primary":true,"line_start":7,"line_end":8,"suggested_replacement":"items","suggestion_applicability":"MachineApplicable"}],"children":[{"message":"Use the iterator."}]}});
        let output = crate::process::CmdOutput {
            success: false,
            timed_out: false,
            code: Some(101),
            stdout: format!(
                "{}\n{}\ntest result: FAILED\n",
                json!({"reason":"compiler-artifact"}),
                message
            ),
            stderr: "build failed".into(),
            duration_ms: 0,
        };
        let root = tempfile::tempdir().unwrap();
        let file = save(root.path(), root.path(), &["test".into()], &output).unwrap();
        let saved: CargoReport = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
        assert_eq!(saved.messages, vec![message]);
        assert!(!saved.success);
        assert!(prompt(&saved.messages, "src/lib.rs", 6, 10).contains("needless_collect"));
        assert!(prompt(&saved.messages, "src/other.rs", 6, 10).is_empty());
    }
}
