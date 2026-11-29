//! Data and campaign controls for the Mac app.

use std::{collections::BTreeMap, path::PathBuf, sync::Arc};

use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    Json,
};
use serde::{Deserialize, Serialize};

use crate::{
    db::{Candidate, Run, TestBaseline, Trial},
    AppState,
};

pub struct ApiError(StatusCode, String);

impl From<anyhow::Error> for ApiError {
    fn from(error: anyhow::Error) -> Self {
        tracing::error!("native API failed: {error:#}");
        Self(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Cannot read campaign data.".into(),
        )
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(serde_json::json!({"error": self.1}))).into_response()
    }
}

#[derive(Serialize)]
struct CampaignOverview {
    status: String,
    started_at: String,
    base_commit: String,
    summary: crate::campaign::CampaignSummary,
}

#[derive(Serialize)]
pub struct RunBody {
    run: Option<Run>,
    campaign: Option<CampaignOverview>,
    baselines: Vec<TestBaseline>,
    candidates: Vec<Candidate>,
    trials: Vec<Trial>,
    commits: BTreeMap<i64, String>,
    commit_order: Vec<String>,
}

pub async fn repository_run(
    State(state): State<Arc<AppState>>,
    Path(id): Path<i64>,
) -> Result<Json<RunBody>, ApiError> {
    let repo = state
        .db
        .get_repository(id)
        .await?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "Repository not found.".into()))?;
    let run = state.db.latest_run(id).await?;
    let mut body = RunBody {
        run,
        campaign: None,
        baselines: vec![],
        candidates: vec![],
        trials: vec![],
        commits: BTreeMap::new(),
        commit_order: vec![],
    };
    if let Some(run) = &body.run {
        body.baselines = state.db.baselines_for_run(run.id).await?;
        let data = state.config.read().await.data_dir();
        let scope = crate::campaign::review_scope(
            &state.db,
            &data,
            std::path::Path::new(&repo.path),
            run.id,
        )
        .await?;
        for id in scope.run_ids {
            body.candidates
                .extend(state.db.candidates_for_run(id).await?);
        }
        body.trials = scope.trials;
        if let Some(report) = &scope.campaign {
            body.commit_order = report.accepted_commits();
        }
        body.campaign = scope.campaign.map(|report| CampaignOverview {
            summary: report.summary(),
            status: report.status,
            started_at: report.started_at,
            base_commit: report.base_commit,
        });
        for trial in &body.trials {
            if let Some(sha) = state.db.commit_for_trial(trial.id).await? {
                body.commits.insert(trial.id, sha);
            }
        }
        if body.campaign.is_none() {
            let mut trials: Vec<_> = body.trials.iter().collect();
            trials.sort_by_key(|trial| trial.id);
            body.commit_order = trials
                .into_iter()
                .filter_map(|trial| body.commits.get(&trial.id).cloned())
                .collect();
        }
    }
    Ok(Json(body))
}

#[derive(Serialize)]
pub struct SourceBody {
    file_blob: String,
    source: String,
}

async fn repository_root(state: &AppState, id: i64) -> Result<PathBuf, ApiError> {
    let repo = state
        .db
        .get_repository(id)
        .await?
        .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "Repository not found.".into()))?;
    tokio::fs::canonicalize(repo.path).await.map_err(|_| {
        ApiError(
            StatusCode::NOT_FOUND,
            "Repository directory unavailable.".into(),
        )
    })
}

async fn file_paths(root: &std::path::Path) -> Result<Vec<String>, ApiError> {
    let output = crate::process::run(
        root,
        "git",
        &[
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ],
        &[],
        std::time::Duration::from_secs(15),
    )
    .await;
    if !output.success {
        return Err(ApiError(
            StatusCode::CONFLICT,
            "Cannot read the repository file list.".into(),
        ));
    }
    let mut paths: Vec<String> = output
        .stdout
        .split('\0')
        .filter(|path| !path.is_empty() && valid_file_path(path))
        .map(str::to_owned)
        .collect();
    paths.sort();
    paths.dedup();
    Ok(paths)
}

