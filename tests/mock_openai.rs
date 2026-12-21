//! Integration tests for the OpenAI provider against a local mock HTTP/SSE server.
//! These tests never contact the real OpenAI API.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use hearth::models::Role;
use hearth::providers::openai;
use hearth::providers::{ChatTurn, GenerationHandle, ProviderEvent, ProviderKind, ProviderRequest};
use serde_json::{Value, json};

#[derive(Clone)]
enum ReplyBody {
    Full(Vec<u8>),
    Chunked(Vec<(Duration, Vec<u8>)>),
}

#[derive(Clone)]
struct MockReply {
    status: u16,
    content_type: String,
    extra_headers: Vec<(String, String)>,
    body: ReplyBody,
}

impl MockReply {
    fn json(status: u16, body: Value) -> Self {
        Self {
            status,
            content_type: "application/json".into(),
            extra_headers: Vec::new(),
            body: ReplyBody::Full(body.to_string().into_bytes()),
        }
    }

    fn text(status: u16, content_type: &str, body: impl Into<Vec<u8>>) -> Self {
        Self {
            status,
            content_type: content_type.into(),
            extra_headers: Vec::new(),
            body: ReplyBody::Full(body.into()),
        }
    }

    fn header(mut self, name: &str, value: &str) -> Self {
        self.extra_headers.push((name.into(), value.into()));
        self
    }
}

fn sse_body(events: &[Value]) -> Vec<u8> {
    let mut out = String::new();
    for event in events {
        out.push_str(&format!(
            "event: {}\ndata: {}\n\n",
            event
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or("message"),
            event
        ));
    }
    out.into_bytes()
}

fn sse_reply(events: &[Value]) -> MockReply {
    MockReply::text(200, "text/event-stream", sse_body(events))
}

#[derive(Debug, Clone)]
struct RecordedRequest {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: String,
}

impl RecordedRequest {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    fn json(&self) -> Value {
        serde_json::from_str(&self.body).expect("request body should be valid JSON")
    }
}

struct MockServer {
    addr: std::net::SocketAddr,
    requests: Arc<Mutex<Vec<RecordedRequest>>>,
}

impl MockServer {
    fn start(replies: Vec<MockReply>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind mock server");
        let addr = listener.local_addr().expect("mock server addr");
        let queue = Arc::new(Mutex::new(VecDeque::from(replies)));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let thread_queue = Arc::clone(&queue);
        let thread_requests = Arc::clone(&requests);
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { break };
                let reply = thread_queue
                    .lock()
                    .ok()
                    .and_then(|mut queue| queue.pop_front())
                    .unwrap_or_else(|| {
                        MockReply::json(500, json!({"error": {"message": "no queued mock reply"}}))
                    });
                if let Some(recorded) = read_request(&stream)
                    && let Ok(mut requests) = thread_requests.lock()
                {
                    requests.push(recorded);
                }
                write_reply(stream, reply);
            }
        });
        Self { addr, requests }
    }

    fn base_url(&self) -> String {
        format!("http://{}/v1", self.addr)
    }

    fn requests(&self) -> Vec<RecordedRequest> {
        self.requests.lock().unwrap().clone()
    }
}

fn read_request(stream: &TcpStream) -> Option<RecordedRequest> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let mut request_line = String::new();
    reader.read_line(&mut request_line).ok()?;
    let mut parts = request_line.split_whitespace();
    let method = parts.next()?.to_string();
    let path = parts.next()?.to_string();
    let mut headers = Vec::new();
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).ok()?;
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((name, value)) = trimmed.split_once(':') {
            headers.push((name.trim().to_string(), value.trim().to_string()));
        }
    }
    let length = headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, value)| value.parse::<usize>().ok())
        .unwrap_or(0);
    let mut body = vec![0u8; length];
    if length > 0 {
        reader.read_exact(&mut body).ok()?;
    }
    Some(RecordedRequest {
        method,
        path,
        headers,
        body: String::from_utf8_lossy(&body).into_owned(),
    })
}

fn write_reply(mut stream: TcpStream, reply: MockReply) {
    let reason = match reply.status {
        200 => "OK",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        _ => "Status",
    };
    let mut head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nConnection: close\r\n",
        reply.status, reason, reply.content_type
    );
    for (name, value) in &reply.extra_headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    match reply.body {
        ReplyBody::Full(bytes) => {
            head.push_str(&format!("Content-Length: {}\r\n\r\n", bytes.len()));
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(&bytes);
            let _ = stream.flush();
        }
        ReplyBody::Chunked(chunks) => {
            head.push_str("Transfer-Encoding: chunked\r\n\r\n");
            if stream.write_all(head.as_bytes()).is_err() {
                return;
            }
            let _ = stream.flush();
            for (delay, bytes) in chunks {
                if !delay.is_zero() {
                    thread::sleep(delay);
                }
                let prefix = format!("{:X}\r\n", bytes.len());
                if stream.write_all(prefix.as_bytes()).is_err()
                    || stream.write_all(&bytes).is_err()
                    || stream.write_all(b"\r\n").is_err()
                    || stream.flush().is_err()
                {
                    return;
                }
            }
            let _ = stream.write_all(b"0\r\n\r\n");
            let _ = stream.flush();
        }
    }
}

fn request(base_url: &str) -> ProviderRequest {
    ProviderRequest {
        provider: ProviderKind::OpenAi,
        conversation_id: "conv-1".into(),
        model_id: "gpt-test-model".into(),
        prompt: "Hello there".into(),
        attachments: Vec::new(),
        approval_responses: Vec::new(),
        history: vec![
            ChatTurn {
                role: Role::User,
                content: "Hi".into(),
            },
            ChatTurn {
                role: Role::Assistant,
                content: "Hello!".into(),
            },
        ],
        previous_response_id: None,
        system_prompt: "Be concise".into(),
        reasoning_effort: "medium".into(),
        attempt: 0,
        web_search: true,
        image_generation: false,
        code_interpreter: false,
        code_tool: "code_interpreter".into(),
        file_search_vector_store_ids: Vec::new(),
        mcp_servers: Vec::new(),
        store: true,
        base_url: base_url.to_string(),
        api_key: Some("sk-test-secret-key-123456".into()),
    }
}

fn collect_events(rx: &mpsc::Receiver<ProviderEvent>, timeout: Duration) -> Vec<ProviderEvent> {
    let deadline = Instant::now() + timeout;
    let mut events = Vec::new();
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        match rx.recv_timeout(remaining) {
            Ok(event) => events.push(event),
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => break,
        }
    }
    events
}

