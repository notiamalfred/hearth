//! Opt-in live smoke tests against the official OpenAI API.
//!
//! Run with:
//!   HEARTH_LIVE_OPENAI_TEST=1 OPENAI_API_KEY=... cargo test --test live_openai -- --ignored --nocapture
//!
//! Without both environment variables these tests print a skip notice and return without
//! making any network request.

use std::sync::mpsc;
use std::time::{Duration, Instant};

use hearth::config;
use hearth::providers::openai;
use hearth::providers::{ChatTurn, ProviderEvent, ProviderKind, ProviderRequest};

fn live_enabled() -> Option<String> {
    if std::env::var("HEARTH_LIVE_OPENAI_TEST").ok().as_deref() != Some("1") {
        println!("SKIP: set HEARTH_LIVE_OPENAI_TEST=1 to run live OpenAI tests");
        return None;
    }
    match config::env_api_key() {
        Some(key) => Some(key),
        None => {
            println!("SKIP: OPENAI_API_KEY is not set");
            None
        }
    }
}

fn live_base_url() -> String {
    config::env_base_url().unwrap_or_else(|| config::DEFAULT_BASE_URL.to_string())
}

fn pick_chat_model(models: &[String]) -> Option<String> {
    if let Ok(explicit) = std::env::var("HEARTH_LIVE_MODEL")
        && !explicit.trim().is_empty()
    {
        return Some(explicit.trim().to_string());
    }
    let excluded = [
        "embedding",
        "tts",
        "whisper",
        "dall-e",
        "moderation",
        "transcribe",
        "realtime",
        "audio",
        "image",
        "search",
    ];
    let preferred = [
        "gpt-6.3-astra",
        "gpt-6.2-sol",
        "gpt-6.1-terra",
        "gpt-6-luna",
        "gpt-6",
        "gpt-5",
        "gpt-4",
    ];
    for prefix in preferred {
        if let Some(model) = models
            .iter()
            .find(|id| id.starts_with(prefix) && !excluded.iter().any(|bad| id.contains(bad)))
        {
            return Some(model.clone());
        }
    }
    models
        .iter()
        .find(|id| id.starts_with("gpt-") && !excluded.iter().any(|bad| id.contains(bad)))
        .cloned()
}

#[test]
#[ignore = "live OpenAI API test; opt in with HEARTH_LIVE_OPENAI_TEST=1 and OPENAI_API_KEY"]
fn live_models_discovery() {
    let Some(key) = live_enabled() else {
        return;
    };
    let (tx, rx) = mpsc::channel();
    let _handle = openai::spawn_model_list(live_base_url(), Some(key), tx);
    let result = rx
        .recv_timeout(Duration::from_secs(45))
        .expect("model list request timed out")
        .expect("model list request failed");
    assert!(!result.is_empty(), "model list should not be empty");
    println!("LIVE models: {} discovered", result.len());
    if let Some(pick) = pick_chat_model(&result) {
        println!("LIVE preferred chat model candidate: {pick}");
    }
}

#[test]
#[ignore = "live OpenAI API test; opt in with HEARTH_LIVE_OPENAI_TEST=1 and OPENAI_API_KEY"]
fn live_streaming_response() {
    let Some(key) = live_enabled() else {
        return;
    };
    let base_url = live_base_url();
    let (tx, rx) = mpsc::channel();
    let _handle = openai::spawn_model_list(base_url.clone(), Some(key.clone()), tx);
    let models = rx
        .recv_timeout(Duration::from_secs(45))
        .expect("model list request timed out")
        .expect("model list request failed");
    let model =
        pick_chat_model(&models).expect("no chat-capable model found; set HEARTH_LIVE_MODEL");
    println!("LIVE streaming smoke model: {model}");

    let (tx, rx) = mpsc::channel();
    let request = ProviderRequest {
        provider: ProviderKind::OpenAi,
        conversation_id: "live-smoke".into(),
        model_id: model.clone(),
        prompt: "Reply with the single word: hearth".into(),
        history: Vec::<ChatTurn>::new(),
        approval_responses: Vec::new(),
        attachments: Vec::new(),
        previous_response_id: None,
        system_prompt: "Reply with exactly one lowercase word.".into(),
        reasoning_effort: "low".into(),
        attempt: 0,
        web_search: false,
        image_generation: false,
        code_interpreter: false,
        code_tool: "code_interpreter".into(),
        file_search_vector_store_ids: Vec::new(),
        mcp_servers: Vec::new(),
        store: false,
        base_url,
        api_key: Some(key),
    };
    let _handle = openai::spawn_generation(request, tx);
    let deadline = Instant::now() + Duration::from_secs(90);
    let mut text = String::new();
    let mut completed_id = None;
    let mut usage = None;
    let mut error = None;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            panic!("live streaming timed out after 90s");
        }
        match rx.recv_timeout(remaining) {
            Ok(ProviderEvent::TextDelta(delta)) => text.push_str(&delta),
            Ok(ProviderEvent::Usage {
                input_tokens,
                output_tokens,
            }) => usage = Some((input_tokens, output_tokens)),
            Ok(ProviderEvent::Completed { response_id }) => {
                completed_id = response_id;
                break;
            }
            Ok(ProviderEvent::Error { message }) => {
                error = Some(message);
                break;
            }
            Ok(_) => {}
            Err(_) => break,
        }
    }
    println!("LIVE model={model} response_id={completed_id:?} usage={usage:?}");
    println!("LIVE text: {text}");
    if let Some(message) = error {
        panic!("live streaming failed: {message}");
    }
    assert!(!text.trim().is_empty(), "live response should contain text");
    assert!(
        completed_id.is_some(),
        "live response should report a completed response id"
    );
    assert!(
        text.to_lowercase().contains("hearth"),
        "unexpected live reply: {text}"
    );
}
