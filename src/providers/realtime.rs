//! Realtime voice session over WebSocket (OpenAI Realtime API).

use std::sync::mpsc::Sender;
use std::time::Duration;

use base64::Engine as _;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::sync::{mpsc::UnboundedSender, oneshot};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;

use crate::audio::{
    AudioPlayback, AudioRecorder, TTS_OUTPUT_RATE, f32_to_pcm16_le, pcm16_le_to_f32,
};
use crate::config::{normalize_base_url, redact_secrets};
use crate::providers::GenerationHandle;

pub const DEFAULT_REALTIME_MODEL: &str = "gpt-realtime";
pub const DEFAULT_REALTIME_VOICE: &str = "coral";

#[derive(Debug, Clone)]
pub struct RealtimeConfig {
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    pub voice: String,
    pub transcription_model: String,
    pub instructions: String,
    /// When false, no local audio devices are opened (protocol tests/headless use).
    pub enable_audio: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RealtimeCommand {
    AppendAudio(Vec<u8>),
    Interrupt,
    Stop,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RealtimeEvent {
    Status(String),
    OutputAudio(Vec<u8>),
    OutputTranscriptDelta(String),
    InputTranscript(String),
    Error(String),
    Closed,
}

pub struct RealtimeSession {
    pub commands: UnboundedSender<RealtimeCommand>,
    pub events: std::sync::mpsc::Receiver<RealtimeEvent>,
    pub handle: GenerationHandle,
}

fn percent_encode(input: &str) -> String {
    let mut out = String::new();
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Derive the Realtime WebSocket URL from the configured API base URL.
pub fn realtime_url(base_url: &str, model: &str) -> Result<String, String> {
    let base = normalize_base_url(base_url)?;
    let ws_base = if let Some(rest) = base.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = base.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        return Err("Unsupported API base URL scheme for Realtime".into());
    };
    Ok(format!(
        "{ws_base}/realtime?model={}",
        percent_encode(model.trim())
    ))
}

pub fn spawn(config: RealtimeConfig) -> RealtimeSession {
    let (commands_tx, commands_rx) = tokio::sync::mpsc::unbounded_channel();
    let (cancel_tx, cancel_rx) = oneshot::channel::<()>();
    let (events_tx, events_rx) = std::sync::mpsc::channel();
    let spawn_error_tx = events_tx.clone();
    match std::thread::Builder::new()
        .name("hearth-realtime".into())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(runtime) => runtime,
                Err(err) => {
                    let _ = events_tx.send(RealtimeEvent::Error(format!(
                        "Could not start network runtime: {err}"
                    )));
                    let _ = events_tx.send(RealtimeEvent::Closed);
                    return;
                }
            };
            runtime.block_on(run_session(config, commands_rx, cancel_rx, events_tx));
        }) {
        Ok(_) => {}
        Err(err) => {
            let _ = spawn_error_tx.send(RealtimeEvent::Error(format!(
                "Could not start Realtime worker: {err}"
            )));
            let _ = spawn_error_tx.send(RealtimeEvent::Closed);
        }
    }
    RealtimeSession {
        commands: commands_tx,
        events: events_rx,
        handle: GenerationHandle::new(cancel_tx),
    }
}

