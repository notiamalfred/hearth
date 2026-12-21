//! OpenAI audio endpoint workers: text-to-speech and speech-to-text.

use std::sync::mpsc::Sender;
use std::time::Duration;

use reqwest::multipart::{Form, Part};
use serde_json::{Value, json};
use tokio::sync::oneshot;

use crate::audio::{
    MAX_SPEECH_CHARS, decode_wav_to_mono, encode_wav_mono, resample_linear, split_speech_chunks,
};
use crate::config::{normalize_base_url, redact_secrets};
use crate::providers::GenerationHandle;

pub const DEFAULT_TTS_MODEL: &str = "gpt-4o-mini-tts";
pub const DEFAULT_TTS_VOICE: &str = "coral";
pub const DEFAULT_STT_MODEL: &str = "gpt-4o-transcribe";

fn client_builder() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(20))
        .timeout(Duration::from_secs(180))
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

async fn response_error(status: u16, body: &str, key: &str) -> String {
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
        403 => "Access denied for this key or voice",
        404 => "Audio endpoint or model not found",
        429 => "Rate limit or quota exceeded",
        500..=599 => "OpenAI server error",
        _ => "Request failed",
    };
    format!(
        "{hint} (HTTP {status}): {}",
        redact_secrets(&detail, Some(key))
    )
}

/// Spawn text-to-speech synthesis; sends a combined WAV byte buffer on success.
pub fn spawn_speech(
    base_url: String,
    api_key: Option<String>,
    model: String,
    voice: String,
    text: String,
    tx: Sender<Result<Vec<u8>, String>>,
) -> GenerationHandle {
    let (cancel_tx, cancel_rx) = oneshot::channel::<()>();
    std::thread::Builder::new()
        .name("hearth-tts".into())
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
            runtime.block_on(run_speech(
                base_url, api_key, model, voice, text, tx, cancel_rx,
            ));
        })
        .ok();
    GenerationHandle::new(cancel_tx)
}

async fn run_speech(
    base_url: String,
    api_key: Option<String>,
    model: String,
    voice: String,
    text: String,
    tx: Sender<Result<Vec<u8>, String>>,
    mut cancel_rx: oneshot::Receiver<()>,
) {
    let key = match check_key(api_key.as_deref()) {
        Ok(key) => key,
        Err(err) => {
            let _ = tx.send(Err(err));
            return;
        }
    };
    let text = text.trim().to_string();
    if text.is_empty() {
        let _ = tx.send(Err("There is no text to read aloud".into()));
        return;
    }
    let url = match endpoint(&base_url, "audio/speech") {
        Ok(url) => url,
        Err(err) => {
            let _ = tx.send(Err(err));
            return;
        }
    };
    let client = match client_builder() {
        Ok(client) => client,
        Err(err) => {
            let _ = tx.send(Err(err));
            return;
        }
    };
    let chunks = split_speech_chunks(&text, MAX_SPEECH_CHARS);
    let mut combined: Vec<f32> = Vec::new();
    let mut combined_rate: u32 = 0;
    for chunk in chunks {
        let body = json!({
            "model": model,
            "voice": voice,
            "input": chunk,
            "response_format": "wav",
        });
        let response = tokio::select! {
            _ = &mut cancel_rx => return,
            result = client
                .post(&url)
                .bearer_auth(&key)
                .json(&body)
                .send() => match result {
                    Ok(response) => response,
                    Err(err) => {
                        let _ = tx.send(Err(format!(
                            "Network error contacting the speech endpoint: {}",
                            redact_secrets(&err.to_string(), Some(&key))
                        )));
                        return;
                    }
                }
        };
        if !response.status().is_success() {
            let status = response.status().as_u16();
            let body = response.text().await.unwrap_or_default();
            let _ = tx.send(Err(response_error(status, &body, &key).await));
            return;
        }
        let bytes = tokio::select! {
            _ = &mut cancel_rx => return,
            result = response.bytes() => match result {
                Ok(bytes) => bytes,
                Err(err) => {
                    let _ = tx.send(Err(format!("Could not read speech audio: {err}")));
                    return;
                }
            }
        };
        let (samples, rate) = match decode_wav_to_mono(&bytes) {
            Ok(decoded) => decoded,
            Err(err) => {
                let _ = tx.send(Err(err));
                return;
            }
        };
        if combined_rate == 0 {
            combined_rate = rate;
            combined = samples;
        } else {
            let samples = if rate == combined_rate {
                samples
            } else {
                resample_linear(&samples, rate, combined_rate)
            };
            combined.extend_from_slice(&samples);
        }
    }
    if combined.is_empty() || combined_rate == 0 {
        let _ = tx.send(Err("The speech endpoint returned no audio".into()));
        return;
    }
    match encode_wav_mono(&combined, combined_rate) {
        Ok(wav) => {
            let _ = tx.send(Ok(wav));
        }
        Err(err) => {
            let _ = tx.send(Err(err));
        }
    }
}

