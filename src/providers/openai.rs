//! OpenAI API client: Responses streaming (SSE), model discovery, and event parsing.

use std::collections::HashSet;
use std::sync::mpsc::Sender;
use std::time::Duration;

use futures_util::StreamExt;
use serde_json::{Value, json};
use tokio::sync::oneshot;

use super::{GenerationHandle, ProviderEvent, ProviderRequest, ToolTrace};
use crate::config::{normalize_base_url, redact_secrets};

#[derive(Debug, Clone)]
pub struct ApiError {
    pub status: Option<u16>,
    pub message: String,
    pub retry_after: Option<String>,
}

impl ApiError {
    pub fn new(status: Option<u16>, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
            retry_after: None,
        }
    }

    pub fn user_message(&self) -> String {
        let mut text = self.message.clone();
        if let Some(status) = self.status {
            text = format!("HTTP {status}: {text}");
        }
        if let Some(retry) = &self.retry_after {
            text.push_str(&format!(" (retry after {retry}s)"));
        }
        text
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.user_message())
    }
}

fn client_builder() -> Result<reqwest::Client, ApiError> {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(600))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(format!("Hearth/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|err| ApiError::new(None, format!("Could not create HTTP client: {err}")))
}

fn endpoint(base_url: &str, path: &str) -> Result<String, ApiError> {
    let base = normalize_base_url(base_url).map_err(|err| ApiError::new(None, err))?;
    Ok(format!("{base}/{}", path.trim_start_matches('/')))
}

fn api_key_or_error(key: Option<&str>) -> Result<&str, ApiError> {
    key.map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            ApiError::new(
                Some(401),
                "No OpenAI API key configured. Set OPENAI_API_KEY or add a key in Settings.",
            )
        })
}