async fn run_session(
    config: RealtimeConfig,
    mut commands_rx: tokio::sync::mpsc::UnboundedReceiver<RealtimeCommand>,
    mut cancel_rx: oneshot::Receiver<()>,
    events_tx: Sender<RealtimeEvent>,
) {
    let send_event = |event: RealtimeEvent| {
        let _ = events_tx.send(event);
    };
    let url = match realtime_url(&config.base_url, &config.model) {
        Ok(url) => url,
        Err(err) => {
            send_event(RealtimeEvent::Error(err));
            send_event(RealtimeEvent::Closed);
            return;
        }
    };
    let mut request = match url.into_client_request() {
        Ok(request) => request,
        Err(err) => {
            send_event(RealtimeEvent::Error(format!("Invalid Realtime URL: {err}")));
            send_event(RealtimeEvent::Closed);
            return;
        }
    };
    match format!("Bearer {}", config.api_key).parse() {
        Ok(value) => {
            request.headers_mut().insert("Authorization", value);
        }
        Err(_) => {
            send_event(RealtimeEvent::Error(
                "API key contains invalid characters".into(),
            ));
            send_event(RealtimeEvent::Closed);
            return;
        }
    }
    send_event(RealtimeEvent::Status("Connecting…".into()));
    let connect_result = tokio::select! {
        _ = &mut cancel_rx => {
            send_event(RealtimeEvent::Closed);
            return;
        }
        result = tokio_tungstenite::connect_async(request) => result,
    };
    let (ws, _response) = match connect_result {
        Ok(pair) => pair,
        Err(err) => {
            send_event(RealtimeEvent::Error(format!(
                "Could not connect to the Realtime API: {}",
                redact_secrets(&err.to_string(), Some(&config.api_key))
            )));
            send_event(RealtimeEvent::Closed);
            return;
        }
    };
    let (mut write, mut read) = ws.split();

    let mut playback: Option<AudioPlayback> = None;
    let mut recorder: Option<AudioRecorder> = None;
    if config.enable_audio {
        match AudioPlayback::streaming() {
            Ok(device) => playback = Some(device),
            Err(err) => {
                send_event(RealtimeEvent::Error(err));
                send_event(RealtimeEvent::Closed);
                return;
            }
        }
        match AudioRecorder::start(TTS_OUTPUT_RATE, true) {
            Ok(device) => recorder = Some(device),
            Err(err) => {
                send_event(RealtimeEvent::Error(err));
                send_event(RealtimeEvent::Closed);
                return;
            }
        }
    }

    let session_update = json!({
        "type": "session.update",
        "session": {
            "modalities": ["audio", "text"],
            "instructions": config.instructions,
            "voice": config.voice,
            "input_audio_format": "pcm16",
            "output_audio_format": "pcm16",
            "input_audio_transcription": {"model": config.transcription_model},
            "turn_detection": {"type": "server_vad"},
        }
    });
    if let Err(err) = write.send(Message::text(session_update.to_string())).await {
        send_event(RealtimeEvent::Error(format!(
            "Could not configure Realtime session: {err}"
        )));
        send_event(RealtimeEvent::Closed);
        return;
    }
    send_event(RealtimeEvent::Status("Listening".into()));

    let mut assistant_speaking = false;
    let mut ticker = tokio::time::interval(Duration::from_millis(80));
    ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    loop {
        tokio::select! {
            _ = &mut cancel_rx => break,
            command = commands_rx.recv() => {
                let Some(command) = command else { break };
                match command {
                    RealtimeCommand::AppendAudio(bytes) => {
                        let audio = base64::engine::general_purpose::STANDARD.encode(bytes);
                        let payload = json!({"type": "input_audio_buffer.append", "audio": audio});
                        if let Err(err) = write.send(Message::text(payload.to_string())).await {
                            let _ = events_tx.send(RealtimeEvent::Error(format!(
                                "Realtime audio send failed: {}",
                                redact_secrets(&err.to_string(), Some(&config.api_key))
                            )));
                            break;
                        }
                    }
                    RealtimeCommand::Interrupt => {
                        if let Err(err) = write
                            .send(Message::text(
                                json!({"type": "response.cancel"}).to_string(),
                            ))
                            .await
                        {
                            let _ = events_tx.send(RealtimeEvent::Error(format!(
                                "Could not interrupt Realtime response: {}",
                                redact_secrets(&err.to_string(), Some(&config.api_key))
                            )));
                            break;
                        }
                        if let Some(device) = &playback {
                            device.clear();
                        }
                        assistant_speaking = false;
                        send_event(RealtimeEvent::Status("Interrupted".into()));
                    }
                    RealtimeCommand::Stop => break,
                }
            }
            incoming = read.next() => {
                match incoming {
                    Some(Ok(Message::Text(text))) => {
                        handle_server_message(
                            &text,
                            &events_tx,
                            playback.as_ref(),
                            &mut assistant_speaking,
                            &config.api_key,
                        );
                    }
                    Some(Ok(Message::Ping(payload))) => {
                        let _ = write.send(Message::Pong(payload)).await;
                    }
                    Some(Ok(Message::Close(_))) | None => {
                        break;
                    }
                    Some(Ok(_)) => {}
                    Some(Err(err)) => {
                        let _ = events_tx.send(RealtimeEvent::Error(format!(
                            "Realtime connection error: {}",
                            redact_secrets(&err.to_string(), Some(&config.api_key))
                        )));
                        break;
                    }
                }
            }
            _ = ticker.tick(), if recorder.is_some() => {
                let samples = recorder
                    .as_ref()
                    .map(|device| device.drain_samples())
                    .unwrap_or_default();
                if !samples.is_empty() {
                    let rms = (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt();
                    if assistant_speaking && rms > 0.06 {
                        if let Err(err) = write
                            .send(Message::text(
                                json!({"type": "response.cancel"}).to_string(),
                            ))
                            .await
                        {
                            let _ = events_tx.send(RealtimeEvent::Error(format!(
                                "Could not interrupt Realtime response: {}",
                                redact_secrets(&err.to_string(), Some(&config.api_key))
                            )));
                            break;
                        }
                        if let Some(device) = &playback {
                            device.clear();
                        }
                        assistant_speaking = false;
                        let _ = events_tx.send(RealtimeEvent::Status("Interrupted".into()));
                    }
                    let pcm = f32_to_pcm16_le(&samples);
                    let audio = base64::engine::general_purpose::STANDARD.encode(pcm);
                    let payload = json!({"type": "input_audio_buffer.append", "audio": audio});
                    if let Err(err) = write.send(Message::text(payload.to_string())).await {
                        let _ = events_tx.send(RealtimeEvent::Error(format!(
                            "Realtime audio send failed: {}",
                            redact_secrets(&err.to_string(), Some(&config.api_key))
                        )));
                        break;
                    }
                }
            }
        }
    }
    if let Some(device) = playback {
        device.stop();
    }
    drop(recorder);
    let _ = write
        .send(Message::text(
            json!({"type": "input_audio_buffer.clear"}).to_string(),
        ))
        .await;
    send_event(RealtimeEvent::Closed);
}

fn handle_server_message(
    text: &str,
    events_tx: &Sender<RealtimeEvent>,
    playback: Option<&AudioPlayback>,
    assistant_speaking: &mut bool,
    secret: &str,
) {
    let Ok(value) = serde_json::from_str::<Value>(text) else {
        return;
    };
    let kind = value
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    match kind {
        "response.output_audio.delta" | "response.audio.delta" => {
            if let Some(delta) = value.get("delta").and_then(Value::as_str) {
                match base64::engine::general_purpose::STANDARD.decode(delta) {
                    Ok(bytes) => {
                        if let Some(device) = playback {
                            device.push_pcm16_le(&bytes);
                        }
                        *assistant_speaking = true;
                        let _ = events_tx.send(RealtimeEvent::Status("Speaking".into()));
                        let _ = events_tx.send(RealtimeEvent::OutputAudio(bytes));
                    }
                    Err(_) => {
                        let _ = events_tx.send(RealtimeEvent::Error(
                            "Received invalid base64 audio from Realtime session".into(),
                        ));
                    }
                }
            }
        }
        "response.output_audio_transcript.delta" | "response.audio_transcript.delta" => {
            if let Some(delta) = value.get("delta").and_then(Value::as_str)
                && !delta.is_empty()
            {
                let _ = events_tx.send(RealtimeEvent::OutputTranscriptDelta(delta.to_string()));
            }
        }
        "response.output_audio.done" | "response.audio.done" | "response.done" => {
            *assistant_speaking = false;
            let _ = events_tx.send(RealtimeEvent::Status("Listening".into()));
        }
        "conversation.item.input_audio_transcription.completed" => {
            if let Some(transcript) = value.get("transcript").and_then(Value::as_str)
                && !transcript.trim().is_empty()
            {
                let _ = events_tx.send(RealtimeEvent::InputTranscript(
                    transcript.trim().to_string(),
                ));
            }
        }
        "session.created" | "session.updated" => {
            let _ = events_tx.send(RealtimeEvent::Status("Listening".into()));
        }
        "error" => {
            let message = value
                .pointer("/error/message")
                .and_then(Value::as_str)
                .or_else(|| value.get("message").and_then(Value::as_str))
                .unwrap_or("Realtime API error");
            let _ = events_tx.send(RealtimeEvent::Error(redact_secrets(message, Some(secret))));
        }
        _ => {}
    }
}

/// Decode helper exposed for tests: convert PCM16 LE bytes to mono f32 samples.
pub fn decode_pcm16(bytes: &[u8]) -> Vec<f32> {
    pcm16_le_to_f32(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn realtime_url_derivation() {
        assert_eq!(
            realtime_url("https://api.openai.com/v1", "gpt-realtime").unwrap(),
            "wss://api.openai.com/v1/realtime?model=gpt-realtime"
        );
        assert_eq!(
            realtime_url("http://127.0.0.1:9123/v1/", "model with space").unwrap(),
            "ws://127.0.0.1:9123/v1/realtime?model=model%20with%20space"
        );
        assert!(realtime_url("http://example.com/v1", "m").is_err());
    }
}
