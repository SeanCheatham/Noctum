//! llama.cpp owned by Noctum. No other local model server is installed or spoken to.
//!
//! The server is started for one completion and stopped before QEMU runs.
//! Apple silicon uses Metal. Linux uses the CPU.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use futures_util::StreamExt;
use serde::Deserialize;
use serde_json::json;
use tokio::io::AsyncWriteExt;

use crate::config::ModelQuant;
use crate::hashutil::{sha256_file, tail_str};
use crate::lockfile::{self, ModelLock};
use crate::ports::{ChatMessage, Completion, Inferencer};
use crate::process::signal_group;
use crate::profile::HotFunction;

const SCHEMA: &str = include_str!("../grammar/patch_schema.json");
const DOWNLOAD_ATTEMPTS: u32 = 3;
const HEALTH_WAIT: Duration = Duration::from_secs(300);
const COMPLETE_TIMEOUT: Duration = Duration::from_secs(30 * 60);
const CONTEXT_TOKENS: u32 = 16384;
const COMPLETION_TOKENS: u32 = 8192;
const TEMPLATE_HEADROOM: u32 = 256;
const REASONING_TOKENS: u32 = 2048;

#[derive(Debug, Clone)]
pub struct PromptInput<'a> {
    pub test_name: &'a str,
    pub test_source: &'a str,
    pub hot: &'a HotFunction,
    pub callee_sources: &'a [(String, String)],
    pub repair_diff: Option<&'a str>,
    pub repair_output: Option<&'a str>,
}

pub fn build_messages(input: &PromptInput<'_>) -> Vec<ChatMessage> {
    build_messages_for_target(input, crate::MUSL_TARGET)
}

pub fn build_messages_for_target(input: &PromptInput<'_>, target: &str) -> Vec<ChatMessage> {
    let system = "\
You reduce the number of guest instruction callbacks inside one single-threaded Rust test body. \
Preserve assertions, fixed loop bounds, and libtest success. Do not add dependencies. \
Do not edit noctum.toml, Cargo.toml, or Cargo.lock. Return a unified diff and a short summary. \
The fence that measures the body is not in the source. Do not delete the work of a fixed loop. \
Replace the hot function with a cheaper algorithm that returns the same value for every input. \
Do not delete a computation the assertions observe, and do not replace it with a constant. \
Each file needs diff --git, --- a/path, and +++ b/path lines before its first hunk. \
Copy unchanged and removed lines exactly from the source, \
including indentation. Put every changed line inside a hunk.";
    let mut user = format!(
        "Target: {target}\nTest: {}\nHot function: {}\nFile: {}\nLines: {}-{}\nExclusive instructions: {}\nShare of fenced total: {:.4}\n\nHot function source:\n```rust\n{}\n```\n\nTest source:\n```rust\n{}\n```\n",
        input.test_name,
        input.hot.name,
        input.hot.file,
        input.hot.line_start,
        input.hot.line_end,
        input.hot.exclusive,
        input.hot.share,
        input.hot.source,
        input.test_source
    );
    if let Some(diff) = input.repair_diff {
        user.push_str("\nThe previous diff failed the build or the test suite. Use the original source above as the base for a replacement diff.\n");
        user.push_str(diff);
        user.push('\n');
    }
    if let Some(output) = input.repair_output {
        user.push_str("\nTool output tail:\n");
        user.push_str(output);
        user.push('\n');
    }
    vec![
        ChatMessage {
            role: "system".into(),
            content: system.into(),
            context: Vec::new(),
        },
        ChatMessage {
            role: "user".into(),
            content: user,
            context: input
                .callee_sources
                .iter()
                .map(|(name, source)| format!("\nDirect callee {name}:\n```rust\n{source}\n```\n"))
                .collect(),
        },
    ]
}

pub struct LlamaManager {
    pub data_dir: PathBuf,
    pub quant: ModelQuant,
}

impl LlamaManager {
    pub fn new(data_dir: impl Into<PathBuf>, quant: ModelQuant) -> Self {
        Self {
            data_dir: data_dir.into(),
            quant,
        }
    }
}

impl Inferencer for LlamaManager {
    async fn complete(
        &self,
        messages: &[ChatMessage],
        cancel: &AtomicBool,
        output: &std::path::Path,
    ) -> Result<Completion> {
        let server = lockfile::server_path(&self.data_dir);
        let gguf = lockfile::gguf_path(self.quant);
        complete_with(&server, &gguf, messages, cancel, output).await
    }
}

/// A llama-server binary and a GGUF chosen by the caller.
///
/// [`LlamaManager`] is the production path and always loads the GGUF named in
/// `model.lock.toml`. This endpoint is the same server invocation with an
/// explicit file, so a machine that cannot hold that model can still run one
/// real completion.
pub struct LlamaEndpoint {
    pub server: PathBuf,
    pub gguf: PathBuf,
}

