//! Domain types shared by the store, responder, exporter, and UI.

use std::collections::{HashMap, HashSet};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// Current wall-clock time in milliseconds since the Unix epoch.
pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Stable, collision-resistant ID for domain records.
pub fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    Light,
    Dark,
    #[default]
    System,
}

impl ThemeMode {
    pub const ALL: [Self; 3] = [Self::Light, Self::Dark, Self::System];

    pub fn label(self) -> &'static str {
        match self {
            Self::Light => "Light",
            Self::Dark => "Dark",
            Self::System => "System",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    User,
    Assistant,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Assistant => "assistant",
        }
    }

    pub fn from_db(value: &str) -> Option<Self> {
        match value {
            "user" => Some(Self::User),
            "assistant" => Some(Self::Assistant),
            _ => None,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::User => "You",
            Self::Assistant => "Hearth",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageStatus {
    Complete,
    Streaming,
    Stopped,
    Error,
}

impl MessageStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Complete => "complete",
            Self::Streaming => "streaming",
            Self::Stopped => "stopped",
            Self::Error => "error",
        }
    }

    pub fn from_db(value: &str) -> Option<Self> {
        match value {
            "complete" => Some(Self::Complete),
            "streaming" => Some(Self::Streaming),
            "stopped" => Some(Self::Stopped),
            "error" => Some(Self::Error),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: ThemeMode,
    pub font_scale: f32,
    pub send_on_enter: bool,
    pub provider: crate::providers::ProviderKind,
    pub model_id: String,
    pub reasoning_effort: String,
    pub system_prompt: String,
    pub base_url: String,
    pub web_search: bool,
    pub image_generation: bool,
    pub code_interpreter: bool,
    pub code_tool: String,
    pub file_search_vector_store_id: String,
    pub tts_model: String,
    pub tts_voice: String,
    pub stt_model: String,
    pub realtime_model: String,
    pub realtime_voice: String,
    pub realtime_enabled: bool,
    pub memory_enabled: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: ThemeMode::System,
            font_scale: 1.0,
            send_on_enter: true,
            provider: crate::providers::ProviderKind::OpenAi,
            model_id: String::new(),
            reasoning_effort: String::new(),
            system_prompt: String::new(),
            base_url: crate::config::DEFAULT_BASE_URL.to_string(),
            web_search: false,
            image_generation: false,
            code_interpreter: false,
            code_tool: "code_interpreter".to_string(),
            file_search_vector_store_id: String::new(),
            tts_model: crate::voice::DEFAULT_TTS_MODEL.to_string(),
            tts_voice: crate::voice::DEFAULT_TTS_VOICE.to_string(),
            stt_model: crate::voice::DEFAULT_STT_MODEL.to_string(),
            realtime_model: crate::providers::realtime::DEFAULT_REALTIME_MODEL.to_string(),
            realtime_voice: crate::providers::realtime::DEFAULT_REALTIME_VOICE.to_string(),
            realtime_enabled: false,
            memory_enabled: true,
        }
    }
}

