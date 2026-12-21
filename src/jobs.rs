//! Background Responses API jobs: create (`background: true`), poll, and cancel.

use std::sync::mpsc::Sender;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::oneshot;

use crate::config::{normalize_base_url, redact_secrets};
use crate::providers::openai;
use crate::providers::{GenerationHandle, ProviderRequest};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackgroundSnapshot {
    pub response_id: String,
    pub status: String,
    pub result_text: String,
    pub error: Option<String>,
}

fn client_builder() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(120))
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
        return Err("Invalid response id".into());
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
        404 => "Background response not found",
        429 => "Rate limit or quota exceeded",
        500..=599 => "OpenAI server error",
        _ => "Request failed",
    };
    format!(
        "{hint} (HTTP {status}): {}",
        redact_secrets(&detail, Some(key))
    )
}

/// Extract assistant text from a Responses object's `output` array.
pub fn extract_output_text(response: &Value) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(output) = response.get("output").and_then(Value::as_array) {
        for item in output {
            if item.get("type").and_then(Value::as_str) != Some("message") {
                continue;
            }
            if let Some(content) = item.get("content").and_then(Value::as_array) {
                for part in content {
                    if let Some(text) = part.get("text").and_then(Value::as_str)
                        && !text.is_empty()
                    {
                        parts.push(text.to_string());
                    }
                }
            }
        }
    }
    parts.join("")
}