impl Inferencer for LlamaEndpoint {
    async fn complete(
        &self,
        messages: &[ChatMessage],
        cancel: &AtomicBool,
        output: &std::path::Path,
    ) -> Result<Completion> {
        complete_with(&self.server, &self.gguf, messages, cancel, output).await
    }
}

async fn complete_with(
    server: &Path,
    gguf: &Path,
    messages: &[ChatMessage],
    cancel: &AtomicBool,
    output: &Path,
) -> Result<Completion> {
    if cancel.load(Ordering::SeqCst) {
        bail!("inference cancelled");
    }
    let start = std::time::Instant::now();
    let mut startup_ms = None;
    let result = async {
        ensure_gguf_fits(gguf)?;
        oneshot(server, gguf, messages, cancel, output, &mut startup_ms).await
    }
    .await;
    crate::evidence::write_json(
        &output.join("timing.json"),
        &json!({
            "elapsed_ms": start.elapsed().as_millis() as u64,
            "startup_ms": startup_ms,
            "error": result.as_ref().err().map(ToString::to_string),
        }),
    )?;
    result
}

fn ensure_gguf_fits(gguf: &Path) -> Result<()> {
    let meta = std::fs::metadata(gguf)
        .with_context(|| format!("model file {} is missing", gguf.display()))?;
    let available = mem_available()?;
    let need = meta.len().saturating_add(1024 * 1024 * 1024);
    if available < need {
        bail!(
            "need {need} bytes of available RAM for {}, have {available}",
            gguf.display()
        );
    }
    Ok(())
}

async fn oneshot(
    server: &Path,
    gguf: &Path,
    messages: &[ChatMessage],
    cancel: &AtomicBool,
    output: &Path,
    startup_ms: &mut Option<u64>,
) -> Result<Completion> {
    let start = std::time::Instant::now();
    let port = ephemeral_port()?;
    let threads = physical_cores().saturating_sub(1).max(1);
    std::fs::create_dir_all(output)?;
    let log_path = output.join("server.log");
    let log_file = std::fs::File::create(&log_path)
        .with_context(|| format!("create {}", log_path.display()))?;
    let lib_dir = server.parent().unwrap_or(Path::new("."));
    let mut child = tokio::process::Command::new(server);
    child
        .args(server_args(gguf, port, threads))
        .env("LD_LIBRARY_PATH", lib_dir)
        .current_dir(lib_dir)
        .kill_on_drop(true)
        .stdout(std::process::Stdio::null())
        .stderr(log_file);
    #[cfg(unix)]
    {
        child.process_group(0);
    }
    let mut child = child.spawn().context("spawn llama-server")?;
    let pid = child.id().unwrap_or(0);
    let base = format!("http://127.0.0.1:{port}");
    let health = wait_health(&base, cancel).await;
    if let Err(err) = health {
        signal_group(pid, "-KILL");
        let _ = child.kill().await;
        let _ = child.wait().await;
        bail!("{err}\n{}", log_tail(&log_path));
    }
    *startup_ms = Some(start.elapsed().as_millis() as u64);
    let result = chat(&base, messages, cancel, output).await;
    stop_server(pid, &mut child).await;
    let result = result.map_err(|error| anyhow::anyhow!("{error:#}\n{}", log_tail(&log_path)));
    result
}

fn log_tail(path: &Path) -> String {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    tail_str(&text, 2000)
}

