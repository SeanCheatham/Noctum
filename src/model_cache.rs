//! Store model weights in the shared Hugging Face cache.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use hf_hub::HFClient;

use crate::hashutil::sha256_file;
use crate::lockfile::ModelLock;

fn repo_folder(lock: &ModelLock) -> String {
    format!("models--{}", lock.gguf_repo.replace('/', "--"))
}

pub(crate) fn snapshot_path(cache: &Path, lock: &ModelLock) -> PathBuf {
    cache
        .join(repo_folder(lock))
        .join("snapshots")
        .join(&lock.gguf_revision)
        .join(&lock.gguf_repo_path)
}

fn matches(path: &Path, lock: &ModelLock) -> Result<bool> {
    if !path.is_file() || std::fs::metadata(path)?.len() != lock.gguf_bytes {
        return Ok(false);
    }
    Ok(sha256_file(path)? == lock.gguf_sha256)
}

pub(crate) async fn ensure(lock: &ModelLock) -> Result<PathBuf> {
    let client = HFClient::new()?;
    ensure_with_client(lock, &client).await
}

async fn ensure_with_client(lock: &ModelLock, client: &HFClient) -> Result<PathBuf> {
    let cache = client.cache_dir();
    let snapshot = snapshot_path(cache, lock);
    if matches(&snapshot, lock)? {
        return Ok(snapshot);
    }

    std::fs::create_dir_all(cache)?;
    let free = crate::model::free_bytes(cache)?;
    let need = lock.gguf_bytes.saturating_add(512 * 1024 * 1024);
    if free < need {
        anyhow::bail!(
            "need {need} free bytes under {}, have {free}",
            cache.display()
        );
    }

    let (owner, name) = hf_hub::split_id(&lock.gguf_repo);
    let path = client
        .model(owner, name)
        .download_file()
        .filename(lock.gguf_repo_path.clone())
        .revision(lock.gguf_revision.clone())
        .force_download(true)
        .send()
        .await
        .context("download model to the Hugging Face cache")?;
    if !matches(&path, lock)? {
        anyhow::bail!("model at {} does not match model.lock.toml", path.display());
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::ModelQuant;
    use crate::hashutil::sha256_bytes;
    use wiremock::{matchers, Mock, MockServer, ResponseTemplate};

    const BYTES: &[u8] = b"shared model weights";

    fn model() -> ModelLock {
        let mut lock = ModelLock::load_quant(ModelQuant::Q2).unwrap();
        lock.gguf_bytes = BYTES.len() as u64;
        lock.gguf_sha256 = sha256_bytes(BYTES);
        lock
    }

    fn client(cache: &Path, endpoint: &str) -> HFClient {
        HFClient::builder()
            .cache_dir(cache)
            .endpoint(endpoint)
            .token("")
            .retry_max_attempts(1)
            .build()
            .unwrap()
    }

    #[tokio::test]
    async fn uses_an_external_snapshot_without_network_or_writes() {
        let cache = tempfile::tempdir().unwrap();
        let server = MockServer::start().await;
        let lock = model();
        let snapshot = snapshot_path(cache.path(), &lock);
        std::fs::create_dir_all(snapshot.parent().unwrap()).unwrap();
        std::fs::write(&snapshot, BYTES).unwrap();
        assert_eq!(
            ensure_with_client(&lock, &client(cache.path(), &server.uri()))
                .await
                .unwrap(),
            snapshot
        );
        assert!(server.received_requests().await.unwrap().is_empty());
        assert!(!crate::lockfile::stamp_path(&snapshot).exists());
    }

    #[tokio::test]
    async fn downloads_to_the_shared_cache_and_replaces_bad_weights() {
        let cache = tempfile::tempdir().unwrap();
        let lock = model();
        let server = MockServer::start().await;
        let url_path = format!(
            "/{}/resolve/{}/{}",
            lock.gguf_repo, lock.gguf_revision, lock.gguf_repo_path
        );
        Mock::given(matchers::method("HEAD"))
            .and(matchers::path(&url_path))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("etag", format!("\"{}\"", lock.gguf_sha256))
                    .insert_header("x-repo-commit", lock.gguf_revision.clone())
                    .insert_header("content-length", BYTES.len().to_string()),
            )
            .expect(2)
            .mount(&server)
            .await;
        Mock::given(matchers::method("GET"))
            .and(matchers::path(&url_path))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(BYTES))
            .expect(2)
            .mount(&server)
            .await;
        let client = client(cache.path(), &server.uri());
        let snapshot = ensure_with_client(&lock, &client).await.unwrap();
        assert_eq!(std::fs::read(&snapshot).unwrap(), BYTES);
        let blob = cache
            .path()
            .join(repo_folder(&lock))
            .join("blobs")
            .join(&lock.gguf_sha256);
        assert_eq!(
            snapshot.canonicalize().unwrap(),
            blob.canonicalize().unwrap()
        );
        std::fs::write(&blob, vec![0; BYTES.len()]).unwrap();
        ensure_with_client(&lock, &client).await.unwrap();
        assert_eq!(std::fs::read(&snapshot).unwrap(), BYTES);
    }

    #[tokio::test]
    async fn rejects_a_download_with_the_wrong_hash() {
        let cache = tempfile::tempdir().unwrap();
        let lock = model();
        let server = MockServer::start().await;
        Mock::given(matchers::method("HEAD"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("etag", lock.gguf_sha256.clone())
                    .insert_header("x-repo-commit", lock.gguf_revision.clone())
                    .insert_header("content-length", BYTES.len().to_string()),
            )
            .mount(&server)
            .await;
        Mock::given(matchers::method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(vec![0; BYTES.len()]))
            .mount(&server)
            .await;
        let error = ensure_with_client(&lock, &client(cache.path(), &server.uri()))
            .await
            .unwrap_err();
        assert!(
            error.to_string().contains("does not match model.lock.toml"),
            "{error:#}"
        );
    }
}
