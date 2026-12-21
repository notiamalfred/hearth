//! Files API and Vector Stores API workers for the local document library.

use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::time::Duration;

use futures_util::StreamExt as _;
use reqwest::multipart::{Form, Part};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::oneshot;

use crate::config::{normalize_base_url, redact_secrets};
use crate::providers::GenerationHandle;

pub const DEFAULT_FILE_PURPOSE: &str = "assistants";
const MAX_UPLOAD_BYTES: u64 = 50 * 1024 * 1024;
const MAX_DOWNLOAD_BYTES: u64 = 100 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileObject {
    pub id: String,
    pub filename: String,
    pub bytes: i64,
    pub purpose: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VectorStore {
    pub id: String,
    pub name: String,
    pub status: String,
    pub file_count: i64,
    pub created_at: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LibraryData {
    pub files: Vec<FileObject>,
    pub stores: Vec<VectorStore>,
}

fn client_builder() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(300))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(format!("Hearth/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|err| format!("Could not create HTTP client: {err}"))
}

fn endpoint(base_url: &str, path: &str) -> Result<String, String> {
    let base = normalize_base_url(base_url)?;
    Ok(format!("{base}/{}", path.trim_start_matches('/')))
}

fn check_key(key: Option<&str>) -> Result<String, String> {
    key.map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .ok_or_else(|| {
            "No OpenAI API key configured. Set OPENAI_API_KEY or add a key in Settings.".to_string()
        })
}

fn safe_id(id: &str) -> Result<&str, String> {
    let trimmed = id.trim();
    if trimmed.is_empty()
        || !trimmed
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-'))
    {
        return Err("Invalid resource id".into());
    }
    Ok(trimmed)
}

async fn api_error(status: u16, body: &str, key: &str) -> String {
    let detail = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|value| {
            value
                .pointer("/error/message")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_else(|| {
            if body.trim().is_empty() {
                "request failed".to_string()
            } else {
                body.chars().take(400).collect()
            }
        });
    let hint = match status {
        401 => "Invalid API key or unauthorized",
        403 => "Access denied",
        404 => "File or vector store not found",
        429 => "Rate limit or quota exceeded",
        500..=599 => "OpenAI server error",
        _ => "Request failed",
    };
    format!(
        "{hint} (HTTP {status}): {}",
        redact_secrets(&detail, Some(key))
    )
}

fn parse_file(value: &Value) -> Option<FileObject> {
    Some(FileObject {
        id: value.get("id")?.as_str()?.to_string(),
        filename: value
            .get("filename")
            .and_then(Value::as_str)
            .unwrap_or("file")
            .to_string(),
        bytes: value.get("bytes").and_then(Value::as_i64).unwrap_or(0),
        purpose: value
            .get("purpose")
            .and_then(Value::as_str)
            .unwrap_or(DEFAULT_FILE_PURPOSE)
            .to_string(),
        created_at: value.get("created_at").and_then(Value::as_i64).unwrap_or(0),
    })
}

fn parse_vector_store(value: &Value) -> Option<VectorStore> {
    let file_count = value
        .pointer("/file_counts/total")
        .and_then(Value::as_i64)
        .unwrap_or(0);
    Some(VectorStore {
        id: value.get("id")?.as_str()?.to_string(),
        name: value
            .get("name")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
            .unwrap_or("Vector store")
            .to_string(),
        status: value
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or("unknown")
            .to_string(),
        file_count,
        created_at: value.get("created_at").and_then(Value::as_i64).unwrap_or(0),
    })
}

fn parse_file_list(value: &Value) -> Result<Vec<FileObject>, String> {
    let data = value
        .get("data")
        .and_then(Value::as_array)
        .ok_or_else(|| "Could not parse files response: missing data array".to_string())?;
    data.iter()
        .map(|item| {
            parse_file(item)
                .ok_or_else(|| "Could not parse files response: entry missing an id".to_string())
        })
        .collect()
}

fn parse_vector_store_list(value: &Value) -> Result<Vec<VectorStore>, String> {
    let data = value
        .get("data")
        .and_then(Value::as_array)
        .ok_or_else(|| "Could not parse vector stores response: missing data array".to_string())?;
    data.iter()
        .map(|item| {
            parse_vector_store(item).ok_or_else(|| {
                "Could not parse vector stores response: entry missing an id".to_string()
            })
        })
        .collect()
}

fn spawn_worker<T, F, Fut>(
    name: &'static str,
    tx: Sender<Result<T, String>>,
    job: F,
) -> GenerationHandle
where
    T: Send + 'static,
    F: FnOnce(oneshot::Receiver<()>) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = Option<Result<T, String>>>,
{
    let (cancel_tx, cancel_rx) = oneshot::channel::<()>();
    let spawned = std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(err) => {
                    let _ = tx.send(Err(format!("Could not start network runtime: {err}")));
                    return;
                }
            };
            if let Some(result) = runtime.block_on(job(cancel_rx)) {
                let _ = tx.send(result);
            }
        });
    if spawned.is_err() {
        let (fallback_tx, _) = oneshot::channel();
        let _ = fallback_tx.send(());
    }
    GenerationHandle::new(cancel_tx)
}