async fn wait_health(base: &str, cancel: &AtomicBool) -> Result<()> {
    let client = reqwest::Client::new();
    let deadline = tokio::time::Instant::now() + HEALTH_WAIT;
    while tokio::time::Instant::now() < deadline {
        if cancel.load(Ordering::SeqCst) {
            bail!("inference cancelled");
        }
        if let Ok(response) = client.get(format!("{base}/health")).send().await {
            if response.status().is_success() {
                let body = response.text().await.unwrap_or_default();
                if body.contains("ok") {
                    return Ok(());
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    bail!("llama-server did not become healthy")
}

async fn prompt_request(
    client: &reqwest::Client,
    base: &str,
    endpoint: &str,
    payload: serde_json::Value,
    cancel: &AtomicBool,
) -> Result<serde_json::Value> {
    tokio::select! {
        result = async {
            client.post(format!("{base}/{endpoint}"))
                .json(&payload).timeout(Duration::from_secs(60)).send().await?
                .error_for_status()?.json().await
        } => result.with_context(|| format!("llama-server {endpoint}")),
        _ = wait_cancel(cancel) => bail!("inference cancelled"),
    }
}

async fn budget_messages(
    base: &str,
    messages: &[ChatMessage],
    cancel: &AtomicBool,
) -> Result<Vec<ChatMessage>> {
    let client = reqwest::Client::new();
    let mut messages = messages.to_vec();
    loop {
        if cancel.load(Ordering::SeqCst) {
            bail!("inference cancelled");
        }
        let template = prompt_request(
            &client,
            base,
            "apply-template",
            chat_payload(&messages)?,
            cancel,
        )
        .await?;
        let prompt = template["prompt"]
            .as_str()
            .context("template has no prompt")?;
        let tokens = prompt_request(
            &client,
            base,
            "tokenize",
            json!({
                "content": prompt, "add_special": false, "parse_special": true,
            }),
            cancel,
        )
        .await?;
        let count = tokens["tokens"]
            .as_array()
            .context("tokenizer has no tokens")?
            .len();
        let limit = (CONTEXT_TOKENS - COMPLETION_TOKENS - TEMPLATE_HEADROOM) as usize;
        if count <= limit {
            for message in &mut messages {
                message.content.push_str(&message.context.concat());
                message.context.clear();
            }
            tracing::info!(
                prompt_tokens = count,
                output_tokens = COMPLETION_TOKENS,
                "model context reserved"
            );
            return Ok(messages);
        }
        let Some(message) = messages
            .iter_mut()
            .rev()
            .find(|message| !message.context.is_empty())
        else {
            bail!("required model input has {count} tokens; input limit is {limit} with {COMPLETION_TOKENS} output tokens reserved");
        };
        message.context.pop();
    }
}

fn chat_payload(messages: &[ChatMessage]) -> Result<serde_json::Value> {
    let schema: serde_json::Value = serde_json::from_str(SCHEMA)?;
    Ok(json!({
        "messages": messages.iter().map(|message| json!({
            "role": message.role,
            "content": format!("{}{}", message.content, message.context.concat()),
        })).collect::<Vec<_>>(),
        "temperature": 0.2,
        "reasoning_effort": "low",
        "max_tokens": COMPLETION_TOKENS,
        "response_format": {
            "type": "json_schema",
            "json_schema": {
                "name": "patch",
                "strict": true,
                "schema": schema,
            }
        }
    }))
}

#[derive(Default, serde::Serialize)]
struct ChatStream {
    content: String,
    reasoning: String,
    usage: serde_json::Value,
    timings: serde_json::Value,
    finish_reason: Option<String>,
}

impl ChatStream {
    fn event(&mut self, line: &[u8]) -> Result<()> {
        let Some(data) = line.strip_prefix(b"data:") else {
            return Ok(());
        };
        let data = std::str::from_utf8(data)?.trim();
        if data == "[DONE]" {
            return Ok(());
        }
        let event: serde_json::Value = serde_json::from_str(data)?;
        if !event["timings"].is_null() {
            self.timings = event["timings"].clone();
        }
        if !event["usage"].is_null() {
            self.usage = event["usage"].clone();
        }
        if let Some(error) = event.get("error") {
            bail!("model stream error: {error}");
        }
        if let Some(choices) = event["choices"].as_array() {
            for choice in choices {
                if let Some(text) = choice["delta"]["content"].as_str() {
                    self.content.push_str(text);
                }
                if let Some(text) = choice["delta"]["reasoning_content"].as_str() {
                    self.reasoning.push_str(text);
                }
                if let Some(reason) = choice["finish_reason"].as_str() {
                    self.finish_reason = Some(reason.into());
                }
            }
        }
        Ok(())
    }

    fn save(&self, output: &Path) -> Result<()> {
        std::fs::write(output.join("response.txt"), &self.content)?;
        std::fs::write(output.join("reasoning.txt"), &self.reasoning)?;
        crate::evidence::write_json(&output.join("response.json"), self)
    }
}

pub async fn chat(
    base: &str,
    messages: &[ChatMessage],
    cancel: &AtomicBool,
    output: &Path,
) -> Result<Completion> {
    std::fs::create_dir_all(output)?;
    crate::evidence::write_json(&output.join("input.json"), &chat_payload(messages)?)?;
    crate::evidence::write_json(&output.join("status.json"), &json!({"status": "running"}))?;
    let result = chat_stream(base, messages, cancel, output).await;
    crate::evidence::write_json(
        &output.join("status.json"),
        &json!({
            "status": if result.is_ok() { "complete" } else if cancel.load(Ordering::SeqCst) { "incomplete" } else { "error" },
            "error": result.as_ref().err().map(|error| format!("{error:#}")),
        }),
    )?;
    result.map_err(|error| anyhow::anyhow!("{error:#}\nEvidence: {}", output.display()))
}

async fn chat_stream(
    base: &str,
    messages: &[ChatMessage],
    cancel: &AtomicBool,
    output: &Path,
) -> Result<Completion> {
    let messages = budget_messages(base, messages, cancel).await?;
    let mut payload = chat_payload(&messages)?;
    payload["stream"] = json!(true);
    payload["stream_options"] = json!({"include_usage": true});
    crate::evidence::write_json(&output.join("request.json"), &payload)?;
    let client = reqwest::Client::new();
    let request = client
        .post(format!("{base}/v1/chat/completions"))
        .json(&payload)
        .timeout(COMPLETE_TIMEOUT)
        .send();
    let response = tokio::select! {
        response = request => response.context("llama-server request")?,
        _ = wait_cancel(cancel) => bail!("inference cancelled"),
    };
    if !response.status().is_success() {
        let text = response.text().await.unwrap_or_default();
        std::fs::write(output.join("response.txt"), &text)?;
        bail!("llama-server returned an error: {}", tail_str(&text, 2000));
    }
    let response = receive_stream(response.bytes_stream(), cancel, output).await?;
    tracing::info!(usage = %response.usage, finish_reason = ?response.finish_reason, "model response saved");
    match response.finish_reason.as_deref() {
        Some("length") => {
            bail!("model response reached the output token limit; no patch was applied")
        }
        None => bail!("model stream ended before completion"),
        _ => parse_completion(&response.content),
    }
}

async fn receive_stream<S, B, E>(
    mut stream: S,
    cancel: &AtomicBool,
    output: &Path,
) -> Result<ChatStream>
where
    S: futures_util::Stream<Item = std::result::Result<B, E>> + Unpin,
    B: AsRef<[u8]>,
    E: std::error::Error + Send + Sync + 'static,
{
    let mut raw = tokio::fs::File::create(output.join("response.sse")).await?;
    let mut pending = Vec::new();
    let mut response = ChatStream::default();
    let mut saved_at = std::time::Instant::now();
    response.save(output)?;
    loop {
        let chunk = tokio::select! {
            chunk = stream.next() => chunk,
            _ = wait_cancel(cancel) => { response.save(output)?; bail!("inference cancelled"); },
        };
        let Some(chunk) = chunk else {
            break;
        };
        let chunk = chunk?;
        raw.write_all(chunk.as_ref()).await?;
        raw.flush().await?;
        pending.extend_from_slice(chunk.as_ref());
        while let Some(end) = pending.iter().position(|byte| *byte == b'\n') {
            let line: Vec<_> = pending.drain(..=end).collect();
            response.event(&line)?;
        }
        if saved_at.elapsed() >= Duration::from_secs(1) {
            response.save(output)?;
            saved_at = std::time::Instant::now();
        }
    }
    if !pending.is_empty() {
        response.event(&pending)?;
    }
    response.save(output)?;
    Ok(response)
}

pub fn parse_completion(content: &str) -> Result<Completion> {
    #[derive(Deserialize)]
    struct Patch {
        summary: String,
        diff: String,
    }
    let mut patch: Patch =
        serde_json::from_str(content.trim()).context("model output was not the patch schema")?;
    if patch.summary.trim().is_empty() || patch.diff.trim().is_empty() {
        bail!("model output was empty");
    }
    if !patch.diff.ends_with('\n') {
        patch.diff.push('\n');
    }
    Ok(Completion {
        summary: patch.summary,
        diff: patch.diff,
    })
}

async fn wait_cancel(cancel: &AtomicBool) {
    while !cancel.load(Ordering::SeqCst) {
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

async fn stop_server(pid: u32, child: &mut tokio::process::Child) {
    signal_group(pid, "-TERM");
    let grace = tokio::time::timeout(Duration::from_secs(10), child.wait()).await;
    if grace.is_err() {
        signal_group(pid, "-KILL");
        let _ = child.kill().await;
    }
}

pub fn server_args(gguf: &Path, port: u16, threads: usize) -> Vec<String> {
    vec![
        "-m".into(),
        gguf.display().to_string(),
        "--host".into(),
        "127.0.0.1".into(),
        "--port".into(),
        port.to_string(),
        "-c".into(),
        CONTEXT_TOKENS.to_string(),
        "-t".into(),
        threads.to_string(),
        "-ngl".into(),
        "99".into(),
        "-np".into(),
        "1".into(),
        "-b".into(),
        "256".into(),
        "-ub".into(),
        "128".into(),
        "--reasoning-effort".into(),
        "low".into(),
        "--reasoning-budget".into(),
        REASONING_TOKENS.to_string(),
        "--jinja".into(),
    ]
}

pub async fn pull(data_dir: &Path, quant: ModelQuant) -> Result<()> {
    let lock = ModelLock::load_quant(quant)?;
    std::fs::create_dir_all(data_dir)?;
    let free = free_bytes(data_dir)?;
    let need = 512 * 1024 * 1024;
    if free < need {
        bail!(
            "need {need} free bytes under {}, have {free}",
            data_dir.display()
        );
    }
    std::fs::create_dir_all(lockfile::model_dir(data_dir))?;
    crate::model_cache::ensure(&lock).await?;
    download_verified(
        &lock.llama_cpp_url,
        &lockfile::archive_path(data_dir),
        &lock.llama_cpp_sha256,
    )
    .await?;
    extract_llama(
        &lockfile::archive_path(data_dir),
        &lockfile::model_dir(data_dir),
    )?;
    lockfile::verify_model(data_dir, quant)?;
    Ok(())
}

pub async fn download_verified(url: &str, dest: &Path, expected: &str) -> Result<()> {
    if dest.is_file() && sha256_file(dest).ok().as_deref() == Some(expected) {
        lockfile::write_stamp(dest, expected)?;
        return Ok(());
    }
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let partial = dest.with_extension("partial");
    let mut last = None;
    for _ in 0..DOWNLOAD_ATTEMPTS {
        match download_once(url, &partial).await {
            Ok(()) => {
                let got = sha256_file(&partial)?;
                if got == expected {
                    std::fs::rename(&partial, dest)?;
                    lockfile::write_stamp(dest, expected)?;
                    return Ok(());
                }
                let _ = std::fs::remove_file(&partial);
                last = Some(anyhow::anyhow!(
                    "checksum mismatch for {} from {url}: expected {expected}, got {got}",
                    dest.display()
                ));
            }
            Err(err) => {
                let _ = std::fs::remove_file(&partial);
                last = Some(err);
            }
        }
    }
    Err(last.unwrap_or_else(|| anyhow::anyhow!("download failed")))
}

async fn download_once(url: &str, partial: &Path) -> Result<()> {
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::limited(10))
        .build()?;
    let mut request = client.get(url);
    let mut append = false;
    if partial.is_file() {
        let len = std::fs::metadata(partial)?.len();
        if len > 0 {
            request = request.header("Range", format!("bytes={len}-"));
            append = true;
        }
    }
    let response = request.send().await.context("download")?;
    let status = response.status();
    if status == reqwest::StatusCode::RANGE_NOT_SATISFIABLE {
        let _ = std::fs::remove_file(partial);
        bail!("range not satisfiable");
    }
    if append && status != reqwest::StatusCode::PARTIAL_CONTENT && status != reqwest::StatusCode::OK
    {
        bail!("download status {status}");
    }
    if !append && !status.is_success() {
        bail!("download status {status}");
    }
    if status == reqwest::StatusCode::OK {
        append = false;
    }
    let mut file = tokio::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .append(append)
        .truncate(!append)
        .open(partial)
        .await?;
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        file.write_all(&chunk?).await?;
    }
    file.flush().await?;
    Ok(())
}

fn extract_llama(archive: &Path, dest: &Path) -> Result<()> {
    std::fs::create_dir_all(dest)?;
    let file = std::fs::File::open(archive)?;
    let decoder = flate2::read::GzDecoder::new(file);
    let mut tar = tar::Archive::new(decoder);
    for entry in tar.entries()? {
        let mut entry = entry?;
        let path = entry.path()?.to_path_buf();
        let mut parts = Vec::new();
        for component in path.components() {
            match component {
                std::path::Component::CurDir => {}
                std::path::Component::Normal(part) => parts.push(part),
                _ => bail!("archive path is not relative: {}", path.display()),
            }
        }
        if parts.first().is_some_and(|part| {
            part.to_str()
                .and_then(|value| value.strip_prefix("llama-b"))
                .is_some_and(|value| value.as_bytes().first().is_some_and(u8::is_ascii_digit))
        }) {
            parts.remove(0);
        }
        let relative: PathBuf = parts.into_iter().collect();
        if relative.as_os_str().is_empty() {
            continue;
        }
        let out = dest.join(relative);
        if entry.header().entry_type().is_dir() {
            std::fs::create_dir_all(&out)?;
        } else {
            if let Some(parent) = out.parent() {
                std::fs::create_dir_all(parent)?;
            }
            entry.unpack(&out)?;
        }
    }
    let server = dest.join("llama-server");
    if !server.is_file() {
        bail!("archive did not contain llama-server");
    }
    Ok(())
}

#[cfg(target_os = "macos")]
pub fn mem_available() -> Result<u64> {
    let total = sysctl_number("hw.memsize")?;
    let output = std::process::Command::new("memory_pressure")
        .arg("-Q")
        .output()
        .context("read memory pressure")?;
    if !output.status.success() {
        bail!("memory_pressure failed");
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let percent = text
        .lines()
        .find_map(|line| {
            line.strip_prefix("System-wide memory free percentage:")
                .and_then(|value| value.trim().strip_suffix('%'))
                .and_then(|value| value.parse::<u64>().ok())
        })
        .filter(|value| *value <= 100)
        .context("memory free percentage is missing")?;
    Ok(total / 100 * percent)
}

#[cfg(target_os = "macos")]
fn sysctl_number(name: &str) -> Result<u64> {
    let output = std::process::Command::new("sysctl")
        .args(["-n", name])
        .output()
        .context("sysctl")?;
    if !output.status.success() {
        bail!("sysctl {name} failed");
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().parse()?)
}

#[cfg(not(target_os = "macos"))]
pub fn mem_available() -> Result<u64> {
    bail!("Local model inference requires macOS on Apple silicon.")
}

pub fn free_bytes(path: &Path) -> Result<u64> {
    if !path.exists() {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).ok();
        }
    }
    let output = std::process::Command::new("df")
        .args(["-Pk", &path.display().to_string()])
        .output()
        .context("df")?;
    if !output.status.success() {
        bail!("df failed: {}", String::from_utf8_lossy(&output.stderr));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let line = text.lines().nth(1).context("df produced no data")?;
    let avail = line
        .split_whitespace()
        .nth(3)
        .context("df available column")?;
    Ok(avail.parse::<u64>()?.saturating_mul(1024))
}

pub fn physical_cores() -> usize {
    #[cfg(target_os = "macos")]
    if let Ok(cores) = sysctl_number("hw.physicalcpu") {
        return (cores as usize).max(1);
    }
    fallback_cores()
}

fn fallback_cores() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
}

fn ephemeral_port() -> Result<u16> {
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    Ok(listener.local_addr()?.port())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::HotFunction;

    fn hot() -> HotFunction {
        HotFunction {
            name: "encode".into(),
            file: "src/lib.rs".into(),
            line_start: 1,
            line_end: 6,
            exclusive: 80_000,
            share: 0.8,
            source: "fn encode(input: &[u8]) -> Vec<u8> { input.to_vec() }".into(),
            is_test: false,
        }
    }

    #[test]
    fn prompt_names_the_test_and_forbids_new_dependencies() {
        let messages = build_messages(&PromptInput {
            test_name: "encode_batch",
            test_source: "fn encode_batch() { assert_eq!(1, 1); }",
            hot: &hot(),
            callee_sources: &[],
            repair_diff: None,
            repair_output: None,
        });
        let system = &messages[0].content;
        assert!(system.contains("unified diff"));
        assert!(system.contains("Do not add dependencies"));
        assert!(system.contains("diff --git"));
        assert!(system.contains("cheaper algorithm"));
        assert!(system.contains("same value for every input"));
        assert!(
            !system.contains("Delete only work"),
            "the prompt must not ask for a deleted unused computation"
        );
        assert!(messages[1].content.contains("encode_batch"));
        assert!(messages[1].content.contains("fn encode"));
    }

    #[test]
    fn server_uses_one_slot_and_bounded_reasoning() {
        let args = server_args(Path::new("model.gguf"), 9, 3);
        let joined = args.join(" ");
        assert!(joined.contains("-ngl 99"));
        assert!(joined.contains("-np 1"));
        assert!(joined.contains("--reasoning-effort low"));
        assert!(joined.contains("--reasoning-budget 2048"));
        assert!(joined.contains("-c 16384"));
        assert!(joined.contains("--host 127.0.0.1"));
    }

    #[test]
    fn parses_a_schema_object() {
        let completion =
            parse_completion(r#"{"summary":"shorter","diff":"diff --git a/a b/a\n"}"#).unwrap();
        assert_eq!(completion.summary, "shorter");
    }

    #[test]
    fn extra_text_is_rejected() {
        assert!(parse_completion("sure, here is a diff").is_err());
    }

    #[tokio::test]
    async fn a_completion_without_a_final_newline_can_be_applied() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(directory.path().join("a.rs"), "old\n").unwrap();
        let raw = json!({
            "summary": "replace the line",
            "diff": "diff --git a/a.rs b/a.rs\n--- a/a.rs\n+++ b/a.rs\n@@ -1 +1 @@\n-old\n+new",
        });
        let completion = parse_completion(&raw.to_string()).unwrap();
        crate::worktree::apply(directory.path(), &completion.diff, false)
            .await
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(directory.path().join("a.rs")).unwrap(),
            "new\n"
        );
    }

    #[test]
    fn extracts_flat_and_wrapped_server_packages() {
        for prefix in ["", "llama-b12588-mix-c0c3de8/"] {
            let temp = tempfile::tempdir().unwrap();
            let archive = temp.path().join("archive.tar.gz");
            let encoder = flate2::write::GzEncoder::new(
                std::fs::File::create(&archive).unwrap(),
                flate2::Compression::fast(),
            );
            let mut tar = tar::Builder::new(encoder);
            let mut header = tar::Header::new_gnu();
            header.set_size(6);
            header.set_mode(0o755);
            header.set_cksum();
            tar.append_data(&mut header, format!("{prefix}llama-server"), &b"server"[..])
                .unwrap();
            tar.into_inner().unwrap().finish().unwrap();
            let dest = temp.path().join("runtime");
            extract_llama(&archive, &dest).unwrap();
            assert_eq!(std::fs::read(dest.join("llama-server")).unwrap(), b"server");
        }
    }

    #[test]
    fn host_resource_checks_return_bytes() {
        assert!(mem_available().unwrap() > 0);
        let temp = tempfile::tempdir().unwrap();
        assert!(free_bytes(temp.path()).unwrap() > 1024 * 1024);
        assert!(physical_cores() > 0);
    }

    #[tokio::test]
    #[ignore = "requires the cached model and server"]
    async fn cached_server_reserves_output_space() {
        let data = PathBuf::from(std::env::var_os("NOCTUM_TEST_RUNTIME_DATA").unwrap());
        let server = lockfile::server_path(&data);
        let gguf = lockfile::gguf_path(ModelQuant::Q2);
        let port = ephemeral_port().unwrap();
        let mut command = tokio::process::Command::new(&server);
        command
            .args(server_args(&gguf, port, 2))
            .current_dir(server.parent().unwrap())
            .kill_on_drop(true)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        #[cfg(unix)]
        command.process_group(0);
        let mut child = command.spawn().unwrap();
        let base = format!("http://127.0.0.1:{port}");
        let cancel = AtomicBool::new(false);
        let result = async {
            wait_health(&base, &cancel).await?;
            let messages = build_messages(&PromptInput {
                test_name: "encode_batch",
                test_source: "assert_eq!(encode(input), expected);",
                hot: &hot(),
                callee_sources: &[(
                    "large".into(),
                    "fn helper() { let n = 123; }\n".repeat(2000),
                )],
                repair_diff: None,
                repair_output: None,
            });
            let trimmed = budget_messages(&base, &messages, &cancel).await?;
            assert!(trimmed[1].content.contains("fn encode("));
            assert!(!trimmed[1].content.contains("fn helper("));
            let mut payload = chat_payload(&trimmed)?;
            payload["stream"] = json!(true);
            payload["stream_options"] = json!({"include_usage": true});
            payload["max_tokens"] = json!(16);
            let response = reqwest::Client::new()
                .post(format!("{base}/v1/chat/completions"))
                .json(&payload)
                .timeout(Duration::from_secs(60))
                .send()
                .await?
                .error_for_status()?;
            let output = tempfile::tempdir()?;
            let response = receive_stream(response.bytes_stream(), &cancel, output.path()).await?;
            assert_eq!(response.finish_reason.as_deref(), Some("length"));
            assert_eq!(response.usage["completion_tokens"], 16);
            assert!(!response.content.is_empty() || !response.reasoning.is_empty());
            anyhow::Ok(())
        }
        .await;
        stop_server(child.id().unwrap(), &mut child).await;
        result.unwrap();
    }

    async fn mock_prompt_budget(server: &wiremock::MockServer) {
        wiremock::Mock::given(wiremock::matchers::path("/apply-template"))
            .respond_with(|request: &wiremock::Request| {
                let body: serde_json::Value = serde_json::from_slice(&request.body).unwrap();
                let large = body["messages"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|message| message["content"].as_str().unwrap().contains("LARGE"));
                wiremock::ResponseTemplate::new(200).set_body_json(json!({
                    "prompt": if large { "large" } else { "small" }
                }))
            })
            .mount(server)
            .await;
        wiremock::Mock::given(wiremock::matchers::path("/tokenize"))
            .respond_with(|request: &wiremock::Request| {
                let body: serde_json::Value = serde_json::from_slice(&request.body).unwrap();
                let count = if body["content"] == "large" {
                    13_763
                } else {
                    100
                };
                wiremock::ResponseTemplate::new(200)
                    .set_body_json(json!({"tokens": vec![1; count]}))
            })
            .mount(server)
            .await;
    }

    #[tokio::test]
    async fn prompt_budget_drops_context_and_keeps_required_repair() {
        let server = wiremock::MockServer::start().await;
        mock_prompt_budget(&server).await;
        let messages = build_messages(&PromptInput {
            test_name: "encode_batch",
            test_source: "assert_eq!(encode(input), expected);",
            hot: &hot(),
            callee_sources: &[("helper".into(), "LARGE".into())],
            repair_diff: Some("failed diff"),
            repair_output: Some("compiler error"),
        });
        let trimmed = budget_messages(&server.uri(), &messages, &AtomicBool::new(false))
            .await
            .unwrap();
        assert!(trimmed[1].content.contains("failed diff"));
        assert!(trimmed[1].content.contains("compiler error"));
        assert!(trimmed[1].content.contains("fn encode("));
        assert!(trimmed[1].content.contains("assert_eq!"));
        assert!(!trimmed[1].content.contains("LARGE"));
        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 4);
    }

    #[tokio::test]
    async fn required_input_over_budget_does_not_start_completion() {
        let server = wiremock::MockServer::start().await;
        mock_prompt_budget(&server).await;
        let error = chat(
            &server.uri(),
            &[ChatMessage {
                role: "user".into(),
                content: "LARGE".into(),
                context: vec![],
            }],
            &AtomicBool::new(false),
            tempfile::tempdir().unwrap().path(),
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("8192 output tokens reserved"));
        assert_eq!(server.received_requests().await.unwrap().len(), 2);
    }

    #[tokio::test]
    async fn stop_cancels_prompt_token_counting() {
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::path("/apply-template"))
            .respond_with(
                wiremock::ResponseTemplate::new(200)
                    .set_delay(Duration::from_secs(5))
                    .set_body_json(json!({"prompt": "text"})),
            )
            .mount(&server)
            .await;
        let cancel = AtomicBool::new(false);
        let base = server.uri();
        let request = budget_messages(&base, &[], &cancel);
        let stop = async {
            tokio::time::sleep(Duration::from_millis(20)).await;
            cancel.store(true, Ordering::SeqCst);
        };
        let (result, _) = tokio::time::timeout(Duration::from_secs(1), async {
            tokio::join!(request, stop)
        })
        .await
        .unwrap();
        assert!(result.unwrap_err().to_string().contains("cancelled"));
    }

    fn sse(event: serde_json::Value) -> String {
        format!("data: {event}\n\ndata: [DONE]\n\n")
    }

    #[tokio::test]
    async fn sends_low_reasoning_and_saves_response_usage() {
        let server = wiremock::MockServer::start().await;
        mock_prompt_budget(&server).await;
        let completion = json!({"summary": "shorter", "diff": "diff --git a/a b/a\n"}).to_string();
        wiremock::Mock::given(wiremock::matchers::path("/v1/chat/completions"))
            .and(wiremock::matchers::body_partial_json(
                json!({"reasoning_effort": "low", "max_tokens": 8192,
                "stream": true, "stream_options": {"include_usage": true},
                "messages": [{"role": "user", "content": "required optional"}]}),
            ))
            .respond_with(
                wiremock::ResponseTemplate::new(200).set_body_string(sse(json!({
                    "choices": [{"delta": {"content": completion}, "finish_reason": "stop"}],
                    "usage": {"prompt_tokens": 100, "completion_tokens": 20}
                }))),
            )
            .expect(1)
            .mount(&server)
            .await;
        let output = tempfile::tempdir().unwrap();
        chat(
            &server.uri(),
            &[ChatMessage {
                role: "user".into(),
                content: "required".into(),
                context: vec![" optional".into()],
            }],
            &AtomicBool::new(false),
            output.path(),
        )
        .await
        .unwrap();
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(output.path().join("response.json")).unwrap())
                .unwrap();
        assert_eq!(saved["usage"]["completion_tokens"], 20);
        assert_eq!(saved["finish_reason"], "stop");
        assert_eq!(saved["content"], completion);
    }

    #[tokio::test]
    async fn truncated_response_keeps_partial_text_and_reasoning() {
        let server = wiremock::MockServer::start().await;
        mock_prompt_budget(&server).await;
        wiremock::Mock::given(wiremock::matchers::path("/v1/chat/completions"))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_string(sse(json!({
                "choices": [{"finish_reason": "length", "delta": {"content": "{\"summary\":", "reasoning_content": "Compare the source."}}],
                "usage": {"completion_tokens": 8192}
            })))).mount(&server).await;
        let output = tempfile::tempdir().unwrap();
        let error = chat(&server.uri(), &[], &AtomicBool::new(false), output.path())
            .await
            .unwrap_err();
        assert!(
            error.to_string().contains("output token limit"),
            "{error:#}"
        );
        assert_eq!(
            std::fs::read_to_string(output.path().join("response.txt")).unwrap(),
            "{\"summary\":"
        );
        assert_eq!(
            std::fs::read_to_string(output.path().join("reasoning.txt")).unwrap(),
            "Compare the source."
        );
        assert!(output.path().join("response.sse").exists());
    }

    #[tokio::test]
    async fn cancellation_keeps_received_stream_data() {
        let output = tempfile::tempdir().unwrap();
        let event = sse(
            json!({"choices": [{"delta": {"content": "partial text", "reasoning_content": "partial reasoning"}}]}),
        );
        let stream = futures_util::stream::iter(vec![Ok::<_, std::io::Error>(event.as_bytes())])
            .chain(futures_util::stream::pending());
        let cancel = AtomicBool::new(false);
        let stop = async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            cancel.store(true, Ordering::SeqCst);
        };
        let (result, _) = tokio::join!(receive_stream(stream, &cancel, output.path()), stop);
        assert!(result.is_err());
        assert_eq!(
            std::fs::read_to_string(output.path().join("response.txt")).unwrap(),
            "partial text"
        );
        assert_eq!(
            std::fs::read(output.path().join("response.sse")).unwrap(),
            event.as_bytes()
        );
    }

    #[tokio::test]
    async fn download_keeps_a_matching_file_and_drops_a_mismatch() {
        let good = b"noctum-bytes";
        let expected = crate::hashutil::sha256_bytes(good);
        let server = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_bytes(good))
            .mount(&server)
            .await;
        let dir = tempfile::tempdir().unwrap();
        let dest = dir.path().join("file.bin");
        download_verified(&server.uri(), &dest, &expected)
            .await
            .unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), good);

        let bad = wiremock::MockServer::start().await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .respond_with(wiremock::ResponseTemplate::new(200).set_body_bytes(b"nope"))
            .expect(3)
            .mount(&bad)
            .await;
        let dest = dir.path().join("bad.bin");
        let error = download_verified(&bad.uri(), &dest, &expected)
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains(&dest.display().to_string()));
        assert!(error.contains(&bad.uri()));
        assert!(error.contains(&format!("expected {expected}")));
        assert!(error.contains(&format!("got {}", crate::hashutil::sha256_bytes(b"nope"))));
        assert!(!dest.exists());
    }
}