fn parse_snapshot(
    value: &Value,
    fallback_id: Option<&str>,
    secret: Option<&str>,
) -> Result<BackgroundSnapshot, String> {
    let response_id = value
        .get("id")
        .and_then(Value::as_str)
        .or(fallback_id)
        .unwrap_or_default()
        .to_string();
    if response_id.is_empty() {
        return Err("Background response did not include an id".into());
    }
    let status = value
        .get("status")
        .and_then(Value::as_str)
        .unwrap_or("unknown")
        .to_string();
    let error = value
        .pointer("/error/message")
        .and_then(Value::as_str)
        .map(|message| redact_secrets(message, secret));
    Ok(BackgroundSnapshot {
        response_id,
        status,
        result_text: extract_output_text(value),
        error,
    })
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

/// Create a background response (`background: true`, `store: true`, non-streaming).
pub fn spawn_create(
    request: ProviderRequest,
    tx: Sender<Result<BackgroundSnapshot, String>>,
) -> GenerationHandle {
    spawn_worker("hearth-job-create", tx, move |mut cancel_rx| async move {
        let key = match check_key(request.api_key.as_deref()) {
            Ok(key) => key,
            Err(err) => return Some(Err(err)),
        };
        let url = match endpoint(&request.base_url, "responses") {
            Ok(url) => url,
            Err(err) => return Some(Err(err)),
        };
        let mut body = openai::build_responses_body(&request, Some(&key));
        body["stream"] = json!(false);
        body["background"] = json!(true);
        body["store"] = json!(true);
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
        let value: Value = match serde_json::from_str(&text) {
            Ok(value) => value,
            Err(err) => return Some(Err(format!("Could not parse background response: {err}"))),
        };
        let snapshot = match parse_snapshot(&value, None, Some(&key)) {
            Ok(snapshot) => snapshot,
            Err(err) => return Some(Err(err)),
        };
        if let Err(err) = safe_id(&snapshot.response_id) {
            return Some(Err(err));
        }
        Some(Ok(snapshot))
    })
}

pub fn is_terminal_status(status: &str) -> bool {
    !matches!(status, "queued" | "in_progress" | "cancelling")
}

/// Create a background response and poll until it reaches a terminal state.
pub fn spawn_background_run(
    request: ProviderRequest,
    poll_interval: Duration,
    tx: Sender<Result<BackgroundSnapshot, String>>,
) -> GenerationHandle {
    spawn_worker("hearth-auto-run", tx, move |mut cancel_rx| async move {
        let key = match check_key(request.api_key.as_deref()) {
            Ok(key) => key,
            Err(err) => return Some(Err(err)),
        };
        let create_url = match endpoint(&request.base_url, "responses") {
            Ok(url) => url,
            Err(err) => return Some(Err(err)),
        };
        let mut body = openai::build_responses_body(&request, Some(&key));
        body["stream"] = json!(false);
        body["background"] = json!(true);
        body["store"] = json!(true);
        let client = match client_builder() {
            Ok(client) => client,
            Err(err) => return Some(Err(err)),
        };
        let response = tokio::select! {
            _ = &mut cancel_rx => return None,
            result = client.post(&create_url).bearer_auth(&key).json(&body).send() => match result {
                Ok(response) => response,
                Err(err) => return Some(Err(format!("Network error: {}", redact_secrets(&err.to_string(), Some(&key))))),
            }
        };
        let status = response.status().as_u16();
        let text = response.text().await.unwrap_or_default();
        if !(200..300).contains(&status) {
            return Some(Err(api_error(status, &text, &key).await));
        }
        let value: Value = match serde_json::from_str(&text) {
            Ok(value) => value,
            Err(err) => return Some(Err(format!("Could not parse background response: {err}"))),
        };
        let mut snapshot = match parse_snapshot(&value, None, Some(&key)) {
            Ok(snapshot) => snapshot,
            Err(err) => return Some(Err(err)),
        };
        if let Err(err) = safe_id(&snapshot.response_id) {
            return Some(Err(err));
        }
        if is_terminal_status(&snapshot.status) {
            return Some(Ok(snapshot));
        }
        let poll_url = match endpoint(
            &request.base_url,
            &format!("responses/{}", snapshot.response_id),
        ) {
            Ok(url) => url,
            Err(err) => return Some(Err(err)),
        };
        for _ in 0..600 {
            tokio::select! {
                _ = &mut cancel_rx => return None,
                _ = tokio::time::sleep(poll_interval) => {}
            }
            let response = tokio::select! {
                _ = &mut cancel_rx => return None,
                result = client.get(&poll_url).bearer_auth(&key).send() => match result {
                    Ok(response) => response,
                    Err(err) => return Some(Err(format!("Network error: {}", redact_secrets(&err.to_string(), Some(&key))))),
                }
            };
            let status = response.status().as_u16();
            let text = response.text().await.unwrap_or_default();
            if !(200..300).contains(&status) {
                return Some(Err(api_error(status, &text, &key).await));
            }
            let value: Value = match serde_json::from_str(&text) {
                Ok(value) => value,
                Err(err) => {
                    return Some(Err(format!("Could not parse background response: {err}")));
                }
            };
            snapshot = match parse_snapshot(&value, Some(&snapshot.response_id), Some(&key)) {
                Ok(snapshot) => snapshot,
                Err(err) => return Some(Err(err)),
            };
            if is_terminal_status(&snapshot.status) {
                return Some(Ok(snapshot));
            }
        }
        Some(Err(
            "Background automation run timed out while polling".into()
        ))
    })
}

/// Poll one background response by id.
pub fn spawn_poll(
    base_url: String,
    api_key: Option<String>,
    response_id: String,
    tx: Sender<Result<BackgroundSnapshot, String>>,
) -> GenerationHandle {
    spawn_worker("hearth-job-poll", tx, move |mut cancel_rx| async move {
        let key = match check_key(api_key.as_deref()) {
            Ok(key) => key,
            Err(err) => return Some(Err(err)),
        };
        let id = match safe_id(&response_id) {
            Ok(id) => id.to_string(),
            Err(err) => return Some(Err(err)),
        };
        let url = match endpoint(&base_url, &format!("responses/{id}")) {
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
        let text = response.text().await.unwrap_or_default();
        if !(200..300).contains(&status) {
            return Some(Err(api_error(status, &text, &key).await));
        }
        let value: Value = match serde_json::from_str(&text) {
            Ok(value) => value,
            Err(err) => return Some(Err(format!("Could not parse background response: {err}"))),
        };
        Some(parse_snapshot(&value, Some(&id), Some(&key)))
    })
}

/// Request cancellation of a background response.
pub fn spawn_cancel(
    base_url: String,
    api_key: Option<String>,
    response_id: String,
    tx: Sender<Result<BackgroundSnapshot, String>>,
) -> GenerationHandle {
    spawn_worker("hearth-job-cancel", tx, move |mut cancel_rx| async move {
        let key = match check_key(api_key.as_deref()) {
            Ok(key) => key,
            Err(err) => return Some(Err(err)),
        };
        let id = match safe_id(&response_id) {
            Ok(id) => id.to_string(),
            Err(err) => return Some(Err(err)),
        };
        let url = match endpoint(&base_url, &format!("responses/{id}/cancel")) {
            Ok(url) => url,
            Err(err) => return Some(Err(err)),
        };
        let client = match client_builder() {
            Ok(client) => client,
            Err(err) => return Some(Err(err)),
        };
        let response = tokio::select! {
            _ = &mut cancel_rx => return None,
            result = client.post(&url).bearer_auth(&key).send() => match result {
                Ok(response) => response,
                Err(err) => return Some(Err(format!("Network error: {}", redact_secrets(&err.to_string(), Some(&key))))),
            }
        };
        let status = response.status().as_u16();
        let text = response.text().await.unwrap_or_default();
        if !(200..300).contains(&status) {
            return Some(Err(api_error(status, &text, &key).await));
        }
        let value: Value = match serde_json::from_str(&text) {
            Ok(value) => value,
            Err(err) => return Some(Err(format!("Could not parse cancel response: {err}"))),
        };
        Some(parse_snapshot(&value, Some(&id), Some(&key)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_text_and_errors() {
        let response = json!({
            "id": "resp_1",
            "status": "completed",
            "output": [
                {"type": "message", "content": [{"type": "output_text", "text": "Hello "}]},
                {"type": "web_search_call"},
                {"type": "message", "content": [{"type": "output_text", "text": "world"}]}
            ]
        });
        let snapshot = parse_snapshot(&response, None, None).unwrap();
        assert_eq!(snapshot.result_text, "Hello world");
        assert_eq!(snapshot.status, "completed");
        let failed = json!({"id": "resp_2", "status": "failed", "error": {"message": "boom"}});
        assert_eq!(
            parse_snapshot(&failed, None, None)
                .unwrap()
                .error
                .as_deref(),
            Some("boom")
        );
        assert!(safe_id("resp_ok-1").is_ok());
        assert!(safe_id("../bad").is_err());
        let secret = "sk-test-leaky-123456";
        let leaky = json!({"id": "resp_3", "status": "failed", "error": {"message": format!("bad {secret}")}});
        let snapshot = parse_snapshot(&leaky, None, Some(secret)).unwrap();
        assert!(!snapshot.error.as_deref().unwrap_or("").contains(secret));
    }
}