async fn error_from_response(response: reqwest::Response) -> ApiError {
    let status = response.status().as_u16();
    let retry_after = response
        .headers()
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let body = response.text().await.unwrap_or_default();
    let detail = serde_json::from_str::<Value>(&body)
        .ok()
        .and_then(|value| {
            value
                .pointer("/error/message")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_else(|| {
            if body.trim().is_empty() {
                format!("request failed with status {status}")
            } else {
                body.chars().take(400).collect()
            }
        });
    let hint = match status {
        401 => "Invalid API key or unauthorized",
        403 => "Access denied for this key or model",
        404 => "Model or endpoint not found",
        429 => "Rate limit or quota exceeded",
        500..=599 => "OpenAI server error",
        _ => "Request failed",
    };
    let mut error = ApiError::new(
        Some(status),
        format!("{hint}: {}", redact_secrets(&detail, None)),
    );
    error.retry_after = retry_after;
    error
}

/// Build the JSON request body for the Responses API.
pub fn build_responses_body(request: &ProviderRequest, _secret: Option<&str>) -> Value {
    let mut body = json!({
        "model": request.model_id,
        "stream": true,
        "store": request.store,
    });

    if !request.system_prompt.trim().is_empty() {
        body["instructions"] = Value::String(request.system_prompt.clone());
    }

    if !request.approval_responses.is_empty() {
        let items: Vec<Value> = request
            .approval_responses
            .iter()
            .map(|(id, approve)| {
                json!({
                    "type": "mcp_approval_response",
                    "approval_request_id": id,
                    "approve": approve,
                })
            })
            .collect();
        body["input"] = Value::Array(items);
    } else {
        let mut input_items: Vec<Value> = Vec::new();
        if request.previous_response_id.is_none() {
            for turn in &request.history {
                let content_type = match turn.role {
                    crate::models::Role::User => "input_text",
                    crate::models::Role::Assistant => "output_text",
                };
                input_items.push(json!({
                    "role": match turn.role {
                        crate::models::Role::User => "user",
                        crate::models::Role::Assistant => "assistant",
                    },
                    "content": [{ "type": content_type, "text": turn.content }],
                }));
            }
        }
        let mut prompt_content = vec![json!({ "type": "input_text", "text": request.prompt })];
        for attachment in &request.attachments {
            match attachment.kind.as_str() {
                "image" => {
                    if let Some(data) = &attachment.data_base64 {
                        prompt_content.push(json!({
                            "type": "input_image",
                            "image_url": format!("data:{};base64,{}", attachment.mime, data),
                        }));
                    }
                }
                "pdf" => {
                    if let Some(data) = &attachment.data_base64 {
                        prompt_content.push(json!({
                            "type": "input_file",
                            "filename": attachment.filename,
                            "file_data": format!("data:{};base64,{}", attachment.mime, data),
                        }));
                    }
                }
                "text" => {
                    if let Some(text) = &attachment.text {
                        prompt_content.push(json!({
                        "type": "input_text",
                        "text": format!("File attachment: {}\n```\n{}\n```", attachment.filename, text),
                    }));
                    }
                }
                _ => {}
            }
        }
        input_items.push(json!({
            "role": "user",
            "content": prompt_content,
        }));
        body["input"] = Value::Array(input_items);
    }
    if let Some(previous) = &request.previous_response_id
        && !previous.trim().is_empty()
    {
        body["previous_response_id"] = Value::String(previous.clone());
    }

    if !request.reasoning_effort.trim().is_empty() && request.reasoning_effort != "default" {
        body["reasoning"] = json!({
            "effort": request.reasoning_effort,
            "summary": "auto",
        });
    }

    let mut tools = Vec::new();
    if request.web_search {
        tools.push(json!({"type": "web_search"}));
    }
    if request.image_generation {
        tools.push(json!({"type": "image_generation"}));
    }
    if !request.file_search_vector_store_ids.is_empty() {
        tools.push(json!({
            "type": "file_search",
            "vector_store_ids": request.file_search_vector_store_ids,
        }));
    }
    if request.code_interpreter {
        let tool_type = if request.code_tool.eq_ignore_ascii_case("shell") {
            "shell"
        } else {
            "code_interpreter"
        };
        if tool_type == "code_interpreter" {
            tools.push(json!({
                "type": "code_interpreter",
                "container": {"type": "auto"},
            }));
        } else {
            tools.push(json!({"type": "shell"}));
        }
    }
    for server in &request.mcp_servers {
        let mut tool = json!({
            "type": "mcp",
            "server_label": server.label,
            "server_url": server.url,
            "require_approval": server.require_approval,
        });
        if let Some(auth) = &server.authorization {
            // Sent verbatim to the configured MCP server; never log or echo this value.
            tool["authorization"] = Value::String(auth.clone());
        }
        tools.push(tool);
    }
    if !tools.is_empty() {
        body["tools"] = Value::Array(tools);
    }
    body
}

/// Spawn a Responses streaming call on a dedicated worker thread.
pub fn spawn_generation(request: ProviderRequest, tx: Sender<ProviderEvent>) -> GenerationHandle {
    let (cancel_tx, cancel_rx) = oneshot::channel::<()>();
    std::thread::Builder::new()
        .name("hearth-openai-stream".into())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(err) => {
                    let _ = tx.send(ProviderEvent::Error {
                        message: format!("Could not start network runtime: {err}"),
                    });
                    return;
                }
            };
            runtime.block_on(run_generation(request, tx, cancel_rx));
        })
        .ok();
    GenerationHandle::new(cancel_tx)
}