impl Settings {
    /// Clamp values into supported ranges and keep provider-specific model ids consistent.
    pub fn sanitized(mut self) -> Self {
        if !self.font_scale.is_finite() {
            self.font_scale = 1.0;
        }
        self.font_scale = self.font_scale.clamp(0.85, 1.3);
        self.model_id = self.model_id.trim().to_string();
        self.reasoning_effort = self.reasoning_effort.trim().to_lowercase();
        if self.provider == crate::providers::ProviderKind::Stub
            && !crate::providers::is_valid_model(&self.model_id)
        {
            self.model_id = crate::providers::stub::DEFAULT_MODEL_ID.to_string();
        }
        if self.base_url.trim().is_empty() {
            self.base_url = crate::config::DEFAULT_BASE_URL.to_string();
        }
        if self.code_tool.trim().is_empty() {
            self.code_tool = "code_interpreter".to_string();
        }
        self.tts_model = self.tts_model.trim().to_string();
        if self.tts_model.is_empty() {
            self.tts_model = crate::voice::DEFAULT_TTS_MODEL.to_string();
        }
        self.tts_voice = self.tts_voice.trim().to_lowercase();
        if self.tts_voice.is_empty() {
            self.tts_voice = crate::voice::DEFAULT_TTS_VOICE.to_string();
        }
        self.stt_model = self.stt_model.trim().to_string();
        if self.stt_model.is_empty() {
            self.stt_model = crate::voice::DEFAULT_STT_MODEL.to_string();
        }
        self.realtime_model = self.realtime_model.trim().to_string();
        if self.realtime_model.is_empty() {
            self.realtime_model = crate::providers::realtime::DEFAULT_REALTIME_MODEL.to_string();
        }
        self.realtime_voice = self.realtime_voice.trim().to_lowercase();
        if self.realtime_voice.is_empty() {
            self.realtime_voice = crate::providers::realtime::DEFAULT_REALTIME_VOICE.to_string();
        }
        self
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Conversation {
    pub id: String,
    pub title: String,
    pub project_id: Option<String>,
    pub pinned: bool,
    pub provider: String,
    pub model_id: String,
    #[serde(default)]
    pub reasoning_effort: String,
    #[serde(default)]
    pub system_prompt: String,
    #[serde(default)]
    pub web_search: bool,
    #[serde(default)]
    pub image_generation: bool,
    #[serde(default)]
    pub code_interpreter: bool,
    #[serde(default)]
    pub temporary: bool,
    pub active_leaf_id: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Message {
    pub id: String,
    pub conversation_id: String,
    pub parent_id: Option<String>,
    pub role: Role,
    pub content: String,
    pub status: MessageStatus,
    pub model_id: Option<String>,
    pub attempt: u32,
    #[serde(default)]
    pub response_id: Option<String>,
    #[serde(default)]
    pub reasoning: String,
    #[serde(default)]
    pub usage_input: i64,
    #[serde(default)]
    pub usage_output: i64,
    #[serde(default)]
    pub error: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SearchHit {
    pub conversation_id: String,
    pub conversation_title: String,
    pub message_id: Option<String>,
    pub snippet: String,
    pub project_id: Option<String>,
}

/// Sidebar history groups.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HistoryGroup {
    Pinned,
    Today,
    Yesterday,
    Previous7Days,
    Older,
}

impl HistoryGroup {
    pub fn label(self) -> &'static str {
        match self {
            Self::Pinned => "Pinned",
            Self::Today => "Today",
            Self::Yesterday => "Yesterday",
            Self::Previous7Days => "Previous 7 days",
            Self::Older => "Older",
        }
    }
}

/// Group a conversation timestamp into a recency bucket relative to `now_ms`.
pub fn group_for(timestamp_ms: i64, now_ms: i64) -> HistoryGroup {
    const DAY_MS: i64 = 86_400_000;
    let diff = now_ms.div_euclid(DAY_MS) - timestamp_ms.div_euclid(DAY_MS);
    if diff <= 0 {
        HistoryGroup::Today
    } else if diff == 1 {
        HistoryGroup::Yesterday
    } else if diff <= 7 {
        HistoryGroup::Previous7Days
    } else {
        HistoryGroup::Older
    }
}

/// Resolve the root-to-leaf message path for the active conversation branch.
///
/// `messages` must be ordered in insertion order. Cycles or missing parents stop the walk.
pub fn thread_path(messages: &[Message], leaf_id: Option<&str>) -> Vec<Message> {
    let Some(leaf_id) = leaf_id else {
        return Vec::new();
    };
    let by_id: HashMap<&str, &Message> = messages.iter().map(|m| (m.id.as_str(), m)).collect();
    let mut path = Vec::new();
    let mut seen = HashSet::new();
    let mut cursor = Some(leaf_id);
    while let Some(id) = cursor {
        if !seen.insert(id) {
            break;
        }
        let Some(message) = by_id.get(id) else {
            break;
        };
        path.push((*message).clone());
        cursor = message.parent_id.as_deref();
    }
    path.reverse();
    path
}

/// Sibling versions of a message (same parent and role), preserving insertion order.
pub fn siblings(messages: &[Message], message_id: &str) -> Vec<Message> {
    let Some(target) = messages.iter().find(|m| m.id == message_id) else {
        return Vec::new();
    };
    messages
        .iter()
        .filter(|m| {
            m.conversation_id == target.conversation_id
                && m.parent_id == target.parent_id
                && m.role == target.role
        })
        .cloned()
        .collect()
}

/// Derive a short conversation title from the first user message.
pub fn title_from_text(text: &str) -> String {
    let collapsed = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return "New chat".to_string();
    }
    let mut title: String = collapsed.chars().take(48).collect();
    if collapsed.chars().count() > 48 {
        title.push('…');
    }
    title
}

/// Format a timestamp as `Mon DD` (UTC) for compact sidebar metadata.
pub fn format_date(timestamp_ms: i64) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let Ok(dt) = time::OffsetDateTime::from_unix_timestamp(timestamp_ms.div_euclid(1000)) else {
        return String::new();
    };
    let month = usize::from(u8::from(dt.month())).saturating_sub(1).min(11);
    format!("{} {}", MONTHS[month], dt.day())
}