fn valid_file_path(path: &str) -> bool {
    !path.is_empty()
        && std::path::Path::new(path)
            .components()
            .all(|part| matches!(part, std::path::Component::Normal(name) if name != ".git"))
}

pub async fn repository_files(
    State(state): State<Arc<AppState>>,
    Path(id): Path<i64>,
) -> Result<Json<Vec<String>>, ApiError> {
    let root = repository_root(&state, id).await?;
    Ok(Json(file_paths(&root).await?))
}

pub async fn repository_heat(
    State(state): State<Arc<AppState>>,
    Path(id): Path<i64>,
) -> Result<Json<Vec<Candidate>>, ApiError> {
    if state.db.get_repository(id).await?.is_none() {
        return Err(ApiError(
            StatusCode::NOT_FOUND,
            "Repository not found.".into(),
        ));
    }
    Ok(Json(state.db.latest_measured_candidates(id).await?))
}

#[derive(Deserialize)]
pub struct FileQuery {
    path: String,
}

#[derive(Serialize)]
pub struct FileBody {
    path: String,
    source: String,
}

pub async fn repository_file(
    State(state): State<Arc<AppState>>,
    Path(id): Path<i64>,
    Query(query): Query<FileQuery>,
) -> Result<Json<FileBody>, ApiError> {
    if !valid_file_path(&query.path) {
        return Err(ApiError(
            StatusCode::BAD_REQUEST,
            "Invalid repository file path.".into(),
        ));
    }
    let root = repository_root(&state, id).await?;
    if file_paths(&root).await?.binary_search(&query.path).is_err() {
        return Err(ApiError(
            StatusCode::NOT_FOUND,
            "Repository file not found.".into(),
        ));
    }
    let path = tokio::fs::canonicalize(root.join(&query.path))
        .await
        .map_err(|_| ApiError(StatusCode::NOT_FOUND, "Repository file unavailable.".into()))?;
    if !path.starts_with(&root) {
        return Err(ApiError(
            StatusCode::FORBIDDEN,
            "File is outside the repository.".into(),
        ));
    }
    let metadata = tokio::fs::metadata(&path)
        .await
        .map_err(|_| ApiError(StatusCode::NOT_FOUND, "Repository file unavailable.".into()))?;
    if !metadata.is_file() || metadata.len() > 2 * 1024 * 1024 {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "Select a text file smaller than 2 MiB.".into(),
        ));
    }
    let bytes = tokio::fs::read(path)
        .await
        .map_err(|_| ApiError(StatusCode::NOT_FOUND, "Repository file unavailable.".into()))?;
    if bytes.contains(&0) {
        return Err(ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "This file contains binary data.".into(),
        ));
    }
    let source = String::from_utf8(bytes).map_err(|_| {
        ApiError(
            StatusCode::UNPROCESSABLE_ENTITY,
            "This file is not UTF-8 text.".into(),
        )
    })?;
    Ok(Json(FileBody {
        path: query.path,
        source,
    }))
}

