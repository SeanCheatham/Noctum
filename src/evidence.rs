//! Save model requests and proposals before checks start.

use std::path::{Path, PathBuf};

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::ports::Completion;

pub const PROPOSAL_VERSION: u32 = 1;

pub fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let parent = path.parent().expect("evidence directory");
    std::fs::create_dir_all(parent)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    serde_json::to_writer_pretty(&mut file, value)?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}

pub fn request_directory(parent: &Path) -> Result<PathBuf> {
    std::fs::create_dir_all(parent)?;
    Ok(tempfile::Builder::new()
        .prefix("request-")
        .tempdir_in(parent)?
        .keep())
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Proposal {
    pub status: String,
    pub stage: String,
    pub completion: Completion,
}

impl Proposal {
    pub fn save(&self, directory: &Path) -> Result<()> {
        std::fs::create_dir_all(directory)?;
        std::fs::write(directory.join("proposal.patch"), &self.completion.diff)?;
        write_json(&directory.join("proposal.json"), self)
    }

    pub fn pending(directory: &Path) -> Result<Option<Self>> {
        let path = directory.join("proposal.json");
        if !path.exists() {
            return Ok(None);
        }
        let proposal: Self = serde_json::from_slice(&std::fs::read(path)?)?;
        Ok(matches!(proposal.status.as_str(), "pending" | "incomplete").then_some(proposal))
    }
}

pub fn stage(directory: &Path, stage: &str, completion: Option<&Completion>) -> Result<()> {
    let mut proposal = Proposal::pending(directory)?.unwrap_or_else(|| Proposal {
        status: "pending".into(),
        stage: stage.into(),
        completion: completion.expect("initial proposal").clone(),
    });
    proposal.stage = stage.into();
    if let Some(completion) = completion {
        proposal.completion = completion.clone();
    }
    proposal.save(directory)
}

pub fn has_pending(parent: &Path, filter: &serde_json::Value) -> Result<bool> {
    Ok(!pending_contexts(parent, filter)?.is_empty())
}

pub(crate) fn pending_contexts(
    parent: &Path,
    filter: &serde_json::Value,
) -> Result<Vec<serde_json::Value>> {
    let mut matches = Vec::new();
    if !parent.exists() {
        return Ok(matches);
    }
    for entry in std::fs::read_dir(parent)? {
        let directory = entry?.path();
        if !directory.is_dir() {
            continue;
        }
        let context_path = directory.join("context.json");
        if !context_path.exists() {
            continue;
        }
        let context: serde_json::Value = serde_json::from_slice(&std::fs::read(context_path)?)?;
        if filter
            .as_object()
            .expect("proposal filter")
            .iter()
            .all(|(key, value)| context.get(key) == Some(value))
            && Proposal::pending(&directory)?.is_some()
        {
            matches.push(context);
        }
    }
    Ok(matches)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn saved_work_requires_matching_context_and_pending_status() {
        let data = tempfile::tempdir().unwrap();
        std::fs::create_dir(data.path().join("unfinished")).unwrap();
        assert!(!has_pending(data.path(), &json!({"version": 1})).unwrap());
        let directory = data.path().join("proposal");
        let context = json!({"version": 1, "repository": 3, "base": "original", "target": "arm"});
        write_json(&directory.join("context.json"), &context).unwrap();
        let mut proposal = Proposal {
            status: "pending".into(),
            stage: "package check".into(),
            completion: Completion {
                summary: "Reduce work.".into(),
                diff: "saved patch".into(),
            },
        };
        proposal.save(&directory).unwrap();
        assert!(has_pending(data.path(), &context).unwrap());
        for changed in [
            json!({"base": "changed"}),
            json!({"repository": 4}),
            json!({"target": "other"}),
            json!({"version": 2}),
        ] {
            assert!(!has_pending(data.path(), &changed).unwrap());
        }
        proposal.status = "incomplete".into();
        proposal.save(&directory).unwrap();
        assert!(has_pending(data.path(), &context).unwrap());
        proposal.status = "complete".into();
        proposal.save(&directory).unwrap();
        assert!(!has_pending(data.path(), &context).unwrap());
        assert_eq!(
            std::fs::read_to_string(directory.join("proposal.patch")).unwrap(),
            "saved patch"
        );
    }
}
