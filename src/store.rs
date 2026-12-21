//! SQLite persistence: migrations, CRUD, branching message tree, search, and settings.

use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension, params};
use thiserror::Error;

use crate::attachments::Attachment;
use crate::models::{
    ApprovalRecord, Assistant, Automation, AutomationRun, BackgroundJob, CanvasDocument,
    Conversation, McpServer, Memory, Message, MessageStatus, Project, Role, SearchHit, Settings,
    new_id, now_ms,
};
use crate::providers::ToolTrace;
use crate::search::{escape_like, make_snippet};

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("database error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("file system error: {0}")]
    Io(#[from] std::io::Error),
    #[error("settings JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("invalid input: {0}")]
    InvalidInput(String),
    #[error("invalid stored data: {0}")]
    InvalidData(String),
}

pub type Result<T> = std::result::Result<T, StoreError>;

/// Ordered `(title, url)` citation pairs for one message.
pub type CitationList = Vec<(String, String)>;
/// Grouped citations per message id.
pub type MessageCitationGroup = (String, CitationList);

/// One message supplied to `create_conversation_with_messages` (atomic import).
#[derive(Debug, Clone)]
pub struct NewMessage {
    pub role: Role,
    pub content: String,
    pub status: MessageStatus,
    pub created_at: i64,
}

#[derive(Debug, Clone)]
pub struct ConversationOptions {
    pub provider: String,
    pub model_id: String,
    pub reasoning_effort: String,
    pub system_prompt: String,
    pub web_search: bool,
    pub image_generation: bool,
    pub code_interpreter: bool,
    pub temporary: bool,
}

impl Default for ConversationOptions {
    fn default() -> Self {
        Self {
            provider: "stub".into(),
            model_id: crate::providers::stub::DEFAULT_MODEL_ID.into(),
            reasoning_effort: String::new(),
            system_prompt: String::new(),
            web_search: false,
            image_generation: false,
            code_interpreter: false,
            temporary: false,
        }
    }
}

const MIGRATIONS: &[&str] = &[
    r#"
    CREATE TABLE projects (
        id TEXT PRIMARY KEY,
        name TEXT NOT NULL,
        created_at INTEGER NOT NULL,
        updated_at INTEGER NOT NULL
    );

    CREATE TABLE conversations (
        id TEXT PRIMARY KEY,
        title TEXT NOT NULL,
        project_id TEXT REFERENCES projects(id) ON DELETE SET NULL,
        pinned INTEGER NOT NULL DEFAULT 0,
        model_id TEXT NOT NULL,
        active_leaf_id TEXT,
        created_at INTEGER NOT NULL,
        updated_at INTEGER NOT NULL
    );

    CREATE TABLE messages (
        id TEXT PRIMARY KEY,
        conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
        parent_id TEXT REFERENCES messages(id) ON DELETE CASCADE,
        role TEXT NOT NULL CHECK (role IN ('user', 'assistant')),
        content TEXT NOT NULL,
        status TEXT NOT NULL,
        model_id TEXT,
        attempt INTEGER NOT NULL DEFAULT 0,
        created_at INTEGER NOT NULL,
        updated_at INTEGER NOT NULL
    );

    CREATE INDEX idx_messages_conversation ON messages(conversation_id);
    CREATE INDEX idx_messages_parent ON messages(parent_id);
    CREATE INDEX idx_conversations_updated ON conversations(updated_at DESC);
    CREATE INDEX idx_conversations_project ON conversations(project_id);

    CREATE TABLE settings (
        key TEXT PRIMARY KEY,
        value TEXT NOT NULL
    );
"#,
    r#"
    ALTER TABLE conversations ADD COLUMN provider TEXT NOT NULL DEFAULT 'stub';
    ALTER TABLE conversations ADD COLUMN reasoning_effort TEXT NOT NULL DEFAULT '';
    ALTER TABLE conversations ADD COLUMN system_prompt TEXT NOT NULL DEFAULT '';
    ALTER TABLE conversations ADD COLUMN web_search INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE conversations ADD COLUMN image_generation INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE conversations ADD COLUMN code_interpreter INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE conversations ADD COLUMN temporary INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE messages ADD COLUMN response_id TEXT;
    ALTER TABLE messages ADD COLUMN reasoning TEXT NOT NULL DEFAULT '';
    ALTER TABLE messages ADD COLUMN usage_input INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE messages ADD COLUMN usage_output INTEGER NOT NULL DEFAULT 0;
    ALTER TABLE messages ADD COLUMN error TEXT;
"#,
    r#"
    CREATE TABLE attachments (
        id TEXT PRIMARY KEY,
        conversation_id TEXT NOT NULL REFERENCES conversations(id) ON DELETE CASCADE,
        message_id TEXT REFERENCES messages(id) ON DELETE CASCADE,
        kind TEXT NOT NULL,
        filename TEXT NOT NULL,
        path TEXT NOT NULL,
        mime TEXT NOT NULL,
        size_bytes INTEGER NOT NULL DEFAULT 0,
        width INTEGER,
        height INTEGER,
        created_at INTEGER NOT NULL
    );
    CREATE INDEX idx_attachments_conversation ON attachments(conversation_id);
    CREATE INDEX idx_attachments_message ON attachments(message_id);

    CREATE TABLE message_citations (
        message_id TEXT NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
        position INTEGER NOT NULL,
        title TEXT NOT NULL,
        url TEXT NOT NULL,
        PRIMARY KEY (message_id, position)
    );
"#,
    r#"
    CREATE TABLE message_tools (
        message_id TEXT NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
        position INTEGER NOT NULL,
        tool_id TEXT NOT NULL,
        name TEXT NOT NULL,
        status TEXT NOT NULL,
        detail TEXT NOT NULL,
        PRIMARY KEY (message_id, position)
    );

    CREATE TABLE message_approvals (
        message_id TEXT NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
        approval_id TEXT NOT NULL,
        position INTEGER NOT NULL,
        name TEXT NOT NULL,
        arguments TEXT NOT NULL,
        status TEXT NOT NULL DEFAULT 'pending',
        PRIMARY KEY (message_id, approval_id)
    );

    CREATE TABLE background_jobs (
        id TEXT PRIMARY KEY,
        response_id TEXT,
        conversation_id TEXT,
        title TEXT NOT NULL,
        prompt TEXT NOT NULL,
        model TEXT NOT NULL,
        status TEXT NOT NULL,
        result_text TEXT NOT NULL DEFAULT '',
        error TEXT,
        created_at INTEGER NOT NULL,
        updated_at INTEGER NOT NULL
    );

    CREATE TABLE mcp_servers (
        id TEXT PRIMARY KEY,
        label TEXT NOT NULL,
        url TEXT NOT NULL,
        require_approval TEXT NOT NULL DEFAULT 'never',
        enabled INTEGER NOT NULL DEFAULT 1,
        created_at INTEGER NOT NULL,
        updated_at INTEGER NOT NULL
    );
"#,
    r#"
    CREATE TABLE memories (
        id TEXT PRIMARY KEY,
        content TEXT NOT NULL,
        enabled INTEGER NOT NULL DEFAULT 1,
        created_at INTEGER NOT NULL,
        updated_at INTEGER NOT NULL
    );

    CREATE TABLE assistants (
        id TEXT PRIMARY KEY,
        name TEXT NOT NULL,
        description TEXT NOT NULL DEFAULT '',
        instructions TEXT NOT NULL DEFAULT '',
        model_id TEXT NOT NULL DEFAULT '',
        reasoning_effort TEXT NOT NULL DEFAULT '',
        web_search INTEGER NOT NULL DEFAULT 0,
        image_generation INTEGER NOT NULL DEFAULT 0,
        code_interpreter INTEGER NOT NULL DEFAULT 0,
        code_tool TEXT NOT NULL DEFAULT 'code_interpreter',
        vector_store_id TEXT NOT NULL DEFAULT '',
        created_at INTEGER NOT NULL,
        updated_at INTEGER NOT NULL
    );

    CREATE TABLE documents (
        id TEXT PRIMARY KEY,
        title TEXT NOT NULL,
        language TEXT NOT NULL DEFAULT 'markdown',
        content TEXT NOT NULL DEFAULT '',
        created_at INTEGER NOT NULL,
        updated_at INTEGER NOT NULL
    );

    CREATE TABLE automations (
        id TEXT PRIMARY KEY,
        name TEXT NOT NULL,
        prompt TEXT NOT NULL,
        interval_minutes INTEGER NOT NULL DEFAULT 60,
        model_id TEXT NOT NULL DEFAULT '',
        web_search INTEGER NOT NULL DEFAULT 0,
        image_generation INTEGER NOT NULL DEFAULT 0,
        code_interpreter INTEGER NOT NULL DEFAULT 0,
        enabled INTEGER NOT NULL DEFAULT 1,
        next_run_at INTEGER,
        created_at INTEGER NOT NULL,
        updated_at INTEGER NOT NULL
    );

    CREATE TABLE automation_runs (
        id TEXT PRIMARY KEY,
        automation_id TEXT NOT NULL REFERENCES automations(id) ON DELETE CASCADE,
        status TEXT NOT NULL,
        result_text TEXT NOT NULL DEFAULT '',
        error TEXT,
        started_at INTEGER NOT NULL,
        finished_at INTEGER
    );
    CREATE INDEX idx_automation_runs_automation ON automation_runs(automation_id, started_at DESC);
"#,
];

/// Local SQLite store for Hearth.
pub struct Store {
    conn: Connection,
    path: PathBuf,
    fts_enabled: bool,
}

impl Store {
    /// Open (creating if necessary) the database inside `data_dir`.
    pub fn open(data_dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(data_dir)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(data_dir, std::fs::Permissions::from_mode(0o700));
        }
        let path = data_dir.join("hearth.db");
        let mut conn = Connection::open(&path)?;
        configure(&conn)?;
        migrate(&mut conn)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        }
        let fts_enabled = init_fts(&conn)?;
        Ok(Self {
            conn,
            path,
            fts_enabled,
        })
    }

    /// Open an isolated in-memory database (used by tests and previews).
    pub fn open_in_memory() -> Result<Self> {
        let mut conn = Connection::open_in_memory()?;
        configure(&conn)?;
        migrate(&mut conn)?;
        let fts_enabled = init_fts(&conn)?;
        Ok(Self {
            conn,
            path: PathBuf::from(":memory:"),
            fts_enabled,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Whether SQLite FTS5 is available and the message index is active.
    pub fn fts_enabled(&self) -> bool {
        self.fts_enabled
    }

    // ----- Projects -----

    pub fn create_project(&mut self, name: &str) -> Result<Project> {
        let name = name.trim();
        if name.is_empty() {
            return Err(StoreError::InvalidInput(
                "project name cannot be empty".into(),
            ));
        }
        let id = new_id();
        let now = now_ms();
        self.conn.execute(
            "INSERT INTO projects (id, name, created_at, updated_at) VALUES (?1, ?2, ?3, ?3)",
            params![id, name, now],
        )?;
        Ok(Project {
            id,
            name: name.to_string(),
            created_at: now,
            updated_at: now,
        })
    }

    pub fn list_projects(&self) -> Result<Vec<Project>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name, created_at, updated_at FROM projects ORDER BY created_at ASC, rowid ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(Project {
                id: row.get(0)?,
                name: row.get(1)?,
                created_at: row.get(2)?,
                updated_at: row.get(3)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn get_project(&self, id: &str) -> Result<Project> {
        self.conn
            .query_row(
                "SELECT id, name, created_at, updated_at FROM projects WHERE id = ?1",
                params![id],
                |row| {
                    Ok(Project {
                        id: row.get(0)?,
                        name: row.get(1)?,
                        created_at: row.get(2)?,
                        updated_at: row.get(3)?,
                    })
                },
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound(format!("project {id}")))
    }

    pub fn rename_project(&mut self, id: &str, name: &str) -> Result<Project> {
        let name = name.trim();
        if name.is_empty() {
            return Err(StoreError::InvalidInput(
                "project name cannot be empty".into(),
            ));
        }
        let changed = self.conn.execute(
            "UPDATE projects SET name = ?1, updated_at = ?2 WHERE id = ?3",
            params![name, now_ms(), id],
        )?;
        if changed == 0 {
            return Err(StoreError::NotFound(format!("project {id}")));
        }
        self.get_project(id)
    }

    pub fn delete_project(&mut self, id: &str) -> Result<()> {
        let tx = self.conn.transaction()?;
        let now = now_ms();
        tx.execute(
            "UPDATE conversations SET project_id = NULL, updated_at = ?1 WHERE project_id = ?2",
            params![now, id],
        )?;
        let changed = tx.execute("DELETE FROM projects WHERE id = ?1", params![id])?;
        if changed == 0 {
            return Err(StoreError::NotFound(format!("project {id}")));
        }
        tx.commit()?;
        Ok(())
    }

    // ----- Conversations -----

    pub fn create_conversation(
        &mut self,
        title: Option<&str>,
        project_id: Option<&str>,
        model_id: &str,
    ) -> Result<Conversation> {
        let mut options = ConversationOptions::default();
        if !model_id.trim().is_empty() {
            options.model_id = model_id.trim().to_string();
        }
        self.create_conversation_with_options(title, project_id, options)
    }

    pub fn create_conversation_with_options(
        &mut self,
        title: Option<&str>,
        project_id: Option<&str>,
        options: ConversationOptions,
    ) -> Result<Conversation> {
        let title = title
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .unwrap_or("New chat");
        let provider = if options.provider.trim().is_empty() {
            "stub".to_string()
        } else {
            options.provider.trim().to_string()
        };
        let model_id = normalize_model_for(&provider, &options.model_id);
        let id = new_id();
        let now = now_ms();
        self.conn.execute(
            "INSERT INTO conversations (id, title, project_id, pinned, provider, model_id, reasoning_effort, system_prompt, web_search, image_generation, code_interpreter, temporary, active_leaf_id, created_at, updated_at)
             VALUES (?1, ?2, ?3, 0, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, NULL, ?12, ?12)",
            params![
                id,
                title,
                project_id,
                provider,
                model_id,
                options.reasoning_effort.trim(),
                options.system_prompt.trim(),
                options.web_search as i64,
                options.image_generation as i64,
                options.code_interpreter as i64,
                options.temporary as i64,
                now
            ],
        )?;
        Ok(Conversation {
            id,
            title: title.to_string(),
            project_id: project_id.map(str::to_string),
            pinned: false,
            provider,
            model_id,
            reasoning_effort: options.reasoning_effort.trim().to_string(),
            system_prompt: options.system_prompt.trim().to_string(),
            web_search: options.web_search,
            image_generation: options.image_generation,
            code_interpreter: options.code_interpreter,
            temporary: options.temporary,
            active_leaf_id: None,
            created_at: now,
            updated_at: now,
        })
    }

    pub fn list_conversations(&self, project_filter: Option<&str>) -> Result<Vec<Conversation>> {
        let mut out = Vec::new();
        match project_filter {
            Some(project_id) => {
                let mut stmt = self.conn.prepare(
                    "SELECT id, title, project_id, pinned, provider, model_id, reasoning_effort, system_prompt, web_search, image_generation, code_interpreter, temporary, active_leaf_id, created_at, updated_at
                     FROM conversations WHERE project_id = ?1 AND temporary = 0
                     ORDER BY pinned DESC, updated_at DESC, rowid DESC",
                )?;
                let rows = stmt.query_map(params![project_id], row_to_conversation_raw)?;
                for row in rows {
                    out.push(conversation_from_raw(row?)?);
                }
            }
            None => {
                let mut stmt = self.conn.prepare(
                    "SELECT id, title, project_id, pinned, provider, model_id, reasoning_effort, system_prompt, web_search, image_generation, code_interpreter, temporary, active_leaf_id, created_at, updated_at
                     FROM conversations WHERE temporary = 0
                     ORDER BY pinned DESC, updated_at DESC, rowid DESC",
                )?;
                let rows = stmt.query_map([], row_to_conversation_raw)?;
                for row in rows {
                    out.push(conversation_from_raw(row?)?);
                }
            }
        }
        Ok(out)
    }

    pub fn get_conversation(&self, id: &str) -> Result<Conversation> {
        let raw = self
            .conn
            .query_row(
                "SELECT id, title, project_id, pinned, provider, model_id, reasoning_effort, system_prompt, web_search, image_generation, code_interpreter, temporary, active_leaf_id, created_at, updated_at
                 FROM conversations WHERE id = ?1",
                params![id],
                row_to_conversation_raw,
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound(format!("conversation {id}")))?;
        conversation_from_raw(raw)
    }

    pub fn rename_conversation(&mut self, id: &str, title: &str) -> Result<()> {
        let title = title.trim();
        if title.is_empty() {
            return Err(StoreError::InvalidInput(
                "conversation title cannot be empty".into(),
            ));
        }
        let changed = self.conn.execute(
            "UPDATE conversations SET title = ?1, updated_at = ?2 WHERE id = ?3",
            params![title, now_ms(), id],
        )?;
        if changed == 0 {
            return Err(StoreError::NotFound(format!("conversation {id}")));
        }
        Ok(())
    }

    pub fn set_pinned(&mut self, id: &str, pinned: bool) -> Result<()> {
        let changed = self.conn.execute(
            "UPDATE conversations SET pinned = ?1, updated_at = ?2 WHERE id = ?3",
            params![pinned as i64, now_ms(), id],
        )?;
        if changed == 0 {
            return Err(StoreError::NotFound(format!("conversation {id}")));
        }
        Ok(())
    }

    pub fn set_conversation_project(&mut self, id: &str, project_id: Option<&str>) -> Result<()> {
        let changed = self.conn.execute(
            "UPDATE conversations SET project_id = ?1, updated_at = ?2 WHERE id = ?3",
            params![project_id, now_ms(), id],
        )?;
        if changed == 0 {
            return Err(StoreError::NotFound(format!("conversation {id}")));
        }
        Ok(())
    }

    pub fn set_conversation_model(&mut self, id: &str, model_id: &str) -> Result<()> {
        let model_id = model_id.trim().to_string();
        let changed = self.conn.execute(
            "UPDATE conversations SET model_id = ?1, updated_at = ?2 WHERE id = ?3",
            params![model_id, now_ms(), id],
        )?;
        if changed == 0 {
            return Err(StoreError::NotFound(format!("conversation {id}")));
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn set_conversation_config(
        &mut self,
        id: &str,
        model_id: &str,
        reasoning_effort: &str,
        system_prompt: &str,
        web_search: bool,
        image_generation: bool,
        code_interpreter: bool,
    ) -> Result<()> {
        let changed = self.conn.execute(
            "UPDATE conversations SET model_id = ?1, reasoning_effort = ?2, system_prompt = ?3, web_search = ?4, image_generation = ?5, code_interpreter = ?6, updated_at = ?7 WHERE id = ?8",
            params![
                model_id.trim(),
                reasoning_effort.trim(),
                system_prompt.trim(),
                web_search as i64,
                image_generation as i64,
                code_interpreter as i64,
                now_ms(),
                id
            ],
        )?;
        if changed == 0 {
            return Err(StoreError::NotFound(format!("conversation {id}")));
        }
        Ok(())
    }

    pub fn set_active_leaf(
        &mut self,
        conversation_id: &str,
        message_id: Option<&str>,
    ) -> Result<()> {
        if let Some(message_id) = message_id {
            let owner: Option<String> = self
                .conn
                .query_row(
                    "SELECT conversation_id FROM messages WHERE id = ?1",
                    params![message_id],
                    |row| row.get(0),
                )
                .optional()?;
            if owner.as_deref() != Some(conversation_id) {
                return Err(StoreError::InvalidInput(
                    "active message does not belong to this conversation".into(),
                ));
            }
        }
        let changed = self.conn.execute(
            "UPDATE conversations SET active_leaf_id = ?1, updated_at = ?2 WHERE id = ?3",
            params![message_id, now_ms(), conversation_id],
        )?;
        if changed == 0 {
            return Err(StoreError::NotFound(format!(
                "conversation {conversation_id}"
            )));
        }
        Ok(())
    }

    pub fn delete_conversation(&mut self, id: &str) -> Result<()> {
        let tx = self.conn.transaction()?;
        if self.fts_enabled {
            tx.execute(
                "DELETE FROM messages_fts WHERE message_id IN (SELECT id FROM messages WHERE conversation_id = ?1)",
                params![id],
            )?;
        }
        let changed = tx.execute("DELETE FROM conversations WHERE id = ?1", params![id])?;
        if changed == 0 {
            return Err(StoreError::NotFound(format!("conversation {id}")));
        }
        tx.commit()?;
        Ok(())
    }

    /// Atomically create a conversation with a linear message thread (used by imports).
    pub fn create_conversation_with_messages(
        &mut self,
        title: &str,
        pinned: bool,
        model_id: &str,
        messages: &[NewMessage],
    ) -> Result<Conversation> {
        let title = title.trim();
        let title = if title.is_empty() { "New chat" } else { title };
        let model_id = normalize_model_for("stub", model_id);
        let id = new_id();
        let now = now_ms();
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO conversations (id, title, project_id, pinned, provider, model_id, active_leaf_id, created_at, updated_at)
             VALUES (?1, ?2, NULL, ?3, 'stub', ?4, NULL, ?5, ?5)",
            params![id, title, pinned as i64, model_id, now],
        )?;
        let mut parent_id: Option<String> = None;
        let mut active_leaf_id: Option<String> = None;
        for (index, source) in messages.iter().enumerate() {
            let timestamp = if source.created_at > 0 {
                source.created_at
            } else {
                now.saturating_add(index as i64)
            };
            let message = Message {
                id: new_id(),
                conversation_id: id.clone(),
                parent_id: parent_id.clone(),
                role: source.role,
                content: source.content.clone(),
                status: source.status,
                model_id: Some(model_id.clone()),
                attempt: 0,
                response_id: None,
                reasoning: String::new(),
                usage_input: 0,
                usage_output: 0,
                error: None,
                created_at: timestamp,
                updated_at: timestamp,
            };
            insert_message_tx(&tx, self.fts_enabled, &message)?;
            parent_id = Some(message.id.clone());
            active_leaf_id = parent_id.clone();
        }
        tx.execute(
            "UPDATE conversations SET active_leaf_id = ?1, updated_at = ?2 WHERE id = ?3",
            params![active_leaf_id, now, id],
        )?;
        tx.commit()?;
        Ok(Conversation {
            id,
            title: title.to_string(),
            project_id: None,
            pinned,
            provider: "stub".to_string(),
            model_id,
            reasoning_effort: String::new(),
            system_prompt: String::new(),
            web_search: false,
            image_generation: false,
            code_interpreter: false,
            temporary: false,
            active_leaf_id,
            created_at: now,
            updated_at: now,
        })
    }

    // ----- Messages -----

    #[allow(clippy::too_many_arguments)]
    pub fn create_message(
        &mut self,
        conversation_id: &str,
        parent_id: Option<&str>,
        role: Role,
        content: &str,
        status: MessageStatus,
        model_id: Option<&str>,
        attempt: u32,
    ) -> Result<Message> {
        let now = now_ms();
        let message = Message {
            id: new_id(),
            conversation_id: conversation_id.to_string(),
            parent_id: parent_id.map(str::to_string),
            role,
            content: content.to_string(),
            status,
            model_id: model_id.map(str::to_string),
            attempt,
            response_id: None,
            reasoning: String::new(),
            usage_input: 0,
            usage_output: 0,
            error: None,
            created_at: now,
            updated_at: now,
        };
        self.insert_message(&message)?;
        Ok(message)
    }

    /// Create a message and make it the conversation's active leaf in one transaction.
    #[allow(clippy::too_many_arguments)]
    pub fn create_message_activated(
        &mut self,
        conversation_id: &str,
        parent_id: Option<&str>,
        role: Role,
        content: &str,
        status: MessageStatus,
        model_id: Option<&str>,
        attempt: u32,
    ) -> Result<Message> {
        let now = now_ms();
        let message = Message {
            id: new_id(),
            conversation_id: conversation_id.to_string(),
            parent_id: parent_id.map(str::to_string),
            role,
            content: content.to_string(),
            status,
            model_id: model_id.map(str::to_string),
            attempt,
            response_id: None,
            reasoning: String::new(),
            usage_input: 0,
            usage_output: 0,
            error: None,
            created_at: now,
            updated_at: now,
        };
        let tx = self.conn.transaction()?;
        insert_message_tx(&tx, self.fts_enabled, &message)?;
        let changed = tx.execute(
            "UPDATE conversations SET active_leaf_id = ?1, updated_at = ?2 WHERE id = ?3",
            params![message.id, now_ms(), conversation_id],
        )?;
        if changed == 0 {
            return Err(StoreError::NotFound(format!(
                "conversation {conversation_id}"
            )));
        }
        tx.commit()?;
        Ok(message)
    }

    pub fn insert_message(&mut self, message: &Message) -> Result<()> {
        let tx = self.conn.transaction()?;
        insert_message_tx(&tx, self.fts_enabled, message)?;
        tx.commit()?;
        Ok(())
    }

    pub fn get_message(&self, id: &str) -> Result<Message> {
        let raw = self
            .conn
            .query_row(
                "SELECT id, conversation_id, parent_id, role, content, status, model_id, attempt, response_id, reasoning, usage_input, usage_output, error, created_at, updated_at
                 FROM messages WHERE id = ?1",
                params![id],
                row_to_message_raw,
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound(format!("message {id}")))?;
        message_from_raw(raw)
    }

    pub fn list_messages(&self, conversation_id: &str) -> Result<Vec<Message>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, conversation_id, parent_id, role, content, status, model_id, attempt, response_id, reasoning, usage_input, usage_output, error, created_at, updated_at
             FROM messages WHERE conversation_id = ?1 ORDER BY rowid ASC",
        )?;
        let rows = stmt.query_map(params![conversation_id], row_to_message_raw)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(message_from_raw(row?)?);
        }
        Ok(out)
    }

    pub fn update_message(&mut self, id: &str, content: &str, status: MessageStatus) -> Result<()> {
        let tx = self.conn.transaction()?;
        let changed = tx.execute(
            "UPDATE messages SET content = ?1, status = ?2, updated_at = ?3 WHERE id = ?4",
            params![content, status.as_str(), now_ms(), id],
        )?;
        if changed == 0 {
            return Err(StoreError::NotFound(format!("message {id}")));
        }
        sync_fts_tx(&tx, self.fts_enabled, id, Some(content))?;
        tx.commit()?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_message_result(
        &mut self,
        id: &str,
        content: &str,
        status: MessageStatus,
        response_id: Option<&str>,
        reasoning: &str,
        usage_input: i64,
        usage_output: i64,
        error: Option<&str>,
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        let changed = tx.execute(
            "UPDATE messages SET content = ?1, status = ?2, response_id = ?3, reasoning = ?4, usage_input = ?5, usage_output = ?6, error = ?7, updated_at = ?8 WHERE id = ?9",
            params![
                content,
                status.as_str(),
                response_id,
                reasoning,
                usage_input,
                usage_output,
                error,
                now_ms(),
                id
            ],
        )?;
        if changed == 0 {
            return Err(StoreError::NotFound(format!("message {id}")));
        }
        sync_fts_tx(&tx, self.fts_enabled, id, Some(content))?;
        tx.commit()?;
        Ok(())
    }

    // ----- Attachments and citations -----

    pub fn add_message_attachments(
        &mut self,
        conversation_id: &str,
        message_id: &str,
        attachments: &[Attachment],
    ) -> Result<()> {
        if attachments.is_empty() {
            return Ok(());
        }
        let tx = self.conn.transaction()?;
        for attachment in attachments {
            tx.execute(
                "INSERT INTO attachments (id, conversation_id, message_id, kind, filename, path, mime, size_bytes, width, height, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    attachment.id,
                    conversation_id,
                    message_id,
                    attachment.kind,
                    attachment.filename,
                    attachment.path,
                    attachment.mime,
                    attachment.size_bytes,
                    attachment.width,
                    attachment.height,
                    attachment.created_at
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn list_attachments(&self, conversation_id: &str) -> Result<Vec<Attachment>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, conversation_id, message_id, kind, filename, path, mime, size_bytes, width, height, created_at
             FROM attachments WHERE conversation_id = ?1 ORDER BY created_at ASC, rowid ASC",
        )?;
        let rows = stmt.query_map(params![conversation_id], row_to_attachment)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn list_message_attachments(&self, message_id: &str) -> Result<Vec<Attachment>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, conversation_id, message_id, kind, filename, path, mime, size_bytes, width, height, created_at
             FROM attachments WHERE message_id = ?1 ORDER BY created_at ASC, rowid ASC",
        )?;
        let rows = stmt.query_map(params![message_id], row_to_attachment)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn replace_message_citations(
        &mut self,
        message_id: &str,
        citations: &[(String, String)],
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        let exists: bool = tx
            .query_row(
                "SELECT 1 FROM messages WHERE id = ?1",
                params![message_id],
                |_| Ok(true),
            )
            .optional()?
            .unwrap_or(false);
        if !exists {
            return Err(StoreError::NotFound(format!("message {message_id}")));
        }
        tx.execute(
            "DELETE FROM message_citations WHERE message_id = ?1",
            params![message_id],
        )?;
        for (position, (title, url)) in citations.iter().enumerate() {
            tx.execute(
                "INSERT INTO message_citations (message_id, position, title, url) VALUES (?1, ?2, ?3, ?4)",
                params![message_id, position as i64, title, url],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn list_message_citations(&self, message_id: &str) -> Result<CitationList> {
        let mut stmt = self.conn.prepare(
            "SELECT title, url FROM message_citations WHERE message_id = ?1 ORDER BY position ASC",
        )?;
        let rows = stmt.query_map(params![message_id], |row| Ok((row.get(0)?, row.get(1)?)))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn list_citations_for_conversation(
        &self,
        conversation_id: &str,
    ) -> Result<Vec<MessageCitationGroup>> {
        let mut stmt = self.conn.prepare(
            "SELECT mc.message_id, mc.title, mc.url
             FROM message_citations mc
             JOIN messages m ON m.id = mc.message_id
             WHERE m.conversation_id = ?1
             ORDER BY mc.message_id ASC, mc.position ASC",
        )?;
        let rows = stmt.query_map(params![conversation_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        let mut grouped: Vec<MessageCitationGroup> = Vec::new();
        for row in rows {
            let (message_id, title, url) = row?;
            match grouped.last_mut() {
                Some((last_id, items)) if *last_id == message_id => {
                    items.push((title, url));
                }
                _ => grouped.push((message_id, vec![(title, url)])),
            }
        }
        Ok(grouped)
    }

    // ----- Tool traces, approvals, background jobs, MCP servers -----

    pub fn replace_message_tools(&mut self, message_id: &str, tools: &[ToolTrace]) -> Result<()> {
        let tx = self.conn.transaction()?;
        let exists: bool = tx
            .query_row(
                "SELECT 1 FROM messages WHERE id = ?1",
                params![message_id],
                |_| Ok(true),
            )
            .optional()?
            .unwrap_or(false);
        if !exists {
            return Err(StoreError::NotFound(format!("message {message_id}")));
        }
        tx.execute(
            "DELETE FROM message_tools WHERE message_id = ?1",
            params![message_id],
        )?;
        for (position, tool) in tools.iter().enumerate() {
            tx.execute(
                "INSERT INTO message_tools (message_id, position, tool_id, name, status, detail) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    message_id,
                    position as i64,
                    tool.id,
                    tool.name,
                    tool.status,
                    tool.detail
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn list_message_tools(&self, message_id: &str) -> Result<Vec<ToolTrace>> {
        let mut stmt = self.conn.prepare(
            "SELECT tool_id, name, status, detail FROM message_tools WHERE message_id = ?1 ORDER BY position ASC",
        )?;
        let rows = stmt.query_map(params![message_id], |row| {
            Ok(ToolTrace {
                id: row.get(0)?,
                name: row.get(1)?,
                status: row.get(2)?,
                detail: row.get(3)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn list_tools_for_conversation(
        &self,
        conversation_id: &str,
    ) -> Result<Vec<(String, Vec<ToolTrace>)>> {
        let mut stmt = self.conn.prepare(
            "SELECT mt.message_id, mt.tool_id, mt.name, mt.status, mt.detail
             FROM message_tools mt JOIN messages m ON m.id = mt.message_id
             WHERE m.conversation_id = ?1 ORDER BY mt.message_id ASC, mt.position ASC",
        )?;
        let rows = stmt.query_map(params![conversation_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                ToolTrace {
                    id: row.get(1)?,
                    name: row.get(2)?,
                    status: row.get(3)?,
                    detail: row.get(4)?,
                },
            ))
        })?;
        let mut grouped: Vec<(String, Vec<ToolTrace>)> = Vec::new();
        for row in rows {
            let (message_id, tool) = row?;
            match grouped.last_mut() {
                Some((last_id, items)) if *last_id == message_id => items.push(tool),
                _ => grouped.push((message_id, vec![tool])),
            }
        }
        Ok(grouped)
    }

    pub fn replace_message_approvals(
        &mut self,
        message_id: &str,
        approvals: &[ApprovalRecord],
    ) -> Result<()> {
        let tx = self.conn.transaction()?;
        let exists: bool = tx
            .query_row(
                "SELECT 1 FROM messages WHERE id = ?1",
                params![message_id],
                |_| Ok(true),
            )
            .optional()?
            .unwrap_or(false);
        if !exists {
            return Err(StoreError::NotFound(format!("message {message_id}")));
        }
        tx.execute(
            "DELETE FROM message_approvals WHERE message_id = ?1",
            params![message_id],
        )?;
        for (position, approval) in approvals.iter().enumerate() {
            tx.execute(
                "INSERT INTO message_approvals (message_id, approval_id, position, name, arguments, status) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    message_id,
                    approval.id,
                    position as i64,
                    approval.name,
                    approval.arguments,
                    approval.status
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn update_message_approval_status(
        &mut self,
        message_id: &str,
        approval_id: &str,
        status: &str,
    ) -> Result<()> {
        let changed = self.conn.execute(
            "UPDATE message_approvals SET status = ?1 WHERE message_id = ?2 AND approval_id = ?3",
            params![status, message_id, approval_id],
        )?;
        if changed == 0 {
            return Err(StoreError::NotFound(format!(
                "approval {approval_id} on message {message_id}"
            )));
        }
        Ok(())
    }

    pub fn list_message_approvals(&self, message_id: &str) -> Result<Vec<ApprovalRecord>> {
        let mut stmt = self.conn.prepare(
            "SELECT approval_id, name, arguments, status FROM message_approvals WHERE message_id = ?1 ORDER BY position ASC",
        )?;
        let rows = stmt.query_map(params![message_id], |row| {
            Ok(ApprovalRecord {
                id: row.get(0)?,
                name: row.get(1)?,
                arguments: row.get(2)?,
                status: row.get(3)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn list_approvals_for_conversation(
        &self,
        conversation_id: &str,
    ) -> Result<Vec<(String, Vec<ApprovalRecord>)>> {
        let mut stmt = self.conn.prepare(
            "SELECT ma.message_id, ma.approval_id, ma.name, ma.arguments, ma.status
             FROM message_approvals ma JOIN messages m ON m.id = ma.message_id
             WHERE m.conversation_id = ?1 ORDER BY ma.message_id ASC, ma.position ASC",
        )?;
        let rows = stmt.query_map(params![conversation_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                ApprovalRecord {
                    id: row.get(1)?,
                    name: row.get(2)?,
                    arguments: row.get(3)?,
                    status: row.get(4)?,
                },
            ))
        })?;
        let mut grouped: Vec<(String, Vec<ApprovalRecord>)> = Vec::new();
        for row in rows {
            let (message_id, approval) = row?;
            match grouped.last_mut() {
                Some((last_id, items)) if *last_id == message_id => items.push(approval),
                _ => grouped.push((message_id, vec![approval])),
            }
        }
        Ok(grouped)
    }

    pub fn save_background_job(&mut self, job: &BackgroundJob) -> Result<()> {
        self.conn.execute(
            "INSERT INTO background_jobs (id, response_id, conversation_id, title, prompt, model, status, result_text, error, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
             ON CONFLICT(id) DO UPDATE SET response_id = excluded.response_id, conversation_id = excluded.conversation_id,
                title = excluded.title, prompt = excluded.prompt, model = excluded.model, status = excluded.status,
                result_text = excluded.result_text, error = excluded.error, updated_at = excluded.updated_at",
            params![
                job.id,
                job.response_id,
                job.conversation_id,
                job.title,
                job.prompt,
                job.model,
                job.status,
                job.result_text,
                job.error,
                job.created_at,
                job.updated_at
            ],
        )?;
        Ok(())
    }

    pub fn list_background_jobs(&self) -> Result<Vec<BackgroundJob>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, response_id, conversation_id, title, prompt, model, status, result_text, error, created_at, updated_at
             FROM background_jobs ORDER BY created_at DESC, rowid DESC",
        )?;
        let rows = stmt.query_map([], row_to_background_job)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn delete_background_job(&mut self, id: &str) -> Result<()> {
        let changed = self
            .conn
            .execute("DELETE FROM background_jobs WHERE id = ?1", params![id])?;
        if changed == 0 {
            return Err(StoreError::NotFound(format!("background job {id}")));
        }
        Ok(())
    }

    pub fn create_mcp_server(
        &mut self,
        label: &str,
        url: &str,
        require_approval: &str,
    ) -> Result<McpServer> {
        let (label, url, approval) = validate_mcp_fields(label, url, require_approval)?;
        let now = now_ms();
        let server = McpServer {
            id: new_id(),
            label,
            url,
            require_approval: approval,
            enabled: true,
            created_at: now,
            updated_at: now,
        };
        self.conn.execute(
            "INSERT INTO mcp_servers (id, label, url, require_approval, enabled, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                server.id,
                server.label,
                server.url,
                server.require_approval,
                server.enabled as i64,
                server.created_at,
                server.updated_at
            ],
        )?;
        Ok(server)
    }

    pub fn update_mcp_server(
        &mut self,
        id: &str,
        label: &str,
        url: &str,
        require_approval: &str,
        enabled: bool,
    ) -> Result<McpServer> {
        let (label, url, approval) = validate_mcp_fields(label, url, require_approval)?;
        let now = now_ms();
        let changed = self.conn.execute(
            "UPDATE mcp_servers SET label = ?1, url = ?2, require_approval = ?3, enabled = ?4, updated_at = ?5 WHERE id = ?6",
            params![label, url, approval, enabled as i64, now, id],
        )?;
        if changed == 0 {
            return Err(StoreError::NotFound(format!("MCP server {id}")));
        }
        let created_at: i64 = self.conn.query_row(
            "SELECT created_at FROM mcp_servers WHERE id = ?1",
            params![id],
            |row| row.get(0),
        )?;
        Ok(McpServer {
            id: id.to_string(),
            label,
            url,
            require_approval: approval,
            enabled,
            created_at,
            updated_at: now,
        })
    }

    pub fn delete_mcp_server(&mut self, id: &str) -> Result<()> {
        let changed = self
            .conn
            .execute("DELETE FROM mcp_servers WHERE id = ?1", params![id])?;
        if changed == 0 {
            return Err(StoreError::NotFound(format!("MCP server {id}")));
        }
        Ok(())
    }

    pub fn list_mcp_servers(&self) -> Result<Vec<McpServer>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, label, url, require_approval, enabled, created_at, updated_at FROM mcp_servers ORDER BY created_at ASC, rowid ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(McpServer {
                id: row.get(0)?,
                label: row.get(1)?,
                url: row.get(2)?,
                require_approval: row.get(3)?,
                enabled: row.get::<_, i64>(4)? != 0,
                created_at: row.get(5)?,
                updated_at: row.get(6)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    // ----- Memories -----

    pub fn list_memories(&self) -> Result<Vec<Memory>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, content, enabled, created_at, updated_at FROM memories ORDER BY created_at ASC, rowid ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(Memory {
                id: row.get(0)?,
                content: row.get(1)?,
                enabled: row.get::<_, i64>(2)? != 0,
                created_at: row.get(3)?,
                updated_at: row.get(4)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn create_memory(&mut self, content: &str) -> Result<Memory> {
        let content = content.trim();
        if content.is_empty() {
            return Err(StoreError::InvalidInput(
                "memory content cannot be empty".into(),
            ));
        }
        let now = now_ms();
        let memory = Memory {
            id: new_id(),
            content: content.to_string(),
            enabled: true,
            created_at: now,
            updated_at: now,
        };
        self.conn.execute(
            "INSERT INTO memories (id, content, enabled, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                memory.id,
                memory.content,
                memory.enabled as i64,
                memory.created_at,
                memory.updated_at
            ],
        )?;
        Ok(memory)
    }

    pub fn update_memory(&mut self, id: &str, content: &str, enabled: bool) -> Result<Memory> {
        let content = content.trim();
        if content.is_empty() {
            return Err(StoreError::InvalidInput(
                "memory content cannot be empty".into(),
            ));
        }
        let now = now_ms();
        let changed = self.conn.execute(
            "UPDATE memories SET content = ?1, enabled = ?2, updated_at = ?3 WHERE id = ?4",
            params![content, enabled as i64, now, id],
        )?;
        if changed == 0 {
            return Err(StoreError::NotFound(format!("memory {id}")));
        }
        let (created_at, stored_enabled): (i64, i64) = self.conn.query_row(
            "SELECT created_at, enabled FROM memories WHERE id = ?1",
            params![id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        Ok(Memory {
            id: id.to_string(),
            content: content.to_string(),
            enabled: stored_enabled != 0,
            created_at,
            updated_at: now,
        })
    }

    pub fn delete_memory(&mut self, id: &str) -> Result<()> {
        let changed = self
            .conn
            .execute("DELETE FROM memories WHERE id = ?1", params![id])?;
        if changed == 0 {
            return Err(StoreError::NotFound(format!("memory {id}")));
        }
        Ok(())
    }

    // ----- Assistants -----

    fn validate_assistant(input: &Assistant) -> Result<Assistant> {
        let name = input.name.trim();
        if name.is_empty() {
            return Err(StoreError::InvalidInput(
                "assistant name cannot be empty".into(),
            ));
        }
        let code_tool = if input.code_tool.eq_ignore_ascii_case("shell") {
            "shell".to_string()
        } else {
            "code_interpreter".to_string()
        };
        Ok(Assistant {
            id: input.id.trim().to_string(),
            name: name.to_string(),
            description: input.description.trim().to_string(),
            instructions: input.instructions.trim().to_string(),
            model_id: input.model_id.trim().to_string(),
            reasoning_effort: input.reasoning_effort.trim().to_lowercase(),
            web_search: input.web_search,
            image_generation: input.image_generation,
            code_interpreter: input.code_interpreter,
            code_tool,
            vector_store_id: input.vector_store_id.trim().to_string(),
            created_at: input.created_at,
            updated_at: input.updated_at,
        })
    }

    pub fn list_assistants(&self) -> Result<Vec<Assistant>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name, description, instructions, model_id, reasoning_effort, web_search,
                    image_generation, code_interpreter, code_tool, vector_store_id, created_at, updated_at
             FROM assistants ORDER BY created_at ASC, rowid ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(Assistant {
                id: row.get(0)?,
                name: row.get(1)?,
                description: row.get(2)?,
                instructions: row.get(3)?,
                model_id: row.get(4)?,
                reasoning_effort: row.get(5)?,
                web_search: row.get::<_, i64>(6)? != 0,
                image_generation: row.get::<_, i64>(7)? != 0,
                code_interpreter: row.get::<_, i64>(8)? != 0,
                code_tool: row.get(9)?,
                vector_store_id: row.get(10)?,
                created_at: row.get(11)?,
                updated_at: row.get(12)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn create_assistant(&mut self, input: &Assistant) -> Result<Assistant> {
        let mut assistant = Self::validate_assistant(input)?;
        let now = now_ms();
        assistant.id = new_id();
        assistant.created_at = now;
        assistant.updated_at = now;
        self.conn.execute(
            "INSERT INTO assistants (id, name, description, instructions, model_id, reasoning_effort,
                web_search, image_generation, code_interpreter, code_tool, vector_store_id, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13)",
            params![
                assistant.id,
                assistant.name,
                assistant.description,
                assistant.instructions,
                assistant.model_id,
                assistant.reasoning_effort,
                assistant.web_search as i64,
                assistant.image_generation as i64,
                assistant.code_interpreter as i64,
                assistant.code_tool,
                assistant.vector_store_id,
                assistant.created_at,
                assistant.updated_at
            ],
        )?;
        Ok(assistant)
    }

    pub fn update_assistant(&mut self, input: &Assistant) -> Result<Assistant> {
        let mut assistant = Self::validate_assistant(input)?;
        if assistant.id.is_empty() {
            return Err(StoreError::InvalidInput("assistant id is required".into()));
        }
        let now = now_ms();
        let changed = self.conn.execute(
            "UPDATE assistants SET name = ?1, description = ?2, instructions = ?3, model_id = ?4,
                reasoning_effort = ?5, web_search = ?6, image_generation = ?7, code_interpreter = ?8,
                code_tool = ?9, vector_store_id = ?10, updated_at = ?11 WHERE id = ?12",
            params![
                assistant.name,
                assistant.description,
                assistant.instructions,
                assistant.model_id,
                assistant.reasoning_effort,
                assistant.web_search as i64,
                assistant.image_generation as i64,
                assistant.code_interpreter as i64,
                assistant.code_tool,
                assistant.vector_store_id,
                now,
                assistant.id
            ],
        )?;
        if changed == 0 {
            return Err(StoreError::NotFound(format!("assistant {}", assistant.id)));
        }
        assistant.updated_at = now;
        assistant.created_at = self.conn.query_row(
            "SELECT created_at FROM assistants WHERE id = ?1",
            params![assistant.id],
            |row| row.get(0),
        )?;
        Ok(assistant)
    }

    pub fn delete_assistant(&mut self, id: &str) -> Result<()> {
        let changed = self
            .conn
            .execute("DELETE FROM assistants WHERE id = ?1", params![id])?;
        if changed == 0 {
            return Err(StoreError::NotFound(format!("assistant {id}")));
        }
        Ok(())
    }

    // ----- Canvas documents -----

    pub fn list_documents(&self) -> Result<Vec<CanvasDocument>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, title, language, content, created_at, updated_at FROM documents ORDER BY updated_at DESC, rowid DESC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(CanvasDocument {
                id: row.get(0)?,
                title: row.get(1)?,
                language: row.get(2)?,
                content: row.get(3)?,
                created_at: row.get(4)?,
                updated_at: row.get(5)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn get_document(&self, id: &str) -> Result<CanvasDocument> {
        self.conn
            .query_row(
                "SELECT id, title, language, content, created_at, updated_at FROM documents WHERE id = ?1",
                params![id],
                |row| {
                    Ok(CanvasDocument {
                        id: row.get(0)?,
                        title: row.get(1)?,
                        language: row.get(2)?,
                        content: row.get(3)?,
                        created_at: row.get(4)?,
                        updated_at: row.get(5)?,
                    })
                },
            )
            .optional()?
            .ok_or_else(|| StoreError::NotFound(format!("document {id}")))
    }

    fn normalized_document_fields(title: &str, language: &str) -> (String, String) {
        let title = title.trim();
        let title = if title.is_empty() {
            "Untitled document".to_string()
        } else {
            title.to_string()
        };
        let language = language.trim().to_lowercase();
        let language = if language.is_empty() {
            "markdown".to_string()
        } else {
            language
        };
        (title, language)
    }

    pub fn create_document(
        &mut self,
        title: &str,
        language: &str,
        content: &str,
    ) -> Result<CanvasDocument> {
        let (title, language) = Self::normalized_document_fields(title, language);
        let now = now_ms();
        let document = CanvasDocument {
            id: new_id(),
            title,
            language,
            content: content.to_string(),
            created_at: now,
            updated_at: now,
        };
        self.conn.execute(
            "INSERT INTO documents (id, title, language, content, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                document.id,
                document.title,
                document.language,
                document.content,
                document.created_at,
                document.updated_at
            ],
        )?;
        Ok(document)
    }

    pub fn update_document(
        &mut self,
        id: &str,
        title: &str,
        language: &str,
        content: &str,
    ) -> Result<()> {
        let (title, language) = Self::normalized_document_fields(title, language);
        let changed = self.conn.execute(
            "UPDATE documents SET title = ?1, language = ?2, content = ?3, updated_at = ?4 WHERE id = ?5",
            params![title, language, content, now_ms(), id],
        )?;
        if changed == 0 {
            return Err(StoreError::NotFound(format!("document {id}")));
        }
        Ok(())
    }

    pub fn delete_document(&mut self, id: &str) -> Result<()> {
        let changed = self
            .conn
            .execute("DELETE FROM documents WHERE id = ?1", params![id])?;
        if changed == 0 {
            return Err(StoreError::NotFound(format!("document {id}")));
        }
        Ok(())
    }

    // ----- Automations -----

    fn validate_automation(mut input: Automation) -> Result<Automation> {
        let prompt = input.prompt.trim().to_string();
        if prompt.is_empty() {
            return Err(StoreError::InvalidInput(
                "automation prompt cannot be empty".into(),
            ));
        }
        let mut name = input.name.trim().to_string();
        if name.is_empty() {
            name = crate::models::title_from_text(&prompt);
        }
        input.name = name;
        input.prompt = prompt;
        input.interval_minutes = input.interval_minutes.clamp(1, 10_080);
        input.model_id = input.model_id.trim().to_string();
        Ok(input)
    }

    pub fn list_automations(&self) -> Result<Vec<Automation>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, name, prompt, interval_minutes, model_id, web_search, image_generation,
                    code_interpreter, enabled, next_run_at, created_at, updated_at
             FROM automations ORDER BY created_at ASC, rowid ASC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(Automation {
                id: row.get(0)?,
                name: row.get(1)?,
                prompt: row.get(2)?,
                interval_minutes: row.get(3)?,
                model_id: row.get(4)?,
                web_search: row.get::<_, i64>(5)? != 0,
                image_generation: row.get::<_, i64>(6)? != 0,
                code_interpreter: row.get::<_, i64>(7)? != 0,
                enabled: row.get::<_, i64>(8)? != 0,
                next_run_at: row.get(9)?,
                created_at: row.get(10)?,
                updated_at: row.get(11)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn create_automation(&mut self, input: Automation) -> Result<Automation> {
        let mut automation = Self::validate_automation(input)?;
        let now = now_ms();
        automation.id = new_id();
        automation.created_at = now;
        automation.updated_at = now;
        automation.next_run_at = if automation.enabled {
            Some(now.saturating_add(automation.interval_minutes.saturating_mul(60_000)))
        } else {
            None
        };
        self.conn.execute(
            "INSERT INTO automations (id, name, prompt, interval_minutes, model_id, web_search,
                image_generation, code_interpreter, enabled, next_run_at, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                automation.id,
                automation.name,
                automation.prompt,
                automation.interval_minutes,
                automation.model_id,
                automation.web_search as i64,
                automation.image_generation as i64,
                automation.code_interpreter as i64,
                automation.enabled as i64,
                automation.next_run_at,
                automation.created_at,
                automation.updated_at
            ],
        )?;
        Ok(automation)
    }

    pub fn update_automation(&mut self, input: Automation) -> Result<Automation> {
        let mut automation = Self::validate_automation(input)?;
        if automation.id.is_empty() {
            return Err(StoreError::InvalidInput("automation id is required".into()));
        }
        let now = now_ms();
        let next_run_at = if automation.enabled {
            automation.next_run_at.or_else(|| {
                Some(now.saturating_add(automation.interval_minutes.saturating_mul(60_000)))
            })
        } else {
            None
        };
        let changed = self.conn.execute(
            "UPDATE automations SET name = ?1, prompt = ?2, interval_minutes = ?3, model_id = ?4,
                web_search = ?5, image_generation = ?6, code_interpreter = ?7, enabled = ?8,
                next_run_at = ?9, updated_at = ?10 WHERE id = ?11",
            params![
                automation.name,
                automation.prompt,
                automation.interval_minutes,
                automation.model_id,
                automation.web_search as i64,
                automation.image_generation as i64,
                automation.code_interpreter as i64,
                automation.enabled as i64,
                next_run_at,
                now,
                automation.id
            ],
        )?;
        if changed == 0 {
            return Err(StoreError::NotFound(format!(
                "automation {}",
                automation.id
            )));
        }
        automation.next_run_at = next_run_at;
        automation.updated_at = now;
        automation.created_at = self.conn.query_row(
            "SELECT created_at FROM automations WHERE id = ?1",
            params![automation.id],
            |row| row.get(0),
        )?;
        Ok(automation)
    }

    pub fn set_automation_next_run(&mut self, id: &str, next_run_at: Option<i64>) -> Result<()> {
        let changed = self.conn.execute(
            "UPDATE automations SET next_run_at = ?1, updated_at = ?2 WHERE id = ?3",
            params![next_run_at, now_ms(), id],
        )?;
        if changed == 0 {
            return Err(StoreError::NotFound(format!("automation {id}")));
        }
        Ok(())
    }

    pub fn delete_automation(&mut self, id: &str) -> Result<()> {
        let changed = self
            .conn
            .execute("DELETE FROM automations WHERE id = ?1", params![id])?;
        if changed == 0 {
            return Err(StoreError::NotFound(format!("automation {id}")));
        }
        Ok(())
    }

    pub fn create_automation_run(&mut self, automation_id: &str) -> Result<AutomationRun> {
        let exists: Option<i64> = self
            .conn
            .query_row(
                "SELECT 1 FROM automations WHERE id = ?1",
                params![automation_id],
                |row| row.get(0),
            )
            .optional()?;
        if exists.is_none() {
            return Err(StoreError::NotFound(format!("automation {automation_id}")));
        }
        let run = AutomationRun {
            id: new_id(),
            automation_id: automation_id.to_string(),
            status: "running".to_string(),
            result_text: String::new(),
            error: None,
            started_at: now_ms(),
            finished_at: None,
        };
        self.conn.execute(
            "INSERT INTO automation_runs (id, automation_id, status, result_text, error, started_at, finished_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                run.id,
                run.automation_id,
                run.status,
                run.result_text,
                run.error,
                run.started_at,
                run.finished_at
            ],
        )?;
        Ok(run)
    }

    pub fn finish_automation_run(
        &mut self,
        id: &str,
        status: &str,
        result_text: &str,
        error: Option<&str>,
    ) -> Result<()> {
        let changed = self.conn.execute(
            "UPDATE automation_runs SET status = ?1, result_text = ?2, error = ?3, finished_at = ?4 WHERE id = ?5",
            params![status, result_text, error, now_ms(), id],
        )?;
        if changed == 0 {
            return Err(StoreError::NotFound(format!("automation run {id}")));
        }
        Ok(())
    }

    /// Mark runs left in `running` state by a previous process as interrupted errors.
    pub fn fail_unfinished_automation_runs(&mut self, error: &str) -> Result<usize> {
        let changed = self.conn.execute(
            "UPDATE automation_runs SET status = 'error', error = ?1, finished_at = ?2 WHERE status = 'running'",
            params![error, now_ms()],
        )?;
        Ok(changed)
    }

    pub fn list_automation_runs(&self, automation_id: &str) -> Result<Vec<AutomationRun>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, automation_id, status, result_text, error, started_at, finished_at
             FROM automation_runs WHERE automation_id = ?1 ORDER BY started_at DESC, rowid DESC LIMIT 50",
        )?;
        let rows = stmt.query_map(params![automation_id], |row| {
            Ok(AutomationRun {
                id: row.get(0)?,
                automation_id: row.get(1)?,
                status: row.get(2)?,
                result_text: row.get(3)?,
                error: row.get(4)?,
                started_at: row.get(5)?,
                finished_at: row.get(6)?,
            })
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    // ----- Temporary chat cleanup -----

    pub fn list_temporary_conversation_ids(&self) -> Result<Vec<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT id FROM conversations WHERE temporary = 1 ORDER BY created_at ASC")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Delete every temporary conversation (cascading messages/attachments metadata); returns ids.
    pub fn delete_temporary_conversations(&mut self) -> Result<Vec<String>> {
        let ids = self.list_temporary_conversation_ids()?;
        for id in &ids {
            self.delete_conversation(id)?;
        }
        if !ids.is_empty() {
            let _ = self.conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
        }
        Ok(ids)
    }

    /// Filesystem paths of all attachments referenced by stored messages.
    pub fn list_attachment_paths(&self) -> Result<Vec<String>> {
        let mut stmt = self.conn.prepare("SELECT path FROM attachments")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    pub fn delete_message(&mut self, id: &str) -> Result<()> {
        let tx = self.conn.transaction()?;
        let conversation_id: Option<String> = tx
            .query_row(
                "SELECT conversation_id FROM messages WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .optional()?;
        let Some(conversation_id) = conversation_id else {
            return Err(StoreError::NotFound(format!("message {id}")));
        };
        tx.execute("DELETE FROM messages WHERE id = ?1", params![id])?;
        if self.fts_enabled {
            tx.execute(
                "DELETE FROM messages_fts WHERE message_id NOT IN (SELECT id FROM messages)",
                [],
            )?;
        }
        let active: Option<Option<String>> = tx
            .query_row(
                "SELECT active_leaf_id FROM conversations WHERE id = ?1",
                params![conversation_id],
                |row| row.get(0),
            )
            .optional()?;
        let active = active.flatten();
        if let Some(active_leaf) = active {
            let still_exists: bool = tx
                .query_row(
                    "SELECT 1 FROM messages WHERE id = ?1",
                    params![active_leaf],
                    |_| Ok(true),
                )
                .optional()?
                .unwrap_or(false);
            if !still_exists {
                let replacement: Option<String> = tx
                    .query_row(
                        "SELECT id FROM messages WHERE conversation_id = ?1 ORDER BY rowid DESC LIMIT 1",
                        params![conversation_id],
                        |row| row.get(0),
                    )
                    .optional()?;
                tx.execute(
                    "UPDATE conversations SET active_leaf_id = ?1, updated_at = ?2 WHERE id = ?3",
                    params![replacement, now_ms(), conversation_id],
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    // ----- Search -----

    /// Case-insensitive search over conversation titles and message bodies.
    pub fn search(&self, query: &str) -> Result<Vec<SearchHit>> {
        let query = query.trim();
        if query.is_empty() {
            return Ok(Vec::new());
        }
        let mut hits = self.search_titles(query)?;
        let message_hits = if self.fts_enabled {
            match self.search_messages_fts(query) {
                Ok(found) if !found.is_empty() => found,
                Ok(_) => self.search_messages_like(query)?,
                Err(err) => {
                    eprintln!("hearth: FTS search failed ({err}); using LIKE fallback");
                    self.search_messages_like(query)?
                }
            }
        } else {
            self.search_messages_like(query)?
        };
        hits.extend(message_hits);
        Ok(hits)
    }

    fn search_titles(&self, query: &str) -> Result<Vec<SearchHit>> {
        let needle = query.to_lowercase();
        let mut stmt = self.conn.prepare(
            "SELECT id, title, project_id FROM conversations
             WHERE temporary = 0
             ORDER BY pinned DESC, updated_at DESC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, title, project_id) = row?;
            if title.to_lowercase().contains(&needle) {
                out.push(SearchHit {
                    conversation_id: id,
                    conversation_title: title.clone(),
                    message_id: None,
                    snippet: title,
                    project_id,
                });
                if out.len() >= 50 {
                    break;
                }
            }
        }
        Ok(out)
    }

    fn search_messages_fts(&self, query: &str) -> Result<Vec<SearchHit>> {
        let Some(fts_query) = fts_query_string(query) else {
            return self.search_messages_like(query);
        };
        let mut stmt = self.conn.prepare(
            "SELECT m.id, m.conversation_id, c.title, c.project_id, m.content
             FROM messages_fts f
             JOIN messages m ON m.id = f.message_id
             JOIN conversations c ON c.id = m.conversation_id
             WHERE messages_fts MATCH ?1 AND c.temporary = 0
             ORDER BY c.updated_at DESC, m.rowid ASC LIMIT 50",
        )?;
        let rows = stmt.query_map(params![fts_query], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, String>(4)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (message_id, conversation_id, title, project_id, content) = row?;
            out.push(SearchHit {
                conversation_id,
                conversation_title: title,
                message_id: Some(message_id),
                snippet: make_snippet(&content, query, 120),
                project_id,
            });
        }
        Ok(out)
    }

    fn search_messages_like(&self, query: &str) -> Result<Vec<SearchHit>> {
        let pattern = format!("%{}%", escape_like(query).to_lowercase());
        let mut stmt = self.conn.prepare(
            "SELECT m.id, m.conversation_id, c.title, c.project_id, m.content
             FROM messages m JOIN conversations c ON c.id = m.conversation_id
             WHERE lower(m.content) LIKE ?1 ESCAPE '\\' AND c.temporary = 0
             ORDER BY c.updated_at DESC, m.rowid ASC LIMIT 50",
        )?;
        let rows = stmt.query_map(params![pattern], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, String>(4)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (message_id, conversation_id, title, project_id, content) = row?;
            out.push(SearchHit {
                conversation_id,
                conversation_title: title,
                message_id: Some(message_id),
                snippet: make_snippet(&content, query, 120),
                project_id,
            });
        }
        Ok(out)
    }

    // ----- Settings -----

    pub fn load_settings(&self) -> Result<Settings> {
        let raw: Option<String> = self
            .conn
            .query_row(
                "SELECT value FROM settings WHERE key = 'settings'",
                [],
                |row| row.get(0),
            )
            .optional()?;
        match raw {
            Some(json) => match serde_json::from_str::<Settings>(&json) {
                Ok(settings) => Ok(settings.sanitized()),
                Err(err) => {
                    eprintln!(
                        "hearth: stored settings were unreadable ({err}); resetting to defaults"
                    );
                    let _ = self
                        .conn
                        .execute("DELETE FROM settings WHERE key = 'settings'", []);
                    Ok(Settings::default())
                }
            },
            None => Ok(Settings::default()),
        }
    }

    pub fn save_settings(&mut self, settings: &Settings) -> Result<()> {
        let settings = settings.clone().sanitized();
        let json = serde_json::to_string(&settings)?;
        self.conn.execute(
            "INSERT INTO settings (key, value) VALUES ('settings', ?1)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![json],
        )?;
        Ok(())
    }
}

fn normalize_model_for(provider: &str, model_id: &str) -> String {
    let trimmed = model_id.trim();
    if provider == "stub" {
        if crate::providers::is_valid_model(trimmed) {
            trimmed.to_string()
        } else {
            crate::providers::stub::DEFAULT_MODEL_ID.to_string()
        }
    } else {
        trimmed.to_string()
    }
}

fn configure(conn: &Connection) -> Result<()> {
    conn.pragma_update(None, "foreign_keys", true)?;
    let _ = conn.pragma_update(None, "secure_delete", true);
    conn.busy_timeout(Duration::from_secs(5))?;
    if let Err(err) = conn.pragma_update(None, "journal_mode", "WAL") {
        eprintln!("hearth: could not enable WAL journal mode: {err}");
    }
    Ok(())
}

fn migrate(conn: &mut Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (version INTEGER PRIMARY KEY);",
    )?;
    let current: i64 = conn.query_row(
        "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
        [],
        |row| row.get(0),
    )?;
    for (index, sql) in MIGRATIONS.iter().enumerate() {
        let version = index as i64 + 1;
        if version > current {
            let tx = conn.transaction()?;
            tx.execute_batch(sql)?;
            tx.execute(
                "INSERT INTO schema_migrations (version) VALUES (?1)",
                params![version],
            )?;
            tx.commit()?;
        }
    }
    Ok(())
}

fn init_fts(conn: &Connection) -> Result<bool> {
    if let Err(err) = conn.execute_batch(
        "CREATE VIRTUAL TABLE IF NOT EXISTS messages_fts USING fts5(message_id UNINDEXED, content, tokenize='unicode61');",
    ) {
        eprintln!("hearth: FTS5 unavailable, using LIKE search fallback: {err}");
        return Ok(false);
    }
    if let Err(err) = rebuild_fts(conn) {
        eprintln!("hearth: FTS rebuild failed, using LIKE search fallback: {err}");
        return Ok(false);
    }
    Ok(true)
}

fn insert_message_tx(conn: &Connection, fts_enabled: bool, message: &Message) -> Result<()> {
    if let Some(parent_id) = &message.parent_id {
        let owner: Option<String> = conn
            .query_row(
                "SELECT conversation_id FROM messages WHERE id = ?1",
                params![parent_id],
                |row| row.get(0),
            )
            .optional()?;
        if owner.as_deref() != Some(message.conversation_id.as_str()) {
            return Err(StoreError::InvalidInput(
                "parent message does not belong to this conversation".into(),
            ));
        }
    }
    conn.execute(
        "INSERT INTO messages (id, conversation_id, parent_id, role, content, status, model_id, attempt, response_id, reasoning, usage_input, usage_output, error, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
        params![
            message.id,
            message.conversation_id,
            message.parent_id,
            message.role.as_str(),
            message.content,
            message.status.as_str(),
            message.model_id,
            message.attempt,
            message.response_id,
            message.reasoning,
            message.usage_input,
            message.usage_output,
            message.error,
            message.created_at,
            message.updated_at,
        ],
    )?;
    sync_fts_tx(conn, fts_enabled, &message.id, Some(&message.content))?;
    conn.execute(
        "UPDATE conversations SET updated_at = ?1 WHERE id = ?2",
        params![now_ms(), message.conversation_id],
    )?;
    Ok(())
}

fn sync_fts_tx(
    conn: &Connection,
    fts_enabled: bool,
    message_id: &str,
    content: Option<&str>,
) -> Result<()> {
    if !fts_enabled {
        return Ok(());
    }
    conn.execute(
        "DELETE FROM messages_fts WHERE message_id = ?1",
        params![message_id],
    )?;
    if let Some(content) = content {
        conn.execute(
            "INSERT INTO messages_fts (message_id, content) VALUES (?1, ?2)",
            params![message_id, content],
        )?;
    }
    Ok(())
}

fn rebuild_fts(conn: &Connection) -> rusqlite::Result<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute("DELETE FROM messages_fts", [])?;
    let rows = {
        let mut stmt = tx.prepare("SELECT id, content FROM messages ORDER BY rowid ASC")?;
        let mapped = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        let mut collected = Vec::new();
        for row in mapped {
            collected.push(row?);
        }
        collected
    };
    for (id, content) in rows {
        tx.execute(
            "INSERT INTO messages_fts (message_id, content) VALUES (?1, ?2)",
            params![id, content],
        )?;
    }
    tx.commit()?;
    Ok(())
}

fn fts_query_string(query: &str) -> Option<String> {
    let tokens: Vec<String> = query
        .split_whitespace()
        .filter(|term| !term.is_empty())
        .map(|term| format!("\"{}\"*", term.replace('"', "\"\"")))
        .collect();
    if tokens.is_empty() {
        None
    } else {
        Some(tokens.join(" AND "))
    }
}

type ConversationRaw = (
    String,
    String,
    Option<String>,
    i64,
    String,
    String,
    String,
    String,
    i64,
    i64,
    i64,
    i64,
    Option<String>,
    i64,
    i64,
);

fn row_to_conversation_raw(row: &rusqlite::Row<'_>) -> rusqlite::Result<ConversationRaw> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
        row.get(6)?,
        row.get(7)?,
        row.get(8)?,
        row.get(9)?,
        row.get(10)?,
        row.get(11)?,
        row.get(12)?,
        row.get(13)?,
        row.get(14)?,
    ))
}

fn conversation_from_raw(raw: ConversationRaw) -> Result<Conversation> {
    Ok(Conversation {
        id: raw.0,
        title: raw.1,
        project_id: raw.2,
        pinned: raw.3 != 0,
        provider: raw.4,
        model_id: raw.5,
        reasoning_effort: raw.6,
        system_prompt: raw.7,
        web_search: raw.8 != 0,
        image_generation: raw.9 != 0,
        code_interpreter: raw.10 != 0,
        temporary: raw.11 != 0,
        active_leaf_id: raw.12,
        created_at: raw.13,
        updated_at: raw.14,
    })
}

type MessageRaw = (
    String,
    String,
    Option<String>,
    String,
    String,
    String,
    Option<String>,
    i64,
    Option<String>,
    String,
    i64,
    i64,
    Option<String>,
    i64,
    i64,
);

fn row_to_background_job(row: &rusqlite::Row<'_>) -> rusqlite::Result<BackgroundJob> {
    Ok(BackgroundJob {
        id: row.get(0)?,
        response_id: row.get(1)?,
        conversation_id: row.get(2)?,
        title: row.get(3)?,
        prompt: row.get(4)?,
        model: row.get(5)?,
        status: row.get(6)?,
        result_text: row.get(7)?,
        error: row.get(8)?,
        created_at: row.get(9)?,
        updated_at: row.get(10)?,
    })
}

fn validate_mcp_fields(
    label: &str,
    url: &str,
    require_approval: &str,
) -> Result<(String, String, String)> {
    let label = label.trim();
    if label.is_empty() {
        return Err(StoreError::InvalidInput(
            "MCP server label cannot be empty".into(),
        ));
    }
    let url = url.trim();
    let normalized = crate::config::normalize_base_url(url)
        .map_err(|err| StoreError::InvalidInput(format!("invalid MCP server URL: {err}")))?;
    if !normalized.contains("/") || normalized.matches('/').count() < 3 {
        // normalize_base_url accepts host-only URLs; MCP endpoints need a path.
        if !normalized.ends_with("/mcp") && !normalized.contains("/sse") {
            return Err(StoreError::InvalidInput(
                "MCP server URL should include a path (for example /mcp or /sse)".into(),
            ));
        }
    }
    let approval = match require_approval.trim().to_lowercase().as_str() {
        "always" => "always".to_string(),
        "never" | "" => "never".to_string(),
        _ => {
            return Err(StoreError::InvalidInput(
                "approval policy must be 'never' or 'always'".into(),
            ));
        }
    };
    Ok((label.to_string(), normalized, approval))
}

fn row_to_attachment(row: &rusqlite::Row<'_>) -> rusqlite::Result<Attachment> {
    Ok(Attachment {
        id: row.get(0)?,
        conversation_id: row.get(1)?,
        message_id: row.get(2)?,
        kind: row.get(3)?,
        filename: row.get(4)?,
        path: row.get(5)?,
        mime: row.get(6)?,
        size_bytes: row.get(7)?,
        width: row.get(8)?,
        height: row.get(9)?,
        created_at: row.get(10)?,
    })
}

fn row_to_message_raw(row: &rusqlite::Row<'_>) -> rusqlite::Result<MessageRaw> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
        row.get(6)?,
        row.get(7)?,
        row.get(8)?,
        row.get(9)?,
        row.get(10)?,
        row.get(11)?,
        row.get(12)?,
        row.get(13)?,
        row.get(14)?,
    ))
}

fn message_from_raw(raw: MessageRaw) -> Result<Message> {
    let role = Role::from_db(&raw.3)
        .ok_or_else(|| StoreError::InvalidData(format!("unknown role {}", raw.3)))?;
    let status = MessageStatus::from_db(&raw.5)
        .ok_or_else(|| StoreError::InvalidData(format!("unknown status {}", raw.5)))?;
    let attempt =
        u32::try_from(raw.7).map_err(|_| StoreError::InvalidData("negative attempt".into()))?;
    Ok(Message {
        id: raw.0,
        conversation_id: raw.1,
        parent_id: raw.2,
        role,
        content: raw.4,
        status,
        model_id: raw.6,
        attempt,
        response_id: raw.8,
        reasoning: raw.9,
        usage_input: raw.10,
        usage_output: raw.11,
        error: raw.12,
        created_at: raw.13,
        updated_at: raw.14,
    })
}