/// Spawn speech-to-text transcription for WAV bytes; sends recognized text on success.
pub fn spawn_transcription(
    base_url: String,
    api_key: Option<String>,
    model: String,
    wav: Vec<u8>,
    filename: String,
    tx: Sender<Result<String, String>>,
) -> GenerationHandle {
    let (cancel_tx, cancel_rx) = oneshot::channel::<()>();
    std::thread::Builder::new()
        .name("hearth-stt".into())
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
            runtime.block_on(run_transcription(
                base_url, api_key, model, wav, filename, tx, cancel_rx,
            ));
        })
        .ok();
    GenerationHandle::new(cancel_tx)
}

async fn run_transcription(
    base_url: String,
    api_key: Option<String>,
    model: String,
    wav: Vec<u8>,
    filename: String,
    tx: Sender<Result<String, String>>,
    mut cancel_rx: oneshot::Receiver<()>,
) {
    let key = match check_key(api_key.as_deref()) {
        Ok(key) => key,
        Err(err) => {
            let _ = tx.send(Err(err));
            return;
        }
    };
    if wav.is_empty() {
        let _ = tx.send(Err("No recorded audio to transcribe".into()));
        return;
    }
    let url = match endpoint(&base_url, "audio/transcriptions") {
        Ok(url) => url,
        Err(err) => {
            let _ = tx.send(Err(err));
            return;
        }
    };
    let client = match client_builder() {
        Ok(client) => client,
        Err(err) => {
            let _ = tx.send(Err(err));
            return;
        }
    };
    let part = match Part::bytes(wav).file_name(filename).mime_str("audio/wav") {
        Ok(part) => part,
        Err(err) => {
            let _ = tx.send(Err(format!("Could not prepare audio upload: {err}")));
            return;
        }
    };
    let form = Form::new()
        .part("file", part)
        .text("model", model)
        .text("response_format", "json");
    let response = tokio::select! {
        _ = &mut cancel_rx => return,
        result = client
            .post(&url)
            .bearer_auth(&key)
            .multipart(form)
            .send() => match result {
                Ok(response) => response,
                Err(err) => {
                    let _ = tx.send(Err(format!(
                        "Network error contacting the transcription endpoint: {}",
                        redact_secrets(&err.to_string(), Some(&key))
                    )));
                    return;
                }
            }
    };
    if !response.status().is_success() {
        let status = response.status().as_u16();
        let body = response.text().await.unwrap_or_default();
        let _ = tx.send(Err(response_error(status, &body, &key).await));
        return;
    }
    let value: Value = tokio::select! {
        _ = &mut cancel_rx => return,
        result = response.json() => match result {
            Ok(value) => value,
            Err(err) => {
                let _ = tx.send(Err(format!("Could not parse transcription response: {err}")));
                return;
            }
        }
    };
    let text = value
        .get("text")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim()
        .to_string();
    if text.is_empty() {
        let _ = tx.send(Err("The transcription endpoint returned no text".into()));
    } else {
        let _ = tx.send(Ok(text));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoint_validation() {
        assert_eq!(
            endpoint("https://api.openai.com/v1", "audio/speech").unwrap(),
            "https://api.openai.com/v1/audio/speech"
        );
        assert!(endpoint("http://example.com/v1", "audio/speech").is_err());
        assert!(check_key(None).is_err());
        assert!(check_key(Some("  ")).is_err());
        assert_eq!(check_key(Some(" sk-test-abc ")).unwrap(), "sk-test-abc");
    }
}