async fn get_json(
    client: &reqwest::Client,
    url: &str,
    key: &str,
    cancel_rx: &mut oneshot::Receiver<()>,
) -> Option<Result<Value, String>> {
    let response = tokio::select! {
        _ = &mut *cancel_rx => return None,
        result = client.get(url).bearer_auth(key).send() => match result {
            Ok(response) => response,
            Err(err) => return Some(Err(format!("Network error: {}", redact_secrets(&err.to_string(), Some(key))))),
        }
    };
    let status = response.status().as_u16();
    let text = response.text().await.unwrap_or_default();
    if !(200..300).contains(&status) {
        return Some(Err(api_error(status, &text, key).await));
    }
    match serde_json::from_str::<Value>(&text) {
        Ok(value) => Some(Ok(value)),
        Err(err) => Some(Err(format!("Could not parse API response: {err}"))),
    }
}

/// Fetch the account's files and vector stores in parallel.
pub fn spawn_list_library(
    base_url: String,
    api_key: Option<String>,
    tx: Sender<Result<LibraryData, String>>,
) -> GenerationHandle {
    spawn_worker("hearth-library", tx, move |mut cancel_rx| async move {
        let key = match check_key(api_key.as_deref()) {
            Ok(key) => key,
            Err(err) => return Some(Err(err)),
        };
        let files_url = match endpoint(&base_url, "files?limit=100") {
            Ok(url) => url,
            Err(err) => return Some(Err(err)),
        };
        let stores_url = match endpoint(&base_url, "vector_stores?limit=100") {
            Ok(url) => url,
            Err(err) => return Some(Err(err)),
        };
        let client = match client_builder() {
            Ok(client) => client,
            Err(err) => return Some(Err(err)),
        };
        let files_json = match get_json(&client, &files_url, &key, &mut cancel_rx).await {
            Some(Ok(value)) => value,
            Some(Err(err)) => return Some(Err(err)),
            None => return None,
        };
        let stores_json = match get_json(&client, &stores_url, &key, &mut cancel_rx).await {
            Some(Ok(value)) => value,
            Some(Err(err)) => return Some(Err(err)),
            None => return None,
        };
        let files = match parse_file_list(&files_json) {
            Ok(files) => files,
            Err(err) => return Some(Err(err)),
        };
        let stores = match parse_vector_store_list(&stores_json) {
            Ok(stores) => stores,
            Err(err) => return Some(Err(err)),
        };
        Some(Ok(LibraryData { files, stores }))
    })
}

/// Upload a local file for use with file search and other tools.
pub fn spawn_upload_file(
    base_url: String,
    api_key: Option<String>,
    path: PathBuf,
    tx: Sender<Result<FileObject, String>>,
) -> GenerationHandle {
    spawn_worker("hearth-upload", tx, move |mut cancel_rx| async move {
        let key = match check_key(api_key.as_deref()) {
            Ok(key) => key,
            Err(err) => return Some(Err(err)),
        };
        let url = match endpoint(&base_url, "files") {
            Ok(url) => url,
            Err(err) => return Some(Err(err)),
        };
        let metadata = match std::fs::metadata(&path) {
            Ok(metadata) => metadata,
            Err(err) => return Some(Err(format!("Could not read file: {err}"))),
        };
        if metadata.len() > MAX_UPLOAD_BYTES {
            return Some(Err("File is too large to upload (max 50 MB)".into()));
        }
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(err) => return Some(Err(format!("Could not read file: {err}"))),
        };
        let filename = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("upload.bin")
            .to_string();
        let mime = mime_guess::from_path(&path)
            .first_or_octet_stream()
            .to_string();
        let part = match Part::bytes(bytes).file_name(filename).mime_str(&mime) {
            Ok(part) => part,
            Err(err) => return Some(Err(format!("Could not prepare upload: {err}"))),
        };
        let form = Form::new()
            .part("file", part)
            .text("purpose", DEFAULT_FILE_PURPOSE);
        let client = match client_builder() {
            Ok(client) => client,
            Err(err) => return Some(Err(err)),
        };
        let response = tokio::select! {
            _ = &mut cancel_rx => return None,
            result = client.post(&url).bearer_auth(&key).multipart(form).send() => match result {
                Ok(response) => response,
                Err(err) => return Some(Err(format!("Network error: {}", redact_secrets(&err.to_string(), Some(&key))))),
            }
        };
        let status = response.status().as_u16();
        let text = response.text().await.unwrap_or_default();
        if !(200..300).contains(&status) {
            return Some(Err(api_error(status, &text, &key).await));
        }
        match serde_json::from_str::<Value>(&text)
            .ok()
            .as_ref()
            .and_then(parse_file)
        {
            Some(file) => Some(Ok(file)),
            None => Some(Err("Could not parse uploaded file response".into())),
        }
    })
}