pub async fn candidate_source(
    State(state): State<Arc<AppState>>,
    Path(id): Path<i64>,
) -> Result<Json<SourceBody>, ApiError> {
    let (file_blob, source) = state.db.candidate_source(id).await?.ok_or_else(|| {
        ApiError(
            StatusCode::NOT_FOUND,
            "Source unavailable for this candidate.".into(),
        )
    })?;
    Ok(Json(SourceBody { file_blob, source }))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RunRequest {
    repository_id: Option<i64>,
    duration_seconds: Option<u64>,
    #[serde(default)]
    until_stopped: bool,
}

pub async fn run(
    State(state): State<Arc<AppState>>,
    Json(request): Json<RunRequest>,
) -> Result<StatusCode, ApiError> {
    use crate::daemon::RunLimit;
    let limit = match (request.duration_seconds, request.until_stopped) {
        (None, false) => RunLimit::OnePass,
        (None, true) => RunLimit::UntilStopped,
        (Some(seconds @ 1..=31_536_000), false) => {
            RunLimit::Until(tokio::time::Instant::now() + std::time::Duration::from_secs(seconds))
        }
        _ => {
            return Err(ApiError(
                StatusCode::BAD_REQUEST,
                "Select one duration from one second to 365 days, or run until stopped.".into(),
            ))
        }
    };
    let path = if let Some(id) = request.repository_id {
        let repo = state
            .db
            .get_repository(id)
            .await?
            .ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "Repository not found.".into()))?;
        if !repo.enabled {
            return Err(ApiError(
                StatusCode::CONFLICT,
                "Enable this repository before a run.".into(),
            ));
        }
        Some(PathBuf::from(repo.path))
    } else {
        if state.db.enabled_repositories().await?.is_empty() {
            return Err(ApiError(
                StatusCode::CONFLICT,
                "No repositories are enabled.".into(),
            ));
        }
        None
    };
    state
        .daemon
        .trigger_campaign(path, limit)
        .map_err(|error| ApiError(StatusCode::CONFLICT, error.to_string()))?;
    Ok(StatusCode::ACCEPTED)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StopRequest {}

pub async fn stop(State(state): State<Arc<AppState>>, Json(_): Json<StopRequest>) -> StatusCode {
    state.daemon.cancel_campaign();
    StatusCode::ACCEPTED
}