async fn run_generation(
    request: ProviderRequest,
    tx: Sender<ProviderEvent>,
    mut cancel_rx: oneshot::Receiver<()>,
) {
    let secret = request.api_key.clone();
    let key = match api_key_or_error(request.api_key.as_deref()) {
        Ok(key) => key.to_string(),
        Err(err) => {
            let _ = tx.send(ProviderEvent::Error {
                message: redact_secrets(&err.user_message(), secret.as_deref()),
            });
            return;
        }
    };
    let url = match endpoint(&request.base_url, "responses") {
        Ok(url) => url,
        Err(err) => {
            let _ = tx.send(ProviderEvent::Error {
                message: err.user_message(),
            });
            return;
        }
    };
    let client = match client_builder() {
        Ok(client) => client,
        Err(err) => {
            let _ = tx.send(ProviderEvent::Error {
                message: err.user_message(),
            });
            return;
        }
    };
    let body = build_responses_body(&request, Some(&key));
    let response = tokio::select! {
        _ = &mut cancel_rx => return,
        result = client
            .post(&url)
            .bearer_auth(&key)
            .header(reqwest::header::ACCEPT, "text/event-stream")
            .json(&body)
            .send() => match result {
            Ok(response) => response,
            Err(err) => {
                let message = redact_secrets(
                    &format!("Network error contacting the API: {err}"),
                    Some(&key),
                );
                let _ = tx.send(ProviderEvent::Error { message });
                return;
            }
        }
    };
    if !response.status().is_success() {
        let mut err = error_from_response(response).await;
        err.message = redact_secrets(&err.message, Some(&key));
        let _ = tx.send(ProviderEvent::Error {
            message: err.user_message(),
        });
        return;
    }

    let mut stream = response.bytes_stream();
    let mut buffer: Vec<u8> = Vec::new();
    let mut state = StreamState::default();

    loop {
        tokio::select! {
            _ = &mut cancel_rx => {
                return;
            }
            next = stream.next() => {
                match next {
                    Some(Ok(bytes)) => {
                        buffer.extend_from_slice(&bytes);
                        while let Some(block) = take_sse_block_bytes(&mut buffer) {
                            if handle_sse_block(&block, &tx, &mut state, Some(&key)) {
                                return;
                            }
                        }
                    }
                    Some(Err(err)) => {
                        let message = redact_secrets(
                            &format!("Stream interrupted: {err}"),
                            Some(&key),
                        );
                        let _ = tx.send(ProviderEvent::Error { message });
                        return;
                    }
                    None => break,
                }
            }
        }
    }
    if !buffer.is_empty() {
        let block = String::from_utf8_lossy(&buffer).into_owned();
        if handle_sse_block(&block, &tx, &mut state, Some(&key)) {
            return;
        }
    }
    if buffer.iter().all(|byte| byte.is_ascii_whitespace()) && !state.completed {
        let _ = tx.send(ProviderEvent::Error {
            message: "The API closed the stream without sending data.".into(),
        });
    } else if !state.completed && !state.failed {
        let _ = tx.send(ProviderEvent::Error {
            message: "The API stream ended before the response completed.".into(),
        });
    }
}

#[derive(Default)]
struct StreamState {
    completed: bool,
    failed: bool,
    saw_text_delta: bool,
    seen_images: HashSet<String>,
    seen_calls: HashSet<String>,
    seen_citations: HashSet<String>,
}