/// Delete a file from the account.
pub fn spawn_delete_file(
    base_url: String,
    api_key: Option<String>,
    file_id: String,
    tx: Sender<Result<String, String>>,
) -> GenerationHandle {
    spawn_worker("hearth-delete-file", tx, move |mut cancel_rx| async move {
        let key = match check_key(api_key.as_deref()) {
            Ok(key) => key,
            Err(err) => return Some(Err(err)),
        };
        let id = match safe_id(&file_id) {
            Ok(id) => id.to_string(),
            Err(err) => return Some(Err(err)),
        };
        let url = match endpoint(&base_url, &format!("files/{id}")) {
            Ok(url) => url,
            Err(err) => return Some(Err(err)),
        };
        let client = match client_builder() {
            Ok(client) => client,
            Err(err) => return Some(Err(err)),
        };
        let response = tokio::select! {
            _ = &mut cancel_rx => return None,
            result = client.delete(&url).bearer_auth(&key).send() => match result {
                Ok(response) => response,
                Err(err) => return Some(Err(format!("Network error: {}", redact_secrets(&err.to_string(), Some(&key))))),
            }
        };
        let status = response.status().as_u16();
        let text = response.text().await.unwrap_or_default();
        if !(200..300).contains(&status) {
            return Some(Err(api_error(status, &text, &key).await));
        }
        Some(Ok(id))
    })
}

/// Create a vector store, optionally seeding it with existing file ids.
pub fn spawn_create_vector_store(
    base_url: String,
    api_key: Option<String>,
    name: String,
    file_ids: Vec<String>,
    tx: Sender<Result<VectorStore, String>>,
) -> GenerationHandle {
    spawn_worker("hearth-create-store", tx, move |mut cancel_rx| async move {
        let key = match check_key(api_key.as_deref()) {
            Ok(key) => key,
            Err(err) => return Some(Err(err)),
        };
        let name = name.trim();
        if name.is_empty() {
            return Some(Err("Enter a name for the vector store".into()));
        }
        let url = match endpoint(&base_url, "vector_stores") {
            Ok(url) => url,
            Err(err) => return Some(Err(err)),
        };
        let mut body = json!({ "name": name });
        if !file_ids.is_empty() {
            let mut clean = Vec::new();
            for id in &file_ids {
                match safe_id(id) {
                    Ok(id) => clean.push(id.to_string()),
                    Err(err) => return Some(Err(err)),
                }
            }
            body["file_ids"] = json!(clean);
        }
        let client = match client_builder() {
            Ok(client) => client,
            Err(err) => return Some(Err(err)),
        };
        let response = tokio::select! {
            _ = &mut cancel_rx => return None,
            result = client.post(&url).bearer_auth(&key).json(&body).send() => match result {
                Ok(response) => response,
                Err(err) => return Some(Err(format!("Network error: {}", redact_secrets(&err.to_string(), Some(&key))))),
            }
        };
        let status = response.status().as_u16();
        let text = response.text().await.unwrap_or_default();
        if !(200..300).contains(&status) {
            return Some(Err(api_error(status, &text, &key).await));
        }
        match serde_json::from_str::<Value>(&text)
            .ok()
            .as_ref()
            .and_then(parse_vector_store)
        {
            Some(store) => Some(Ok(store)),
            None => Some(Err("Could not parse vector store response".into())),
        }
    })
}

/// Delete a vector store by id.
pub fn spawn_delete_vector_store(
    base_url: String,
    api_key: Option<String>,
    store_id: String,
    tx: Sender<Result<String, String>>,
) -> GenerationHandle {
    spawn_worker("hearth-delete-store", tx, move |mut cancel_rx| async move {
        let key = match check_key(api_key.as_deref()) {
            Ok(key) => key,
            Err(err) => return Some(Err(err)),
        };
        let id = match safe_id(&store_id) {
            Ok(id) => id.to_string(),
            Err(err) => return Some(Err(err)),
        };
        let url = match endpoint(&base_url, &format!("vector_stores/{id}")) {
            Ok(url) => url,
            Err(err) => return Some(Err(err)),
        };
        let client = match client_builder() {
            Ok(client) => client,
            Err(err) => return Some(Err(err)),
        };
        let response = tokio::select! {
            _ = &mut cancel_rx => return None,
            result = client.delete(&url).bearer_auth(&key).send() => match result {
                Ok(response) => response,
                Err(err) => return Some(Err(format!("Network error: {}", redact_secrets(&err.to_string(), Some(&key))))),
            }
        };
        let status = response.status().as_u16();
        let text = response.text().await.unwrap_or_default();
        if !(200..300).contains(&status) {
            return Some(Err(api_error(status, &text, &key).await));
        }
        Some(Ok(id))
    })
}