pub async fn stop_daemon(
    State(state): State<Arc<AppState>>,
    Json(_): Json<StopRequest>,
) -> StatusCode {
    state.daemon.request_stop();
    StatusCode::ACCEPTED
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{config::Config, daemon::Daemon, db::Database};
    use tokio::sync::RwLock;

    #[tokio::test]
    async fn repository_browser_reads_files_without_candidate_snapshots() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(repo.join("src")).unwrap();
        let init = crate::process::run(
            &repo,
            "git",
            &["init", "-q"],
            &[],
            std::time::Duration::from_secs(10),
        )
        .await;
        assert!(init.success);
        std::fs::write(repo.join(".gitignore"), "ignored.txt\n").unwrap();
        std::fs::write(repo.join("ignored.txt"), "private").unwrap();
        std::fs::write(repo.join("src/a file.rs"), "fn current() {}\n").unwrap();
        std::fs::write(repo.join("binary"), [0, 1, 2]).unwrap();
        std::fs::write(repo.join("large"), vec![b'a'; 2 * 1024 * 1024 + 1]).unwrap();
        std::fs::write(dir.path().join("outside"), "outside").unwrap();
        std::os::unix::fs::symlink(dir.path().join("outside"), repo.join("link")).unwrap();
        let db = Database::new(&dir.path().join("perf.db")).await.unwrap();
        db.run_migrations().await.unwrap();
        let id = db
            .add_repository(repo.to_str().unwrap(), "fixture")
            .await
            .unwrap();
        let config = Arc::new(RwLock::new(Config::default()));
        let (_daemon, daemon) = Daemon::new(db.clone(), config.clone());
        let state = Arc::new(AppState {
            db,
            config,
            config_path: None,
            daemon,
        });
        let Json(files) = repository_files(State(state.clone()), Path(id))
            .await
            .ok()
            .unwrap();
        assert!(files.contains(&"src/a file.rs".into()));
        assert!(!files.contains(&"ignored.txt".into()));
        assert!(!files.iter().any(|path| path.starts_with(".git/")));
        let Json(file) = repository_file(
            State(state.clone()),
            Path(id),
            Query(FileQuery {
                path: "src/a file.rs".into(),
            }),
        )
        .await
        .ok()
        .unwrap();
        assert_eq!(file.source, "fn current() {}\n");
        assert_eq!(file.path, "src/a file.rs");
        for (path, status) in [
            ("../outside", StatusCode::BAD_REQUEST),
            ("/etc/passwd", StatusCode::BAD_REQUEST),
            (".git/config", StatusCode::BAD_REQUEST),
            ("ignored.txt", StatusCode::NOT_FOUND),
            ("missing.rs", StatusCode::NOT_FOUND),
            ("link", StatusCode::FORBIDDEN),
            ("binary", StatusCode::UNPROCESSABLE_ENTITY),
            ("large", StatusCode::UNPROCESSABLE_ENTITY),
        ] {
            let error = repository_file(
                State(state.clone()),
                Path(id),
                Query(FileQuery { path: path.into() }),
            )
            .await
            .err()
            .unwrap();
            assert_eq!(error.0, status, "{path}");
        }
        assert_eq!(
            std::fs::read_to_string(repo.join("src/a file.rs")).unwrap(),
            "fn current() {}\n"
        );
    }

    #[tokio::test]
    async fn native_routes_keep_source_and_control_campaigns() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::new(&dir.path().join("perf.db")).await.unwrap();
        db.run_migrations().await.unwrap();
        let repo = db.add_repository("/repo", "fixture").await.unwrap();
        let config = Arc::new(RwLock::new(Config {
            data_dir: Some(dir.path().into()),
            ..Default::default()
        }));
        let (daemon, handle) = Daemon::new(db.clone(), config.clone());
        let state = Arc::new(AppState {
            db: db.clone(),
            config,
            config_path: None,
            daemon: handle.clone(),
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            axum::serve(listener, super::super::router(state))
                .await
                .unwrap()
        });
        let client = reqwest::Client::new();
        let get = |path: String| client.get(format!("{address}{path}"));
        let response = get(format!("/api/repositories/{repo}/run"))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let empty: serde_json::Value = response.json().await.unwrap();
        assert!(empty["run"].is_null());
        assert_eq!(empty["commit_order"], serde_json::json!([]));
        assert_eq!(
            get("/api/repositories/999/run".into())
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::NOT_FOUND
        );
        let workload_run = db.insert_run(repo, "base", None, "ok", None).await.unwrap();
        let run = db.insert_run(repo, "base", None, "ok", None).await.unwrap();
        let candidate = db
            .insert_candidate(
                run,
                "work",
                "harness",
                0,
                "hot",
                "src/lib.rs",
                2,
                4,
                700,
                0.7,
                "old-blob",
            )
            .await
            .unwrap();
        let source = "// source\nfn hot() {\n    work();\n}\n";
        db.save_candidate_source(candidate, "old-blob", source)
            .await
            .unwrap();
        db.set_candidate_blob(candidate, "later-blob")
            .await
            .unwrap();
        let trial = db
            .insert_trial(
                candidate,
                "accepted",
                None,
                Some("Less work"),
                Some("saved diff"),
                Some(1000),
                Some(800),
                Some(0.2),
                true,
                true,
                None,
            )
            .await
            .unwrap();
        db.insert_commit(trial, "commit-sha").await.unwrap();
        let report: serde_json::Value = get(format!("/api/repositories/{repo}/run"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(report["candidates"][0]["exclusive_count"], 700);
        assert_eq!(report["trials"][0]["candidate_id"], candidate);
        assert_eq!(report["commits"][trial.to_string()], "commit-sha");
        assert_eq!(report["commit_order"], serde_json::json!(["commit-sha"]));
        let snapshot: serde_json::Value = get(format!("/api/candidates/{candidate}/source"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(snapshot["file_blob"], "old-blob");
        assert_eq!(snapshot["source"], source);
        let empty_run = db
            .insert_run(repo, "later", None, "ok", None)
            .await
            .unwrap();
        let output = dir.path().join("campaigns/auto-fixture");
        std::fs::create_dir_all(&output).unwrap();
        let mut campaign = crate::campaign::CampaignReport::new(
            "/repo".into(),
            "base".into(),
            std::time::Duration::from_secs(7200),
        );
        campaign.passes.push(crate::campaign::OptimizationPass {
            run_id: run,
            measurement_only: false,
            status: "ok".into(),
            error: None,
            baselines: vec![],
            trials: db.trials_for_run(run).await.unwrap(),
            commits: vec!["commit-sha".into()],
        });
        campaign.workloads.push(crate::campaign::WorkloadAttempt {
            file: "src/lib.rs".into(),
            function: "hot".into(),
            status: "accepted".into(),
            reason: None,
            commit: Some("workload-sha".into()),
            run_id: Some(workload_run),
            tests: vec![],
        });
        campaign.save(&output).unwrap();
        crate::campaign::register_run(&output, empty_run, true).unwrap();
        let report: serde_json::Value = get(format!("/api/repositories/{repo}/run"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(report["run"]["id"], empty_run);
        assert_eq!(report["campaign"]["summary"]["accepted_changes"], 1);
        assert_eq!(
            report["commit_order"],
            serde_json::json!(["workload-sha", "commit-sha"])
        );
        assert_eq!(report["trials"][0]["id"], trial);
        assert_eq!(report["commits"][trial.to_string()], "commit-sha");
        let heat: serde_json::Value = get(format!("/api/repositories/{repo}/heat"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(heat[0]["id"], candidate);
        let newer = db
            .insert_candidate(
                empty_run,
                "work",
                "harness",
                0,
                "hot",
                "src/lib.rs",
                2,
                4,
                600,
                0.6,
                "new-blob",
            )
            .await
            .unwrap();
        let heat: serde_json::Value = get(format!("/api/repositories/{repo}/heat"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(heat.as_array().unwrap().len(), 1);
        assert_eq!(heat[0]["id"], newer);
        assert_eq!(
            get("/api/candidates/999/source".into())
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::NOT_FOUND
        );
        let post = |path: &str| client.post(format!("{address}{path}"));
        assert_eq!(
            post("/api/run")
                .json(&serde_json::json!({"repository_id": 999}))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::NOT_FOUND
        );
        db.set_enabled(repo, false).await.unwrap();
        assert_eq!(
            post("/api/run")
                .json(&serde_json::json!({"repository_id": repo}))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::CONFLICT
        );
        assert_eq!(
            post("/api/run")
                .json(&serde_json::json!({}))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::CONFLICT
        );
        db.set_enabled(repo, true).await.unwrap();
        assert_eq!(
            post("/api/run")
                .header("content-type", "application/x-www-form-urlencoded")
                .body("repository_id=1")
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::UNSUPPORTED_MEDIA_TYPE
        );
        assert_eq!(
            post("/api/stop").send().await.unwrap().status(),
            StatusCode::UNSUPPORTED_MEDIA_TYPE
        );
        for options in [
            serde_json::json!({"duration_seconds": 0}),
            serde_json::json!({"duration_seconds": 60, "until_stopped": true}),
        ] {
            assert_eq!(
                post("/api/run")
                    .json(&options)
                    .send()
                    .await
                    .unwrap()
                    .status(),
                StatusCode::BAD_REQUEST
            );
        }
        assert_eq!(
            post("/api/run")
                .json(&serde_json::json!({"repository_id": repo, "duration_seconds": 60}))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::ACCEPTED
        );
        assert!(handle.campaign_active());
        let status: serde_json::Value = get("/api/status".into())
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(status["activity"]["repository_path"], "/repo");
        assert_eq!(status["activity"]["stop_requested"], false);
        assert!(status["activity"]["elapsed_seconds"].is_number());
        assert_eq!(
            post("/api/run")
                .json(&serde_json::json!({}))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::CONFLICT
        );
        assert_eq!(
            post("/api/stop")
                .json(&serde_json::json!({}))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::ACCEPTED
        );
        let status: serde_json::Value = get("/api/status".into())
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        assert_eq!(status["campaign_active"], true);
        assert_eq!(status["activity"]["stop_requested"], true);
        assert_eq!(
            get("/api/repositories".into())
                .header("host", "other.example")
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            post("/api/daemon/stop").send().await.unwrap().status(),
            StatusCode::UNSUPPORTED_MEDIA_TYPE
        );
        assert_eq!(
            post("/api/daemon/stop")
                .json(&serde_json::json!({}))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::ACCEPTED
        );
        tokio::time::timeout(std::time::Duration::from_secs(2), daemon.run())
            .await
            .expect("The daemon must stop.");
        server.abort();
    }
}