/// Local MCP server configuration (authorization token stored separately in secrets).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpServer {
    pub id: String,
    pub label: String,
    pub url: String,
    pub require_approval: String,
    pub enabled: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Persisted background Responses job.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackgroundJob {
    pub id: String,
    pub response_id: Option<String>,
    pub conversation_id: Option<String>,
    pub title: String,
    pub prompt: String,
    pub model: String,
    pub status: String,
    pub result_text: String,
    pub error: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Persisted tool approval request attached to an assistant message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalRecord {
    pub id: String,
    pub name: String,
    pub arguments: String,
    pub status: String,
}

/// Locally stored memory item injected into chat instructions when enabled.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Memory {
    pub id: String,
    pub content: String,
    pub enabled: bool,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Custom local assistant preset (name, instructions, model and tool defaults).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Assistant {
    pub id: String,
    pub name: String,
    pub description: String,
    pub instructions: String,
    pub model_id: String,
    pub reasoning_effort: String,
    pub web_search: bool,
    pub image_generation: bool,
    pub code_interpreter: bool,
    pub code_tool: String,
    pub vector_store_id: String,
    pub created_at: i64,
    pub updated_at: i64,
}

impl Default for Assistant {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            description: String::new(),
            instructions: String::new(),
            model_id: String::new(),
            reasoning_effort: String::new(),
            web_search: false,
            image_generation: false,
            code_interpreter: false,
            code_tool: "code_interpreter".to_string(),
            vector_store_id: String::new(),
            created_at: 0,
            updated_at: 0,
        }
    }
}

/// Local canvas document (Markdown or code artifact).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CanvasDocument {
    pub id: String,
    pub title: String,
    pub language: String,
    pub content: String,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Local scheduled automation (runs while Hearth is open).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Automation {
    pub id: String,
    pub name: String,
    pub prompt: String,
    pub interval_minutes: i64,
    pub model_id: String,
    pub web_search: bool,
    pub image_generation: bool,
    pub code_interpreter: bool,
    pub enabled: bool,
    pub next_run_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

impl Default for Automation {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            prompt: String::new(),
            interval_minutes: 60,
            model_id: String::new(),
            web_search: false,
            image_generation: false,
            code_interpreter: false,
            enabled: true,
            next_run_at: None,
            created_at: 0,
            updated_at: 0,
        }
    }
}

/// One execution record for an automation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AutomationRun {
    pub id: String,
    pub automation_id: String,
    pub status: String,
    pub result_text: String,
    pub error: Option<String>,
    pub started_at: i64,
    pub finished_at: Option<i64>,
}