fn handle_sse_block(
    block: &str,
    tx: &Sender<ProviderEvent>,
    state: &mut StreamState,
    secret: Option<&str>,
) -> bool {
    let Some(data) = sse_data(block) else {
        return false;
    };
    if data.trim() == "[DONE]" {
        return false;
    }
    if let Ok(value) = serde_json::from_str::<Value>(&data) {
        handle_event(&value, tx, state, secret);
        return state.failed;
    }
    false
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn take_sse_block_bytes(buffer: &mut Vec<u8>) -> Option<String> {
    let lf = find_subslice(buffer, b"\n\n").map(|index| (index, 2));
    let crlf = find_subslice(buffer, b"\r\n\r\n").map(|index| (index, 4));
    let (index, sep_len) = match (lf, crlf) {
        (Some(a), Some(b)) => {
            if a.0 <= b.0 {
                a
            } else {
                b
            }
        }
        (Some(a), None) => a,
        (None, Some(b)) => b,
        (None, None) => return None,
    };
    let block = String::from_utf8_lossy(&buffer[..index]).into_owned();
    buffer.drain(..index + sep_len);
    Some(block)
}

#[cfg(test)]
fn take_sse_block(buffer: &mut String) -> Option<String> {
    let normalized_index = buffer.find("\n\n").map(|index| (index, 2));
    let crlf_index = buffer.find("\r\n\r\n").map(|index| (index, 4));
    let (index, sep_len) = match (normalized_index, crlf_index) {
        (Some(a), Some(b)) => {
            if a.0 <= b.0 {
                a
            } else {
                b
            }
        }
        (Some(a), None) => a,
        (None, Some(b)) => b,
        (None, None) => return None,
    };
    let block = buffer[..index].to_string();
    buffer.drain(..index + sep_len);
    Some(block)
}

fn sse_data(block: &str) -> Option<String> {
    let mut lines = Vec::new();
    for line in block.lines() {
        let line = line.trim_end_matches('\r');
        if let Some(rest) = line.strip_prefix("data:") {
            lines.push(rest.trim_start().to_string());
        }
    }
    if lines.is_empty() {
        None
    } else {
        Some(lines.join("\n"))
    }
}

fn send(tx: &Sender<ProviderEvent>, event: ProviderEvent) {
    let _ = tx.send(event);
}

fn string_field<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

fn handle_event(
    value: &Value,
    tx: &Sender<ProviderEvent>,
    state: &mut StreamState,
    secret: Option<&str>,
) {
    let kind = string_field(value, "type").unwrap_or_default();
    match kind {
        "response.output_text.delta" | "response.refusal.delta" => {
            if let Some(delta) = string_field(value, "delta")
                && !delta.is_empty()
            {
                state.saw_text_delta = true;
                send(tx, ProviderEvent::TextDelta(delta.to_string()));
            }
        }
        "response.reasoning_summary_text.delta" | "response.reasoning_text.delta" => {
            if let Some(delta) = string_field(value, "delta")
                && !delta.is_empty()
            {
                send(tx, ProviderEvent::ReasoningDelta(delta.to_string()));
            }
        }
        "response.output_item.done" => {
            if let Some(item) = value.get("item") {
                handle_output_item(item, tx, state);
            }
        }
        "response.completed" | "response.incomplete" => {
            if let Some(response) = value.get("response") {
                if kind == "response.incomplete" {
                    let reason = response
                        .pointer("/incomplete_details/reason")
                        .and_then(Value::as_str)
                        .unwrap_or("unknown reason");
                    send(
                        tx,
                        ProviderEvent::TextDelta(format!("\n\n_Response incomplete: {reason}._")),
                    );
                }
                if let Some(output) = response.get("output").and_then(Value::as_array) {
                    for item in output {
                        emit_fallback_text(item, tx, state);
                        handle_output_item(item, tx, state);
                    }
                }
                if let Some(usage) = response.get("usage") {
                    let input = usage
                        .get("input_tokens")
                        .and_then(Value::as_i64)
                        .unwrap_or(0);
                    let output = usage
                        .get("output_tokens")
                        .and_then(Value::as_i64)
                        .unwrap_or(0);
                    send(
                        tx,
                        ProviderEvent::Usage {
                            input_tokens: input,
                            output_tokens: output,
                        },
                    );
                }
                let response_id = string_field(response, "id").map(str::to_string);
                state.completed = true;
                send(tx, ProviderEvent::Completed { response_id });
            }
        }
        "response.failed" | "error" => {
            let message = value
                .pointer("/response/error/message")
                .or_else(|| value.pointer("/error/message"))
                .or_else(|| value.pointer("/message"))
                .or_else(|| value.pointer("/error"))
                .and_then(Value::as_str)
                .unwrap_or("The API returned an error response");
            send(
                tx,
                ProviderEvent::Error {
                    message: redact_secrets(message, secret),
                },
            );
            state.failed = true;
        }
        _ => {}
    }
}

fn emit_fallback_text(item: &Value, tx: &Sender<ProviderEvent>, state: &mut StreamState) {
    if state.saw_text_delta || string_field(item, "type") != Some("message") {
        return;
    }
    let Some(content) = item.get("content").and_then(Value::as_array) else {
        return;
    };
    for part in content {
        let kind = string_field(part, "type").unwrap_or_default();
        if matches!(kind, "output_text" | "text")
            && let Some(text) = string_field(part, "text")
            && !text.is_empty()
        {
            state.saw_text_delta = true;
            send(tx, ProviderEvent::TextDelta(text.to_string()));
        }
    }
}

fn handle_output_item(item: &Value, tx: &Sender<ProviderEvent>, state: &mut StreamState) {
    let item_type = string_field(item, "type").unwrap_or_default();
    let item_id = string_field(item, "id").unwrap_or_default().to_string();
    match item_type {
        "image_generation_call" => {
            if let Some(result) = string_field(item, "result")
                && !result.is_empty()
                && state.seen_images.insert(item_id.clone())
            {
                let revised_prompt = string_field(item, "revised_prompt").map(str::to_string);
                send(
                    tx,
                    ProviderEvent::Image {
                        base64: result.to_string(),
                        revised_prompt,
                    },
                );
            }
        }
        "web_search_call"
        | "file_search_call"
        | "code_interpreter_call"
        | "shell_call"
        | "mcp_call"
        | "mcp_list_tools"
        | "function_call" => {
            if state.seen_calls.insert(item_id.clone()) {
                let status = string_field(item, "status").unwrap_or("completed");
                let detail = summarize_item(item);
                send(
                    tx,
                    ProviderEvent::Tool(ToolTrace {
                        id: item_id.clone(),
                        name: item_type.to_string(),
                        status: status.to_string(),
                        detail,
                    }),
                );
            }
        }
        "mcp_approval_request" => {
            if state.seen_calls.insert(format!("approval:{item_id}")) {
                let name = string_field(item, "name")
                    .or_else(|| string_field(item, "server_label"))
                    .unwrap_or("MCP tool")
                    .to_string();
                let arguments = match item.get("arguments") {
                    Some(Value::String(text)) => text.clone(),
                    Some(value) => value.to_string(),
                    None => String::new(),
                };
                send(
                    tx,
                    ProviderEvent::ApprovalRequest {
                        id: item_id,
                        name,
                        arguments,
                    },
                );
            }
        }
        "message" => {
            if let Some(content) = item.get("content").and_then(Value::as_array) {
                for part in content {
                    emit_annotations(part, tx, state);
                }
            }
        }
        _ => {}
    }
}

fn emit_annotations(part: &Value, tx: &Sender<ProviderEvent>, state: &mut StreamState) {
    let Some(annotations) = part.get("annotations").and_then(Value::as_array) else {
        return;
    };
    for annotation in annotations {
        let kind = string_field(annotation, "type").unwrap_or_default();
        let url = match kind {
            "url_citation" => string_field(annotation, "url").map(str::to_string),
            "file_citation" => string_field(annotation, "file_id").map(|id| format!("file:{id}")),
            "container_file_citation" => {
                match (
                    string_field(annotation, "container_id"),
                    string_field(annotation, "file_id"),
                ) {
                    (Some(container_id), Some(file_id)) => {
                        Some(format!("container:{container_id}:{file_id}"))
                    }
                    (None, Some(file_id)) => Some(format!("container::{file_id}")),
                    _ => None,
                }
            }
            _ => None,
        };
        let Some(url) = url else {
            continue;
        };
        let title = string_field(annotation, "title")
            .or_else(|| string_field(annotation, "filename"))
            .unwrap_or(&url)
            .to_string();
        let key = format!("{url}|{title}");
        if state.seen_citations.insert(key) {
            send(tx, ProviderEvent::Citation { title, url });
        }
    }
}

fn summarize_item(item: &Value) -> String {
    let mut parts = Vec::new();
    if let Some(action) = item.get("action") {
        if let Some(query) = string_field(action, "query") {
            parts.push(format!("query: {query}"));
        }
        if let Some(code) = string_field(action, "code") {
            parts.push(code.chars().take(160).collect());
        }
        if let Some(command) = action.get("command").and_then(Value::as_array) {
            parts.push(
                command
                    .iter()
                    .filter_map(Value::as_str)
                    .collect::<Vec<_>>()
                    .join(" "),
            );
        }
    }
    for key in ["arguments", "output", "result"] {
        if let Some(value) = item.get(key) {
            let text = match value {
                Value::String(s) => s.clone(),
                other => other.to_string(),
            };
            parts.push(format!(
                "{key}: {}",
                text.chars().take(200).collect::<String>()
            ));
        }
    }
    if parts.is_empty() {
        item.to_string().chars().take(200).collect()
    } else {
        parts.join(" · ")
    }
}

// ----- Models discovery -----

pub fn spawn_model_list(
    base_url: String,
    api_key: Option<String>,
    tx: Sender<Result<Vec<String>, ApiError>>,
) -> GenerationHandle {
    let (cancel_tx, _cancel_rx) = oneshot::channel::<()>();
    std::thread::Builder::new()
        .name("hearth-openai-models".into())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(err) => {
                    let _ = tx.send(Err(ApiError::new(
                        None,
                        format!("Could not start network runtime: {err}"),
                    )));
                    return;
                }
            };
            let result = runtime.block_on(async {
                let key = api_key_or_error(api_key.as_deref())?.to_string();
                let url = endpoint(&base_url, "models")?;
                let client = client_builder()?;
                let response = client
                    .get(&url)
                    .bearer_auth(&key)
                    .send()
                    .await
                    .map_err(|err| {
                        ApiError::new(
                            None,
                            redact_secrets(&format!("Network error: {err}"), Some(&key)),
                        )
                    })?;
                if !response.status().is_success() {
                    let mut err = error_from_response(response).await;
                    err.message = redact_secrets(&err.message, Some(&key));
                    return Err(err);
                }
                let value: Value = response.json().await.map_err(|err| {
                    ApiError::new(None, format!("Could not parse model list: {err}"))
                })?;
                let mut models: Vec<String> = value
                    .get("data")
                    .and_then(Value::as_array)
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(|item| string_field(item, "id").map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default();
                models.sort();
                models.dedup();
                Ok(models)
            });
            let _ = tx.send(result);
        })
        .ok();
    GenerationHandle::new(cancel_tx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::Role;
    use crate::providers::ProviderKind;

    fn request() -> ProviderRequest {
        ProviderRequest {
            provider: ProviderKind::OpenAi,
            conversation_id: "c1".into(),
            model_id: "gpt-test".into(),
            prompt: "Hello".into(),
            history: vec![
                super::super::ChatTurn {
                    role: Role::User,
                    content: "Hi".into(),
                },
                super::super::ChatTurn {
                    role: Role::Assistant,
                    content: "Hello!".into(),
                },
            ],
            attachments: Vec::new(),
            approval_responses: Vec::new(),
            previous_response_id: None,
            system_prompt: "Be brief".into(),
            reasoning_effort: "medium".into(),
            attempt: 0,
            web_search: true,
            image_generation: false,
            code_interpreter: false,
            code_tool: "code_interpreter".into(),
            file_search_vector_store_ids: vec![],
            mcp_servers: vec![],
            store: true,
            base_url: "https://api.openai.com/v1".into(),
            api_key: Some("sk-test-secret-value-123456".into()),
        }
    }

    #[test]
    fn builds_responses_request_body() {
        let req = request();
        let body = build_responses_body(&req, req.api_key.as_deref());
        assert_eq!(body["model"], "gpt-test");
        assert_eq!(body["stream"], true);
        assert_eq!(body["instructions"], "Be brief");
        assert_eq!(body["reasoning"]["effort"], "medium");
        assert_eq!(body["tools"][0]["type"], "web_search");
        let input = body["input"].as_array().unwrap();
        assert_eq!(input.len(), 3);
        assert_eq!(input[2]["content"][0]["text"], "Hello");
    }

    #[test]
    fn builds_multimodal_prompt_parts() {
        let mut req = request();
        req.attachments = vec![
            super::super::AttachmentInput {
                kind: "image".into(),
                filename: "pixel.png".into(),
                mime: "image/png".into(),
                data_base64: Some("AAAA".into()),
                text: None,
            },
            super::super::AttachmentInput {
                kind: "pdf".into(),
                filename: "doc.pdf".into(),
                mime: "application/pdf".into(),
                data_base64: Some("BBBB".into()),
                text: None,
            },
            super::super::AttachmentInput {
                kind: "text".into(),
                filename: "notes.txt".into(),
                mime: "text/plain".into(),
                data_base64: None,
                text: Some("hello".into()),
            },
        ];
        let body = build_responses_body(&req, None);
        let content = body["input"][2]["content"].as_array().unwrap();
        assert_eq!(content.len(), 4);
        assert_eq!(content[0]["type"], "input_text");
        assert_eq!(content[1]["type"], "input_image");
        assert_eq!(content[1]["image_url"], "data:image/png;base64,AAAA");
        assert_eq!(content[2]["type"], "input_file");
        assert_eq!(content[2]["filename"], "doc.pdf");
        assert_eq!(content[2]["file_data"], "data:application/pdf;base64,BBBB");
        assert_eq!(content[3]["type"], "input_text");
        assert!(content[3]["text"].as_str().unwrap().contains("hello"));
    }

    #[test]
    fn previous_response_id_uses_only_prompt_input() {
        let mut req = request();
        req.previous_response_id = Some("resp_123".into());
        let body = build_responses_body(&req, None);
        assert_eq!(body["previous_response_id"], "resp_123");
        assert_eq!(body["input"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn approval_responses_replace_prompt_input() {
        let mut req = request();
        req.previous_response_id = Some("resp_1".into());
        req.prompt = "ignored".into();
        req.approval_responses = vec![("apr_1".into(), true), ("apr_2".into(), false)];
        let body = build_responses_body(&req, None);
        assert_eq!(body["previous_response_id"], "resp_1");
        let input = body["input"].as_array().unwrap();
        assert_eq!(input.len(), 2);
        assert_eq!(
            input[0],
            json!({
                "type": "mcp_approval_response",
                "approval_request_id": "apr_1",
                "approve": true,
            })
        );
        assert_eq!(
            input[1],
            json!({
                "type": "mcp_approval_response",
                "approval_request_id": "apr_2",
                "approve": false,
            })
        );
    }

    #[test]
    fn approval_request_item_emits_event_once() {
        let (tx, rx) = std::sync::mpsc::channel();
        let mut state = StreamState::default();
        let item = json!({
            "id": "apr_1",
            "type": "mcp_approval_request",
            "name": "search_docs",
            "arguments": {"query": "hearth"},
        });
        handle_output_item(&item, &tx, &mut state);
        handle_output_item(&item, &tx, &mut state);
        let events: Vec<_> = rx.try_iter().collect();
        assert_eq!(events.len(), 1);
        match &events[0] {
            ProviderEvent::ApprovalRequest {
                id,
                name,
                arguments,
            } => {
                assert_eq!(id, "apr_1");
                assert_eq!(name, "search_docs");
                assert!(arguments.contains("hearth"));
            }
            other => panic!("unexpected event: {other:?}"),
        }
    }

    #[test]
    fn mcp_authorization_is_sent_verbatim() {
        let mut req = request();
        req.mcp_servers.push(super::super::McpServerConfig {
            label: "docs".into(),
            url: "https://mcp.example.com/sse".into(),
            authorization: Some("Bearer sk-test-mcp-token-123456".into()),
            require_approval: "always".into(),
        });
        let body = build_responses_body(&req, req.api_key.as_deref());
        let mcp = body["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["type"] == "mcp")
            .expect("mcp tool present");
        assert_eq!(mcp["server_label"], "docs");
        assert_eq!(mcp["server_url"], "https://mcp.example.com/sse");
        assert_eq!(mcp["require_approval"], "always");
        assert_eq!(mcp["authorization"], "Bearer sk-test-mcp-token-123456");
    }

    #[test]
    fn parses_sse_blocks() {
        let mut buffer = String::from("event: x\ndata: {\"a\":1}\n\ndata: [DONE]\n\n");
        let first = take_sse_block(&mut buffer).unwrap();
        assert_eq!(sse_data(&first).unwrap(), "{\"a\":1}");
        let second = take_sse_block(&mut buffer).unwrap();
        assert_eq!(sse_data(&second).unwrap(), "[DONE]");
        assert!(take_sse_block(&mut buffer).is_none());
    }
}