/// Download a file generated inside a hosted code-interpreter container and save it locally.
pub fn spawn_download_container_file(
    base_url: String,
    api_key: Option<String>,
    container_id: String,
    file_id: String,
    destination: PathBuf,
    tx: Sender<Result<PathBuf, String>>,
) -> GenerationHandle {
    spawn_worker("hearth-download", tx, move |mut cancel_rx| async move {
        let key = match check_key(api_key.as_deref()) {
            Ok(key) => key,
            Err(err) => return Some(Err(err)),
        };
        let container = match safe_id(&container_id) {
            Ok(id) => id.to_string(),
            Err(err) => return Some(Err(err)),
        };
        let file = match safe_id(&file_id) {
            Ok(id) => id.to_string(),
            Err(err) => return Some(Err(err)),
        };
        let url = match endpoint(
            &base_url,
            &format!("containers/{container}/files/{file}/content"),
        ) {
            Ok(url) => url,
            Err(err) => return Some(Err(err)),
        };
        let client = match client_builder() {
            Ok(client) => client,
            Err(err) => return Some(Err(err)),
        };
        let response = tokio::select! {
            _ = &mut cancel_rx => return None,
            result = client.get(&url).bearer_auth(&key).send() => match result {
                Ok(response) => response,
                Err(err) => return Some(Err(format!("Network error: {}", redact_secrets(&err.to_string(), Some(&key))))),
            }
        };
        let status = response.status().as_u16();
        if !(200..300).contains(&status) {
            let text = response.text().await.unwrap_or_default();
            return Some(Err(api_error(status, &text, &key).await));
        }
        if response
            .content_length()
            .is_some_and(|len| len > MAX_DOWNLOAD_BYTES)
        {
            return Some(Err(
                "Generated file is too large to download (max 100 MB)".into()
            ));
        }
        let mut stream = response.bytes_stream();
        let mut bytes: Vec<u8> = Vec::new();
        loop {
            let next = tokio::select! {
                _ = &mut cancel_rx => return None,
                next = stream.next() => next,
            };
            match next {
                Some(Ok(chunk)) => {
                    if bytes.len() as u64 + chunk.len() as u64 > MAX_DOWNLOAD_BYTES {
                        return Some(Err(
                            "Generated file is too large to download (max 100 MB)".into()
                        ));
                    }
                    bytes.extend_from_slice(&chunk);
                }
                Some(Err(err)) => {
                    return Some(Err(format!(
                        "Download interrupted: {}",
                        redact_secrets(&err.to_string(), Some(&key))
                    )));
                }
                None => break,
            }
        }
        if let Some(parent) = destination.parent()
            && let Err(err) = std::fs::create_dir_all(parent)
        {
            return Some(Err(format!("Could not create download folder: {err}")));
        }
        if let Err(err) = std::fs::write(&destination, &bytes) {
            return Some(Err(format!("Could not save downloaded file: {err}")));
        }
        Some(Ok(destination))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_ids_and_parses_objects() {
        assert_eq!(safe_id("file_abc-123").unwrap(), "file_abc-123");
        assert!(safe_id("../etc").is_err());
        assert!(safe_id("").is_err());
        let file = parse_file(&json!({"id":"file_1","filename":"notes.md","bytes":42,"purpose":"assistants","created_at":7})).unwrap();
        assert_eq!(file.filename, "notes.md");
        assert_eq!(file.bytes, 42);
        let store = parse_vector_store(&json!({"id":"vs_1","name":"Docs","status":"completed","file_counts":{"total":3},"created_at":9})).unwrap();
        assert_eq!(store.file_count, 3);
        assert_eq!(store.name, "Docs");
        assert!(parse_file_list(&json!({"object": "list"})).is_err());
        assert!(parse_file_list(&json!({"data": [{"filename": "no-id.txt"}]})).is_err());
        assert!(parse_vector_store_list(&json!({"data": "wrong"})).is_err());
        let files =
            parse_file_list(&json!({"data": [{"id": "file_1", "filename": "a.txt"}]})).unwrap();
        assert_eq!(files.len(), 1);
    }
}