#[test]
fn responses_stream_text_reasoning_tools_citations_usage_and_request_shape() {
    let mock = MockServer::start(vec![sse_reply(&[
        json!({"type": "response.created", "response": {"id": "resp_early"}}),
        json!({"type": "response.reasoning_summary_text.delta", "delta": "Thinking"}),
        json!({"type": "response.output_text.delta", "delta": "Hello "}),
        json!({"type": "response.output_text.delta", "delta": "world"}),
        json!({
            "type": "response.output_item.done",
            "item": {
                "id": "ws_1",
                "type": "web_search_call",
                "status": "completed",
                "action": {"query": "rust tests"}
            }
        }),
        json!({
            "type": "response.output_item.done",
            "item": {
                "id": "msg_1",
                "type": "message",
                "role": "assistant",
                "content": [{
                    "type": "output_text",
                    "text": "Hello world",
                    "annotations": [{
                        "type": "url_citation",
                        "url": "https://example.com/a",
                        "title": "Example"
                    }]
                }]
            }
        }),
        json!({
            "type": "response.completed",
            "response": {
                "id": "resp_123",
                "usage": {"input_tokens": 12, "output_tokens": 34},
                "output": []
            }
        }),
    ])]);
    let (tx, rx) = mpsc::channel();
    let _handle = openai::spawn_generation(request(&mock.base_url()), tx);
    let events = collect_events(&rx, Duration::from_secs(5));

    let requests = mock.requests();
    assert_eq!(requests.len(), 1);
    let recorded = &requests[0];
    assert_eq!(recorded.method, "POST");
    assert_eq!(recorded.path, "/v1/responses");
    assert_eq!(
        recorded.header("authorization"),
        Some("Bearer sk-test-secret-key-123456")
    );
    let body = recorded.json();
    assert_eq!(body["model"], "gpt-test-model");
    assert_eq!(body["stream"], true);
    assert_eq!(body["store"], true);
    assert_eq!(body["instructions"], "Be concise");
    assert_eq!(body["reasoning"]["effort"], "medium");
    assert_eq!(body["tools"][0]["type"], "web_search");
    let input = body["input"].as_array().unwrap();
    assert_eq!(input.len(), 3);
    assert_eq!(input[0]["role"], "user");
    assert_eq!(input[1]["role"], "assistant");
    assert_eq!(input[1]["content"][0]["type"], "output_text");
    assert_eq!(input[2]["content"][0]["text"], "Hello there");
    assert!(body.get("previous_response_id").is_none());

    let text: String = events
        .iter()
        .filter_map(|event| match event {
            ProviderEvent::TextDelta(delta) => Some(delta.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(text, "Hello world");
    assert!(events.iter().any(|event| matches!(
        event,
        ProviderEvent::ReasoningDelta(delta) if delta == "Thinking"
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        ProviderEvent::Tool(trace) if trace.name == "web_search_call" && trace.detail.contains("rust tests")
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        ProviderEvent::Citation { title, url } if title == "Example" && url == "https://example.com/a"
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        ProviderEvent::Usage {
            input_tokens: 12,
            output_tokens: 34
        }
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        ProviderEvent::Completed { response_id: Some(id) } if id == "resp_123"
    )));
}

#[test]
fn previous_response_id_suppresses_history_and_completed_output_falls_back_to_text() {
    let mock = MockServer::start(vec![sse_reply(&[json!({
        "type": "response.completed",
        "response": {
            "id": "resp_prev_next",
            "output": [{
                "id": "msg_final",
                "type": "message",
                "role": "assistant",
                "content": [{"type": "output_text", "text": "Completed only text"}]
            }],
            "usage": {"input_tokens": 5, "output_tokens": 6}
        }
    })])]);
    let mut req = request(&mock.base_url());
    req.previous_response_id = Some("resp_prev".into());
    let (tx, rx) = mpsc::channel();
    let _handle = openai::spawn_generation(req, tx);
    let events = collect_events(&rx, Duration::from_secs(5));
    let body = mock.requests()[0].json();
    assert_eq!(body["previous_response_id"], "resp_prev");
    let input = body["input"].as_array().unwrap();
    assert_eq!(input.len(), 1);
    assert_eq!(input[0]["content"][0]["text"], "Hello there");
    let text: String = events
        .iter()
        .filter_map(|event| match event {
            ProviderEvent::TextDelta(delta) => Some(delta.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(text, "Completed only text");
    assert!(events.iter().any(|event| matches!(
        event,
        ProviderEvent::Completed { response_id: Some(id) } if id == "resp_prev_next"
    )));
}

#[test]
fn stream_handles_split_utf8_chunks_and_trailing_block_without_blank_line() {
    let delta_event = json!({
        "type": "response.output_text.delta",
        "delta": "Héllo 🌍 café"
    });
    let completed_event = json!({
        "type": "response.completed",
        "response": {"id": "resp_unicode", "usage": {"input_tokens": 1, "output_tokens": 2}}
    });
    let mut bytes = sse_body(&[delta_event]);
    // Split the multi-byte emoji across two HTTP chunks.
    let emoji_start = String::from_utf8(bytes.clone())
        .unwrap()
        .find('🌍')
        .unwrap();
    let split_at = (emoji_start + 2).min(bytes.len() - 1);
    let tail = bytes.split_off(split_at);
    // Final event intentionally has no trailing blank line.
    let trailing = format!("data: {completed_event}");
    let mock = MockServer::start(vec![MockReply {
        status: 200,
        content_type: "text/event-stream".into(),
        extra_headers: Vec::new(),
        body: ReplyBody::Chunked(vec![
            (Duration::ZERO, bytes),
            (Duration::ZERO, tail),
            (Duration::ZERO, trailing.into_bytes()),
        ]),
    }]);
    let (tx, rx) = mpsc::channel();
    let _handle = openai::spawn_generation(request(&mock.base_url()), tx);
    let events = collect_events(&rx, Duration::from_secs(5));
    let text: String = events
        .iter()
        .filter_map(|event| match event {
            ProviderEvent::TextDelta(delta) => Some(delta.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(text, "Héllo 🌍 café");
    assert!(events.iter().any(|event| matches!(
        event,
        ProviderEvent::Completed { response_id: Some(id) } if id == "resp_unicode"
    )));
}

#[test]
fn http_errors_are_mapped_without_leaking_secrets() {
    let cases = [
        (
            401u16,
            None,
            json!({"error": {"message": "Incorrect API key provided: sk-test-secret-key-123456"}}),
            vec!["401", "Invalid API key", "[REDACTED]"],
        ),
        (
            429,
            Some("7"),
            json!({"error": {"message": "Rate limit reached for sk-test-live-abcdefghijklmnop"}}),
            vec!["429", "Rate limit", "retry after 7", "[REDACTED]"],
        ),
        (
            500,
            None,
            json!({"error": {"message": "upstream boom"}}),
            vec!["500", "OpenAI server error", "upstream boom"],
        ),
    ];
    for (status, retry_after, body, expected) in cases {
        let mut reply = MockReply::json(status, body);
        if let Some(retry) = retry_after {
            reply = reply.header("Retry-After", retry);
        }
        let mock = MockServer::start(vec![reply]);
        let (tx, rx) = mpsc::channel();
        let _handle = openai::spawn_generation(request(&mock.base_url()), tx);
        let events = collect_events(&rx, Duration::from_secs(5));
        assert_eq!(events.len(), 1, "expected one error event for {status}");
        let ProviderEvent::Error { message } = &events[0] else {
            panic!("expected error event for {status}, got {:?}", events[0]);
        };
        for needle in &expected {
            assert!(
                message.contains(needle),
                "{status} error missing {needle:?}: {message}"
            );
        }
        assert!(!message.contains("sk-test-secret-key-123456"), "{message}");
        assert!(
            !message.contains("sk-test-live-abcdefghijklmnop"),
            "{message}"
        );
        assert!(!message.contains("sk-"), "secret pattern leaked: {message}");
    }
}

#[test]
fn cancel_stops_stream_promptly_without_completion() {
    let first = sse_body(&[json!({"type": "response.output_text.delta", "delta": "first"})]);
    let second = sse_body(&[
        json!({"type": "response.output_text.delta", "delta": "second"}),
        json!({"type": "response.completed", "response": {"id": "resp_late"}}),
    ]);
    let mock = MockServer::start(vec![MockReply {
        status: 200,
        content_type: "text/event-stream".into(),
        extra_headers: Vec::new(),
        body: ReplyBody::Chunked(vec![
            (Duration::ZERO, first),
            (Duration::from_secs(2), second),
        ]),
    }]);
    let (tx, rx) = mpsc::channel();
    let mut handle: GenerationHandle = openai::spawn_generation(request(&mock.base_url()), tx);
    let first_event = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("first streamed event");
    assert_eq!(first_event, ProviderEvent::TextDelta("first".into()));
    let cancel_started = Instant::now();
    handle.cancel();
    let mut later_events = Vec::new();
    loop {
        match rx.recv_timeout(Duration::from_millis(700)) {
            Ok(event) => later_events.push(event),
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => panic!("stream worker did not stop after cancel"),
        }
    }
    assert!(
        cancel_started.elapsed() < Duration::from_millis(700),
        "cancel took too long"
    );
    assert!(
        !later_events
            .iter()
            .any(|event| matches!(event, ProviderEvent::TextDelta(delta) if delta == "second")),
        "unexpected events after cancel: {later_events:?}"
    );
    assert!(
        !later_events
            .iter()
            .any(|event| matches!(event, ProviderEvent::Completed { .. })),
        "completion should not arrive after cancel"
    );
}

#[test]
fn model_discovery_sorts_dedups_and_authenticates() {
    let mock = MockServer::start(vec![MockReply::json(
        200,
        json!({
            "object": "list",
            "data": [
                {"id": "gpt-b"},
                {"id": "gpt-a"},
                {"id": "gpt-b"},
                {"id": "gpt-6.3-astra"}
            ]
        }),
    )]);
    let (tx, rx) = mpsc::channel();
    let _handle = openai::spawn_model_list(
        mock.base_url(),
        Some("sk-test-secret-key-123456".into()),
        tx,
    );
    let result = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("model list result")
        .expect("model list should succeed");
    assert_eq!(
        result,
        vec![
            "gpt-6.3-astra".to_string(),
            "gpt-a".to_string(),
            "gpt-b".to_string()
        ]
    );
    let requests = mock.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].method, "GET");
    assert_eq!(requests[0].path, "/v1/models");
    assert_eq!(
        requests[0].header("authorization"),
        Some("Bearer sk-test-secret-key-123456")
    );
}

#[test]
fn model_discovery_error_is_reported_redacted() {
    let mock = MockServer::start(vec![MockReply::json(
        401,
        json!({"error": {"message": "bad key sk-test-secret-key-123456"}}),
    )]);
    let (tx, rx) = mpsc::channel();
    let _handle = openai::spawn_model_list(
        mock.base_url(),
        Some("sk-test-secret-key-123456".into()),
        tx,
    );
    let error = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("model list result")
        .expect_err("401 should fail");
    let message = error.user_message();
    assert!(message.contains("401"), "{message}");
    assert!(message.contains("Invalid API key"), "{message}");
    assert!(!message.contains("sk-"), "{message}");
}

#[test]
fn connection_failure_maps_to_network_error_without_secret() {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
    let addr = listener.local_addr().unwrap();
    drop(listener);
    let base_url = format!("http://{addr}/v1");
    let (tx, rx) = mpsc::channel();
    let _handle = openai::spawn_generation(request(&base_url), tx);
    let events = collect_events(&rx, Duration::from_secs(10));
    assert_eq!(events.len(), 1);
    let ProviderEvent::Error { message } = &events[0] else {
        panic!("expected network error, got {events:?}");
    };
    assert!(message.contains("Network error"), "{message}");
    assert!(!message.contains("sk-"), "{message}");
}

#[test]
fn missing_key_and_invalid_base_url_fail_before_network() {
    let mut req = request("http://127.0.0.1:1/v1");
    req.api_key = None;
    let (tx, rx) = mpsc::channel();
    let _handle = openai::spawn_generation(req, tx);
    let events = collect_events(&rx, Duration::from_secs(5));
    let ProviderEvent::Error { message } = &events[0] else {
        panic!("expected missing key error");
    };
    assert!(message.contains("No OpenAI API key"), "{message}");

    let req = request("http://example.com/v1");
    let (tx, rx) = mpsc::channel();
    let _handle = openai::spawn_generation(req, tx);
    let events = collect_events(&rx, Duration::from_secs(5));
    let ProviderEvent::Error { message } = &events[0] else {
        panic!("expected invalid URL error");
    };
    assert!(message.to_lowercase().contains("https"), "{message}");
}

mod ui_tests {
    use super::*;

    use std::os::unix::fs::PermissionsExt;

    use egui::accesskit::Role as A11yRole;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable as _;
    use hearth::app::HearthApp;
    use hearth::config;
    use hearth::models::{MessageStatus, Settings};
    use hearth::store::Store;
    use tempfile::TempDir;

    fn make_openai_harness(
        dir: &std::path::Path,
        base_url: &str,
        model_id: &str,
        system_prompt: &str,
    ) -> Harness<'static, HearthApp> {
        let mut store = Store::open(dir).unwrap();
        let settings = Settings {
            provider: ProviderKind::OpenAi,
            model_id: model_id.to_string(),
            base_url: base_url.to_string(),
            reasoning_effort: "medium".to_string(),
            system_prompt: system_prompt.to_string(),
            web_search: true,
            ..Settings::default()
        };
        store.save_settings(&settings).unwrap();
        let app = HearthApp::from_store(store, dir.to_path_buf())
            .unwrap()
            .with_manual_stream();
        Harness::builder()
            .with_size([1240.0, 800.0])
            .with_max_steps(96)
            .build_ui_state(|ui, app: &mut HearthApp| app.render_ui(ui), app)
    }

    fn send_from_ui(h: &mut Harness<'_, HearthApp>, text: &str) {
        let composer = h.get_by_role(A11yRole::MultilineTextInput);
        composer.focus();
        composer.type_text(text);
        h.run();
        h.get_by_label("Send").click();
        h.run();
    }

    fn run_until(
        h: &mut Harness<'_, HearthApp>,
        timeout: Duration,
        mut done: impl FnMut(&HearthApp) -> bool,
    ) {
        let deadline = Instant::now() + timeout;
        loop {
            h.run();
            if done(h.state()) {
                return;
            }
            if Instant::now() >= deadline {
                panic!(
                    "condition not reached in {timeout:?}; active path: {:?}",
                    h.state().active_path()
                );
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn openai_app_streams_through_mock_and_persists_metadata() {
        let mock = MockServer::start(vec![sse_reply(&[
            json!({"type": "response.reasoning_summary_text.delta", "delta": "Considering"}),
            json!({"type": "response.output_text.delta", "delta": "Hello "}),
            json!({"type": "response.output_text.delta", "delta": "from mock"}),
            json!({
                "type": "response.output_item.done",
                "item": {
                    "id": "ws_ui",
                    "type": "web_search_call",
                    "status": "completed",
                    "action": {"query": "hearth"}
                }
            }),
            json!({
                "type": "response.output_item.done",
                "item": {
                    "id": "msg_ui",
                    "type": "message",
                    "content": [{
                        "type": "output_text",
                        "text": "Hello from mock",
                        "annotations": [{
                            "type": "url_citation",
                            "url": "https://example.com/source",
                            "title": "Example Source"
                        }]
                    }]
                }
            }),
            json!({
                "type": "response.completed",
                "response": {
                    "id": "resp_ui_1",
                    "usage": {"input_tokens": 12, "output_tokens": 34},
                    "output": []
                }
            }),
        ])]);
        let dir = TempDir::new().unwrap();
        let key = "sk-test-ui-secret-key-123456";
        config::save_stored_key(dir.path(), Some(key)).unwrap();
        let mut h = make_openai_harness(dir.path(), &mock.base_url(), "gpt-test-ui", "Be brief");
        h.run();
        send_from_ui(&mut h, "Hello UI");
        run_until(&mut h, Duration::from_secs(5), |app| {
            let path = app.active_path();
            path.len() == 2 && path[1].status == MessageStatus::Complete
        });

        let path = h.state().active_path().to_vec();
        assert_eq!(path.len(), 2);
        assert_eq!(path[0].content, "Hello UI");
        let reply = &path[1];
        assert_eq!(reply.status, MessageStatus::Complete);
        assert_eq!(reply.response_id.as_deref(), Some("resp_ui_1"));
        assert_eq!(reply.model_id.as_deref(), Some("gpt-test-ui"));
        assert_eq!(reply.usage_input, 12);
        assert_eq!(reply.usage_output, 34);
        assert_eq!(reply.reasoning, "Considering");
        assert!(
            reply.content.starts_with("Hello from mock"),
            "{}",
            reply.content
        );
        assert!(reply.error.is_none());
        let citations = h.state().store().list_message_citations(&reply.id).unwrap();
        assert_eq!(
            citations,
            vec![(
                "Example Source".to_string(),
                "https://example.com/source".to_string()
            )]
        );

        let requests = mock.requests();
        assert_eq!(requests.len(), 1, "only /responses should be called");
        assert_eq!(requests[0].path, "/v1/responses");
        assert_eq!(
            requests[0].header("authorization"),
            Some(format!("Bearer {key}").as_str())
        );
        let body = requests[0].json();
        assert_eq!(body["model"], "gpt-test-ui");
        assert_eq!(body["instructions"], "Be brief");
        assert_eq!(body["tools"][0]["type"], "web_search");
        assert_eq!(body["reasoning"]["effort"], "medium");

        let conversation_id = h.state().current_conversation().unwrap().id.clone();
        let store = Store::open(dir.path()).unwrap();
        let stored = store
            .list_messages(&conversation_id)
            .unwrap()
            .into_iter()
            .find(|message| message.id == reply.id)
            .unwrap();
        assert_eq!(stored.status, MessageStatus::Complete);
        assert_eq!(stored.response_id.as_deref(), Some("resp_ui_1"));
        assert_eq!(stored.usage_input, 12);
        assert_eq!(stored.usage_output, 34);
        assert_eq!(stored.reasoning, "Considering");
        assert!(stored.content.contains("Hello from mock"));
    }

    #[test]
    fn openai_app_shows_and_persists_http_error_without_leaking_key() {
        let mock = MockServer::start(vec![MockReply::json(
            401,
            json!({"error": {"message": "Incorrect API key provided: sk-test-error-key-123456"}}),
        )]);
        let dir = TempDir::new().unwrap();
        let key = "sk-test-error-key-123456";
        config::save_stored_key(dir.path(), Some(key)).unwrap();
        let mut h = make_openai_harness(dir.path(), &mock.base_url(), "gpt-test-ui", "");
        h.run();
        send_from_ui(&mut h, "Trigger error");
        run_until(&mut h, Duration::from_secs(5), |app| {
            let path = app.active_path();
            path.len() == 2 && path[1].status == MessageStatus::Error
        });
        let path = h.state().active_path().to_vec();
        let reply = &path[1];
        assert_eq!(reply.status, MessageStatus::Error);
        let error = reply.error.clone().expect("error message should be stored");
        assert!(error.contains("401"), "{error}");
        assert!(error.contains("Invalid API key"), "{error}");
        assert!(!error.contains("sk-test-error-key-123456"), "{error}");
        assert!(!error.contains("sk-"), "{error}");
        assert!(h.query_by_label("Error").is_some());

        let conversation_id = h.state().current_conversation().unwrap().id.clone();
        let store = Store::open(dir.path()).unwrap();
        let stored = store
            .list_messages(&conversation_id)
            .unwrap()
            .into_iter()
            .find(|message| message.id == reply.id)
            .unwrap();
        assert_eq!(stored.status, MessageStatus::Error);
        assert!(
            stored
                .error
                .as_deref()
                .is_some_and(|message| message.contains("401"))
        );
    }

    #[test]
    fn openai_app_stop_button_cancels_live_stream() {
        let first =
            sse_body(&[json!({"type": "response.output_text.delta", "delta": "first chunk"})]);
        let late = sse_body(&[
            json!({"type": "response.output_text.delta", "delta": " late text"}),
            json!({"type": "response.completed", "response": {"id": "resp_late_ui"}}),
        ]);
        let mock = MockServer::start(vec![MockReply {
            status: 200,
            content_type: "text/event-stream".into(),
            extra_headers: Vec::new(),
            body: ReplyBody::Chunked(vec![
                (Duration::ZERO, first),
                (Duration::from_millis(800), late),
            ]),
        }]);
        let dir = TempDir::new().unwrap();
        config::save_stored_key(dir.path(), Some("sk-test-stop-key-123456")).unwrap();
        let mut h = make_openai_harness(dir.path(), &mock.base_url(), "gpt-test-ui", "");
        h.run();
        send_from_ui(&mut h, "Stop me");
        run_until(&mut h, Duration::from_secs(5), |app| {
            let path = app.active_path();
            path.len() == 2 && app.is_streaming() && path[1].content == "first chunk"
        });
        h.get_by_label("Stop").click();
        h.run();
        let path = h.state().active_path().to_vec();
        assert_eq!(path.len(), 2);
        assert_eq!(path[1].status, MessageStatus::Stopped);
        assert_eq!(path[1].content, "first chunk");
        assert!(!h.state().is_streaming());
        // Wait past the point where the mock would have sent the late chunk.
        thread::sleep(Duration::from_millis(950));
        for _ in 0..5 {
            h.run();
            thread::sleep(Duration::from_millis(10));
        }
        let path = h.state().active_path().to_vec();
        assert_eq!(path[1].content, "first chunk");
        assert_eq!(path[1].status, MessageStatus::Stopped);
        assert!(h.query_by_label("Send").is_some());
    }

    #[test]
    fn settings_modal_saves_and_clears_api_key_and_refreshes_models() {
        let mock = MockServer::start(vec![MockReply::json(
            200,
            json!({
                "object": "list",
                "data": [
                    {"id": "gpt-6.3-astra"},
                    {"id": "text-embedding-3-small"},
                    {"id": "gpt-4o-mini"}
                ]
            }),
        )]);
        let dir = TempDir::new().unwrap();
        let key = "sk-test-settings-key-987654";
        let mut h = make_openai_harness(dir.path(), &mock.base_url(), "", "");
        h.run();
        h.get_by_label("Settings").click();
        h.run();

        let key_label = "API key (stored in secrets.json with 0600 permissions)";
        let field = h.get_by_role_and_label(A11yRole::PasswordInput, key_label);
        field.focus();
        field.type_text(key);
        h.run();
        h.get_by_label("Save key").click_accesskit();
        h.run();

        let secrets = config::secrets_path(dir.path());
        assert!(
            secrets.exists(),
            "secrets file should exist after saving key"
        );
        let mode = std::fs::metadata(&secrets).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "secrets file should be 0600");
        let saved = config::load_stored_key(dir.path()).expect("stored key");
        assert_eq!(saved, key);

        run_until(&mut h, Duration::from_secs(5), |app| {
            !app.models().is_empty()
        });
        let models = h.state().models().to_vec();
        assert!(models.contains(&"gpt-6.3-astra".to_string()));
        assert!(models.contains(&"gpt-4o-mini".to_string()));
        assert_eq!(h.state().settings().model_id, "gpt-6.3-astra");
        let requests = mock.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].path, "/v1/models");
        assert_eq!(
            requests[0].header("authorization"),
            Some(format!("Bearer {key}").as_str())
        );
        // Masked key is shown; the full key must never be rendered in the UI text.
        assert!(
            h.query_by_label(&format!("Saved key: {}", config::mask_key(key)))
                .is_some(),
            "masked saved key label should be visible"
        );

        h.get_by_label("Clear saved key").click();
        h.run();
        assert!(!secrets.exists(), "secrets file should be removed on clear");
        assert!(config::load_stored_key(dir.path()).is_none());
        assert!(h.state().models().is_empty());
    }
}

const TINY_PNG_B64: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==";

#[test]
fn responses_builds_multimodal_content_and_emits_generated_images() {
    let mock = MockServer::start(vec![sse_reply(&[
        json!({
            "type": "response.output_item.done",
            "item": {
                "id": "img_direct",
                "type": "image_generation_call",
                "status": "completed",
                "result": TINY_PNG_B64,
                "revised_prompt": "a tiny pixel"
            }
        }),
        json!({
            "type": "response.completed",
            "response": {
                "id": "resp_mm",
                "usage": {"input_tokens": 1, "output_tokens": 2},
                "output": []
            }
        }),
    ])]);
    let mut req = request(&mock.base_url());
    req.attachments = vec![
        hearth::providers::AttachmentInput {
            kind: "image".into(),
            filename: "pixel.png".into(),
            mime: "image/png".into(),
            data_base64: Some(TINY_PNG_B64.into()),
            text: None,
        },
        hearth::providers::AttachmentInput {
            kind: "pdf".into(),
            filename: "doc.pdf".into(),
            mime: "application/pdf".into(),
            data_base64: Some("JVBERi0=".into()),
            text: None,
        },
        hearth::providers::AttachmentInput {
            kind: "text".into(),
            filename: "notes.txt".into(),
            mime: "text/plain".into(),
            data_base64: None,
            text: Some("hello world".into()),
        },
    ];
    let (tx, rx) = mpsc::channel();
    let _handle = openai::spawn_generation(req, tx);
    let events = collect_events(&rx, Duration::from_secs(5));
    let body = mock.requests()[0].json();
    let content = body["input"][2]["content"].as_array().unwrap();
    assert_eq!(content.len(), 4);
    assert_eq!(content[1]["type"], "input_image");
    assert_eq!(
        content[1]["image_url"],
        format!("data:image/png;base64,{TINY_PNG_B64}")
    );
    assert_eq!(content[2]["type"], "input_file");
    assert_eq!(content[2]["filename"], "doc.pdf");
    assert_eq!(
        content[3]["text"].as_str().unwrap(),
        "File attachment: notes.txt\n```\nhello world\n```"
    );
    assert!(events.iter().any(|event| matches!(
        event,
        ProviderEvent::Image { base64, revised_prompt }
            if base64 == TINY_PNG_B64 && revised_prompt.as_deref() == Some("a tiny pixel")
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        ProviderEvent::Completed { response_id: Some(id) } if id == "resp_mm"
    )));
}

mod ui_m7_tests {
    use super::*;

    use egui::accesskit::Role as A11yRole;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable as _;
    use hearth::app::HearthApp;
    use hearth::config;
    use hearth::models::{MessageStatus, Settings};
    use hearth::store::Store;
    use tempfile::TempDir;

    fn make_harness(dir: &std::path::Path, base_url: &str) -> Harness<'static, HearthApp> {
        let mut store = Store::open(dir).unwrap();
        let settings = Settings {
            provider: ProviderKind::OpenAi,
            model_id: "gpt-test-ui".to_string(),
            base_url: base_url.to_string(),
            reasoning_effort: "low".to_string(),
            system_prompt: String::new(),
            web_search: false,
            ..Settings::default()
        };
        store.save_settings(&settings).unwrap();
        config::save_stored_key(dir, Some("sk-test-m7-key-123456")).unwrap();
        let app = HearthApp::from_store(store, dir.to_path_buf())
            .unwrap()
            .with_manual_stream();
        Harness::builder()
            .with_size([1240.0, 800.0])
            .with_max_steps(96)
            .build_ui_state(|ui, app: &mut HearthApp| app.render_ui(ui), app)
    }

    fn send_ui(h: &mut Harness<'_, HearthApp>, text: &str) {
        if !text.is_empty() {
            let composer = h.get_by_role(A11yRole::MultilineTextInput);
            composer.focus();
            composer.type_text(text);
            h.run();
        }
        h.get_by_label("Send").click();
        h.run();
    }

    fn run_until(
        h: &mut Harness<'_, HearthApp>,
        timeout: Duration,
        mut done: impl FnMut(&HearthApp) -> bool,
    ) {
        let deadline = Instant::now() + timeout;
        loop {
            h.run();
            if done(h.state()) {
                return;
            }
            if Instant::now() >= deadline {
                panic!(
                    "condition not reached in {timeout:?}; active path: {:?}",
                    h.state().active_path()
                );
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn write_source_files(dir: &std::path::Path) -> (std::path::PathBuf, std::path::PathBuf) {
        let source = dir.join("sources");
        std::fs::create_dir_all(&source).unwrap();
        let image_path = source.join("pixel.png");
        std::fs::write(
            &image_path,
            hearth::attachments::decode_base64_png(TINY_PNG_B64).unwrap(),
        )
        .unwrap();
        let text_path = source.join("notes.txt");
        std::fs::write(&text_path, "hello attachment").unwrap();
        (image_path, text_path)
    }

    #[test]
    fn attachment_messages_send_multimodal_input_persist_and_delete_cleans_files() {
        let mock = MockServer::start(vec![sse_reply(&[
            json!({"type": "response.output_text.delta", "delta": "I can see it"}),
            json!({
                "type": "response.completed",
                "response": {"id": "resp_attach", "usage": {"input_tokens": 4, "output_tokens": 3}}
            }),
        ])]);
        let dir = TempDir::new().unwrap();
        let mut h = make_harness(dir.path(), &mock.base_url());
        h.run();
        let (image_path, text_path) = write_source_files(dir.path());
        h.state_mut().attach_file(&image_path).unwrap();
        h.run();
        assert_eq!(h.state().pending_attachments().len(), 1);
        // Remove a pending attachment through the public API and verify cleanup.
        let pending_id = h.state().pending_attachments()[0].id.clone();
        let pending_path = h.state().pending_attachments()[0].path.clone();
        h.state_mut().remove_pending_attachment(&pending_id);
        h.run();
        assert!(h.state().pending_attachments().is_empty());
        assert!(!std::path::Path::new(&pending_path).exists());

        h.state_mut().attach_file(&image_path).unwrap();
        h.state_mut().attach_file(&text_path).unwrap();
        h.run();
        send_ui(&mut h, "Describe these");
        run_until(&mut h, Duration::from_secs(5), |app| {
            let path = app.active_path();
            path.len() == 2 && path[1].status == MessageStatus::Complete
        });
        let path = h.state().active_path().to_vec();
        let user_id = path[0].id.clone();
        assert_eq!(h.state().message_attachments(&user_id).len(), 2);
        assert!(h.state().pending_attachments().is_empty());
        let conversation_id = h.state().current_conversation().unwrap().id.clone();

        let stored_attachments = h
            .state()
            .store()
            .list_message_attachments(&user_id)
            .unwrap();
        assert_eq!(stored_attachments.len(), 2);
        for attachment in &stored_attachments {
            assert!(std::path::Path::new(&attachment.path).exists());
        }
        let requests = mock.requests();
        assert_eq!(requests.len(), 1);
        let body = requests[0].json();
        let input = body["input"].as_array().unwrap();
        let user_item = input.last().unwrap();
        let content = user_item["content"].as_array().unwrap();
        assert_eq!(content[0]["type"], "input_text");
        assert_eq!(content[0]["text"], "Describe these");
        assert_eq!(content[1]["type"], "input_image");
        assert!(
            content[1]["image_url"]
                .as_str()
                .unwrap()
                .starts_with("data:image/png;base64,")
        );
        assert_eq!(content[2]["type"], "input_text");
        let text_part = content[2]["text"].as_str().unwrap();
        assert!(
            text_part.contains("File attachment: notes.txt"),
            "{text_part}"
        );
        assert!(text_part.contains("hello attachment"), "{text_part}");

        h.state_mut().delete_current().unwrap();
        h.run();
        assert!(
            h.state()
                .store()
                .list_attachments(&conversation_id)
                .unwrap()
                .is_empty()
        );
        for attachment in &stored_attachments {
            assert!(
                !std::path::Path::new(&attachment.path).exists(),
                "attachment file should be removed with its conversation"
            );
        }
    }

    #[test]
    fn attachment_only_message_uses_fallback_prompt_and_titles_chat() {
        let mock = MockServer::start(vec![sse_reply(&[
            json!({"type": "response.output_text.delta", "delta": "Got the image"}),
            json!({
                "type": "response.completed",
                "response": {"id": "resp_img_only", "usage": {"input_tokens": 2, "output_tokens": 2}}
            }),
        ])]);
        let dir = TempDir::new().unwrap();
        let mut h = make_harness(dir.path(), &mock.base_url());
        h.run();
        let (image_path, _) = write_source_files(dir.path());
        h.state_mut().attach_file(&image_path).unwrap();
        h.run();
        send_ui(&mut h, "");
        run_until(&mut h, Duration::from_secs(5), |app| {
            let path = app.active_path();
            path.len() == 2 && path[1].status == MessageStatus::Complete
        });
        let path = h.state().active_path().to_vec();
        assert_eq!(path[0].content, "");
        assert_eq!(h.state().message_attachments(&path[0].id).len(), 1);
        let title = h.state().current_conversation().unwrap().title.clone();
        assert_ne!(title, "New chat");
        assert!(title.contains("pixel"), "{title}");
        let body = mock.requests()[0].json();
        let content = body["input"][0]["content"].as_array().unwrap();
        assert_eq!(content[0]["text"], "Please examine the attached content.");
        assert_eq!(content[1]["type"], "input_image");
        assert!(h.query_by_label("Attach").is_some());
        assert!(h.query_by_label("Paste image").is_some());
    }

    #[test]
    fn image_generation_event_saves_file_and_renders_generated_attachment() {
        let mock = MockServer::start(vec![sse_reply(&[
            json!({
                "type": "response.output_item.done",
                "item": {
                    "id": "img_ui_1",
                    "type": "image_generation_call",
                    "status": "completed",
                    "result": TINY_PNG_B64,
                    "revised_prompt": "a tiny pixel"
                }
            }),
            json!({
                "type": "response.completed",
                "response": {
                    "id": "resp_img_ui",
                    "usage": {"input_tokens": 3, "output_tokens": 4},
                    "output": []
                }
            }),
        ])]);
        let dir = TempDir::new().unwrap();
        let mut h = make_harness(dir.path(), &mock.base_url());
        let mut settings = h.state().settings().clone();
        settings.image_generation = true;
        assert!(h.state_mut().set_settings(settings));
        h.run();
        send_ui(&mut h, "Draw a pixel");
        run_until(&mut h, Duration::from_secs(5), |app| {
            let path = app.active_path();
            path.len() == 2 && path[1].status == MessageStatus::Complete
        });
        let path = h.state().active_path().to_vec();
        let reply = &path[1];
        assert!(
            reply.content.contains("Generated image:"),
            "{}",
            reply.content
        );
        let attachments = h.state().message_attachments(&reply.id).to_vec();
        assert_eq!(attachments.len(), 1);
        let generated = &attachments[0];
        assert_eq!(generated.kind, "generated_image");
        assert_eq!(generated.width, Some(1));
        assert_eq!(generated.height, Some(1));
        assert!(std::path::Path::new(&generated.path).exists());
        assert_eq!(
            h.state()
                .store()
                .list_message_attachments(&reply.id)
                .unwrap()
                .len(),
            1
        );
        let body = mock.requests()[0].json();
        let tools = body["tools"].as_array().unwrap();
        assert!(tools.iter().any(|tool| tool["type"] == "image_generation"));
        assert!(
            h.query_by_label(&format!("Generated image · {}", generated.filename))
                .is_some(),
            "generated image caption should render"
        );
    }
}

#[test]
fn library_workers_list_upload_create_and_delete_with_redaction() {
    use hearth::retrieval;
    let mock = MockServer::start(vec![
        MockReply::json(
            200,
            json!({"data": [{"id": "file_1", "filename": "notes.md", "bytes": 12, "purpose": "assistants", "created_at": 5}]}),
        ),
        MockReply::json(
            200,
            json!({"data": [{"id": "vs_1", "name": "Docs", "status": "completed", "file_counts": {"total": 1}, "created_at": 6}]}),
        ),
        MockReply::json(
            200,
            json!({"id": "file_2", "filename": "upload.txt", "bytes": 3, "purpose": "assistants", "created_at": 7}),
        ),
        MockReply::json(
            200,
            json!({"id": "vs_2", "name": "Research", "status": "completed", "file_counts": {"total": 1}, "created_at": 8}),
        ),
        MockReply::json(200, json!({"id": "file_1", "deleted": true})),
        MockReply::json(200, json!({"id": "vs_1", "deleted": true})),
    ]);
    let key = "sk-test-library-key-123456";
    let (tx, rx) = mpsc::channel();
    let _h = retrieval::spawn_list_library(mock.base_url(), Some(key.into()), tx);
    let data = rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
    assert_eq!(data.files.len(), 1);
    assert_eq!(data.files[0].filename, "notes.md");
    assert_eq!(data.stores.len(), 1);
    assert_eq!(data.stores[0].file_count, 1);
    assert_eq!(data.stores[0].name, "Docs");

    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("upload.txt");
    std::fs::write(&path, b"abc").unwrap();
    let (tx, rx) = mpsc::channel();
    let _h = retrieval::spawn_upload_file(mock.base_url(), Some(key.into()), path, tx);
    let uploaded = rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
    assert_eq!(uploaded.id, "file_2");

    let (tx, rx) = mpsc::channel();
    let _h = retrieval::spawn_create_vector_store(
        mock.base_url(),
        Some(key.into()),
        "Research".into(),
        vec!["file_2".into()],
        tx,
    );
    let store = rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
    assert_eq!(store.id, "vs_2");

    let (tx, rx) = mpsc::channel();
    let _h = retrieval::spawn_delete_file(mock.base_url(), Some(key.into()), "file_1".into(), tx);
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap(),
        "file_1"
    );
    let (tx, rx) = mpsc::channel();
    let _h =
        retrieval::spawn_delete_vector_store(mock.base_url(), Some(key.into()), "vs_1".into(), tx);
    assert_eq!(
        rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap(),
        "vs_1"
    );

    let requests = mock.requests();
    assert_eq!(requests.len(), 6);
    assert_eq!(requests[0].method, "GET");
    assert_eq!(requests[0].path, "/v1/files?limit=100");
    assert_eq!(requests[1].path, "/v1/vector_stores?limit=100");
    assert_eq!(requests[2].method, "POST");
    assert_eq!(requests[2].path, "/v1/files");
    assert_eq!(
        requests[2].header("authorization"),
        Some(format!("Bearer {key}").as_str())
    );
    let upload_body = &requests[2].body;
    assert!(upload_body.contains("name=\"file\""), "{upload_body}");
    assert!(upload_body.contains("filename=\"upload.txt\""));
    assert!(upload_body.contains("name=\"purpose\""));
    assert!(upload_body.contains("assistants"));
    assert_eq!(requests[3].path, "/v1/vector_stores");
    assert_eq!(requests[3].json()["name"], "Research");
    assert_eq!(requests[3].json()["file_ids"], json!(["file_2"]));
    assert_eq!(requests[4].method, "DELETE");
    assert_eq!(requests[4].path, "/v1/files/file_1");
    assert_eq!(requests[5].method, "DELETE");
    assert_eq!(requests[5].path, "/v1/vector_stores/vs_1");

    let error_mock = MockServer::start(vec![MockReply::json(
        401,
        json!({"error": {"message": format!("bad key {key}")}}),
    )]);
    let (tx, rx) = mpsc::channel();
    let _h = retrieval::spawn_list_library(error_mock.base_url(), Some(key.into()), tx);
    let error = rx
        .recv_timeout(Duration::from_secs(5))
        .unwrap()
        .unwrap_err();
    assert!(error.contains("401"), "{error}");
    assert!(!error.contains("sk-"), "{error}");
}

#[test]
fn background_job_workers_create_poll_and_cancel() {
    use hearth::jobs;
    let mock = MockServer::start(vec![
        MockReply::json(200, json!({"id": "resp_bg_1", "status": "queued"})),
        MockReply::json(
            200,
            json!({"id": "resp_bg_1", "status": "completed", "output": [{"type": "message", "content": [{"type": "output_text", "text": "Research done"}]}]}),
        ),
        MockReply::json(200, json!({"id": "resp_bg_1", "status": "cancelled"})),
    ]);
    let key = "sk-test-jobs-key-123456";
    let mut req = request(&mock.base_url());
    req.store = true;
    req.web_search = true;
    let (tx, rx) = mpsc::channel();
    let _h = jobs::spawn_create(req, tx);
    let created = rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
    assert_eq!(created.response_id, "resp_bg_1");
    assert_eq!(created.status, "queued");

    let (tx, rx) = mpsc::channel();
    let _h = jobs::spawn_poll(mock.base_url(), Some(key.into()), "resp_bg_1".into(), tx);
    let polled = rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
    assert_eq!(polled.status, "completed");
    assert_eq!(polled.result_text, "Research done");

    let (tx, rx) = mpsc::channel();
    let _h = jobs::spawn_cancel(mock.base_url(), Some(key.into()), "resp_bg_1".into(), tx);
    let cancelled = rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
    assert_eq!(cancelled.status, "cancelled");

    let requests = mock.requests();
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[0].method, "POST");
    assert_eq!(requests[0].path, "/v1/responses");
    let body = requests[0].json();
    assert_eq!(body["background"], true);
    assert_eq!(body["store"], true);
    assert_eq!(body["stream"], false);
    assert_eq!(body["tools"][0]["type"], "web_search");
    assert_eq!(requests[1].method, "GET");
    assert_eq!(requests[1].path, "/v1/responses/resp_bg_1");
    assert_eq!(requests[2].method, "POST");
    assert_eq!(requests[2].path, "/v1/responses/resp_bg_1/cancel");
    assert_eq!(
        requests[2].header("authorization"),
        Some(format!("Bearer {key}").as_str())
    );
}

#[test]
fn background_run_worker_polls_until_completed() {
    use hearth::jobs;
    let mock = MockServer::start(vec![
        MockReply::json(200, json!({"id": "resp_auto_1", "status": "queued"})),
        MockReply::json(
            200,
            json!({"id": "resp_auto_1", "status": "in_progress", "output": []}),
        ),
        MockReply::json(
            200,
            json!({"id": "resp_auto_1", "status": "completed", "output": [{"type": "message", "content": [{"type": "output_text", "text": "Automation result"}]}]}),
        ),
    ]);
    let req = request(&mock.base_url());
    let (tx, rx) = mpsc::channel();
    let _h = jobs::spawn_background_run(req, Duration::from_millis(20), tx);
    let snapshot = rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
    assert_eq!(snapshot.status, "completed");
    assert_eq!(snapshot.result_text, "Automation result");
    let requests = mock.requests();
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[0].method, "POST");
    assert_eq!(requests[0].path, "/v1/responses");
    let body = requests[0].json();
    assert_eq!(body["background"], true);
    assert_eq!(body["store"], true);
    assert_eq!(body["stream"], false);
    assert_eq!(requests[1].method, "GET");
    assert_eq!(requests[1].path, "/v1/responses/resp_auto_1");
    assert_eq!(requests[2].method, "GET");
    assert_eq!(requests[2].path, "/v1/responses/resp_auto_1");
}

mod ui_m9_tests {
    use super::*;

    use egui::accesskit::Role as A11yRole;
    use egui::{Key, Modifiers};
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable as _;
    use hearth::app::HearthApp;
    use hearth::config;
    use hearth::models::{MessageStatus, Settings};
    use hearth::store::Store;
    use tempfile::TempDir;

    fn make_harness(dir: &std::path::Path, base_url: &str) -> Harness<'static, HearthApp> {
        let mut store = Store::open(dir).unwrap();
        let settings = Settings {
            provider: ProviderKind::OpenAi,
            model_id: "gpt-test-ui".to_string(),
            base_url: base_url.to_string(),
            web_search: false,
            ..Settings::default()
        };
        store.save_settings(&settings).unwrap();
        config::save_stored_key(dir, Some("sk-test-m9-key-123456")).unwrap();
        let app = HearthApp::from_store(store, dir.to_path_buf())
            .unwrap()
            .with_manual_stream();
        Harness::builder()
            .with_size([1240.0, 800.0])
            .with_max_steps(96)
            .build_ui_state(|ui, app: &mut HearthApp| app.render_ui(ui), app)
    }

    fn send_ui(h: &mut Harness<'_, HearthApp>, text: &str) {
        let composer = h.get_by_role(A11yRole::MultilineTextInput);
        composer.focus();
        composer.type_text(text);
        h.run();
        h.get_by_label("Send").click();
        h.run();
    }

    fn run_until(
        h: &mut Harness<'_, HearthApp>,
        timeout: Duration,
        mut done: impl FnMut(&HearthApp) -> bool,
    ) {
        let deadline = Instant::now() + timeout;
        loop {
            h.run();
            if done(h.state()) {
                return;
            }
            if Instant::now() >= deadline {
                panic!(
                    "condition not reached; error={:?} jobs={:?} active={:?}",
                    h.state().error_banner(),
                    h.state().jobs(),
                    h.state().active_path()
                );
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn file_search_citations_and_shell_traces_render_and_persist() {
        let mock = MockServer::start(vec![
            sse_reply(&[
                json!({
                    "type": "response.output_item.done",
                    "item": {
                        "id": "fs_1",
                        "type": "file_search_call",
                        "status": "completed",
                        "action": {"query": "notes"}
                    }
                }),
                json!({
                    "type": "response.output_item.done",
                    "item": {
                        "id": "sh_1",
                        "type": "shell_call",
                        "status": "completed",
                        "action": {"command": ["ls", "-la"]},
                        "output": "total 0"
                    }
                }),
                json!({
                    "type": "response.output_item.done",
                    "item": {
                        "id": "msg_tools",
                        "type": "message",
                        "content": [{
                            "type": "output_text",
                            "text": "Found it",
                            "annotations": [
                                {"type": "file_citation", "file_id": "file_123", "filename": "notes.md"},
                                {"type": "container_file_citation", "file_id": "cfile_9", "container_id": "cntr_1", "filename": "report.csv"}
                            ]
                        }]
                    }
                }),
                json!({
                    "type": "response.completed",
                    "response": {"id": "resp_tools", "usage": {"input_tokens": 9, "output_tokens": 4}, "output": []}
                }),
            ]),
            MockReply::text(200, "text/csv", b"a,b\n1,2\n".to_vec()),
        ]);
        let dir = TempDir::new().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        let settings = Settings {
            provider: ProviderKind::OpenAi,
            model_id: "gpt-test-ui".to_string(),
            base_url: mock.base_url(),
            file_search_vector_store_id: "vs_1".to_string(),
            code_interpreter: true,
            code_tool: "shell".to_string(),
            ..Settings::default()
        };
        store.save_settings(&settings).unwrap();
        config::save_stored_key(dir.path(), Some("sk-test-m9-key-123456")).unwrap();
        let app = HearthApp::from_store(store, dir.path().to_path_buf())
            .unwrap()
            .with_manual_stream();
        let mut h = Harness::builder()
            .with_size([1240.0, 800.0])
            .with_max_steps(96)
            .build_ui_state(|ui, app: &mut HearthApp| app.render_ui(ui), app);
        h.run();
        send_ui(&mut h, "Search docs and run ls");
        run_until(&mut h, Duration::from_secs(5), |app| {
            let path = app.active_path();
            path.len() == 2 && path[1].status == MessageStatus::Complete
        });
        let path = h.state().active_path().to_vec();
        let reply = &path[1];
        let conversation_id = h.state().current_conversation().unwrap().id.clone();
        let body = mock.requests()[0].json();
        let tools = body["tools"].as_array().unwrap();
        assert!(
            tools
                .iter()
                .any(|t| t["type"] == "file_search" && t["vector_store_ids"] == json!(["vs_1"]))
        );
        assert!(tools.iter().any(|t| t["type"] == "shell"));

        let traces = h.state().store().list_message_tools(&reply.id).unwrap();
        assert_eq!(traces.len(), 2);
        assert_eq!(traces[0].name, "file_search_call");
        assert!(traces[0].detail.contains("query: notes"), "{:?}", traces[0]);
        assert_eq!(traces[1].name, "shell_call");
        assert!(traces[1].detail.contains("ls -la"), "{:?}", traces[1]);
        assert!(
            traces[1].detail.contains("output: total 0"),
            "{:?}",
            traces[1]
        );
        let citations = h.state().store().list_message_citations(&reply.id).unwrap();
        assert!(
            citations
                .iter()
                .any(|(title, url)| title == "notes.md" && url == "file:file_123")
        );
        assert!(
            citations
                .iter()
                .any(|(title, url)| title == "report.csv" && url == "container:cntr_1:cfile_9")
        );
        assert!(
            h.query_by_label("shell_call — completed · ls -la · output: total 0")
                .is_some()
        );
        assert!(h.query_by_label("notes.md (file:file_123)").is_some());
        assert!(h.query_by_label("report.csv").is_some());
        h.get_by_label("Save report.csv").click();
        h.run();
        run_until(&mut h, Duration::from_secs(5), |_app| {
            dir.path().join("downloads/report.csv").exists()
        });
        assert_eq!(
            std::fs::read(dir.path().join("downloads/report.csv")).unwrap(),
            b"a,b\n1,2\n"
        );
        let requests = mock.requests();
        assert_eq!(requests.len(), 2);
        assert_eq!(requests[1].method, "GET");
        assert_eq!(
            requests[1].path,
            "/v1/containers/cntr_1/files/cfile_9/content"
        );
        assert!(
            requests[1]
                .header("authorization")
                .is_some_and(|value| value.starts_with("Bearer sk-test-"))
        );
        drop(h);

        // Reopen the stored chat: tool traces and citations are loaded from SQLite.
        let store = Store::open(dir.path()).unwrap();
        let mut app = HearthApp::from_store(store, dir.path().to_path_buf())
            .unwrap()
            .with_manual_stream();
        app.open_conversation(&conversation_id);
        let mut h = Harness::builder()
            .with_size([1240.0, 800.0])
            .with_max_steps(64)
            .build_ui_state(|ui, app: &mut HearthApp| app.render_ui(ui), app);
        h.run();
        assert!(
            h.query_by_label("shell_call — completed · ls -la · output: total 0")
                .is_some()
        );
        assert!(h.query_by_label("notes.md (file:file_123)").is_some());
        assert!(h.query_by_label("Save report.csv").is_some());
    }

    #[test]
    fn container_download_worker_saves_bytes_and_redacts_errors() {
        use hearth::retrieval;
        let key = "sk-test-download-key-123456";
        let mock = MockServer::start(vec![
            MockReply::text(200, "text/csv", b"x,y\n".to_vec()),
            MockReply::json(404, json!({"error": {"message": format!("missing {key}")}})),
        ]);
        let temp = tempfile::tempdir().unwrap();
        let dest = temp.path().join("downloads").join("out.csv");
        let (tx, rx) = mpsc::channel();
        let _h = retrieval::spawn_download_container_file(
            mock.base_url(),
            Some(key.into()),
            "cntr_1".into(),
            "cfile_1".into(),
            dest.clone(),
            tx,
        );
        let saved = rx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
        assert_eq!(saved, dest);
        assert_eq!(std::fs::read(&dest).unwrap(), b"x,y\n");
        let requests = mock.requests();
        assert_eq!(requests.len(), 1);
        assert_eq!(requests[0].method, "GET");
        assert_eq!(
            requests[0].path,
            "/v1/containers/cntr_1/files/cfile_1/content"
        );
        assert_eq!(
            requests[0].header("authorization"),
            Some(format!("Bearer {key}").as_str())
        );

        let bad_dest = temp.path().join("downloads").join("bad.csv");
        let (tx, rx) = mpsc::channel();
        let _h = retrieval::spawn_download_container_file(
            mock.base_url(),
            Some(key.into()),
            "cntr_1".into(),
            "cfile_2".into(),
            bad_dest.clone(),
            tx,
        );
        let err = rx
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap_err();
        assert!(err.contains("404"), "{err}");
        assert!(!err.contains("sk-"), "{err}");
        assert!(!bad_dest.exists());

        let (tx, rx) = mpsc::channel();
        let _h = retrieval::spawn_download_container_file(
            mock.base_url(),
            Some(key.into()),
            "../x".into(),
            "cfile_1".into(),
            dest.clone(),
            tx,
        );
        let err = rx
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap_err();
        assert!(err.contains("Invalid resource id"), "{err}");
        assert_eq!(mock.requests().len(), 2);
    }

    #[test]
    fn mcp_approval_flow_approve_continues_response_and_persists() {
        let mock = MockServer::start(vec![
            sse_reply(&[
                json!({
                    "type": "response.output_item.done",
                    "item": {
                        "id": "apr_1",
                        "type": "mcp_approval_request",
                        "name": "search_docs",
                        "arguments": {"query": "hearth"}
                    }
                }),
                json!({
                    "type": "response.output_item.done",
                    "item": {
                        "id": "mcp_1",
                        "type": "mcp_call",
                        "status": "completed",
                        "name": "search_docs",
                        "output": "echoed Bearer sk-test-mcp-token-123456"
                    }
                }),
                json!({
                    "type": "response.completed",
                    "response": {"id": "resp_approval_1", "usage": {"input_tokens": 5, "output_tokens": 2}, "output": []}
                }),
            ]),
            sse_reply(&[
                json!({"type": "response.output_text.delta", "delta": "Approved result"}),
                json!({
                    "type": "response.completed",
                    "response": {"id": "resp_approval_2", "usage": {"input_tokens": 6, "output_tokens": 3}, "output": []}
                }),
            ]),
        ]);
        let dir = TempDir::new().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        let server = store
            .create_mcp_server("Docs", "https://mcp.example.com/mcp", "always")
            .unwrap();
        config::save_mcp_authorization(
            dir.path(),
            &server.id,
            Some("Bearer sk-test-mcp-token-123456"),
        )
        .unwrap();
        let settings = Settings {
            provider: ProviderKind::OpenAi,
            model_id: "gpt-test-ui".to_string(),
            base_url: mock.base_url(),
            ..Settings::default()
        };
        store.save_settings(&settings).unwrap();
        config::save_stored_key(dir.path(), Some("sk-test-m9-key-123456")).unwrap();
        let app = HearthApp::from_store(store, dir.path().to_path_buf())
            .unwrap()
            .with_manual_stream();
        let mut h = Harness::builder()
            .with_size([1240.0, 800.0])
            .with_max_steps(96)
            .build_ui_state(|ui, app: &mut HearthApp| app.render_ui(ui), app);
        h.run();
        send_ui(&mut h, "Search MCP docs");
        run_until(&mut h, Duration::from_secs(5), |app| {
            let path = app.active_path();
            path.len() == 2 && path[1].status == MessageStatus::Complete
        });
        let first_body = mock.requests()[0].json();
        let mcp_tool = first_body["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["type"] == "mcp")
            .expect("mcp tool");
        assert_eq!(mcp_tool["server_label"], "Docs");
        assert_eq!(mcp_tool["server_url"], "https://mcp.example.com/mcp");
        assert_eq!(mcp_tool["require_approval"], "always");
        assert_eq!(mcp_tool["authorization"], "Bearer sk-test-mcp-token-123456");
        assert!(
            h.query_by_label("Approval required · search_docs")
                .is_some()
        );
        let parent_id = h.state().active_path()[1].id.clone();
        let traces = h.state().store().list_message_tools(&parent_id).unwrap();
        assert!(
            traces
                .iter()
                .any(|trace| trace.name == "mcp_call" && trace.detail.contains("[REDACTED]"))
        );
        assert!(
            traces
                .iter()
                .all(|trace| !trace.detail.contains("sk-test-mcp-token-123456"))
        );
        h.get_by_label("Approve").click();
        h.run();
        run_until(&mut h, Duration::from_secs(5), |app| {
            let path = app.active_path();
            path.len() == 3 && path[2].status == MessageStatus::Complete
        });
        let path = h.state().active_path().to_vec();
        assert_eq!(path[2].content, "Approved result");
        let requests = mock.requests();
        assert_eq!(requests.len(), 2);
        let second_body = requests[1].json();
        assert_eq!(second_body["previous_response_id"], "resp_approval_1");
        let input = second_body["input"].as_array().unwrap();
        assert_eq!(input.len(), 1);
        assert_eq!(input[0]["type"], "mcp_approval_response");
        assert_eq!(input[0]["approval_request_id"], "apr_1");
        assert_eq!(input[0]["approve"], true);
        let approvals = h
            .state()
            .store()
            .list_message_approvals(&parent_id)
            .unwrap();
        assert_eq!(approvals.len(), 1);
        assert_eq!(approvals[0].status, "approved");
        assert!(h.query_by_label("Approved · search_docs").is_some());
    }

    #[test]
    fn library_modal_lists_use_and_clear_file_search_store() {
        let mock = MockServer::start(vec![
            MockReply::json(
                200,
                json!({"data": [{"id": "file_1", "filename": "notes.md", "bytes": 42, "purpose": "assistants", "created_at": 5}]}),
            ),
            MockReply::json(
                200,
                json!({"data": [{"id": "vs_1", "name": "Docs", "status": "completed", "file_counts": {"total": 1}, "created_at": 6}]}),
            ),
        ]);
        let dir = TempDir::new().unwrap();
        let mut h = make_harness(dir.path(), &mock.base_url());
        h.run();
        h.get_by_label("Library").click();
        h.run();
        run_until(&mut h, Duration::from_secs(5), |app| {
            app.library_files().len() == 1 && app.library_stores().len() == 1
        });
        h.run();
        assert!(h.query_by_label("notes.md").is_some());
        assert!(h.query_by_label("Docs").is_some());
        let requests = mock.requests();
        assert_eq!(requests[0].path, "/v1/files?limit=100");
        assert_eq!(requests[1].path, "/v1/vector_stores?limit=100");
        h.get_by_label("Use for file search").click();
        h.run();
        assert_eq!(h.state().settings().file_search_vector_store_id, "vs_1");
        assert!(h.query_by_label("Active for file search").is_some());
        h.get_by_label("Clear file search").click();
        h.run();
        assert!(h.state().settings().file_search_vector_store_id.is_empty());
        h.get_by_label("Close").click();
        h.run();
        assert!(h.query_by_label("Files & vector stores").is_none());
    }

    #[test]
    fn background_job_ui_completes_and_persists() {
        let mock = MockServer::start(vec![
            MockReply::json(200, json!({"id": "resp_bg_ui", "status": "queued"})),
            MockReply::json(
                200,
                json!({"id": "resp_bg_ui", "status": "in_progress", "output": []}),
            ),
            MockReply::json(
                200,
                json!({"id": "resp_bg_ui", "status": "completed", "output": [{"type": "message", "content": [{"type": "output_text", "text": "Research findings are ready."}]}]}),
            ),
        ]);
        let dir = TempDir::new().unwrap();
        let mut h = make_harness(dir.path(), &mock.base_url());
        h.run();
        h.get_by_label("Jobs").click();
        h.run();
        assert!(h.query_by_label("Background jobs").is_some());
        let prompt_field =
            h.get_by_role_and_label(A11yRole::MultilineTextInput, "Background prompt");
        prompt_field.focus();
        prompt_field.type_text("Research Hearth");
        h.run();
        h.get_by_label("Start background job").click();
        h.run();
        run_until(&mut h, Duration::from_secs(6), |app| {
            app.jobs()
                .first()
                .is_some_and(|job| job.status == "completed")
        });
        let job = h.state().jobs()[0].clone();
        assert_eq!(job.model, "gpt-test-ui");
        assert_eq!(job.response_id.as_deref(), Some("resp_bg_ui"));
        assert_eq!(job.result_text, "Research findings are ready.");
        h.run();
        assert!(h.query_by_label("Research findings are ready.").is_some());
        let requests = mock.requests();
        assert!(requests.len() >= 3, "requests: {requests:?}");
        assert_eq!(requests[0].method, "POST");
        assert_eq!(requests[0].path, "/v1/responses");
        let body = requests[0].json();
        assert_eq!(body["background"], true);
        assert_eq!(body["store"], true);
        assert_eq!(body["stream"], false);
        assert_eq!(body["input"][0]["content"][0]["text"], "Research Hearth");
        assert_eq!(requests[1].method, "GET");
        assert_eq!(requests[1].path, "/v1/responses/resp_bg_ui");
        drop(h);
        let store = Store::open(dir.path()).unwrap();
        let jobs = store.list_background_jobs().unwrap();
        assert_eq!(jobs.len(), 1);
        assert_eq!(jobs[0].status, "completed");
        assert_eq!(jobs[0].result_text, "Research findings are ready.");
    }

    #[test]
    fn hosted_code_toggle_requires_confirmation() {
        let mock = MockServer::start(vec![sse_reply(&[
            json!({"type": "response.output_text.delta", "delta": "ok"}),
            json!({"type": "response.completed", "response": {"id": "resp_code_1", "output": []}}),
        ])]);
        let dir = TempDir::new().unwrap();
        let mut h = make_harness(dir.path(), &mock.base_url());
        h.run();
        h.get_by_label("Code").click();
        h.run();
        assert!(h.query_by_label("Enable hosted code tool?").is_some());
        h.get_by_label("Cancel").click();
        h.run();
        assert!(!h.state().settings().code_interpreter);
        h.get_by_label("Code").click();
        h.run();
        h.get_by_label("Enable hosted code").click();
        h.run();
        assert!(h.state().settings().code_interpreter);
        send_ui(&mut h, "Run code");
        run_until(&mut h, Duration::from_secs(5), |app| {
            let path = app.active_path();
            path.len() == 2 && path[1].status == MessageStatus::Complete
        });
        let body = mock.requests()[0].json();
        let tools = body["tools"].as_array().unwrap();
        assert!(tools.iter().any(|tool| tool["type"] == "code_interpreter"));
    }

    #[test]
    fn mcp_modal_adds_edits_and_deletes_connector_with_protected_auth() {
        let dir = TempDir::new().unwrap();
        let mut h = make_harness(dir.path(), "http://127.0.0.1:9/v1");
        h.run();
        h.get_by_label("MCP").click();
        h.run();
        assert!(h.query_by_label("MCP connectors").is_some());
        let label_field = h.get_by_role_and_label(A11yRole::TextInput, "Server label");
        label_field.focus();
        label_field.type_text("Docs");
        h.run();
        let url_field = h.get_by_role_and_label(A11yRole::TextInput, "Server URL");
        url_field.focus();
        url_field.type_text("https://mcp.example.com/mcp");
        h.run();
        let auth_field =
            h.get_by_role_and_label(A11yRole::PasswordInput, "Authorization header (optional)");
        auth_field.focus();
        auth_field.type_text("Bearer sk-test-mcp-ui-123456");
        h.run();
        h.get_by_label("Save server").click_accesskit();
        h.run();
        let servers = h.state().store().list_mcp_servers().unwrap();
        assert_eq!(servers.len(), 1);
        assert_eq!(servers[0].label, "Docs");
        assert_eq!(servers[0].require_approval, "never");
        let tokens = config::load_mcp_authorizations(dir.path());
        assert_eq!(
            tokens.get(&servers[0].id).map(String::as_str),
            Some("Bearer sk-test-mcp-ui-123456")
        );
        assert!(h.query_by_label("Docs").is_some());
        assert!(h.query_by_label("Authorization saved").is_some());
        h.get_by_label("Edit server").click();
        h.run();
        let url_field = h.get_by_role_and_label(A11yRole::TextInput, "Server URL");
        url_field.focus();
        h.key_press_modifiers(Modifiers::COMMAND, Key::A);
        url_field.type_text("https://mcp2.example.com/mcp");
        h.run();
        h.get_by_label("Save server").click_accesskit();
        h.run();
        assert!(
            h.state().store().list_mcp_servers().unwrap()[0]
                .url
                .contains("mcp2.example.com")
        );
        assert!(config::load_mcp_authorizations(dir.path()).is_empty());
        assert!(h.query_by_label("Authorization saved").is_none());
        h.get_by_label("Delete server").click();
        h.run();
        assert!(h.state().store().list_mcp_servers().unwrap().is_empty());
        assert!(config::load_mcp_authorizations(dir.path()).is_empty());
    }
}

mod ui_m10_tests {
    use super::*;

    use egui::accesskit::Role as A11yRole;
    use egui::{Key, Modifiers};
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable as _;
    use hearth::app::HearthApp;
    use hearth::config;
    use hearth::models::{Automation, BackgroundJob, MessageStatus, Settings};
    use hearth::store::{ConversationOptions, Store};
    use tempfile::TempDir;

    fn make_harness(dir: &std::path::Path, base_url: &str) -> Harness<'static, HearthApp> {
        let mut store = Store::open(dir).unwrap();
        let settings = Settings {
            provider: ProviderKind::OpenAi,
            model_id: "gpt-test-ui".to_string(),
            base_url: base_url.to_string(),
            ..Settings::default()
        };
        store.save_settings(&settings).unwrap();
        config::save_stored_key(dir, Some("sk-test-m10-key-123456")).unwrap();
        let app = HearthApp::from_store(store, dir.to_path_buf())
            .unwrap()
            .with_manual_stream();
        Harness::builder()
            .with_size([1240.0, 800.0])
            .with_max_steps(96)
            .build_ui_state(|ui, app: &mut HearthApp| app.render_ui(ui), app)
    }

    fn send_ui(h: &mut Harness<'_, HearthApp>, text: &str) {
        let composer = h.get_by_role(A11yRole::MultilineTextInput);
        composer.focus();
        composer.type_text(text);
        h.run();
        h.get_by_label("Send").click();
        h.run();
    }

    fn run_until(
        h: &mut Harness<'_, HearthApp>,
        timeout: Duration,
        mut done: impl FnMut(&HearthApp) -> bool,
    ) {
        let deadline = Instant::now() + timeout;
        loop {
            h.run();
            if done(h.state()) {
                return;
            }
            if Instant::now() >= deadline {
                panic!(
                    "condition not reached; error={:?} active={:?}",
                    h.state().error_banner(),
                    h.state().active_path()
                );
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn replace_text(h: &mut Harness<'_, HearthApp>, role: A11yRole, label: &str, text: &str) {
        let field = h.get_by_role_and_label(role, label);
        field.focus();
        h.key_press_modifiers(Modifiers::COMMAND, Key::A);
        field.type_text(text);
        h.run();
    }

    #[test]
    fn memory_and_chat_instructions_are_injected_and_manageable() {
        let mock = MockServer::start(vec![
            sse_reply(&[
                json!({"type": "response.output_text.delta", "delta": "First"}),
                json!({"type": "response.completed", "response": {"id": "resp_m1", "output": []}}),
            ]),
            sse_reply(&[
                json!({"type": "response.output_text.delta", "delta": "Second"}),
                json!({"type": "response.completed", "response": {"id": "resp_m2", "output": []}}),
            ]),
        ]);
        let dir = TempDir::new().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        store.create_memory("Prefers metric units").unwrap();
        let disabled = store.create_memory("Disabled secret fact").unwrap();
        store
            .update_memory(&disabled.id, "Disabled secret fact", false)
            .unwrap();
        let settings = Settings {
            provider: ProviderKind::OpenAi,
            model_id: "gpt-test-ui".to_string(),
            base_url: mock.base_url(),
            system_prompt: "Global rule.".to_string(),
            ..Settings::default()
        };
        store.save_settings(&settings).unwrap();
        config::save_stored_key(dir.path(), Some("sk-test-m10-key-123456")).unwrap();
        let app = HearthApp::from_store(store, dir.path().to_path_buf())
            .unwrap()
            .with_manual_stream();
        let mut h = Harness::builder()
            .with_size([1240.0, 800.0])
            .with_max_steps(96)
            .build_ui_state(|ui, app: &mut HearthApp| app.render_ui(ui), app);
        h.run();
        assert!(h.query_by_label("Memory · 1").is_some());
        h.get_by_label("Memory").click();
        h.run();
        assert!(h.query_by_label("Prefers metric units").is_some());
        assert!(h.query_by_label("Disabled secret fact").is_some());
        h.get_by_label("Use saved memories in chats").click();
        h.run();
        assert!(h.query_by_label("Memory · 1").is_none());
        h.get_by_label("Use saved memories in chats").click();
        h.run();
        assert!(h.query_by_label("Memory · 1").is_some());
        let input = h.get_by_role_and_label(A11yRole::MultilineTextInput, "New memory");
        input.focus();
        input.type_text("New UI fact");
        h.run();
        h.get_by_role_and_label(A11yRole::Button, "Add memory")
            .click();
        h.run();
        assert_eq!(h.state().memories().len(), 3);
        h.get_by_label("Close").click();
        h.run();

        send_ui(&mut h, "Hello memory");
        run_until(&mut h, Duration::from_secs(5), |app| {
            let path = app.active_path();
            path.len() == 2 && path[1].status == MessageStatus::Complete
        });
        let requests = mock.requests();
        let body = requests[0].json();
        let instructions = body["instructions"].as_str().unwrap_or_default();
        assert!(instructions.contains("Global rule."), "{instructions}");
        assert!(
            instructions.contains("Prefers metric units"),
            "{instructions}"
        );
        assert!(instructions.contains("New UI fact"), "{instructions}");
        assert!(
            !instructions.contains("Disabled secret fact"),
            "{instructions}"
        );

        h.get_by_label("Instructions").click();
        h.run();
        replace_text(
            &mut h,
            A11yRole::MultilineTextInput,
            "Instructions for this chat",
            "Chat-only rule.",
        );
        h.get_by_label("Save instructions").click();
        h.run();
        let conv_id = h.state().current_conversation().unwrap().id.clone();
        assert_eq!(
            h.state().current_conversation().unwrap().system_prompt,
            "Chat-only rule."
        );
        send_ui(&mut h, "Second message");
        run_until(&mut h, Duration::from_secs(5), |app| {
            let path = app.active_path();
            path.len() == 4 && path[3].status == MessageStatus::Complete
        });
        let requests = mock.requests();
        let body = requests[1].json();
        let instructions = body["instructions"].as_str().unwrap_or_default();
        assert!(instructions.contains("Chat-only rule."), "{instructions}");
        assert!(!instructions.contains("Global rule."), "{instructions}");
        assert!(
            instructions.contains("Prefers metric units"),
            "{instructions}"
        );
        drop(h);
        let store = Store::open(dir.path()).unwrap();
        assert_eq!(
            store.get_conversation(&conv_id).unwrap().system_prompt,
            "Chat-only rule."
        );
    }

    #[test]
    fn memory_modal_edits_and_deletes_single_memory() {
        let dir = TempDir::new().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        store.create_memory("Old fact").unwrap();
        let app = HearthApp::from_store(store, dir.path().to_path_buf())
            .unwrap()
            .with_manual_stream();
        let mut h = Harness::builder()
            .with_size([1240.0, 800.0])
            .with_max_steps(64)
            .build_ui_state(|ui, app: &mut HearthApp| app.render_ui(ui), app);
        h.run();
        h.get_by_label("Memory").click();
        h.run();
        h.get_by_label("Edit memory").click();
        h.run();
        let field = h.get_by_role_and_label(A11yRole::MultilineTextInput, "Edit memory");
        field.focus();
        h.key_press_modifiers(Modifiers::COMMAND, Key::A);
        field.type_text("New fact");
        h.run();
        h.get_by_label("Save memory").click();
        h.run();
        assert_eq!(h.state().memories().len(), 1);
        assert_eq!(h.state().memories()[0].content, "New fact");
        h.get_by_label("Delete memory").click();
        h.run();
        assert!(h.state().memories().is_empty());
        assert!(h.state().store().list_memories().unwrap().is_empty());
        h.get_by_label("Close").click();
        h.run();
    }

    #[test]
    fn temporary_chat_uses_store_false_hides_and_confirms_discard() {
        let mock = MockServer::start(vec![
            sse_reply(&[
                json!({"type": "response.output_text.delta", "delta": "Temp answer"}),
                json!({"type": "response.completed", "response": {"id": "resp_t1", "output": []}}),
            ]),
            sse_reply(&[
                json!({"type": "response.output_text.delta", "delta": "Temp follow-up"}),
                json!({"type": "response.completed", "response": {"id": "resp_t2", "output": []}}),
            ]),
        ]);
        let dir = TempDir::new().unwrap();
        let mut h = make_harness(dir.path(), &mock.base_url());
        h.run();
        h.get_by_label("Temporary chat").click();
        h.run();
        assert!(h.state().is_temporary_chat());
        assert!(h.query_by_label("Temporary").is_some());
        send_ui(&mut h, "Secret question");
        run_until(&mut h, Duration::from_secs(5), |app| {
            let path = app.active_path();
            path.len() == 2 && path[1].status == MessageStatus::Complete
        });
        let requests = mock.requests();
        let first = requests[0].json();
        assert_eq!(first["store"], false);
        assert!(first.get("previous_response_id").is_none());
        assert!(
            h.state()
                .store()
                .list_conversations(None)
                .unwrap()
                .is_empty()
        );
        assert!(
            h.state()
                .store()
                .search("Secret question")
                .unwrap()
                .is_empty()
        );
        let temp_id = h.state().current_conversation().unwrap().id.clone();
        assert_eq!(
            h.state().store().list_temporary_conversation_ids().unwrap(),
            vec![temp_id.clone()]
        );
        send_ui(&mut h, "Secret follow-up");
        run_until(&mut h, Duration::from_secs(5), |app| {
            let path = app.active_path();
            path.len() == 4 && path[3].status == MessageStatus::Complete
        });
        let requests = mock.requests();
        let second = requests[1].json();
        assert_eq!(second["store"], false);
        assert!(second.get("previous_response_id").is_none());
        assert!(second["input"].as_array().unwrap().len() >= 3);
        h.key_press_modifiers(Modifiers::COMMAND, Key::N);
        h.run();
        assert!(h.query_by_label("Discard temporary chat?").is_some());
        h.get_by_label("Stay").click();
        h.run();
        assert!(h.state().current_conversation().is_some());
        h.key_press_modifiers(Modifiers::COMMAND, Key::N);
        h.run();
        h.get_by_label("Discard").click();
        h.run();
        assert!(h.state().current_conversation().is_none());
        assert!(
            h.state()
                .store()
                .list_temporary_conversation_ids()
                .unwrap()
                .is_empty()
        );
        assert!(h.state().store().get_conversation(&temp_id).is_err());
        assert!(h.query_by_label("What shall we explore?").is_some());
    }

    #[test]
    fn startup_purges_stale_temporary_conversations() {
        let dir = TempDir::new().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        let options = ConversationOptions {
            provider: "openai".into(),
            model_id: "gpt-test-ui".into(),
            temporary: true,
            ..ConversationOptions::default()
        };
        let temporary = store
            .create_conversation_with_options(Some("Stale temp"), None, options)
            .unwrap();
        store
            .create_message(
                &temporary.id,
                None,
                Role::User,
                "stale temporary message",
                MessageStatus::Complete,
                None,
                0,
            )
            .unwrap();
        let now = hearth::models::now_ms();
        store
            .save_background_job(&BackgroundJob {
                id: "job-stale".into(),
                response_id: None,
                conversation_id: None,
                title: "Stale job".into(),
                prompt: "Was starting".into(),
                model: "gpt-test-ui".into(),
                status: "starting".into(),
                result_text: String::new(),
                error: None,
                created_at: now,
                updated_at: now,
            })
            .unwrap();
        let automation = store
            .create_automation(Automation {
                name: "Stale automation".into(),
                prompt: "Run".into(),
                interval_minutes: 60,
                model_id: "gpt-test-ui".into(),
                ..Automation::default()
            })
            .unwrap();
        let stale_run = store.create_automation_run(&automation.id).unwrap();
        let app = HearthApp::from_store(store, dir.path().to_path_buf()).unwrap();
        assert!(app.current_conversation().is_none());
        assert_eq!(app.jobs().len(), 1);
        assert_eq!(app.jobs()[0].status, "error");
        assert!(
            app.jobs()[0]
                .error
                .as_deref()
                .is_some_and(|error| error.contains("Interrupted"))
        );
        drop(app);
        let store = Store::open(dir.path()).unwrap();
        assert!(store.list_temporary_conversation_ids().unwrap().is_empty());
        assert!(store.list_conversations(None).unwrap().is_empty());
        assert!(store.get_conversation(&temporary.id).is_err());
        let runs = store.list_automation_runs(&automation.id).unwrap();
        assert_eq!(runs[0].id, stale_run.id);
        assert_eq!(runs[0].status, "error");
        assert!(
            runs[0]
                .error
                .as_deref()
                .is_some_and(|error| error.contains("Interrupted"))
        );
        assert_eq!(store.list_background_jobs().unwrap()[0].status, "error");
    }

    #[test]
    fn assistants_crud_export_import_and_apply() {
        let mock = MockServer::start(vec![sse_reply(&[
            json!({"type": "response.output_text.delta", "delta": "Assistant reply"}),
            json!({"type": "response.completed", "response": {"id": "resp_as1", "output": []}}),
        ])]);
        let dir = TempDir::new().unwrap();
        let mut h = make_harness(dir.path(), &mock.base_url());
        h.run();
        h.get_by_label("Assistants").click();
        h.run();
        let name = h.get_by_role_and_label(A11yRole::TextInput, "Assistant name");
        name.focus();
        name.type_text("Researcher");
        h.run();
        let description = h.get_by_role_and_label(A11yRole::TextInput, "Assistant description");
        description.focus();
        description.type_text("Finds sources");
        h.run();
        let instructions =
            h.get_by_role_and_label(A11yRole::MultilineTextInput, "Assistant instructions");
        instructions.focus();
        instructions.type_text("Always cite files.");
        h.run();
        let model = h.get_by_role_and_label(A11yRole::TextInput, "Assistant model");
        model.focus();
        model.type_text("gpt-test-ui");
        h.run();
        h.get_by_label("Web search").click();
        h.run();
        h.get_by_label("Save assistant").click_accesskit();
        h.run();
        let assistants = h.state().assistants().to_vec();
        assert_eq!(assistants.len(), 1);
        assert_eq!(assistants[0].name, "Researcher");
        assert_eq!(assistants[0].description, "Finds sources");
        assert!(assistants[0].web_search);

        h.get_by_role_and_label(A11yRole::Button, "Edit assistant")
            .click();
        h.run();
        replace_text(
            &mut h,
            A11yRole::TextInput,
            "Assistant description",
            "Finds and verifies sources",
        );
        h.get_by_label("Save assistant").click_accesskit();
        h.run();
        assert_eq!(
            h.state().store().list_assistants().unwrap()[0].description,
            "Finds and verifies sources"
        );

        h.get_by_label("Export assistant").click();
        h.run();
        let exports = dir.path().join("exports");
        let files: Vec<_> = std::fs::read_dir(&exports)
            .unwrap()
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .collect();
        assert_eq!(files.len(), 1);
        let exported_path = files[0].clone();
        let exported: Value =
            serde_json::from_str(&std::fs::read_to_string(&exported_path).unwrap()).unwrap();
        assert_eq!(exported["name"], "Researcher");
        assert_eq!(exported["instructions"], "Always cite files.");

        h.get_by_label("Use assistant").click();
        h.run();
        assert_eq!(h.state().active_assistant_name(), Some("Researcher"));
        assert_eq!(h.state().settings().system_prompt, "Always cite files.");
        assert!(h.state().settings().web_search);
        assert!(!h.state().assistants().is_empty());

        h.get_by_label("Assistants").click();
        h.run();
        h.get_by_label("Delete assistant").click();
        h.run();
        assert!(h.state().assistants().is_empty());
        let imported = h
            .state_mut()
            .import_assistant_from_path(&exported_path)
            .unwrap();
        assert_eq!(imported.name, "Researcher");
        h.run();
        assert_eq!(h.state().assistants().len(), 1);
        h.get_by_label("Duplicate assistant").click();
        h.run();
        assert_eq!(h.state().store().list_assistants().unwrap().len(), 2);
        h.get_by_label("Close").click();
        h.run();

        send_ui(&mut h, "Help me research");
        run_until(&mut h, Duration::from_secs(5), |app| {
            let path = app.active_path();
            path.len() == 2 && path[1].status == MessageStatus::Complete
        });
        let body = mock.requests()[0].json();
        assert_eq!(body["instructions"], "Always cite files.");
        assert!(
            body["tools"]
                .as_array()
                .unwrap()
                .iter()
                .any(|tool| tool["type"] == "web_search")
        );
    }

    #[test]
    fn canvas_documents_edit_export_and_open_from_message() {
        let mock = MockServer::start(vec![sse_reply(&[
            json!({"type": "response.output_text.delta", "delta": "First line\nSecond line"}),
            json!({"type": "response.completed", "response": {"id": "resp_cv1", "output": []}}),
        ])]);
        let dir = TempDir::new().unwrap();
        let mut h = make_harness(dir.path(), &mock.base_url());
        h.run();
        send_ui(&mut h, "Draft something");
        run_until(&mut h, Duration::from_secs(5), |app| {
            let path = app.active_path();
            path.len() == 2 && path[1].status == MessageStatus::Complete
        });
        h.get_by_label("Open in canvas").click();
        h.run();
        assert_eq!(h.state().documents().len(), 1);
        assert_eq!(h.state().documents()[0].content, "First line\nSecond line");
        assert!(h.query_by_label("Save document").is_some());
        h.get_by_label("New document").click();
        h.run();
        replace_text(
            &mut h,
            A11yRole::TextInput,
            "Document title",
            "Release Notes",
        );
        replace_text(
            &mut h,
            A11yRole::MultilineTextInput,
            "Document content",
            "# Release notes\n- Shipped M10",
        );
        h.get_by_label("Save document").click();
        h.run();
        assert_eq!(h.state().documents().len(), 2);
        let saved = h
            .state()
            .documents()
            .iter()
            .find(|document| document.title == "Release Notes")
            .unwrap()
            .clone();
        assert_eq!(saved.content, "# Release notes\n- Shipped M10");
        h.get_by_label("Export document").click();
        h.run();
        let exported = dir.path().join("exports/Release_Notes.md");
        assert_eq!(
            std::fs::read_to_string(&exported).unwrap(),
            "# Release notes\n- Shipped M10"
        );
        h.get_by_label("Copy document").click();
        h.run();
        h.get_by_label("Close canvas").click();
        h.run();
        let store = Store::open(dir.path()).unwrap();
        assert_eq!(store.list_documents().unwrap().len(), 2);
    }

    #[test]
    fn automations_modal_creates_runs_toggles_and_persists() {
        let mock = MockServer::start(vec![MockReply::json(
            200,
            json!({"id": "resp_auto_ui", "status": "completed", "output": [{"type": "message", "content": [{"type": "output_text", "text": "Automation output"}]}]}),
        )]);
        let dir = TempDir::new().unwrap();
        let mut h = make_harness(dir.path(), &mock.base_url());
        h.run();
        h.get_by_label("Automate").click();
        h.run();
        let name = h.get_by_role_and_label(A11yRole::TextInput, "Automation name");
        name.focus();
        name.type_text("Daily brief");
        h.run();
        let prompt = h.get_by_role_and_label(A11yRole::MultilineTextInput, "Automation prompt");
        prompt.focus();
        prompt.type_text("Summarize the news.");
        h.run();
        replace_text(&mut h, A11yRole::TextInput, "Interval (minutes)", "15");
        h.get_by_label("Web search").click();
        h.run();
        h.get_by_label("Save automation").click();
        h.run();
        let automations = h.state().store().list_automations().unwrap();
        assert_eq!(automations.len(), 1);
        let id = automations[0].id.clone();
        assert_eq!(automations[0].name, "Daily brief");
        assert_eq!(automations[0].interval_minutes, 15);
        assert!(automations[0].web_search);
        assert!(automations[0].enabled);
        assert!(h.query_by_label("Every 15 min").is_some());
        h.get_by_label("Run now").click();
        h.run();
        run_until(&mut h, Duration::from_secs(5), |app| {
            app.automation_runs(&id)
                .iter()
                .any(|run| run.status == "completed")
        });
        let runs = h.state().automation_runs(&id).to_vec();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].result_text, "Automation output");
        assert!(h.query_by_label("Automation output").is_some());
        let requests = mock.requests();
        assert_eq!(requests.len(), 1);
        let body = requests[0].json();
        assert_eq!(body["background"], true);
        assert_eq!(
            body["input"][0]["content"][0]["text"],
            "Summarize the news."
        );
        assert!(
            body["tools"]
                .as_array()
                .unwrap()
                .iter()
                .any(|tool| tool["type"] == "web_search")
        );
        h.get_by_label("Disable automation").click();
        h.run();
        let disabled = h.state().store().list_automations().unwrap().remove(0);
        assert!(!disabled.enabled);
        assert!(disabled.next_run_at.is_none());
        h.get_by_label("Enable automation").click();
        h.run();
        assert!(h.state().store().list_automations().unwrap()[0].enabled);
        h.get_by_label("Close").click();
        h.run();
        drop(h);
        let store = Store::open(dir.path()).unwrap();
        assert_eq!(store.list_automations().unwrap().len(), 1);
        assert_eq!(
            store.list_automation_runs(&id).unwrap()[0].result_text,
            "Automation output"
        );
    }

    #[test]
    fn due_automation_runs_on_render_and_reschedules() {
        let mock = MockServer::start(vec![MockReply::json(
            200,
            json!({"id": "resp_auto_tick", "status": "completed", "output": [{"type": "message", "content": [{"type": "output_text", "text": "Tick result"}]}]}),
        )]);
        let dir = TempDir::new().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        let settings = Settings {
            provider: ProviderKind::OpenAi,
            model_id: "gpt-test-ui".to_string(),
            base_url: mock.base_url(),
            ..Settings::default()
        };
        store.save_settings(&settings).unwrap();
        config::save_stored_key(dir.path(), Some("sk-test-m10-key-123456")).unwrap();
        let automation = store
            .create_automation(Automation {
                name: "Due job".into(),
                prompt: "Run on schedule".into(),
                interval_minutes: 30,
                model_id: "gpt-test-ui".into(),
                ..Automation::default()
            })
            .unwrap();
        store
            .set_automation_next_run(
                &automation.id,
                Some(hearth::models::now_ms().saturating_sub(1_000)),
            )
            .unwrap();
        let id = automation.id.clone();
        let app = HearthApp::from_store(store, dir.path().to_path_buf())
            .unwrap()
            .with_manual_stream();
        let mut h = Harness::builder()
            .with_size([1240.0, 800.0])
            .with_max_steps(96)
            .build_ui_state(|ui, app: &mut HearthApp| app.render_ui(ui), app);
        run_until(&mut h, Duration::from_secs(5), |app| {
            app.automation_runs(&id)
                .iter()
                .any(|run| run.status == "completed")
        });
        assert_eq!(h.state().automation_runs(&id)[0].result_text, "Tick result");
        let stored = h.state().store().list_automations().unwrap();
        assert!(stored[0].next_run_at.unwrap() > hearth::models::now_ms());
        let body = mock.requests()[0].json();
        assert_eq!(body["background"], true);
        assert_eq!(body["input"][0]["content"][0]["text"], "Run on schedule");
    }
}

mod ui_m11_tests {
    use super::*;

    use egui::accesskit::Role as A11yRole;
    use egui::{Key, Modifiers};
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable as _;
    use hearth::app::HearthApp;
    use hearth::config;
    use hearth::desktop::DesktopEvent;
    use hearth::models::{BackgroundJob, Settings};
    use hearth::store::Store;
    use tempfile::TempDir;

    fn make_harness(dir: &std::path::Path, base_url: &str) -> Harness<'static, HearthApp> {
        let mut store = Store::open(dir).unwrap();
        let settings = Settings {
            provider: ProviderKind::OpenAi,
            model_id: "gpt-test-ui".to_string(),
            base_url: base_url.to_string(),
            ..Settings::default()
        };
        store.save_settings(&settings).unwrap();
        config::save_stored_key(dir, Some("sk-test-m11-key-123456")).unwrap();
        let app = HearthApp::from_store(store, dir.to_path_buf())
            .unwrap()
            .with_manual_stream();
        Harness::builder()
            .with_size([1240.0, 800.0])
            .with_max_steps(96)
            .build_ui_state(|ui, app: &mut HearthApp| app.render_ui(ui), app)
    }

    #[test]
    fn deep_links_open_surfaces_and_prefill_prompts() {
        let mock = MockServer::start(vec![]);
        let dir = TempDir::new().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        let conversation = store
            .create_conversation(Some("Existing chat"), None, "gpt-test-ui")
            .unwrap();
        let settings = Settings {
            provider: ProviderKind::OpenAi,
            model_id: "gpt-test-ui".to_string(),
            base_url: mock.base_url(),
            ..Settings::default()
        };
        store.save_settings(&settings).unwrap();
        config::save_stored_key(dir.path(), Some("sk-test-m11-key-123456")).unwrap();
        let app = HearthApp::from_store(store, dir.path().to_path_buf())
            .unwrap()
            .with_manual_stream();
        let mut h = Harness::builder()
            .with_size([1240.0, 800.0])
            .with_max_steps(96)
            .build_ui_state(|ui, app: &mut HearthApp| app.render_ui(ui), app);
        h.run();

        assert!(h.state_mut().handle_desktop_link_str("hearth://memory"));
        h.run();
        assert!(h.query_by_label("Use saved memories in chats").is_some());
        h.get_by_label("Close").click();
        h.run();
        assert!(h.query_by_label("Use saved memories in chats").is_none());

        assert!(
            h.state_mut()
                .handle_desktop_link_str("hearth://new?prompt=Deep%20link%20prompt")
        );
        h.run();
        assert_eq!(h.state().composer_text(), "Deep link prompt");

        assert!(
            h.state_mut()
                .handle_desktop_link_str(&format!("hearth://chat/{}", conversation.id))
        );
        h.run();
        assert_eq!(
            h.state()
                .current_conversation()
                .map(|conv| conv.id.as_str()),
            Some(conversation.id.as_str())
        );

        assert!(h.state_mut().handle_desktop_link_str("hearth://canvas"));
        h.run();
        assert!(h.query_by_label("Close canvas").is_some());
        h.get_by_label("Close canvas").click();
        h.run();
        assert!(h.query_by_label("Close canvas").is_none());

        assert!(
            h.state_mut()
                .handle_desktop_link_str("hearth://automations")
        );
        h.run();
        assert!(h.query_by_label("Save automation").is_some());
        h.get_by_label("Close").click();
        h.run();

        assert!(h.state_mut().handle_desktop_link_str("hearth://palette"));
        h.run();
        assert!(h.query_by_label("Command palette").is_some());
        h.key_press_modifiers(Modifiers::NONE, Key::Escape);
        h.run();
        assert!(h.query_by_label("Command palette").is_none());

        assert!(!h.state_mut().handle_desktop_link_str("hearth://unknown"));
        assert!(
            h.state()
                .error_banner()
                .is_some_and(|error| error.contains("Unrecognized Hearth link"))
        );
    }

    #[test]
    fn command_palette_filters_runs_commands_and_prompt_starters() {
        let mock = MockServer::start(vec![]);
        let dir = TempDir::new().unwrap();
        let mut h = make_harness(dir.path(), &mock.base_url());
        h.run();
        h.get_by_label("Commands").click();
        h.run();
        assert!(h.query_by_label("Command palette").is_some());
        let field = h.get_by_role_and_label(A11yRole::TextInput, "Search commands and prompts");
        field.focus();
        field.type_text("saved memories");
        h.run();
        assert!(h.query_by_label("Manage saved memories").is_some());
        assert!(h.query_by_label("Custom presets").is_none());
        h.key_press_modifiers(Modifiers::NONE, Key::Enter);
        h.run();
        assert!(h.query_by_label("Use saved memories in chats").is_some());
        h.get_by_label("Close").click();
        h.run();

        h.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::P);
        h.run();
        assert!(h.query_by_label("Command palette").is_some());
        let field = h.get_by_role_and_label(A11yRole::TextInput, "Search commands and prompts");
        field.focus();
        field.type_text("prompt starter");
        h.run();
        h.key_press_modifiers(Modifiers::NONE, Key::ArrowDown);
        h.run();
        h.key_press_modifiers(Modifiers::NONE, Key::Enter);
        h.run();
        assert!(h.state().composer_text().contains("tricky concept"));
        assert!(h.query_by_label("Command palette").is_none());

        h.get_by_label("Commands").click();
        h.run();
        let field = h.get_by_role_and_label(A11yRole::TextInput, "Search commands and prompts");
        field.focus();
        field.type_text("zzzz-nothing");
        h.run();
        assert!(
            h.query_by_label("No matching commands or prompts")
                .is_some()
        );
        h.key_press_modifiers(Modifiers::NONE, Key::Escape);
        h.run();
        assert!(h.query_by_label("Command palette").is_none());
    }

    #[test]
    fn prompt_starter_on_empty_state_fills_composer() {
        let mock = MockServer::start(vec![]);
        let dir = TempDir::new().unwrap();
        let mut h = make_harness(dir.path(), &mock.base_url());
        h.run();
        assert!(h.query_by_label("Try a starter").is_some());
        h.get_by_label("Draft an email").click();
        h.run();
        assert!(
            h.state()
                .composer_text()
                .starts_with("Draft a concise, friendly email")
        );
        assert!(h.state().active_path().is_empty());
    }

    #[test]
    fn desktop_events_open_palette_and_temporary_chat() {
        let mock = MockServer::start(vec![]);
        let dir = TempDir::new().unwrap();
        let mut h = make_harness(dir.path(), &mock.base_url());
        h.run();
        h.state_mut()
            .handle_desktop_event(DesktopEvent::GlobalShortcut);
        h.run();
        assert!(h.query_by_label("Command palette").is_some());
        h.key_press_modifiers(Modifiers::NONE, Key::Escape);
        h.run();
        h.state_mut()
            .handle_desktop_event(DesktopEvent::TemporaryChat);
        h.run();
        assert!(h.state().is_temporary_chat());
        assert!(h.query_by_label("Temporary").is_some());
        h.state_mut().handle_desktop_event(DesktopEvent::NewChat);
        h.run();
        assert!(!h.state().is_temporary_chat());
        assert!(h.query_by_label("What shall we explore?").is_some());
    }

    #[test]
    fn missing_key_marks_active_job_error_without_polling() {
        let mock = MockServer::start(vec![]);
        let dir = TempDir::new().unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        let settings = Settings {
            provider: ProviderKind::OpenAi,
            model_id: "gpt-test-ui".to_string(),
            base_url: mock.base_url(),
            ..Settings::default()
        };
        store.save_settings(&settings).unwrap();
        let now = hearth::models::now_ms();
        store
            .save_background_job(&BackgroundJob {
                id: "job-waiting".into(),
                response_id: Some("resp_wait".into()),
                conversation_id: None,
                title: "Waiting job".into(),
                prompt: "Wait".into(),
                model: "gpt-test-ui".into(),
                status: "in_progress".into(),
                result_text: String::new(),
                error: None,
                created_at: now,
                updated_at: now,
            })
            .unwrap();
        let app = HearthApp::from_store(store, dir.path().to_path_buf())
            .unwrap()
            .with_manual_stream();
        let mut h = Harness::builder()
            .with_size([1240.0, 800.0])
            .with_max_steps(64)
            .build_ui_state(|ui, app: &mut HearthApp| app.render_ui(ui), app);
        h.run();
        let job = &h.state().jobs()[0];
        assert_eq!(job.status, "in_progress");
        assert!(
            job.error
                .as_deref()
                .is_some_and(|error| error.contains("No OpenAI API key configured"))
        );
        assert!(mock.requests().is_empty());
    }
}
