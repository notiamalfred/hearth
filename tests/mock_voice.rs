//! Mock-server and protocol tests for voice features (TTS, STT, Realtime WebSocket).

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use base64::Engine as _;
use hearth::audio::{decode_wav_to_mono, encode_wav_mono, f32_to_pcm16_le};
use hearth::providers::realtime::{RealtimeCommand, RealtimeConfig, RealtimeEvent};
use hearth::providers::{GenerationHandle, realtime};
use hearth::voice;
use serde_json::{Value, json};

#[derive(Clone)]
struct Reply {
    status: u16,
    content_type: String,
    body: Vec<u8>,
    delay: Duration,
}

impl Reply {
    fn json(status: u16, body: Value) -> Self {
        Self {
            status,
            content_type: "application/json".into(),
            body: body.to_string().into_bytes(),
            delay: Duration::ZERO,
        }
    }

    fn bytes(status: u16, content_type: &str, body: Vec<u8>) -> Self {
        Self {
            status,
            content_type: content_type.into(),
            body,
            delay: Duration::ZERO,
        }
    }

    fn delayed(mut self, delay: Duration) -> Self {
        self.delay = delay;
        self
    }
}

#[derive(Debug, Clone)]
struct Recorded {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Recorded {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }

    fn json(&self) -> Value {
        serde_json::from_slice(&self.body).expect("valid JSON request body")
    }
}

struct MockHttp {
    addr: std::net::SocketAddr,
    requests: Arc<Mutex<Vec<Recorded>>>,
}

impl MockHttp {
    fn start(replies: Vec<Reply>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let queue = Arc::new(Mutex::new(VecDeque::from(replies)));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let q2 = Arc::clone(&queue);
        let r2 = Arc::clone(&requests);
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let reply = q2
                    .lock()
                    .ok()
                    .and_then(|mut q| q.pop_front())
                    .unwrap_or_else(|| Reply::json(500, json!({"error":{"message":"no reply"}})));
                if let Some(recorded) = read_request(&stream)
                    && let Ok(mut list) = r2.lock()
                {
                    list.push(recorded);
                }
                if !reply.delay.is_zero() {
                    thread::sleep(reply.delay);
                }
                let reason = match reply.status {
                    200 => "OK",
                    401 => "Unauthorized",
                    429 => "Too Many Requests",
                    _ => "Status",
                };
                let head = format!(
                    "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    reply.status,
                    reason,
                    reply.content_type,
                    reply.body.len()
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&reply.body);
                let _ = stream.flush();
            }
        });
        Self { addr, requests }
    }

    fn base_url(&self) -> String {
        format!("http://{}/v1", self.addr)
    }

    fn requests(&self) -> Vec<Recorded> {
        self.requests.lock().unwrap().clone()
    }
}

