//! Provider layer: offline stub and OpenAI streaming providers.

pub mod openai;
pub mod realtime;
pub mod stub;

pub use stub::is_valid_model;

use std::sync::mpsc::Sender;

use serde::{Deserialize, Serialize};
use tokio::sync::oneshot;

use crate::models::Role;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    #[default]
    #[serde(rename = "openai", alias = "open_ai")]
    OpenAi,
    #[serde(rename = "stub")]
    Stub,
}

impl ProviderKind {
    pub const ALL: [Self; 2] = [Self::OpenAi, Self::Stub];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::OpenAi => "openai",
            Self::Stub => "stub",
        }
    }

    pub fn from_db(value: &str) -> Option<Self> {
        match value {
            "openai" => Some(Self::OpenAi),
            "stub" => Some(Self::Stub),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::OpenAi => "OpenAI API",
            Self::Stub => "Offline stub",
        }
    }
}

/// One reply request handed to the legacy/simple provider trait (used by the stub/tests).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GenerationRequest {
    pub conversation_id: String,
    pub model_id: String,
    pub prompt: String,
    pub attempt: u32,
    pub history_len: usize,
}

/// Streaming reply provider contract (offline deterministic stub).
pub trait ModelProvider: Send + Sync {
    /// Return the ordered chunks for this request. Concatenating them gives the full reply.
    fn stream(&self, request: &GenerationRequest) -> Vec<String>;

    /// Convenience helper returning the complete reply text.
    fn complete_text(&self, request: &GenerationRequest) -> String {
        self.stream(request).concat()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatTurn {
    pub role: Role,
    pub content: String,
}

/// Multimodal attachment payload attached to the current prompt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachmentInput {
    /// `image`, `pdf`, or `text`.
    pub kind: String,
    pub filename: String,
    pub mime: String,
    pub data_base64: Option<String>,
    pub text: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServerConfig {
    pub label: String,
    pub url: String,
    #[serde(default)]
    pub authorization: Option<String>,
    #[serde(default = "default_approval")]
    pub require_approval: String,
}

fn default_approval() -> String {
    "never".to_string()
}

/// Full request for the multi-provider streaming worker.
#[derive(Debug, Clone)]
pub struct ProviderRequest {
    pub provider: ProviderKind,
    pub conversation_id: String,
    pub model_id: String,
    pub prompt: String,
    pub history: Vec<ChatTurn>,
    pub attachments: Vec<AttachmentInput>,
    /// `(approval_request_id, approve)` items for continuing an MCP approval turn.
    pub approval_responses: Vec<(String, bool)>,
    pub previous_response_id: Option<String>,
    pub system_prompt: String,
    pub reasoning_effort: String,
    pub attempt: u32,
    pub web_search: bool,
    pub image_generation: bool,
    pub code_interpreter: bool,
    pub code_tool: String,
    pub file_search_vector_store_ids: Vec<String>,
    pub mcp_servers: Vec<McpServerConfig>,
    pub store: bool,
    pub base_url: String,
    pub api_key: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolTrace {
    pub id: String,
    pub name: String,
    pub status: String,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderEvent {
    TextDelta(String),
    ReasoningDelta(String),
    Tool(ToolTrace),
    Citation {
        title: String,
        url: String,
    },
    Image {
        base64: String,
        revised_prompt: Option<String>,
    },
    Usage {
        input_tokens: i64,
        output_tokens: i64,
    },
    ApprovalRequest {
        id: String,
        name: String,
        arguments: String,
    },
    Completed {
        response_id: Option<String>,
    },
    Error {
        message: String,
    },
}

/// Handle for cancelling an in-flight provider worker.
pub struct GenerationHandle {
    cancel: Option<oneshot::Sender<()>>,
}

impl GenerationHandle {
    pub fn new(tx: oneshot::Sender<()>) -> Self {
        Self { cancel: Some(tx) }
    }

    pub fn cancel(&mut self) {
        if let Some(tx) = self.cancel.take() {
            let _ = tx.send(());
        }
    }
}

impl Drop for GenerationHandle {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// Spawn the configured provider worker and stream events over `tx`.
pub fn spawn_generation(request: ProviderRequest, tx: Sender<ProviderEvent>) -> GenerationHandle {
    match request.provider {
        ProviderKind::OpenAi => openai::spawn_generation(request, tx),
        ProviderKind::Stub => {
            // Stub is normally driven synchronously by the app, but provide a worker fallback.
            let (cancel_tx, _cancel_rx) = oneshot::channel::<()>();
            std::thread::spawn(move || {
                let req = GenerationRequest {
                    conversation_id: request.conversation_id,
                    model_id: request.model_id,
                    prompt: request.prompt,
                    attempt: request.attempt,
                    history_len: request.history.len(),
                };
                let provider = stub::StubProvider::new();
                for chunk in provider.stream(&req) {
                    if tx.send(ProviderEvent::TextDelta(chunk)).is_err() {
                        return;
                    }
                }
                let _ = tx.send(ProviderEvent::Completed { response_id: None });
            });
            GenerationHandle::new(cancel_tx)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_kind_serializes_consistently_with_database_values() {
        assert_eq!(
            serde_json::to_string(&ProviderKind::OpenAi).unwrap(),
            "\"openai\""
        );
        assert_eq!(
            serde_json::to_string(&ProviderKind::Stub).unwrap(),
            "\"stub\""
        );
        assert_eq!(
            serde_json::from_str::<ProviderKind>("\"openai\"").unwrap(),
            ProviderKind::OpenAi
        );
        assert_eq!(
            serde_json::from_str::<ProviderKind>("\"open_ai\"").unwrap(),
            ProviderKind::OpenAi
        );
        assert_eq!(ProviderKind::OpenAi.as_str(), "openai");
    }
}
