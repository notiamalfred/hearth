//! Conversation export/import: JSON (round-trip) and Markdown (human readable/best effort).

use serde::{Deserialize, Serialize};

use crate::models::{Conversation, MessageStatus, Role, now_ms, thread_path, title_from_text};
use crate::providers::stub::DEFAULT_MODEL_ID;
use crate::store::{NewMessage, Result, Store, StoreError};

pub const EXPORT_FORMAT: &str = "hearth-export";
pub const EXPORT_VERSION: u32 = 1;
const MAX_IMPORT_BYTES: usize = 8_000_000;
const MAX_IMPORT_MESSAGES: usize = 2000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportAttachment {
    pub kind: String,
    pub filename: String,
    pub mime: String,
    #[serde(default)]
    pub size_bytes: i64,
    #[serde(default)]
    pub width: Option<i64>,
    #[serde(default)]
    pub height: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportMessage {
    pub role: Role,
    pub content: String,
    #[serde(default = "default_status")]
    pub status: MessageStatus,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub attachments: Vec<ExportAttachment>,
}

fn default_status() -> MessageStatus {
    MessageStatus::Complete
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportBundle {
    pub format: String,
    pub version: u32,
    #[serde(default)]
    pub exported_at: i64,
    pub title: String,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub messages: Vec<ExportMessage>,
}

/// Serialize the active conversation thread as a versioned JSON bundle.
pub fn export_json(store: &Store, conversation_id: &str) -> Result<String> {
    let conversation = store.get_conversation(conversation_id)?;
    let messages = active_messages(store, &conversation)?;
    let mut exported_messages = Vec::with_capacity(messages.len());
    for message in messages {
        let attachments = store
            .list_message_attachments(&message.id)?
            .into_iter()
            .map(|attachment| ExportAttachment {
                kind: attachment.kind,
                filename: attachment.filename,
                mime: attachment.mime,
                size_bytes: attachment.size_bytes,
                width: attachment.width,
                height: attachment.height,
            })
            .collect();
        exported_messages.push(ExportMessage {
            role: message.role,
            content: message.content,
            status: message.status,
            created_at: message.created_at,
            attachments,
        });
    }
    let bundle = ExportBundle {
        format: EXPORT_FORMAT.to_string(),
        version: EXPORT_VERSION,
        exported_at: now_ms(),
        title: conversation.title,
        pinned: conversation.pinned,
        messages: exported_messages,
    };
    Ok(serde_json::to_string_pretty(&bundle)?)
}

/// Validate and import a JSON bundle as a new conversation (atomically).
pub fn import_json(store: &mut Store, text: &str) -> Result<Conversation> {
    if text.len() > MAX_IMPORT_BYTES {
        return Err(StoreError::InvalidInput("export file is too large".into()));
    }
    let bundle: ExportBundle = serde_json::from_str(text)?;
    if bundle.format != EXPORT_FORMAT {
        return Err(StoreError::InvalidInput(format!(
            "unsupported export format {}",
            bundle.format
        )));
    }
    if bundle.version != EXPORT_VERSION {
        return Err(StoreError::InvalidInput(format!(
            "unsupported export version {}",
            bundle.version
        )));
    }
    if bundle.messages.is_empty() {
        return Err(StoreError::InvalidInput(
            "export contains no messages".into(),
        ));
    }
    if bundle.messages.len() > MAX_IMPORT_MESSAGES {
        return Err(StoreError::InvalidInput(
            "too many messages in export".into(),
        ));
    }
    let title = if bundle.title.trim().is_empty() {
        "Imported chat".to_string()
    } else {
        bundle.title.trim().to_string()
    };
    let messages: Vec<NewMessage> = bundle
        .messages
        .into_iter()
        .map(|msg| NewMessage {
            role: msg.role,
            content: msg.content,
            status: if msg.status == MessageStatus::Streaming {
                MessageStatus::Stopped
            } else {
                msg.status
            },
            created_at: msg.created_at,
        })
        .collect();
    store.create_conversation_with_messages(&title, bundle.pinned, DEFAULT_MODEL_ID, &messages)
}

/// Serialize the active conversation thread as Markdown.
pub fn export_markdown(store: &Store, conversation_id: &str) -> Result<String> {
    let conversation = store.get_conversation(conversation_id)?;
    let messages = active_messages(store, &conversation)?;
    let title = conversation
        .title
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let mut out = format!("# {title}\n");
    for message in messages {
        out.push_str("\n## ");
        out.push_str(message.role.label());
        out.push_str("\n\n");
        for line in message.content.trim_end().lines() {
            out.push_str(&escape_section_line(line));
            out.push('\n');
        }
        let attachments = store.list_message_attachments(&message.id)?;
        if !attachments.is_empty() {
            let names: Vec<&str> = attachments
                .iter()
                .map(|attachment| attachment.filename.as_str())
                .collect();
            out.push_str(&format!("\n_Attachments: {}_\n", names.join(", ")));
        }
    }
    Ok(out)
}

/// Best-effort Markdown import of Hearth's own export format (`# Title`, `## You`, `## Hearth`).
pub fn import_markdown(store: &mut Store, text: &str) -> Result<Conversation> {
    if text.len() > MAX_IMPORT_BYTES {
        return Err(StoreError::InvalidInput("import file is too large".into()));
    }
    let mut title: Option<String> = None;
    let mut parsed: Vec<(Role, String)> = Vec::new();
    let mut current: Option<(Role, Vec<String>)> = None;
    let mut saw_heading = false;
    let mut in_fence = false;
    let mut preamble = false;
    let mut message_count = 0usize;

    let flush = |current: &mut Option<(Role, Vec<String>)>, parsed: &mut Vec<(Role, String)>| {
        if let Some((role, lines)) = current.take() {
            parsed.push((role, lines.join("\n").trim().to_string()));
        }
    };

    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix('\\')
            && (rest == "## You" || rest == "## Hearth")
        {
            if let Some((_, lines)) = current.as_mut() {
                if let Some(pos) = line.find("\\## ") {
                    let mut restored = line.to_string();
                    restored.remove(pos);
                    lines.push(restored);
                } else {
                    lines.push(rest.to_string());
                }
            }
            continue;
        }
        let fence_marker = trimmed.starts_with("```") || trimmed.starts_with("~~~");
        if in_fence {
            if let Some((_, lines)) = current.as_mut() {
                lines.push(line.to_string());
            }
            if fence_marker {
                in_fence = false;
            }
            continue;
        }
        if fence_marker {
            in_fence = true;
            if let Some((_, lines)) = current.as_mut() {
                lines.push(line.to_string());
            }
            continue;
        }
        if trimmed == "## You" || trimmed == "## Hearth" {
            flush(&mut current, &mut parsed);
            message_count += 1;
            if message_count > MAX_IMPORT_MESSAGES {
                return Err(StoreError::InvalidInput(
                    "too many messages in import".into(),
                ));
            }
            let role = if trimmed == "## You" {
                Role::User
            } else {
                Role::Assistant
            };
            current = Some((role, Vec::new()));
            saw_heading = true;
        } else if let Some(rest) = trimmed.strip_prefix("# ")
            && title.is_none()
            && current.is_none()
            && !saw_heading
        {
            title = Some(rest.trim().to_string());
        } else if let Some((_, lines)) = current.as_mut() {
            lines.push(line.to_string());
        } else if !trimmed.is_empty() {
            preamble = true;
        }
    }
    flush(&mut current, &mut parsed);
    parsed.retain(|(_, content)| !content.trim().is_empty());
    if preamble {
        return Err(StoreError::InvalidInput(
            "unexpected text before the first '## You' / '## Hearth' section".into(),
        ));
    }
    if !saw_heading || parsed.is_empty() {
        return Err(StoreError::InvalidInput(
            "no Hearth message sections found in Markdown".into(),
        ));
    }

    let title = title
        .filter(|t| !t.is_empty())
        .or_else(|| parsed.first().map(|(_, content)| title_from_text(content)))
        .unwrap_or_else(|| "Imported chat".to_string());
    let messages: Vec<NewMessage> = parsed
        .into_iter()
        .map(|(role, content)| NewMessage {
            role,
            content,
            status: MessageStatus::Complete,
            created_at: 0,
        })
        .collect();
    store.create_conversation_with_messages(&title, false, DEFAULT_MODEL_ID, &messages)
}

fn escape_section_line(line: &str) -> String {
    let trimmed = line.trim();
    if (trimmed == "## You" || trimmed == "## Hearth")
        && let Some(pos) = line.find("## ")
    {
        let mut escaped = line.to_string();
        escaped.insert(pos, '\\');
        return escaped;
    }
    line.to_string()
}

fn active_messages(
    store: &Store,
    conversation: &Conversation,
) -> Result<Vec<crate::models::Message>> {
    let all = store.list_messages(&conversation.id)?;
    let leaf = conversation
        .active_leaf_id
        .clone()
        .or_else(|| all.last().map(|m| m.id.clone()));
    Ok(thread_path(&all, leaf.as_deref()))
}