fn read_request(stream: &std::net::TcpStream) -> Option<Recorded> {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    let mut parts = line.split_whitespace();
    let method = parts.next()?.to_string();
    let path = parts.next()?.to_string();
    let mut headers = Vec::new();
    loop {
        let mut header = String::new();
        reader.read_line(&mut header).ok()?;
        let trimmed = header.trim_end_matches(['\r', '\n']);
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
    Some(Recorded {
        method,
        path,
        headers,
        body,
    })
}

fn fixture_wav() -> Vec<u8> {
    let samples: Vec<f32> = (0..800)
        .map(|i| (i as f32 / 800.0 * std::f32::consts::TAU).sin() * 0.25)
        .collect();
    encode_wav_mono(&samples, 16_000).unwrap()
}

#[test]
fn speech_request_shape_and_chunked_combination() {
    let wav = fixture_wav();
    let mock = MockHttp::start(vec![
        Reply::bytes(200, "audio/wav", wav.clone()),
        Reply::bytes(200, "audio/wav", wav.clone()),
    ]);
    let long_text = format!("{} {}", "harbor".repeat(600), "lantern".repeat(200));
    let (tx, rx) = mpsc::channel();
    let _handle: GenerationHandle = voice::spawn_speech(
        mock.base_url(),
        Some("sk-test-tts-key-123456".into()),
        "gpt-4o-mini-tts".into(),
        "coral".into(),
        long_text.clone(),
        tx,
    );
    let result = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("speech result")
        .expect("speech should succeed");
    let (samples, rate) = decode_wav_to_mono(&result).unwrap();
    assert_eq!(rate, 16_000);
    assert_eq!(samples.len(), 1600, "two chunks should be combined");
    let requests = mock.requests();
    assert_eq!(requests.len(), 2);
    for request in &requests {
        assert_eq!(request.method, "POST");
        assert_eq!(request.path, "/v1/audio/speech");
        assert_eq!(
            request.header("authorization"),
            Some("Bearer sk-test-tts-key-123456")
        );
        let body = request.json();
        assert_eq!(body["model"], "gpt-4o-mini-tts");
        assert_eq!(body["voice"], "coral");
        assert_eq!(body["response_format"], "wav");
        assert!(body["input"].as_str().unwrap().len() <= 3800);
    }
    let combined_input: String = requests
        .iter()
        .map(|r| r.json()["input"].as_str().unwrap().to_string())
        .collect::<Vec<_>>()
        .join(" ");
    assert!(combined_input.contains("harbor") && combined_input.contains("lantern"));
}

#[test]
fn speech_errors_are_redacted_and_missing_key_fails_cleanly() {
    let key = "sk-test-tts-bad-key-123456";
    let mock = MockHttp::start(vec![Reply::json(
        401,
        json!({"error": {"message": format!("bad key {key}")}}),
    )]);
    let (tx, rx) = mpsc::channel();
    let _handle = voice::spawn_speech(
        mock.base_url(),
        Some(key.into()),
        "gpt-4o-mini-tts".into(),
        "coral".into(),
        "hello".into(),
        tx,
    );
    let error = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("speech result")
        .expect_err("401 should fail");
    assert!(error.contains("401"), "{error}");
    assert!(error.contains("Invalid API key"), "{error}");
    assert!(!error.contains("sk-"), "{error}");

    let (tx, rx) = mpsc::channel();
    let _handle = voice::spawn_speech(
        mock.base_url(),
        None,
        "gpt-4o-mini-tts".into(),
        "coral".into(),
        "hello".into(),
        tx,
    );
    let error = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("speech result")
        .expect_err("missing key should fail");
    assert!(error.contains("No OpenAI API key"), "{error}");

    // Empty text fails before any network request.
    let (tx, rx) = mpsc::channel();
    let _handle = voice::spawn_speech(
        mock.base_url(),
        Some("sk-test-key-123456".into()),
        "gpt-4o-mini-tts".into(),
        "coral".into(),
        "   ".into(),
        tx,
    );
    let error = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("speech result")
        .expect_err("empty text should fail");
    assert!(error.contains("no text"), "{error}");
    assert_eq!(mock.requests().len(), 1);
}

#[test]
fn speech_cancel_stops_slow_request() {
    let mock = MockHttp::start(vec![
        Reply::bytes(200, "audio/wav", fixture_wav()).delayed(Duration::from_secs(2)),
    ]);
    let (tx, rx) = mpsc::channel();
    let mut handle = voice::spawn_speech(
        mock.base_url(),
        Some("sk-test-cancel-key-123456".into()),
        "gpt-4o-mini-tts".into(),
        "coral".into(),
        "slow".into(),
        tx,
    );
    thread::sleep(Duration::from_millis(80));
    let started = Instant::now();
    handle.cancel();
    let outcome = rx.recv_timeout(Duration::from_millis(700));
    assert!(
        matches!(outcome, Err(RecvTimeoutError::Disconnected)),
        "{outcome:?}"
    );
    assert!(started.elapsed() < Duration::from_millis(700));
}

#[test]
fn transcription_multipart_request_and_error_mapping() {
    let wav = fixture_wav();
    let mock = MockHttp::start(vec![Reply::json(
        200,
        json!({"text": "  hello dictated  "}),
    )]);
    let (tx, rx) = mpsc::channel();
    let _handle = voice::spawn_transcription(
        mock.base_url(),
        Some("sk-test-stt-key-123456".into()),
        "gpt-4o-transcribe".into(),
        wav.clone(),
        "dictation.wav".into(),
        tx,
    );
    let text = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("transcription result")
        .expect("transcription should succeed");
    assert_eq!(text, "hello dictated");
    let requests = mock.requests();
    assert_eq!(requests.len(), 1);
    let request = &requests[0];
    assert_eq!(request.method, "POST");
    assert_eq!(request.path, "/v1/audio/transcriptions");
    assert_eq!(
        request.header("authorization"),
        Some("Bearer sk-test-stt-key-123456")
    );
    let content_type = request.header("content-type").unwrap();
    assert!(content_type.starts_with("multipart/form-data; boundary="));
    let body = request.body.clone();
    let text_body = String::from_utf8_lossy(&body[..body.len().min(2048)]).into_owned();
    assert!(text_body.contains("name=\"file\""), "{text_body}");
    assert!(text_body.contains("filename=\"dictation.wav\""));
    assert!(text_body.contains("name=\"model\""));
    assert!(text_body.contains("gpt-4o-transcribe"));
    assert!(
        body.windows(4).any(|window| window == b"RIFF"),
        "upload should contain WAV bytes"
    );

    let mock = MockHttp::start(vec![Reply::json(
        429,
        json!({"error": {"message": "rate limited sk-test-stt-key-123456"}}),
    )]);
    let (tx, rx) = mpsc::channel();
    let _handle = voice::spawn_transcription(
        mock.base_url(),
        Some("sk-test-stt-key-123456".into()),
        "gpt-4o-transcribe".into(),
        wav,
        "dictation.wav".into(),
        tx,
    );
    let error = rx
        .recv_timeout(Duration::from_secs(5))
        .expect("transcription result")
        .expect_err("429 should fail");
    assert!(error.contains("429"), "{error}");
    assert!(error.contains("Rate limit"), "{error}");
    assert!(!error.contains("sk-"), "{error}");
}

#[test]
fn realtime_protocol_against_mock_websocket() {
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::Message;
    use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let auth_seen: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let server_auth = Arc::clone(&auth_seen);
    let (server_done_tx, server_done_rx) = mpsc::channel::<Result<(), String>>();
    thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let outcome: Result<(), String> = runtime.block_on(async move {
            let listener = tokio::net::TcpListener::from_std(listener)
                .map_err(|err| format!("listener: {err}"))?;
            let (stream, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
                .await
                .map_err(|_| "accept timeout".to_string())?
                .map_err(|err| format!("accept: {err}"))?;
            let ws = tokio_tungstenite::accept_hdr_async(
                stream,
                |request: &Request, response: Response| {
                    if let Some(value) = request.headers().get("authorization") {
                        *server_auth.lock().unwrap() = value.to_str().ok().map(str::to_string);
                    }
                    Ok(response)
                },
            )
            .await
            .map_err(|err| format!("ws handshake: {err}"))?;
            let (mut write, mut read) = ws.split();
            let first = tokio::time::timeout(Duration::from_secs(5), read.next())
                .await
                .map_err(|_| "session.update timeout".to_string())?
                .ok_or_else(|| "connection closed before session.update".to_string())?
                .map_err(|err| format!("read session.update: {err}"))?;
            let Message::Text(text) = first else {
                return Err("expected text session.update".into());
            };
            let update: Value = serde_json::from_str(&text).map_err(|err| err.to_string())?;
            if update["type"] != "session.update" {
                return Err(format!("unexpected first message: {update}"));
            }
            let session = &update["session"];
            if session["modalities"] != json!(["audio", "text"]) {
                return Err(format!("unexpected modalities: {session}"));
            }
            if session["voice"] != "alloy"
                || session["input_audio_format"] != "pcm16"
                || session["output_audio_format"] != "pcm16"
                || session["input_audio_transcription"]["model"] != "gpt-4o-transcribe"
                || session["turn_detection"]["type"] != "server_vad"
                || session["instructions"] != "Be brief"
            {
                return Err(format!("unexpected session config: {session}"));
            }
            write
                .send(Message::text(
                    json!({"type": "session.updated", "session": {"id": "sess_1"}}).to_string(),
                ))
                .await
                .map_err(|err| err.to_string())?;
            let pcm = f32_to_pcm16_le(&[0.5, -0.25]);
            let audio_b64 = base64::engine::general_purpose::STANDARD.encode(&pcm);
            write
                .send(Message::text(
                    json!({"type": "response.output_audio.delta", "delta": audio_b64}).to_string(),
                ))
                .await
                .map_err(|err| err.to_string())?;
            write
                .send(Message::text(
                    json!({"type": "response.output_audio_transcript.delta", "delta": "Hello "})
                        .to_string(),
                ))
                .await
                .map_err(|err| err.to_string())?;
            write
                .send(Message::text(
                    json!({"type": "response.output_audio_transcript.delta", "delta": "back"})
                        .to_string(),
                ))
                .await
                .map_err(|err| err.to_string())?;
            write
                .send(Message::text(
                    json!({"type": "conversation.item.input_audio_transcription.completed", "transcript": "hi there"}).to_string(),
                ))
                .await
                .map_err(|err| err.to_string())?;
            // Expect the client's audio append command.
            let append = tokio::time::timeout(Duration::from_secs(5), read.next())
                .await
                .map_err(|_| "append timeout".to_string())?
                .ok_or_else(|| "closed before append".to_string())?
                .map_err(|err| err.to_string())?;
            let Message::Text(text) = append else {
                return Err("expected text append".into());
            };
            let append: Value = serde_json::from_str(&text).map_err(|err| err.to_string())?;
            if append["type"] != "input_audio_buffer.append"
                || base64::engine::general_purpose::STANDARD
                    .decode(append["audio"].as_str().unwrap_or_default())
                    .map_err(|err| err.to_string())?
                    != vec![1u8, 2, 3, 4]
            {
                return Err(format!("unexpected append payload: {append}"));
            }
            // Expect response.cancel after Interrupt.
            let cancel = tokio::time::timeout(Duration::from_secs(5), read.next())
                .await
                .map_err(|_| "cancel timeout".to_string())?
                .ok_or_else(|| "closed before cancel".to_string())?
                .map_err(|err| err.to_string())?;
            let Message::Text(text) = cancel else {
                return Err("expected text cancel".into());
            };
            let cancel: Value = serde_json::from_str(&text).map_err(|err| err.to_string())?;
            if cancel["type"] != "response.cancel" {
                return Err(format!("unexpected cancel payload: {cancel}"));
            }
            write
                .send(Message::text(
                    json!({"type": "error", "error": {"message": "boom sk-test-realtime-key-123456"}})
                        .to_string(),
                ))
                .await
                .map_err(|err| err.to_string())?;
            // Let the client read the error then close connection.
            tokio::time::sleep(Duration::from_millis(120)).await;
            let _ = write.send(Message::Close(None)).await;
            Ok(())
        });
        let _ = server_done_tx.send(outcome);
    });

    let session = realtime::spawn(RealtimeConfig {
        base_url: format!("http://{addr}/v1"),
        api_key: "sk-test-realtime-key-123456".into(),
        model: "gpt-realtime".into(),
        voice: "alloy".into(),
        transcription_model: "gpt-4o-transcribe".into(),
        instructions: "Be brief".into(),
        enable_audio: false,
    });
    let mut events = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut sent_append = false;
    let mut sent_interrupt = false;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            panic!("realtime events timed out: {events:?}");
        }
        match session
            .events
            .recv_timeout(remaining.min(Duration::from_millis(150)))
        {
            Ok(event) => {
                if matches!(event, RealtimeEvent::Status(ref status) if status == "Listening")
                    && !sent_append
                {
                    session
                        .commands
                        .send(RealtimeCommand::AppendAudio(vec![1, 2, 3, 4]))
                        .unwrap();
                    sent_append = true;
                    thread::sleep(Duration::from_millis(60));
                    session.commands.send(RealtimeCommand::Interrupt).unwrap();
                    sent_interrupt = true;
                }
                let closed = matches!(event, RealtimeEvent::Closed);
                events.push(event);
                if closed {
                    break;
                }
            }
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
    assert_eq!(
        *auth_seen.lock().unwrap(),
        Some("Bearer sk-test-realtime-key-123456".to_string())
    );
    assert!(sent_append && sent_interrupt);
    let pcm = f32_to_pcm16_le(&[0.5, -0.25]);
    assert!(
        events
            .iter()
            .any(|event| matches!(event, RealtimeEvent::OutputAudio(bytes) if bytes == &pcm))
    );
    let transcript: String = events
        .iter()
        .filter_map(|event| match event {
            RealtimeEvent::OutputTranscriptDelta(delta) => Some(delta.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(transcript, "Hello back");
    assert!(events.iter().any(|event| matches!(
        event,
        RealtimeEvent::InputTranscript(text) if text == "hi there"
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        RealtimeEvent::Error(message)
            if message.contains("boom") && !message.contains("sk-")
    )));
    let server_result = server_done_rx
        .recv_timeout(Duration::from_secs(5))
        .expect("server result");
    assert!(
        server_result.is_ok(),
        "mock server failed: {server_result:?}"
    );
}

mod ui_voice_tests {
    use super::*;

    use egui::accesskit::Role as A11yRole;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable as _;
    use hearth::app::HearthApp;
    use hearth::config;
    use hearth::models::{MessageStatus, Settings};
    use hearth::providers::ProviderKind;
    use hearth::store::Store;
    use tempfile::TempDir;

    fn make_harness(
        dir: &std::path::Path,
        provider: ProviderKind,
        base_url: &str,
        realtime_enabled: bool,
    ) -> Harness<'static, HearthApp> {
        let mut store = Store::open(dir).unwrap();
        let settings = Settings {
            provider,
            model_id: if provider == ProviderKind::Stub {
                "balanced".to_string()
            } else {
                "gpt-test-ui".to_string()
            },
            base_url: base_url.to_string(),
            realtime_enabled,
            tts_model: "gpt-4o-mini-tts".to_string(),
            tts_voice: "coral".to_string(),
            stt_model: "gpt-4o-transcribe".to_string(),
            realtime_model: "gpt-realtime".to_string(),
            realtime_voice: "alloy".to_string(),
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

    fn send_stub(h: &mut Harness<'_, HearthApp>, text: &str) {
        let composer = h.get_by_role(A11yRole::MultilineTextInput);
        composer.focus();
        composer.type_text(text);
        h.run();
        h.get_by_label("Send").click();
        h.run();
        h.state_mut().tick_stream(u64::MAX);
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
                    "condition not reached; error banner: {:?}",
                    h.state().error_banner()
                );
            }
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn voice_controls_settings_toggle_and_modal() {
        let dir = TempDir::new().unwrap();
        let mut h = make_harness(
            dir.path(),
            ProviderKind::Stub,
            "http://127.0.0.1:9/v1",
            false,
        );
        h.run();
        send_stub(&mut h, "Hello voice controls");
        assert_eq!(h.state().active_path()[1].status, MessageStatus::Complete);
        assert!(h.query_by_label("Read aloud").is_some());
        assert!(h.query_by_label("Dictate").is_some());
        assert!(h.query_by_label("Voice mode").is_none());

        // Enable realtime in the settings modal through the UI.
        h.get_by_label("Settings").click();
        h.run();
        h.get_by_label("Voice & audio").click();
        h.run();
        assert!(
            h.query_by_label("Enable Realtime voice mode (experimental)")
                .is_some()
        );
        assert!(h.query_by_label("Read-aloud voice").is_some());
        h.get_by_label("Enable Realtime voice mode (experimental)")
            .click();
        h.run();
        assert!(h.state().settings().realtime_enabled);
        h.get_by_label("Done").click();
        h.run();
        let stored = Store::open(dir.path()).unwrap().load_settings().unwrap();
        assert!(stored.realtime_enabled);
        assert_eq!(stored.tts_voice, "coral");
        assert_eq!(stored.realtime_voice, "alloy");

        // Voice mode button opens the modal; Close returns.
        h.get_by_label("Voice mode").click();
        h.run();
        assert!(h.query_by_label("Start voice session").is_some());
        assert!(h.query_by_label("Status: Not connected").is_some());
        h.get_by_label("Close").click();
        h.run();
        assert!(h.query_by_label("Start voice session").is_none());
    }

    #[test]
    fn read_aloud_without_key_or_with_corrupt_audio_reports_errors() {
        let dir = TempDir::new().unwrap();
        let mut h = make_harness(
            dir.path(),
            ProviderKind::Stub,
            "http://127.0.0.1:9/v1",
            false,
        );
        h.run();
        send_stub(&mut h, "Read me aloud");
        if config::env_api_key().is_none() {
            h.get_by_label("Read aloud").click();
            h.run();
            assert!(
                h.state()
                    .error_banner()
                    .is_some_and(|message| message.contains("No OpenAI API key")),
                "{:?}",
                h.state().error_banner()
            );
        }
        drop(h);

        // With a key and a mock TTS endpoint returning corrupt audio, the worker runs
        // and surfaces a decode error without touching audio devices.
        let mock = MockHttp::start(vec![Reply::bytes(200, "audio/wav", b"not-a-wav".to_vec())]);
        let dir = TempDir::new().unwrap();
        config::save_stored_key(dir.path(), Some("sk-test-tts-ui-key-123456")).unwrap();
        let mut store = Store::open(dir.path()).unwrap();
        let settings = Settings {
            provider: ProviderKind::OpenAi,
            model_id: "gpt-test-ui".to_string(),
            base_url: mock.base_url(),
            tts_model: "gpt-4o-mini-tts".to_string(),
            tts_voice: "coral".to_string(),
            ..Settings::default()
        };
        store.save_settings(&settings).unwrap();
        let conversation = store
            .create_conversation(Some("Voice test"), None, "gpt-test-ui")
            .unwrap();
        let assistant = store
            .create_message(
                &conversation.id,
                None,
                hearth::models::Role::Assistant,
                "Hello **world**",
                MessageStatus::Complete,
                Some("gpt-test-ui"),
                0,
            )
            .unwrap();
        store
            .set_active_leaf(&conversation.id, Some(&assistant.id))
            .unwrap();
        let mut app = HearthApp::from_store(store, dir.path().to_path_buf())
            .unwrap()
            .with_manual_stream();
        app.open_conversation(&conversation.id);
        app.start_speech(&assistant.id, "Hello **world**");
        let mut h = Harness::builder()
            .with_size([1240.0, 800.0])
            .with_max_steps(64)
            .build_ui_state(|ui, app: &mut HearthApp| app.render_ui(ui), app);
        run_until(&mut h, Duration::from_secs(5), |app| {
            app.error_banner()
                .is_some_and(|message| message.contains("Read aloud failed"))
        });
        let requests = mock.requests();
        assert!(
            requests
                .iter()
                .any(|request| request.path == "/v1/audio/speech"),
            "expected TTS request, got {requests:?}"
        );
        assert_eq!(requests[0].json()["input"], "Hello world");
        assert_eq!(requests[0].json()["voice"], "coral");
    }
}
