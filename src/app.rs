//! Root application state and eframe UI: sidebar, chat transcript, composer, settings, dialogs.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::time::{Duration, Instant};

use egui::{
    Align, Align2, Color32, ComboBox, CornerRadius, Frame, Id, Layout, Margin, Modal, RichText,
    ScrollArea, Stroke, TextEdit, Ui, vec2,
};

use crate::attachments::{self, Attachment};
use crate::audio::{self, AudioPlayback, AudioRecorder};
use crate::commands::{self, PaletteAction};
use crate::config;
use crate::desktop::{self, DesktopEvent, DesktopLink};
use crate::export::{export_json, export_markdown, import_json, import_markdown};
use crate::jobs::{self, BackgroundSnapshot};
use crate::markdown;
use crate::models::{
    ApprovalRecord, Assistant, Automation, AutomationRun, BackgroundJob, CanvasDocument,
    Conversation, HistoryGroup, McpServer, Memory, Message, MessageStatus, Project, Role,
    SearchHit, Settings, ThemeMode, format_date, group_for, new_id, now_ms, siblings, thread_path,
    title_from_text,
};
use crate::providers::openai::{self, ApiError};
use crate::providers::realtime::{self, RealtimeCommand, RealtimeConfig, RealtimeEvent};
use crate::providers::stub::{StubProvider, model_name, model_profiles};
use crate::providers::{
    ChatTurn, GenerationHandle, GenerationRequest, McpServerConfig, ModelProvider, ProviderEvent,
    ProviderKind, ProviderRequest, ToolTrace,
};
use crate::retrieval::{self, FileObject, LibraryData, VectorStore};
use crate::store::{ConversationOptions, Store};
use crate::theme::{self, Palette, resolve_dark};
use crate::voice;
use crate::widgets;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    Markdown,
    Json,
}

impl ExportFormat {
    pub fn label(self) -> &'static str {
        match self {
            Self::Markdown => "Markdown",
            Self::Json => "JSON",
        }
    }

    pub fn extension(self) -> &'static str {
        match self {
            Self::Markdown => "md",
            Self::Json => "json",
        }
    }
}

struct ActiveStream {
    message_id: String,
    conversation_id: String,
    kind: StreamKind,
}

enum StreamKind {
    Stub {
        chunks: VecDeque<String>,
        next_emit_ms: u64,
    },
    Live {
        rx: Receiver<ProviderEvent>,
        handle: GenerationHandle,
        response_id: Option<String>,
        usage_input: i64,
        usage_output: i64,
        citations: Vec<(String, String)>,
        tool_traces: Vec<ToolTrace>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    General,
    Voice,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CodeConfirmTarget {
    Settings,
    Chat,
}

struct RealtimeUi {
    events: Receiver<RealtimeEvent>,
    commands: tokio::sync::mpsc::UnboundedSender<RealtimeCommand>,
    handle: Option<GenerationHandle>,
    status: String,
    output_transcript: String,
    input_transcript: String,
    error: Option<String>,
}

struct Toast {
    text: String,
    until: Instant,
}

struct ExportDialog {
    conversation_id: String,
    format: ExportFormat,
    path: String,
    error: Option<String>,
}

struct ImportDialog {
    path: String,
    error: Option<String>,
}

enum ProjectDialogMode {
    Create,
    Rename { id: String },
}

struct ProjectDialog {
    mode: ProjectDialogMode,
    name: String,
    error: Option<String>,
}

struct RenameDialog {
    title: String,
    error: Option<String>,
}

struct AssignDialog;

#[derive(Clone)]
enum DeleteTarget {
    Conversation { id: String, title: String },
    Project { id: String, name: String },
}

enum SidebarAction {
    NewChat,
    NewTemporaryChat,
    OpenCommands,
    SearchChanged,
    OpenCreateProject,
    SelectProject(Option<String>),
    OpenRenameProject(String),
    AskDeleteProject(String),
    OpenConversation(String),
    OpenHit(SearchHit),
    OpenSettings,
    OpenImport,
}

enum HeaderAction {
    TogglePin,
    OpenRename,
    OpenMove,
    OpenExport,
    OpenInstructions,
    AskDelete,
}

enum TranscriptAction {
    Copy(String),
    Edit(String),
    Regenerate(String),
    Speak(String, String),
    SwitchBranch(String, i32),
    Approval(String, String, bool),
    SaveContainerFile(String, String, String),
    OpenInCanvas(String),
    Toast(String),
}

#[derive(Clone)]
enum PendingTempLeave {
    NewChat,
    TemporaryChat,
    OpenConversation(String),
}

struct ActiveAutomationRun {
    rx: Receiver<Result<BackgroundSnapshot, String>>,
    handle: GenerationHandle,
    run_id: String,
    automation_id: String,
}

/// Hearth application root.
pub struct HearthApp {
    store: Store,
    data_dir: PathBuf,
    provider: StubProvider,
    settings: Settings,
    palette: Palette,
    applied_style: Option<(ThemeMode, bool, f32)>,
    conversations: Vec<Conversation>,
    projects: Vec<Project>,
    current: Option<Conversation>,
    messages: Vec<Message>,
    active_path: Vec<Message>,
    search_query: String,
    search_hits: Vec<SearchHit>,
    selected_project: Option<String>,
    composer_text: String,
    composer_focused: bool,
    editing_message_id: Option<String>,
    active_stream: Option<ActiveStream>,
    stream_interval_ms: u64,
    clock_origin: Instant,
    settings_open: bool,
    export_dialog: Option<ExportDialog>,
    import_dialog: Option<ImportDialog>,
    project_dialog: Option<ProjectDialog>,
    rename_dialog: Option<RenameDialog>,
    assign_dialog: Option<AssignDialog>,
    delete_confirm: Option<DeleteTarget>,
    focus_search: bool,
    focus_composer: bool,
    scroll_to_message: Option<String>,
    toast: Option<Toast>,
    error_banner: Option<String>,
    search_error: Option<String>,
    auto_tick_stream: bool,
    screenshot_path: Option<PathBuf>,
    screenshot_frames: u32,
    screenshot_done: Arc<AtomicBool>,
    exit_after_screenshot: bool,
    api_key_input: String,
    models: Vec<String>,
    model_fetch: Option<Receiver<Result<Vec<String>, ApiError>>>,
    model_fetch_handle: Option<GenerationHandle>,
    models_loading: bool,
    models_note: Option<String>,
    live_tools: Vec<ToolTrace>,
    live_citations: Vec<(String, String)>,
    tool_traces: HashMap<String, Vec<ToolTrace>>,
    pending_attachments: Vec<Attachment>,
    attachments: HashMap<String, Vec<Attachment>>,
    citations: HashMap<String, Vec<(String, String)>>,
    container_download_rx: Option<Receiver<Result<PathBuf, String>>>,
    container_download_handle: Option<GenerationHandle>,
    attachment_textures: HashMap<String, egui::TextureHandle>,
    speech_loading: bool,
    speech_message_id: Option<String>,
    speech_rx: Option<Receiver<Result<Vec<u8>, String>>>,
    speech_handle: Option<GenerationHandle>,
    speech_paused: bool,
    audio_player: Option<AudioPlayback>,
    recorder: Option<AudioRecorder>,
    recording_started: Option<Instant>,
    stt_loading: bool,
    stt_rx: Option<Receiver<Result<String, String>>>,
    stt_handle: Option<GenerationHandle>,
    voice_modal_open: bool,
    realtime: Option<RealtimeUi>,
    settings_tab: SettingsTab,
    approvals: HashMap<String, Vec<ApprovalRecord>>,
    code_confirm: Option<CodeConfirmTarget>,
    library_open: bool,
    library_files: Vec<FileObject>,
    library_stores: Vec<VectorStore>,
    library_status: Option<String>,
    library_loading: bool,
    library_list_rx: Option<Receiver<Result<LibraryData, String>>>,
    library_list_handle: Option<GenerationHandle>,
    library_action_rx: Option<Receiver<Result<String, String>>>,
    library_action_handle: Option<GenerationHandle>,
    library_store_name: String,
    library_selected_file: Option<String>,
    jobs_open: bool,
    jobs: Vec<BackgroundJob>,
    job_prompt: String,
    job_start_rx: Option<Receiver<Result<BackgroundSnapshot, String>>>,
    job_start_handle: Option<GenerationHandle>,
    job_start_local_id: Option<String>,
    job_polls: HashMap<
        String,
        (
            Receiver<Result<BackgroundSnapshot, String>>,
            GenerationHandle,
        ),
    >,
    job_last_poll: Option<Instant>,
    job_cancel_rx: Option<Receiver<Result<BackgroundSnapshot, String>>>,
    job_cancel_handle: Option<GenerationHandle>,
    job_cancel_local_id: Option<String>,
    job_cancel_previous_status: Option<String>,
    mcp_open: bool,
    mcp_servers: Vec<McpServer>,
    mcp_editing_id: Option<String>,
    mcp_label: String,
    mcp_url: String,
    mcp_approval: String,
    mcp_auth_input: String,
    mcp_note: Option<String>,
    memory_open: bool,
    memories: Vec<Memory>,
    memory_input: String,
    memory_editing_id: Option<String>,
    memory_edit_text: String,
    chat_instructions_open: bool,
    chat_instructions_text: String,
    temp_new_chat: bool,
    temp_leave_confirm: Option<PendingTempLeave>,
    assistants_open: bool,
    assistants: Vec<Assistant>,
    assistant_editing_id: Option<String>,
    assistant_name: String,
    assistant_description: String,
    assistant_instructions: String,
    assistant_model_id: String,
    assistant_reasoning: String,
    assistant_web_search: bool,
    assistant_image_generation: bool,
    assistant_code_interpreter: bool,
    assistant_code_tool: String,
    assistant_vector_store_id: String,
    assistant_note: Option<String>,
    active_assistant_name: Option<String>,
    canvas_open: bool,
    documents: Vec<CanvasDocument>,
    canvas_editing_id: Option<String>,
    canvas_title: String,
    canvas_language: String,
    canvas_content: String,
    canvas_status: Option<String>,
    automations_open: bool,
    automations: Vec<Automation>,
    automation_runs: HashMap<String, Vec<AutomationRun>>,
    automation_editing_id: Option<String>,
    automation_name: String,
    automation_prompt: String,
    automation_interval: String,
    automation_model_id: String,
    automation_web_search: bool,
    automation_image_generation: bool,
    automation_code_interpreter: bool,
    automation_enabled: bool,
    automation_note: Option<String>,
    automation_running: HashMap<String, ActiveAutomationRun>,
    command_palette_open: bool,
    command_query: String,
    command_selected: usize,
    desktop_rx: Option<Receiver<DesktopEvent>>,
    instance_rx: Option<Receiver<String>>,
    instance_server: Option<desktop::InstanceServer>,
    tray_handle: Option<desktop::TrayHandle>,
    shortcut_handle: Option<desktop::ShortcutHandle>,
    last_window_state: Option<desktop::WindowState>,
    notifications_enabled: bool,
    desktop_status: Vec<String>,
    pending_focus_window: bool,
    quit_requested: bool,
    instance_rx_closed: bool,
    desktop_rx_closed: bool,
}

impl HearthApp {
    pub fn new(cc: &eframe::CreationContext<'_>, data_dir: PathBuf) -> anyhow::Result<Self> {
        let store = Store::open(&data_dir)
            .map_err(|err| anyhow::anyhow!("could not open data store: {err}"))?;
        let mut app = Self::from_store(store, data_dir)?;
        app.sync_theme(&cc.egui_ctx);
        app.enable_desktop_integration(cc.egui_ctx.clone());
        if app.settings.provider == ProviderKind::OpenAi && app.api_key().is_some() {
            app.refresh_models();
        }
        Ok(app)
    }

    pub fn from_store(mut store: Store, data_dir: PathBuf) -> anyhow::Result<Self> {
        let _ = std::fs::create_dir_all(&data_dir);
        let mut stale_attachments = Vec::new();
        let mut cleanup_warning: Option<String> = None;
        match store.list_temporary_conversation_ids() {
            Ok(ids) => {
                for id in ids {
                    if let Ok(found) = store.list_attachments(&id) {
                        stale_attachments.extend(found);
                    }
                }
                if let Err(err) = store.delete_temporary_conversations() {
                    cleanup_warning = Some(format!("Could not clean up temporary chats: {err}"));
                }
            }
            Err(err) => {
                cleanup_warning = Some(format!(
                    "Could not inspect temporary chats for cleanup: {err}"
                ));
            }
        }
        for attachment in &stale_attachments {
            attachments::remove_attachment_file(attachment);
        }
        if let Ok(stored_paths) = store.list_attachment_paths() {
            let referenced: Vec<PathBuf> = stored_paths
                .iter()
                .map(|stored| {
                    let path = PathBuf::from(stored);
                    let joined = if path.is_absolute() {
                        path
                    } else {
                        data_dir.join(stored)
                    };
                    std::fs::canonicalize(&joined).unwrap_or(joined)
                })
                .collect();
            let attachments_dir = std::fs::canonicalize(&data_dir)
                .unwrap_or_else(|_| data_dir.clone())
                .join("attachments");
            if let Ok(entries) = std::fs::read_dir(&attachments_dir) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    if !path.is_file() {
                        continue;
                    }
                    let resolved = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
                    if !referenced.contains(&resolved) {
                        let _ = std::fs::remove_file(&path);
                    }
                }
            }
        }
        let settings = store
            .load_settings()
            .map_err(|err| anyhow::anyhow!("could not load settings: {err}"))?;
        let memories = store
            .list_memories()
            .map_err(|err| anyhow::anyhow!("could not load memories: {err}"))?;
        let assistants = store
            .list_assistants()
            .map_err(|err| anyhow::anyhow!("could not load assistants: {err}"))?;
        let documents = store
            .list_documents()
            .map_err(|err| anyhow::anyhow!("could not load documents: {err}"))?;
        let automations = store
            .list_automations()
            .map_err(|err| anyhow::anyhow!("could not load automations: {err}"))?;
        let projects = store
            .list_projects()
            .map_err(|err| anyhow::anyhow!("could not load projects: {err}"))?;
        let conversations = store
            .list_conversations(None)
            .map_err(|err| anyhow::anyhow!("could not load chats: {err}"))?;
        let mut jobs = store
            .list_background_jobs()
            .map_err(|err| anyhow::anyhow!("could not load background jobs: {err}"))?;
        for job in &mut jobs {
            if job.status == "starting" && job.response_id.is_none() {
                job.status = "error".to_string();
                job.error =
                    Some("Interrupted before the background request was created".to_string());
                job.updated_at = now_ms();
                if let Err(err) = store.save_background_job(job) {
                    eprintln!("hearth: could not reconcile interrupted background job: {err}");
                }
            }
        }
        if let Err(err) = store.fail_unfinished_automation_runs("Interrupted when Hearth closed") {
            eprintln!("hearth: could not reconcile unfinished automation runs: {err}");
        }
        let mut app = Self {
            store,
            data_dir,
            provider: StubProvider::new(),
            settings,
            palette: Palette::dark(),
            applied_style: None,
            conversations,
            projects,
            current: None,
            messages: Vec::new(),
            active_path: Vec::new(),
            search_query: String::new(),
            search_hits: Vec::new(),
            selected_project: None,
            composer_text: String::new(),
            composer_focused: false,
            editing_message_id: None,
            active_stream: None,
            stream_interval_ms: 16,
            clock_origin: Instant::now(),
            settings_open: false,
            export_dialog: None,
            import_dialog: None,
            project_dialog: None,
            rename_dialog: None,
            assign_dialog: None,
            delete_confirm: None,
            focus_search: false,
            focus_composer: false,
            scroll_to_message: None,
            toast: None,
            error_banner: None,
            search_error: None,
            auto_tick_stream: true,
            screenshot_path: None,
            screenshot_frames: 0,
            screenshot_done: Arc::new(AtomicBool::new(false)),
            exit_after_screenshot: false,
            api_key_input: String::new(),
            models: Vec::new(),
            model_fetch: None,
            model_fetch_handle: None,
            models_loading: false,
            models_note: None,
            live_tools: Vec::new(),
            live_citations: Vec::new(),
            tool_traces: HashMap::new(),
            pending_attachments: Vec::new(),
            attachments: HashMap::new(),
            citations: HashMap::new(),
            container_download_rx: None,
            container_download_handle: None,
            attachment_textures: HashMap::new(),
            speech_loading: false,
            speech_message_id: None,
            speech_rx: None,
            speech_handle: None,
            speech_paused: false,
            audio_player: None,
            recorder: None,
            recording_started: None,
            stt_loading: false,
            stt_rx: None,
            stt_handle: None,
            voice_modal_open: false,
            realtime: None,
            settings_tab: SettingsTab::General,
            approvals: HashMap::new(),
            code_confirm: None,
            library_open: false,
            library_files: Vec::new(),
            library_stores: Vec::new(),
            library_status: None,
            library_loading: false,
            library_list_rx: None,
            library_list_handle: None,
            library_action_rx: None,
            library_action_handle: None,
            library_store_name: String::new(),
            library_selected_file: None,
            jobs_open: false,
            jobs,
            job_prompt: String::new(),
            job_start_rx: None,
            job_start_handle: None,
            job_start_local_id: None,
            job_polls: HashMap::new(),
            job_last_poll: None,
            job_cancel_rx: None,
            job_cancel_handle: None,
            job_cancel_local_id: None,
            job_cancel_previous_status: None,
            mcp_open: false,
            mcp_servers: Vec::new(),
            mcp_editing_id: None,
            mcp_label: String::new(),
            mcp_url: String::new(),
            mcp_approval: "never".to_string(),
            mcp_auth_input: String::new(),
            mcp_note: None,
            memory_open: false,
            memories,
            memory_input: String::new(),
            memory_editing_id: None,
            memory_edit_text: String::new(),
            chat_instructions_open: false,
            chat_instructions_text: String::new(),
            temp_new_chat: false,
            temp_leave_confirm: None,
            assistants_open: false,
            assistants,
            assistant_editing_id: None,
            assistant_name: String::new(),
            assistant_description: String::new(),
            assistant_instructions: String::new(),
            assistant_model_id: String::new(),
            assistant_reasoning: String::new(),
            assistant_web_search: false,
            assistant_image_generation: false,
            assistant_code_interpreter: false,
            assistant_code_tool: "code_interpreter".to_string(),
            assistant_vector_store_id: String::new(),
            assistant_note: None,
            active_assistant_name: None,
            canvas_open: false,
            documents,
            canvas_editing_id: None,
            canvas_title: String::new(),
            canvas_language: "markdown".to_string(),
            canvas_content: String::new(),
            canvas_status: None,
            automations_open: false,
            automations,
            automation_runs: HashMap::new(),
            automation_editing_id: None,
            automation_name: String::new(),
            automation_prompt: String::new(),
            automation_interval: "60".to_string(),
            automation_model_id: String::new(),
            automation_web_search: false,
            automation_image_generation: false,
            automation_code_interpreter: false,
            automation_enabled: true,
            automation_note: None,
            automation_running: HashMap::new(),
            command_palette_open: false,
            command_query: String::new(),
            command_selected: 0,
            desktop_rx: None,
            instance_rx: None,
            instance_server: None,
            tray_handle: None,
            shortcut_handle: None,
            last_window_state: None,
            notifications_enabled: false,
            desktop_status: Vec::new(),
            pending_focus_window: false,
            quit_requested: false,
            instance_rx_closed: false,
            desktop_rx_closed: false,
        };
        if let Some(warning) = cleanup_warning {
            app.report_error(warning);
        }
        Ok(app)
    }

    // ----- Accessors (used by tests and UI) -----

    pub fn load_demo(&mut self) -> anyhow::Result<()> {
        let conversation_id = crate::demo::seed(&mut self.store)
            .map_err(|err| anyhow::anyhow!("demo seed failed: {err}"))?;
        self.settings = self
            .store
            .load_settings()
            .map_err(|err| anyhow::anyhow!("could not load settings: {err}"))?;
        self.refresh_lists();
        if let Some(id) = conversation_id {
            self.open_conversation(&id);
        }
        Ok(())
    }

    pub fn set_theme_mode(&mut self, mode: ThemeMode) {
        self.settings.theme = mode;
        if let Err(err) = self.store.save_settings(&self.settings) {
            self.report_error(format!("Could not save theme: {err}"));
        }
    }

    /// Disable wall-clock stream ticking (used by deterministic UI tests).
    pub fn with_manual_stream(mut self) -> Self {
        self.auto_tick_stream = false;
        self
    }

    pub fn open_settings_modal(&mut self) {
        self.settings_open = true;
    }

    pub fn open_settings_voice_tab(&mut self) {
        self.settings_tab = SettingsTab::Voice;
        self.settings_open = true;
    }

    pub fn open_voice_modal(&mut self) {
        self.voice_modal_open = true;
    }

    pub fn open_code_confirm_modal(&mut self) {
        self.code_confirm = Some(CodeConfirmTarget::Chat);
    }

    pub fn open_memory_modal(&mut self) {
        self.memory_open = true;
        self.memory_editing_id = None;
        self.memory_edit_text.clear();
        self.refresh_memories();
    }

    pub fn open_assistants_modal(&mut self) {
        self.assistants_open = true;
        self.refresh_assistants();
    }

    pub fn open_canvas(&mut self) {
        self.canvas_open = true;
        self.refresh_documents();
        if self.canvas_editing_id.is_none() && self.canvas_title.is_empty() {
            if let Some(first) = self.documents.first().map(|document| document.id.clone()) {
                self.select_canvas_document(&first);
            } else {
                self.new_canvas_document();
            }
        }
    }

    pub fn open_automations(&mut self) {
        self.automations_open = true;
        self.refresh_automations();
    }

    pub fn desktop_status(&self) -> &[String] {
        &self.desktop_status
    }

    pub fn last_window_state(&self) -> Option<desktop::WindowState> {
        self.last_window_state
    }

    fn enable_desktop_integration(&mut self, ctx: egui::Context) {
        self.notifications_enabled = true;
        match desktop::InstanceServer::start(&self.data_dir) {
            Ok((server, raw_rx)) => {
                self.instance_server = Some(server);
                self.instance_rx = Some(forward_instance_messages(raw_rx, ctx.clone()));
                self.desktop_status
                    .push("Single instance: listening on hearth.sock".into());
            }
            Err(err) => self
                .desktop_status
                .push(format!("Single instance unavailable: {err}")),
        }
        let (raw_tx, raw_rx) = mpsc::channel();
        self.desktop_rx = Some(forward_desktop_events(raw_rx, ctx));
        match desktop::start_tray(raw_tx.clone()) {
            Ok(handle) => {
                self.tray_handle = Some(handle);
                self.desktop_status.push("System tray: active".into());
            }
            Err(err) => self.desktop_status.push(err),
        }
        match desktop::start_global_shortcut(raw_tx) {
            Ok(handle) => {
                self.shortcut_handle = Some(handle);
                self.desktop_status
                    .push("Global shortcut: Ctrl+Alt+Space opens the palette".into());
            }
            Err(err) => self.desktop_status.push(err),
        }
        self.desktop_status
            .push("Notifications: enabled when a desktop notification service is available".into());
        for line in &self.desktop_status {
            eprintln!("hearth desktop: {line}");
        }
    }

    pub fn open_command_palette(&mut self) {
        self.command_palette_open = true;
        self.command_query.clear();
        self.command_selected = 0;
    }

    fn execute_palette_action(&mut self, action: PaletteAction) {
        self.command_palette_open = false;
        self.command_query.clear();
        self.command_selected = 0;
        match action {
            PaletteAction::NewChat => self.new_chat(),
            PaletteAction::TemporaryChat => self.new_temporary_chat(),
            PaletteAction::Settings => self.settings_open = true,
            PaletteAction::Memory => self.open_memory_modal(),
            PaletteAction::Assistants => self.open_assistants_modal(),
            PaletteAction::Canvas => self.open_canvas(),
            PaletteAction::Automations => self.open_automations(),
            PaletteAction::Library => self.open_library(),
            PaletteAction::Jobs => self.open_jobs(),
            PaletteAction::Mcp => self.open_mcp_modal(),
            PaletteAction::Voice => {
                if self.settings.realtime_enabled {
                    self.open_voice_modal();
                } else {
                    self.open_settings_voice_tab();
                }
            }
            PaletteAction::ToggleTheme => {
                let dark = self.applied_style.map(|(_, dark, _)| dark).unwrap_or(false);
                self.set_theme_mode(if dark {
                    ThemeMode::Light
                } else {
                    ThemeMode::Dark
                });
            }
            PaletteAction::ExportChat => {
                if let Some(conversation) = self.current.clone() {
                    let format = ExportFormat::Markdown;
                    let path = self.default_export_path(&conversation.title, format);
                    self.export_dialog = Some(ExportDialog {
                        conversation_id: conversation.id,
                        format,
                        path,
                        error: None,
                    });
                } else {
                    self.report_error("Open a chat to export.");
                }
            }
            PaletteAction::ImportChat => {
                self.import_dialog = Some(ImportDialog {
                    path: String::new(),
                    error: None,
                });
            }
            PaletteAction::FocusSearch => self.focus_search = true,
            PaletteAction::Prompt(prompt) => {
                self.composer_text = prompt;
                self.focus_composer = true;
            }
        }
    }

    pub fn handle_desktop_link_str(&mut self, input: &str) -> bool {
        match desktop::parse_deep_link(input) {
            Some(link) => {
                self.apply_desktop_link(link);
                true
            }
            None => {
                self.report_error(format!("Unrecognized Hearth link: {input}"));
                false
            }
        }
    }

    fn apply_desktop_link(&mut self, link: DesktopLink) {
        self.pending_focus_window = true;
        match link {
            DesktopLink::NewChat => self.new_chat(),
            DesktopLink::NewChatPrompt(prompt) => {
                if self.temporary_has_content() {
                    self.report_error("Leave the temporary chat before opening a new-chat link.");
                } else {
                    self.new_chat_internal();
                    self.composer_text = prompt;
                    self.focus_composer = true;
                }
            }
            DesktopLink::TemporaryChat => self.new_temporary_chat(),
            DesktopLink::OpenConversation(id) => self.open_conversation(&id),
            DesktopLink::Settings => self.settings_open = true,
            DesktopLink::Memory => self.open_memory_modal(),
            DesktopLink::Assistants => self.open_assistants_modal(),
            DesktopLink::Canvas => self.open_canvas(),
            DesktopLink::Automations => self.open_automations(),
            DesktopLink::Jobs => self.open_jobs(),
            DesktopLink::Library => self.open_library(),
            DesktopLink::Mcp => self.open_mcp_modal(),
            DesktopLink::Voice => {
                if self.settings.realtime_enabled {
                    self.open_voice_modal();
                } else {
                    self.open_settings_voice_tab();
                }
            }
            DesktopLink::CommandPalette => self.open_command_palette(),
        }
    }

    pub fn handle_desktop_event(&mut self, event: DesktopEvent) {
        match event {
            DesktopEvent::Link(link) => self.apply_desktop_link(link),
            DesktopEvent::Show => self.pending_focus_window = true,
            DesktopEvent::NewChat => {
                self.pending_focus_window = true;
                self.new_chat();
            }
            DesktopEvent::TemporaryChat => {
                self.pending_focus_window = true;
                self.new_temporary_chat();
            }
            DesktopEvent::Quit => self.quit_requested = true,
            DesktopEvent::GlobalShortcut => {
                self.pending_focus_window = true;
                self.open_command_palette();
            }
            DesktopEvent::ServiceError { service, message } => {
                let line = format!("{service} stopped: {message}");
                if !self.desktop_status.contains(&line) {
                    self.desktop_status.push(line.clone());
                }
                self.report_error(line);
            }
        }
    }

    fn poll_desktop_events(&mut self, ctx: &egui::Context) {
        let mut lines = Vec::new();
        let mut instance_closed = false;
        if let Some(rx) = &self.instance_rx {
            loop {
                match rx.try_recv() {
                    Ok(line) => lines.push(line),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        instance_closed = true;
                        break;
                    }
                }
            }
        }
        if instance_closed && !self.instance_rx_closed {
            self.instance_rx_closed = true;
            self.desktop_status
                .push("Single instance listener stopped unexpectedly".into());
        }
        for line in lines {
            if line == "show" {
                self.handle_desktop_event(DesktopEvent::Show);
            } else if let Some(link) = desktop::parse_deep_link(&line) {
                self.apply_desktop_link(link);
            } else {
                self.desktop_status
                    .push(format!("Ignored message from second instance: {line}"));
            }
        }
        let mut events = Vec::new();
        let mut desktop_closed = false;
        if let Some(rx) = &self.desktop_rx {
            loop {
                match rx.try_recv() {
                    Ok(event) => events.push(event),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        desktop_closed = true;
                        break;
                    }
                }
            }
        }
        if desktop_closed && !self.desktop_rx_closed {
            self.desktop_rx_closed = true;
            self.desktop_status
                .push("Desktop event channel stopped unexpectedly".into());
        }
        for event in events {
            self.handle_desktop_event(event);
        }
        if self
            .tray_handle
            .as_ref()
            .is_some_and(desktop::TrayHandle::is_closed)
        {
            self.tray_handle = None;
            let line = "System tray stopped unexpectedly".to_string();
            if !self.desktop_status.contains(&line) {
                self.desktop_status.push(line.clone());
            }
            self.report_error(line);
        }
        if self.pending_focus_window {
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            self.pending_focus_window = false;
        }
        if self.quit_requested {
            self.quit_requested = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        let window_state = ctx.input(|input| {
            let viewport = input.viewport();
            if viewport.maximized == Some(true) {
                return None;
            }
            let inner = viewport.inner_rect?;
            Some(desktop::WindowState {
                width: inner.width().round().max(1.0) as u32,
                height: inner.height().round().max(1.0) as u32,
                x: viewport.outer_rect.map(|rect| rect.min.x.round() as i32),
                y: viewport.outer_rect.map(|rect| rect.min.y.round() as i32),
            })
        });
        if let Some(state) = window_state {
            self.last_window_state = Some(state.sanitized());
        }
    }

    fn notify_desktop(&self, summary: &str, body: &str) {
        if self.notifications_enabled {
            let _ = desktop::send_notification(summary, body);
        }
    }

    fn secret_values(&self) -> Vec<String> {
        let mut values = Vec::new();
        if let Some(key) = self.api_key() {
            values.push(key);
        }
        values.extend(config::load_mcp_authorizations(&self.data_dir).into_values());
        values
    }

    fn redact_for_request(&self, text: &str) -> String {
        config::redact_secrets_many(text, &self.secret_values())
    }

    pub fn open_chat_instructions_modal(&mut self) {
        if let Some(conversation) = &self.current {
            self.chat_instructions_text = conversation.system_prompt.clone();
            self.chat_instructions_open = true;
        } else {
            self.report_error("Open a chat first to edit its instructions.");
        }
    }

    pub fn new_temporary_chat(&mut self) {
        if self.temporary_has_content() && self.temp_leave_confirm.is_none() {
            self.temp_leave_confirm = Some(PendingTempLeave::TemporaryChat);
            return;
        }
        self.new_temporary_chat_internal();
    }

    fn new_temporary_chat_internal(&mut self) {
        if self.active_stream.is_some() {
            self.stop_stream();
        }
        self.discard_current_temporary_if_any();
        self.reset_new_chat_state();
        self.temp_new_chat = true;
        self.focus_composer = true;
        self.set_toast("Temporary chat — not saved to history");
    }

    pub fn memories(&self) -> &[Memory] {
        &self.memories
    }

    pub fn documents(&self) -> &[CanvasDocument] {
        &self.documents
    }

    pub fn assistants(&self) -> &[Assistant] {
        &self.assistants
    }

    pub fn automations(&self) -> &[Automation] {
        &self.automations
    }

    pub fn automation_runs(&self, automation_id: &str) -> &[AutomationRun] {
        self.automation_runs
            .get(automation_id)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub fn active_assistant_name(&self) -> Option<&str> {
        self.active_assistant_name.as_deref()
    }

    pub fn is_temporary_chat(&self) -> bool {
        self.temp_new_chat
            || self
                .current
                .as_ref()
                .is_some_and(|conversation| conversation.temporary)
    }

    pub fn canvas_draft(&self) -> (&str, &str, &str) {
        (
            self.canvas_title.as_str(),
            self.canvas_language.as_str(),
            self.canvas_content.as_str(),
        )
    }

    pub fn enabled_memory_count(&self) -> usize {
        if !self.settings.memory_enabled {
            return 0;
        }
        self.memories
            .iter()
            .filter(|memory| memory.enabled && !memory.content.trim().is_empty())
            .count()
    }

    fn memory_context(&self) -> Option<String> {
        if !self.settings.memory_enabled {
            return None;
        }
        let items: Vec<&str> = self
            .memories
            .iter()
            .filter(|memory| memory.enabled && !memory.content.trim().is_empty())
            .map(|memory| memory.content.trim())
            .collect();
        if items.is_empty() {
            return None;
        }
        let mut block = String::from("Saved memories (user-provided facts; apply when relevant):");
        for item in items {
            block.push_str("\n- ");
            block.push_str(item);
        }
        Some(block)
    }

    fn effective_system_prompt(&self, conversation: Option<&Conversation>) -> String {
        let base = conversation
            .map(|conversation| conversation.system_prompt.trim())
            .filter(|value| !value.is_empty())
            .unwrap_or(self.settings.system_prompt.trim());
        match (base.is_empty(), self.memory_context()) {
            (_, None) => base.to_string(),
            (true, Some(memory)) => memory,
            (false, Some(memory)) => format!("{base}\n\n{memory}"),
        }
    }

    fn refresh_memories(&mut self) {
        match self.store.list_memories() {
            Ok(memories) => self.memories = memories,
            Err(err) => self.report_error(format!("Could not load memories: {err}")),
        }
    }

    fn add_memory(&mut self, content: &str) {
        match self.store.create_memory(content) {
            Ok(_) => {
                self.memory_input.clear();
                self.refresh_memories();
                self.set_toast("Memory added");
            }
            Err(err) => self.report_error(format!("Could not add memory: {err}")),
        }
    }

    fn update_memory(&mut self, id: &str, content: &str, enabled: bool) {
        match self.store.update_memory(id, content, enabled) {
            Ok(_) => {
                self.memory_editing_id = None;
                self.memory_edit_text.clear();
                self.refresh_memories();
                self.set_toast("Memory updated");
            }
            Err(err) => self.report_error(format!("Could not update memory: {err}")),
        }
    }

    fn delete_memory(&mut self, id: &str) {
        match self.store.delete_memory(id) {
            Ok(()) => {
                if self.memory_editing_id.as_deref() == Some(id) {
                    self.memory_editing_id = None;
                    self.memory_edit_text.clear();
                }
                self.refresh_memories();
                self.set_toast("Memory deleted");
            }
            Err(err) => self.report_error(format!("Could not delete memory: {err}")),
        }
    }

    fn set_memory_enabled(&mut self, enabled: bool) {
        self.settings.memory_enabled = enabled;
        if let Err(err) = self.store.save_settings(&self.settings) {
            self.report_error(format!("Could not save memory setting: {err}"));
        }
    }

    fn save_chat_instructions(&mut self) {
        let Some(conversation) = self.current.clone() else {
            self.chat_instructions_open = false;
            return;
        };
        if let Err(err) = self.store.set_conversation_config(
            &conversation.id,
            &conversation.model_id,
            &conversation.reasoning_effort,
            &self.chat_instructions_text,
            conversation.web_search,
            conversation.image_generation,
            conversation.code_interpreter,
        ) {
            self.report_error(format!("Could not save chat instructions: {err}"));
            return;
        }
        self.sync_current();
        self.chat_instructions_open = false;
        self.set_toast("Chat instructions saved");
    }

    fn temporary_has_content(&self) -> bool {
        self.current
            .as_ref()
            .is_some_and(|conversation| conversation.temporary)
            && !self.messages.is_empty()
    }

    fn discard_temporary_conversation(&mut self, id: &str) {
        let files = self.store.list_attachments(id).unwrap_or_default();
        if let Err(err) = self.store.delete_conversation(id) {
            self.report_error(format!("Could not discard temporary chat: {err}"));
        }
        for file in &files {
            attachments::remove_attachment_file(file);
        }
    }

    fn discard_current_temporary_if_any(&mut self) {
        if let Some(current) = self.current.clone()
            && current.temporary
        {
            if self.active_stream.is_some() {
                self.stop_stream();
            }
            self.discard_temporary_conversation(&current.id);
            self.current = None;
            self.messages.clear();
            self.active_path.clear();
            self.tool_traces.clear();
            self.approvals.clear();
            self.attachments.clear();
            self.citations.clear();
        }
        self.temp_new_chat = false;
    }

    fn cancel_pending_transcription(&mut self) {
        if self.stt_loading || self.stt_rx.is_some() {
            self.stt_rx = None;
            self.stt_handle = None;
            self.stt_loading = false;
        }
    }

    fn reset_new_chat_state(&mut self) {
        self.cancel_pending_transcription();
        self.current = None;
        self.messages.clear();
        self.active_path.clear();
        self.composer_text.clear();
        self.editing_message_id = None;
        self.scroll_to_message = None;
        self.live_tools.clear();
        self.live_citations.clear();
        self.tool_traces.clear();
        self.approvals.clear();
        self.clear_pending_attachments();
        self.attachments.clear();
        self.citations.clear();
        self.search_query.clear();
        self.search_hits.clear();
        self.search_error = None;
        self.active_assistant_name = None;
        self.focus_composer = true;
    }

    fn discard_temporary_and(&mut self, action: PendingTempLeave) {
        self.temp_leave_confirm = None;
        self.discard_current_temporary_if_any();
        match action {
            PendingTempLeave::NewChat => self.new_chat_internal(),
            PendingTempLeave::TemporaryChat => self.new_temporary_chat_internal(),
            PendingTempLeave::OpenConversation(id) => {
                if let Err(err) = self.open_conversation_result(&id) {
                    self.report_error(err);
                }
            }
        }
    }

    fn refresh_assistants(&mut self) {
        match self.store.list_assistants() {
            Ok(assistants) => self.assistants = assistants,
            Err(err) => self.report_error(format!("Could not load assistants: {err}")),
        }
    }

    fn reset_assistant_form(&mut self) {
        self.assistant_editing_id = None;
        self.assistant_name.clear();
        self.assistant_description.clear();
        self.assistant_instructions.clear();
        self.assistant_model_id.clear();
        self.assistant_reasoning.clear();
        self.assistant_web_search = false;
        self.assistant_image_generation = false;
        self.assistant_code_interpreter = false;
        self.assistant_code_tool = "code_interpreter".to_string();
        self.assistant_vector_store_id.clear();
        self.assistant_note = None;
    }

    fn edit_assistant(&mut self, id: &str) {
        if let Some(assistant) = self.assistants.iter().find(|assistant| assistant.id == id) {
            self.assistant_editing_id = Some(assistant.id.clone());
            self.assistant_name = assistant.name.clone();
            self.assistant_description = assistant.description.clone();
            self.assistant_instructions = assistant.instructions.clone();
            self.assistant_model_id = assistant.model_id.clone();
            self.assistant_reasoning = assistant.reasoning_effort.clone();
            self.assistant_web_search = assistant.web_search;
            self.assistant_image_generation = assistant.image_generation;
            self.assistant_code_interpreter = assistant.code_interpreter;
            self.assistant_code_tool = assistant.code_tool.clone();
            self.assistant_vector_store_id = assistant.vector_store_id.clone();
            self.assistant_note = None;
        }
    }

    fn assistant_from_form(&self) -> Assistant {
        Assistant {
            id: self.assistant_editing_id.clone().unwrap_or_default(),
            name: self.assistant_name.clone(),
            description: self.assistant_description.clone(),
            instructions: self.assistant_instructions.clone(),
            model_id: self.assistant_model_id.clone(),
            reasoning_effort: self.assistant_reasoning.clone(),
            web_search: self.assistant_web_search,
            image_generation: self.assistant_image_generation,
            code_interpreter: self.assistant_code_interpreter,
            code_tool: self.assistant_code_tool.clone(),
            vector_store_id: self.assistant_vector_store_id.clone(),
            created_at: 0,
            updated_at: 0,
        }
    }

    fn save_assistant(&mut self) {
        let input = self.assistant_from_form();
        let result = match &self.assistant_editing_id {
            Some(_) => self.store.update_assistant(&input),
            None => self.store.create_assistant(&input),
        };
        match result {
            Ok(saved) => {
                self.assistant_editing_id = Some(saved.id);
                self.assistant_note = Some("Assistant saved".into());
                self.refresh_assistants();
                self.set_toast("Assistant saved");
            }
            Err(err) => self.report_error(format!("Could not save assistant: {err}")),
        }
    }

    fn delete_assistant(&mut self, id: &str) {
        match self.store.delete_assistant(id) {
            Ok(()) => {
                if self.assistant_editing_id.as_deref() == Some(id) {
                    self.reset_assistant_form();
                }
                self.refresh_assistants();
                self.set_toast("Assistant deleted");
            }
            Err(err) => self.report_error(format!("Could not delete assistant: {err}")),
        }
    }

    fn duplicate_assistant(&mut self, id: &str) {
        let Some(source) = self
            .assistants
            .iter()
            .find(|assistant| assistant.id == id)
            .cloned()
        else {
            return;
        };
        let mut copy = source;
        copy.id.clear();
        copy.name = format!("{} copy", copy.name);
        match self.store.create_assistant(&copy) {
            Ok(saved) => {
                self.assistant_editing_id = Some(saved.id.clone());
                self.assistant_note = Some("Duplicated assistant".into());
                self.refresh_assistants();
                self.edit_assistant(&saved.id);
                self.assistant_note = Some("Duplicated assistant".into());
                self.set_toast("Assistant duplicated");
            }
            Err(err) => self.report_error(format!("Could not duplicate assistant: {err}")),
        }
    }

    pub fn export_assistant(&mut self, id: &str) -> Result<PathBuf, String> {
        let assistant = self
            .assistants
            .iter()
            .find(|assistant| assistant.id == id)
            .cloned()
            .ok_or_else(|| "Assistant not found".to_string())?;
        let dir = self.data_dir.join("exports");
        std::fs::create_dir_all(&dir)
            .map_err(|err| format!("Could not create export folder: {err}"))?;
        let stem = sanitize_download_name(&assistant.name);
        let filename = unique_download_path(&dir, &format!("assistant-{stem}.json"));
        let json = serde_json::to_string_pretty(&assistant)
            .map_err(|err| format!("Could not serialize assistant: {err}"))?;
        std::fs::write(&filename, json)
            .map_err(|err| format!("Could not export assistant: {err}"))?;
        self.assistant_note = Some(format!("Exported to {}", filename.display()));
        self.set_toast(format!("Assistant exported to {}", filename.display()));
        Ok(filename)
    }

    pub fn import_assistant_from_path(&mut self, path: &Path) -> Result<Assistant, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|err| format!("Could not read assistant file: {err}"))?;
        let parsed: Assistant = serde_json::from_str(&text)
            .map_err(|err| format!("Could not parse assistant file: {err}"))?;
        let saved = self
            .store
            .create_assistant(&parsed)
            .map_err(|err| format!("Could not import assistant: {err}"))?;
        self.refresh_assistants();
        self.edit_assistant(&saved.id);
        self.assistant_note = Some("Assistant imported".into());
        self.set_toast(format!("Assistant imported: {}", saved.name));
        Ok(saved)
    }

    fn import_assistant_dialog(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .set_title("Import assistant JSON")
            .add_filter("Assistant JSON", &["json"])
            .pick_file()
        else {
            return;
        };
        if let Err(err) = self.import_assistant_from_path(&path) {
            self.report_error(err);
        }
    }

    pub fn apply_assistant(&mut self, id: &str) {
        let Some(assistant) = self
            .assistants
            .iter()
            .find(|assistant| assistant.id == id)
            .cloned()
        else {
            return;
        };
        if let Some(current) = self.current.clone() {
            let model = if assistant.model_id.trim().is_empty() {
                if current.model_id.trim().is_empty() {
                    self.settings.model_id.clone()
                } else {
                    current.model_id.clone()
                }
            } else {
                assistant.model_id.clone()
            };
            let reasoning = if assistant.reasoning_effort.trim().is_empty() {
                self.settings.reasoning_effort.clone()
            } else {
                assistant.reasoning_effort.clone()
            };
            if let Err(err) = self.store.set_conversation_config(
                &current.id,
                &model,
                &reasoning,
                &assistant.instructions,
                assistant.web_search,
                assistant.image_generation,
                assistant.code_interpreter,
            ) {
                self.report_error(format!("Could not apply assistant: {err}"));
                return;
            }
            self.sync_current();
            if !assistant.vector_store_id.trim().is_empty() {
                self.settings.file_search_vector_store_id = assistant.vector_store_id.clone();
            }
            if assistant.code_interpreter {
                self.settings.code_tool = assistant.code_tool.clone();
            }
            if let Err(err) = self.store.save_settings(&self.settings) {
                self.report_error(format!("Could not save assistant defaults: {err}"));
            }
        } else {
            if !assistant.model_id.trim().is_empty() {
                self.settings.model_id = assistant.model_id.clone();
            }
            if !assistant.reasoning_effort.trim().is_empty() {
                self.settings.reasoning_effort = assistant.reasoning_effort.clone();
            }
            self.settings.system_prompt = assistant.instructions.clone();
            self.settings.web_search = assistant.web_search;
            self.settings.image_generation = assistant.image_generation;
            self.settings.code_interpreter = assistant.code_interpreter;
            self.settings.code_tool = assistant.code_tool.clone();
            if !assistant.vector_store_id.trim().is_empty() {
                self.settings.file_search_vector_store_id = assistant.vector_store_id.clone();
            }
            if let Err(err) = self.store.save_settings(&self.settings) {
                self.report_error(format!("Could not save assistant defaults: {err}"));
            }
        }
        self.active_assistant_name = Some(assistant.name.clone());
        self.assistants_open = false;
        self.set_toast(format!("Assistant applied: {}", assistant.name));
    }

    fn refresh_documents(&mut self) {
        match self.store.list_documents() {
            Ok(documents) => self.documents = documents,
            Err(err) => self.report_error(format!("Could not load canvas documents: {err}")),
        }
    }

    fn new_canvas_document(&mut self) {
        self.canvas_editing_id = None;
        self.canvas_title = "Untitled document".to_string();
        self.canvas_language = "markdown".to_string();
        self.canvas_content.clear();
        self.canvas_status = Some("New document — not saved yet".into());
    }

    fn select_canvas_document(&mut self, id: &str) {
        match self.store.get_document(id) {
            Ok(document) => {
                self.canvas_editing_id = Some(document.id);
                self.canvas_title = document.title;
                self.canvas_language = document.language;
                self.canvas_content = document.content;
                self.canvas_status = None;
            }
            Err(err) => self.report_error(format!("Could not open document: {err}")),
        }
    }

    pub fn save_canvas_document(&mut self) {
        match self.canvas_editing_id.clone() {
            Some(id) => {
                if let Err(err) = self.store.update_document(
                    &id,
                    &self.canvas_title,
                    &self.canvas_language,
                    &self.canvas_content,
                ) {
                    self.report_error(format!("Could not save document: {err}"));
                    return;
                }
                self.refresh_documents();
            }
            None => match self.store.create_document(
                &self.canvas_title,
                &self.canvas_language,
                &self.canvas_content,
            ) {
                Ok(document) => {
                    self.canvas_editing_id = Some(document.id);
                    self.canvas_title = document.title;
                    self.canvas_language = document.language;
                    self.refresh_documents();
                }
                Err(err) => {
                    self.report_error(format!("Could not create document: {err}"));
                    return;
                }
            },
        }
        self.canvas_status = Some("Saved".into());
        self.set_toast("Canvas document saved");
    }

    pub fn export_canvas_document(&mut self) -> Result<PathBuf, String> {
        let dir = self.data_dir.join("exports");
        std::fs::create_dir_all(&dir)
            .map_err(|err| format!("Could not create export folder: {err}"))?;
        let stem = sanitize_download_name(&self.canvas_title);
        let filename = format!("{stem}.{}", canvas_extension(&self.canvas_language));
        let path = unique_download_path(&dir, &filename);
        std::fs::write(&path, &self.canvas_content)
            .map_err(|err| format!("Could not export document: {err}"))?;
        self.canvas_status = Some(format!("Exported to {}", path.display()));
        self.set_toast(format!("Exported to {}", path.display()));
        Ok(path)
    }

    fn delete_canvas_document(&mut self, id: &str) {
        match self.store.delete_document(id) {
            Ok(()) => {
                if self.canvas_editing_id.as_deref() == Some(id) {
                    self.new_canvas_document();
                }
                self.refresh_documents();
                self.set_toast("Document deleted");
            }
            Err(err) => self.report_error(format!("Could not delete document: {err}")),
        }
    }

    fn open_message_in_canvas(&mut self, content: &str) {
        let title = content
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .map(|line| title_from_text(line.trim_start_matches('#')))
            .unwrap_or_else(|| "Assistant reply".to_string());
        match self.store.create_document(&title, "markdown", content) {
            Ok(document) => {
                self.refresh_documents();
                self.canvas_editing_id = Some(document.id);
                self.canvas_title = document.title;
                self.canvas_language = document.language;
                self.canvas_content = document.content;
                self.canvas_status = Some("Saved from chat".into());
                self.canvas_open = true;
                self.set_toast("Saved to Canvas");
            }
            Err(err) => self.report_error(format!("Could not save to Canvas: {err}")),
        }
    }

    fn refresh_automations(&mut self) {
        match self.store.list_automations() {
            Ok(automations) => {
                self.automations = automations;
                let ids: Vec<String> = self
                    .automations
                    .iter()
                    .map(|automation| automation.id.clone())
                    .collect();
                for id in ids {
                    self.refresh_automation_runs(&id);
                }
            }
            Err(err) => self.report_error(format!("Could not load automations: {err}")),
        }
    }

    fn refresh_automation_runs(&mut self, automation_id: &str) {
        match self.store.list_automation_runs(automation_id) {
            Ok(runs) => {
                self.automation_runs.insert(automation_id.to_string(), runs);
            }
            Err(err) => self.report_error(format!("Could not load automation runs: {err}")),
        }
    }

    fn reset_automation_form(&mut self) {
        self.automation_editing_id = None;
        self.automation_name.clear();
        self.automation_prompt.clear();
        self.automation_interval = "60".to_string();
        self.automation_model_id = self.settings.model_id.clone();
        self.automation_web_search = self.settings.web_search;
        self.automation_image_generation = self.settings.image_generation;
        self.automation_code_interpreter = false;
        self.automation_enabled = true;
        self.automation_note = None;
    }

    fn edit_automation(&mut self, id: &str) {
        if let Some(automation) = self.automations.iter().find(|item| item.id == id) {
            self.automation_editing_id = Some(automation.id.clone());
            self.automation_name = automation.name.clone();
            self.automation_prompt = automation.prompt.clone();
            self.automation_interval = automation.interval_minutes.to_string();
            self.automation_model_id = automation.model_id.clone();
            self.automation_web_search = automation.web_search;
            self.automation_image_generation = automation.image_generation;
            self.automation_code_interpreter = automation.code_interpreter;
            self.automation_enabled = automation.enabled;
            self.automation_note = None;
        }
    }

    fn save_automation(&mut self) {
        let interval: i64 = match self.automation_interval.trim().parse() {
            Ok(value) if (1..=10_080).contains(&value) => value,
            _ => {
                self.report_error("Enter an interval between 1 and 10080 minutes.");
                return;
            }
        };
        if self.automation_prompt.trim().is_empty() {
            self.report_error("Enter a prompt for the automation.");
            return;
        }
        let existing = self
            .automation_editing_id
            .as_ref()
            .and_then(|id| self.automations.iter().find(|item| &item.id == id));
        let existing_next = existing.and_then(|item| {
            (item.interval_minutes == interval)
                .then_some(item.next_run_at)
                .flatten()
        });
        let mut input = Automation {
            id: self.automation_editing_id.clone().unwrap_or_default(),
            name: self.automation_name.clone(),
            prompt: self.automation_prompt.clone(),
            interval_minutes: interval,
            model_id: self.automation_model_id.clone(),
            web_search: self.automation_web_search,
            image_generation: self.automation_image_generation,
            code_interpreter: self.automation_code_interpreter,
            enabled: self.automation_enabled,
            next_run_at: existing_next,
            created_at: 0,
            updated_at: 0,
        };
        if input.next_run_at.is_none() && input.enabled {
            input.next_run_at = Some(now_ms().saturating_add(interval.saturating_mul(60_000)));
        }
        let result = match &self.automation_editing_id {
            Some(_) => self.store.update_automation(input),
            None => self.store.create_automation(input),
        };
        match result {
            Ok(saved) => {
                self.automation_editing_id = Some(saved.id);
                self.automation_note = Some("Automation saved".into());
                self.refresh_automations();
                self.set_toast("Automation saved");
            }
            Err(err) => self.report_error(format!("Could not save automation: {err}")),
        }
    }

    fn delete_automation(&mut self, id: &str) {
        if let Some(active) = self.automation_running.remove(id) {
            drop(active.handle);
            if let Err(err) = self.store.finish_automation_run(
                &active.run_id,
                "cancelled",
                "",
                Some("Automation deleted"),
            ) {
                self.report_error(format!("Could not update automation run: {err}"));
            }
        }
        match self.store.delete_automation(id) {
            Ok(()) => {
                self.automation_runs.remove(id);
                if self.automation_editing_id.as_deref() == Some(id) {
                    self.reset_automation_form();
                }
                self.refresh_automations();
                self.set_toast("Automation deleted");
            }
            Err(err) => self.report_error(format!("Could not delete automation: {err}")),
        }
    }

    fn toggle_automation_enabled(&mut self, id: &str) {
        let Some(mut automation) = self.automations.iter().find(|item| item.id == id).cloned()
        else {
            return;
        };
        automation.enabled = !automation.enabled;
        automation.next_run_at = if automation.enabled {
            Some(now_ms().saturating_add(automation.interval_minutes.saturating_mul(60_000)))
        } else {
            None
        };
        match self.store.update_automation(automation) {
            Ok(_) => self.refresh_automations(),
            Err(err) => self.report_error(format!("Could not update automation: {err}")),
        }
    }

    fn schedule_next_automation_run(&mut self, id: &str, interval_minutes: i64) {
        let next = now_ms().saturating_add(interval_minutes.saturating_mul(60_000));
        if let Err(err) = self.store.set_automation_next_run(id, Some(next)) {
            self.report_error(format!("Could not schedule next run: {err}"));
        }
        if let Some(item) = self.automations.iter_mut().find(|item| item.id == id) {
            item.next_run_at = Some(next);
        }
    }

    fn start_automation_run(&mut self, id: &str, scheduled: bool) {
        if self.automation_running.contains_key(id) {
            return;
        }
        let Some(automation) = self.automations.iter().find(|item| item.id == id).cloned() else {
            return;
        };
        let Some(key) = self.api_key() else {
            let message =
                "No OpenAI API key configured. Set OPENAI_API_KEY or add a key in Settings.";
            if scheduled {
                self.schedule_next_automation_run(id, automation.interval_minutes);
                self.automation_note =
                    Some("Skipped scheduled run: no OpenAI API key configured.".into());
            }
            self.report_error(message);
            return;
        };
        let settings = self.settings.clone();
        let model_id = if automation.model_id.trim().is_empty() {
            settings.model_id.trim().to_string()
        } else {
            automation.model_id.trim().to_string()
        };
        if model_id.is_empty() {
            let message = "Select an OpenAI model in Settings before running automations.";
            if scheduled {
                self.schedule_next_automation_run(id, automation.interval_minutes);
                self.automation_note =
                    Some("Skipped scheduled run: no OpenAI model configured.".into());
            }
            self.report_error(message);
            return;
        }
        let vector_ids: Vec<String> = settings
            .file_search_vector_store_id
            .split(',')
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .collect();
        let mcp_servers: Vec<_> = self
            .mcp_request_servers()
            .into_iter()
            .filter(|server| server.require_approval == "never")
            .collect();
        let request = ProviderRequest {
            provider: ProviderKind::OpenAi,
            conversation_id: format!("automation-{}", automation.id),
            model_id,
            prompt: automation.prompt.clone(),
            history: Vec::new(),
            attachments: Vec::new(),
            approval_responses: Vec::new(),
            previous_response_id: None,
            system_prompt: self.effective_system_prompt(None),
            reasoning_effort: settings.reasoning_effort.clone(),
            attempt: 0,
            web_search: automation.web_search,
            image_generation: automation.image_generation,
            code_interpreter: automation.code_interpreter,
            code_tool: settings.code_tool.clone(),
            file_search_vector_store_ids: vector_ids,
            mcp_servers,
            store: true,
            base_url: self.effective_base_url(),
            api_key: Some(key),
        };
        let run = match self.store.create_automation_run(id) {
            Ok(run) => run,
            Err(err) => {
                if scheduled {
                    self.schedule_next_automation_run(id, automation.interval_minutes);
                }
                self.report_error(format!("Could not start automation: {err}"));
                return;
            }
        };
        if scheduled {
            self.schedule_next_automation_run(id, automation.interval_minutes);
        }
        self.refresh_automation_runs(id);
        let (tx, rx) = mpsc::channel();
        let handle = jobs::spawn_background_run(request, Duration::from_secs(2), tx);
        self.automation_running.insert(
            id.to_string(),
            ActiveAutomationRun {
                rx,
                handle,
                run_id: run.id,
                automation_id: id.to_string(),
            },
        );
        self.automation_note = Some("Automation running…".into());
    }

    fn poll_automation_runs(&mut self) {
        let ids: Vec<String> = self.automation_running.keys().cloned().collect();
        for id in ids {
            let outcome = if let Some(active) = self.automation_running.get(&id) {
                match active.rx.try_recv() {
                    Ok(result) => Some(result),
                    Err(TryRecvError::Empty) => None,
                    Err(TryRecvError::Disconnected) => {
                        Some(Err("Automation worker ended unexpectedly".into()))
                    }
                }
            } else {
                None
            };
            let Some(result) = outcome else {
                continue;
            };
            let Some(active) = self.automation_running.remove(&id) else {
                continue;
            };
            let (status, result_text, error) = match result {
                Ok(snapshot) => {
                    let status = match snapshot.status.as_str() {
                        "completed" => "completed".to_string(),
                        "cancelled" => "cancelled".to_string(),
                        "failed" => "failed".to_string(),
                        other => other.to_string(),
                    };
                    let error = snapshot.error.clone().or_else(|| {
                        if status != "completed"
                            && status != "incomplete"
                            && snapshot.result_text.is_empty()
                        {
                            Some(format!("Background run ended with status {status}"))
                        } else {
                            None
                        }
                    });
                    (status, snapshot.result_text, error)
                }
                Err(err) => ("error".to_string(), String::new(), Some(err)),
            };
            let error = error.map(|error| self.redact_for_request(&error));
            if let Err(err) = self.store.finish_automation_run(
                &active.run_id,
                &status,
                &result_text,
                error.as_deref(),
            ) {
                self.report_error(format!("Could not save automation result: {err}"));
            }
            self.refresh_automation_runs(&active.automation_id);
            let name = self
                .automations
                .iter()
                .find(|item| item.id == active.automation_id)
                .map(|item| item.name.clone())
                .unwrap_or_else(|| "Automation".to_string());
            if status == "completed" {
                self.automation_note = Some(format!("Completed: {name}"));
                self.notify_desktop("Automation completed", &format!("“{name}” finished."));
                self.set_toast(format!("Automation completed: {name}"));
            } else if let Some(err) = error {
                if status == "error" || status == "failed" {
                    self.notify_desktop(
                        "Automation failed",
                        &format!("“{name}” could not complete."),
                    );
                }
                self.automation_note = Some(format!("Failed: {err}"));
                self.report_error(format!("Automation failed: {err}"));
            } else {
                let message = format!("Automation finished with status: {status}");
                self.automation_note = Some(message.clone());
                self.notify_desktop(
                    "Automation incomplete",
                    &format!("“{name}” finished with status {status}."),
                );
                self.report_error(message);
            }
        }
    }

    fn tick_automations(&mut self, ctx: &egui::Context) {
        let now = now_ms();
        let due: Vec<String> = self
            .automations
            .iter()
            .filter(|automation| {
                automation.enabled
                    && automation.next_run_at.is_some_and(|next| next <= now)
                    && !self.automation_running.contains_key(&automation.id)
            })
            .map(|automation| automation.id.clone())
            .collect();
        for id in due {
            self.start_automation_run(&id, true);
        }
        if self.running_automation_count() > 0 {
            ctx.request_repaint_after(Duration::from_millis(200));
        } else if self.automations.iter().any(|automation| automation.enabled) {
            ctx.request_repaint_after(Duration::from_secs(1));
        }
    }

    fn running_automation_count(&self) -> usize {
        self.automation_running.len()
    }

    pub fn with_screenshot(mut self, path: PathBuf, exit_after: bool) -> Self {
        self.screenshot_path = Some(path);
        self.exit_after_screenshot = exit_after;
        self
    }

    pub fn store(&self) -> &Store {
        &self.store
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    pub fn error_banner(&self) -> Option<&str> {
        self.error_banner.as_deref()
    }

    pub fn jobs(&self) -> &[BackgroundJob] {
        &self.jobs
    }

    pub fn library_files(&self) -> &[FileObject] {
        &self.library_files
    }

    pub fn library_stores(&self) -> &[VectorStore] {
        &self.library_stores
    }

    pub fn library_status(&self) -> Option<&str> {
        self.library_status.as_deref()
    }

    pub fn mcp_servers(&self) -> &[McpServer] {
        &self.mcp_servers
    }

    pub fn palette(&self) -> Palette {
        self.palette
    }

    pub fn set_search_query(&mut self, query: &str) {
        self.search_query = query.to_string();
        self.refresh_search();
    }

    pub fn current_conversation(&self) -> Option<&Conversation> {
        self.current.as_ref()
    }

    pub fn active_path(&self) -> &[Message] {
        &self.active_path
    }

    pub fn conversations(&self) -> &[Conversation] {
        &self.conversations
    }

    pub fn projects(&self) -> &[Project] {
        &self.projects
    }

    pub fn composer_text(&self) -> &str {
        &self.composer_text
    }

    pub fn set_composer_text(&mut self, text: &str) {
        self.composer_text = text.to_string();
        self.focus_composer = true;
    }

    pub fn is_streaming(&self) -> bool {
        self.active_stream.is_some()
    }

    // ----- Core actions -----

    fn elapsed_ms(&self) -> u64 {
        self.clock_origin.elapsed().as_millis() as u64
    }

    pub fn api_key(&self) -> Option<String> {
        config::resolve_api_key(&self.data_dir)
    }

    pub fn effective_base_url(&self) -> String {
        config::env_base_url().unwrap_or_else(|| self.settings.base_url.clone())
    }

    pub fn models(&self) -> &[String] {
        &self.models
    }

    pub fn refresh_models(&mut self) {
        if self.models_loading {
            return;
        }
        let Some(key) = self.api_key() else {
            self.models_note = Some("Add an OpenAI API key to refresh models".into());
            self.report_error(
                "No OpenAI API key configured. Set OPENAI_API_KEY or add a key in Settings.",
            );
            return;
        };
        let (tx, rx) = mpsc::channel();
        let handle = openai::spawn_model_list(self.effective_base_url(), Some(key), tx);
        self.model_fetch = Some(rx);
        self.model_fetch_handle = Some(handle);
        self.models_loading = true;
        self.models_note = Some("Loading models…".into());
    }

    // ----- Voice and audio -----

    pub fn start_speech(&mut self, message_id: &str, content: &str) {
        self.stop_speech();
        let speech = audio::markdown_to_speech(content);
        if speech.is_empty() {
            self.report_error("There is no text to read aloud");
            return;
        }
        let Some(key) = self.api_key() else {
            self.report_error(
                "No OpenAI API key configured. Set OPENAI_API_KEY or add a key in Settings.",
            );
            return;
        };
        let settings = self.settings.clone();
        let (tx, rx) = mpsc::channel();
        let handle = voice::spawn_speech(
            self.effective_base_url(),
            Some(key),
            settings.tts_model,
            settings.tts_voice,
            speech,
            tx,
        );
        self.speech_rx = Some(rx);
        self.speech_handle = Some(handle);
        self.speech_loading = true;
        self.speech_message_id = Some(message_id.to_string());
        self.speech_paused = false;
    }

    pub fn stop_speech(&mut self) {
        if let Some(mut handle) = self.speech_handle.take() {
            handle.cancel();
        }
        self.speech_rx = None;
        self.speech_loading = false;
        self.speech_paused = false;
        self.speech_message_id = None;
        if let Some(player) = self.audio_player.take() {
            player.stop();
        }
    }

    pub fn toggle_speech_pause(&mut self) {
        if let Some(player) = &self.audio_player {
            if player.is_paused() {
                player.resume();
                self.speech_paused = false;
            } else {
                player.pause();
                self.speech_paused = true;
            }
        }
    }

    pub fn start_dictation(&mut self) {
        if self.recorder.is_some() || self.stt_loading {
            return;
        }
        if self.api_key().is_none() {
            self.report_error(
                "No OpenAI API key configured. Set OPENAI_API_KEY or add a key in Settings.",
            );
            return;
        }
        match AudioRecorder::start(audio::STT_INPUT_RATE, false) {
            Ok(recorder) => {
                self.recorder = Some(recorder);
                self.recording_started = Some(Instant::now());
            }
            Err(err) => self.report_error(err),
        }
    }

    pub fn stop_dictation(&mut self) {
        let Some(recorder) = self.recorder.take() else {
            return;
        };
        self.recording_started = None;
        let samples = recorder.stop();
        if samples.is_empty() {
            self.report_error("No audio was recorded");
            return;
        }
        let Some(key) = self.api_key() else {
            self.report_error(
                "No OpenAI API key configured. Set OPENAI_API_KEY or add a key in Settings.",
            );
            return;
        };
        let wav = match audio::encode_wav_mono(&samples, audio::STT_INPUT_RATE) {
            Ok(wav) => wav,
            Err(err) => {
                self.report_error(err);
                return;
            }
        };
        let settings = self.settings.clone();
        let (tx, rx) = mpsc::channel();
        let handle = voice::spawn_transcription(
            self.effective_base_url(),
            Some(key),
            settings.stt_model,
            wav,
            "dictation.wav".to_string(),
            tx,
        );
        self.stt_rx = Some(rx);
        self.stt_handle = Some(handle);
        self.stt_loading = true;
    }

    pub fn apply_transcription_text(&mut self, text: &str) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        if self
            .composer_text
            .chars()
            .last()
            .is_some_and(|ch| !ch.is_whitespace())
        {
            self.composer_text.push(' ');
        }
        self.composer_text.push_str(text);
        self.focus_composer = true;
        self.set_toast("Transcribed");
    }

    pub fn start_realtime_session(&mut self) {
        if !self.settings.realtime_enabled {
            self.report_error("Realtime voice mode is disabled in Settings");
            return;
        }
        let Some(key) = self.api_key() else {
            self.report_error(
                "No OpenAI API key configured. Set OPENAI_API_KEY or add a key in Settings.",
            );
            return;
        };
        self.stop_realtime_session();
        let settings = self.settings.clone();
        let config = RealtimeConfig {
            base_url: self.effective_base_url(),
            api_key: key,
            model: settings.realtime_model,
            voice: settings.realtime_voice,
            transcription_model: settings.stt_model,
            instructions: settings.system_prompt,
            enable_audio: true,
        };
        let session = realtime::spawn(config);
        self.realtime = Some(RealtimeUi {
            events: session.events,
            commands: session.commands,
            handle: Some(session.handle),
            status: "Connecting…".into(),
            output_transcript: String::new(),
            input_transcript: String::new(),
            error: None,
        });
    }

    pub fn stop_realtime_session(&mut self) {
        if let Some(rt) = self.realtime.take() {
            let _ = rt.commands.send(RealtimeCommand::Stop);
            if let Some(mut handle) = rt.handle {
                handle.cancel();
            }
        }
    }

    pub fn interrupt_realtime(&mut self) {
        if let Some(rt) = &self.realtime {
            let _ = rt.commands.send(RealtimeCommand::Interrupt);
        }
    }

    fn poll_realtime(&mut self) {
        if self.realtime.is_none() {
            return;
        }
        let mut events = Vec::new();
        let mut disconnected = false;
        if let Some(rt) = &self.realtime {
            loop {
                match rt.events.try_recv() {
                    Ok(event) => events.push(event),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
        }
        if events.is_empty() && !disconnected {
            return;
        }
        if let Some(rt) = &mut self.realtime {
            let mut closed = false;
            for event in events {
                match event {
                    RealtimeEvent::Status(status) => rt.status = status,
                    RealtimeEvent::OutputAudio(_) => {}
                    RealtimeEvent::OutputTranscriptDelta(delta) => {
                        rt.output_transcript.push_str(&delta);
                    }
                    RealtimeEvent::InputTranscript(text) => {
                        if !rt.input_transcript.is_empty() {
                            rt.input_transcript.push(' ');
                        }
                        rt.input_transcript.push_str(&text);
                    }
                    RealtimeEvent::Error(message) => {
                        rt.error = Some(message);
                        rt.status = "Error".into();
                    }
                    RealtimeEvent::Closed => {
                        closed = true;
                        rt.status = if rt.error.is_some() {
                            "Error".into()
                        } else {
                            "Closed".into()
                        };
                    }
                }
            }
            if disconnected && !closed {
                closed = true;
                rt.error = Some("Realtime connection ended unexpectedly.".into());
                rt.status = "Error".into();
            }
            if closed {
                rt.handle = None;
            }
        }
    }

    pub fn voice_active(&self) -> bool {
        self.recorder.is_some()
            || self.stt_loading
            || self.speech_loading
            || self.audio_player.is_some()
            || self.realtime.as_ref().is_some_and(|rt| rt.handle.is_some())
    }

    // ----- MCP approvals continuation -----

    fn respond_to_approval(&mut self, message_id: &str, approval_id: &str, approve: bool) {
        if self.active_stream.is_some() {
            return;
        }
        let Some(key) = self.api_key() else {
            self.report_error(
                "No OpenAI API key configured. Set OPENAI_API_KEY or add a key in Settings.",
            );
            return;
        };
        let Some(conversation) = self.current.clone() else {
            self.report_error("No chat is open.");
            return;
        };
        let Some(parent_message) = self
            .messages
            .iter()
            .find(|message| message.id == message_id)
            .cloned()
        else {
            self.report_error("Could not find the approval request message.");
            return;
        };
        let Some(response_id) = parent_message.response_id.clone() else {
            self.report_error("Cannot continue: the original response id is missing.");
            return;
        };
        if conversation.temporary {
            self.report_error(
                "MCP approvals require a stored response and are unavailable in temporary chats.",
            );
            return;
        }
        let settings = self.settings.clone();
        let model_id = if !conversation.model_id.trim().is_empty() {
            conversation.model_id.clone()
        } else {
            settings.model_id.clone()
        };
        if model_id.trim().is_empty() {
            self.report_error("Select an OpenAI model in Settings.");
            return;
        }
        let status = if approve { "approved" } else { "denied" };
        if let Some(list) = self.approvals.get_mut(message_id)
            && let Some(record) = list.iter_mut().find(|record| record.id == approval_id)
        {
            record.status = status.to_string();
        }
        if let Err(err) = self
            .store
            .update_message_approval_status(message_id, approval_id, status)
        {
            self.report_error(format!("Could not update approval: {err}"));
        }
        let attempt = self
            .messages
            .iter()
            .filter(|message| {
                message.parent_id.as_deref() == Some(message_id) && message.role == Role::Assistant
            })
            .map(|message| message.attempt)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        let vector_ids: Vec<String> = settings
            .file_search_vector_store_id
            .split(',')
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .collect();
        let mcp_servers = self.mcp_request_servers();
        let request = ProviderRequest {
            provider: ProviderKind::OpenAi,
            conversation_id: conversation.id.clone(),
            model_id: model_id.clone(),
            prompt: String::new(),
            history: Vec::new(),
            attachments: Vec::new(),
            approval_responses: vec![(approval_id.to_string(), approve)],
            previous_response_id: Some(response_id),
            system_prompt: self.effective_system_prompt(Some(&conversation)),
            reasoning_effort: if conversation.reasoning_effort.trim().is_empty() {
                settings.reasoning_effort.clone()
            } else {
                conversation.reasoning_effort.clone()
            },
            attempt,
            web_search: conversation.web_search,
            image_generation: conversation.image_generation,
            code_interpreter: conversation.code_interpreter,
            code_tool: settings.code_tool.clone(),
            file_search_vector_store_ids: vector_ids,
            mcp_servers,
            store: !conversation.temporary,
            base_url: self.effective_base_url(),
            api_key: Some(key),
        };
        let (tx, rx) = mpsc::channel();
        match self.store.create_message_activated(
            &conversation.id,
            Some(message_id),
            Role::Assistant,
            "",
            MessageStatus::Streaming,
            Some(&model_id),
            attempt,
        ) {
            Ok(assistant) => {
                self.messages.push(assistant.clone());
                if !self.sync_current() {
                    let _ = self.store.update_message_result(
                        &assistant.id,
                        "",
                        MessageStatus::Error,
                        None,
                        "",
                        0,
                        0,
                        Some("Could not refresh chat"),
                    );
                    self.refresh_lists();
                    return;
                }
                self.refresh_lists();
                self.live_tools.clear();
                self.live_citations.clear();
                let handle = openai::spawn_generation(request, tx);
                self.active_stream = Some(ActiveStream {
                    message_id: assistant.id,
                    conversation_id: conversation.id,
                    kind: StreamKind::Live {
                        rx,
                        handle,
                        response_id: None,
                        usage_input: 0,
                        usage_output: 0,
                        citations: Vec::new(),
                        tool_traces: Vec::new(),
                    },
                });
            }
            Err(err) => self.report_error(format!("Could not continue after approval: {err}")),
        }
    }

    // ----- Files & vector store library -----

    fn poll_container_download(&mut self) {
        let mut outcome: Option<Result<PathBuf, String>> = None;
        if let Some(rx) = &self.container_download_rx {
            match rx.try_recv() {
                Ok(result) => outcome = Some(result),
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    outcome = Some(Err("File download ended unexpectedly".into()));
                }
            }
        }
        if let Some(result) = outcome {
            self.container_download_rx = None;
            self.container_download_handle = None;
            match result {
                Ok(path) => self.set_toast(format!("Saved to {}", path.display())),
                Err(err) => self.report_error(format!("Could not save container file: {err}")),
            }
        }
    }

    fn download_container_file(&mut self, title: &str, container_id: &str, file_id: &str) {
        if self.container_download_rx.is_some() {
            self.set_toast("A file download is already in progress");
            return;
        }
        let Some(key) = self.api_key() else {
            self.report_error(
                "No OpenAI API key configured. Set OPENAI_API_KEY or add a key in Settings.",
            );
            return;
        };
        let dir = self.data_dir.join("downloads");
        let filename = sanitize_download_name(title);
        let destination = unique_download_path(&dir, &filename);
        let (tx, rx) = mpsc::channel();
        let handle = retrieval::spawn_download_container_file(
            self.effective_base_url(),
            Some(key),
            container_id.to_string(),
            file_id.to_string(),
            destination,
            tx,
        );
        self.container_download_rx = Some(rx);
        self.container_download_handle = Some(handle);
        self.set_toast("Downloading generated file…");
    }

    pub fn open_library(&mut self) {
        self.library_open = true;
        self.refresh_library();
    }

    fn library_action_blocked(&mut self, action: &str) -> bool {
        if self.library_action_rx.is_some() {
            self.library_status = Some(format!(
                "Wait for the current library action to finish before you {action}."
            ));
            true
        } else {
            false
        }
    }

    fn refresh_library(&mut self) {
        if self.library_loading {
            return;
        }
        let Some(key) = self.api_key() else {
            self.library_list_rx = None;
            self.library_list_handle = None;
            self.library_loading = false;
            self.library_files.clear();
            self.library_stores.clear();
            self.library_status =
                Some("Add an OpenAI API key in Settings to manage files and vector stores.".into());
            return;
        };
        self.library_loading = true;
        self.library_status = Some("Loading library…".into());
        let (tx, rx) = mpsc::channel();
        let handle = retrieval::spawn_list_library(self.effective_base_url(), Some(key), tx);
        self.library_list_rx = Some(rx);
        self.library_list_handle = Some(handle);
    }

    fn library_pick_upload(&mut self) {
        if self.library_action_blocked("upload") {
            return;
        }
        if self.api_key().is_none() {
            self.library_status = Some("Add an OpenAI API key in Settings to upload files.".into());
            return;
        }
        let Some(path) = rfd::FileDialog::new().set_title("Upload file").pick_file() else {
            return;
        };
        self.start_library_upload(path);
    }

    fn start_library_upload(&mut self, path: PathBuf) {
        if self.library_action_blocked("upload") {
            return;
        }
        let Some(key) = self.api_key() else {
            self.library_status = Some("Add an OpenAI API key in Settings to upload files.".into());
            return;
        };
        let name = path
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or("file")
            .to_string();
        self.library_status = Some(format!("Uploading {name}…"));
        let (tx, rx) = mpsc::channel();
        let handle = retrieval::spawn_upload_file(self.effective_base_url(), Some(key), path, tx);
        let relay = rx;
        let (relay_tx, relay_rx) = mpsc::channel::<Result<String, String>>();
        let relay_handle = std::thread::spawn(move || {
            if let Ok(result) = relay.recv() {
                let _ = relay_tx.send(result.map(|file| format!("Uploaded {}", file.filename)));
            }
        });
        let _ = relay_handle;
        // Wrap the typed worker in a string-result channel by polling on a helper thread
        // would add overhead; instead keep a dedicated relay receiver below.
        self.library_action_rx = Some(relay_rx);
        self.library_action_handle = Some(handle);
    }

    fn create_library_store(&mut self) {
        if self.library_action_blocked("create a vector store") {
            return;
        }
        let Some(key) = self.api_key() else {
            self.library_status =
                Some("Add an OpenAI API key in Settings to create vector stores.".into());
            return;
        };
        let name = self.library_store_name.trim().to_string();
        if name.is_empty() {
            self.library_status = Some("Enter a name for the vector store".into());
            return;
        }
        let file_ids = self
            .library_selected_file
            .clone()
            .filter(|id| !id.is_empty())
            .into_iter()
            .collect();
        self.library_status = Some(format!("Creating vector store “{name}”…"));
        let (tx, rx) = mpsc::channel();
        let handle = retrieval::spawn_create_vector_store(
            self.effective_base_url(),
            Some(key),
            name,
            file_ids,
            tx,
        );
        let (relay_tx, relay_rx) = mpsc::channel::<Result<String, String>>();
        let relay = rx;
        std::thread::spawn(move || {
            if let Ok(result) = relay.recv() {
                let _ = relay_tx
                    .send(result.map(|store| format!("Created vector store “{}”", store.name)));
            }
        });
        self.library_action_rx = Some(relay_rx);
        self.library_action_handle = Some(handle);
    }

    fn delete_library_file(&mut self, id: &str) {
        if self.library_action_blocked("delete a file") {
            return;
        }
        let Some(key) = self.api_key() else {
            self.library_status = Some("Add an OpenAI API key in Settings to delete files.".into());
            return;
        };
        self.library_status = Some("Deleting file…".into());
        let (tx, rx) = mpsc::channel();
        let handle =
            retrieval::spawn_delete_file(self.effective_base_url(), Some(key), id.to_string(), tx);
        let (relay_tx, relay_rx) = mpsc::channel::<Result<String, String>>();
        std::thread::spawn(move || {
            if let Ok(result) = rx.recv() {
                let _ = relay_tx.send(result.map(|id| format!("Deleted file {id}")));
            }
        });
        self.library_action_rx = Some(relay_rx);
        self.library_action_handle = Some(handle);
    }

    fn delete_library_store(&mut self, id: &str) {
        if self.library_action_blocked("delete a vector store") {
            return;
        }
        let Some(key) = self.api_key() else {
            self.library_status =
                Some("Add an OpenAI API key in Settings to delete vector stores.".into());
            return;
        };
        self.library_status = Some("Deleting vector store…".into());
        let (tx, rx) = mpsc::channel();
        let handle = retrieval::spawn_delete_vector_store(
            self.effective_base_url(),
            Some(key),
            id.to_string(),
            tx,
        );
        let (relay_tx, relay_rx) = mpsc::channel::<Result<String, String>>();
        std::thread::spawn(move || {
            if let Ok(result) = rx.recv() {
                let _ = relay_tx.send(result.map(|id| format!("Deleted vector store {id}")));
            }
        });
        self.library_action_rx = Some(relay_rx);
        self.library_action_handle = Some(handle);
    }

    fn set_file_search_store(&mut self, store_id: Option<&str>) {
        let mut settings = self.settings.clone();
        settings.file_search_vector_store_id = store_id.unwrap_or_default().to_string();
        if self.set_settings(settings) {
            self.set_toast(if store_id.is_some() {
                "File search enabled for the selected vector store"
            } else {
                "File search cleared"
            });
        }
    }

    fn poll_library_channels(&mut self) {
        let mut list_outcome: Option<Result<LibraryData, String>> = None;
        if let Some(rx) = &self.library_list_rx {
            match rx.try_recv() {
                Ok(result) => list_outcome = Some(result),
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    list_outcome = Some(Err("Library request ended unexpectedly".into()));
                }
            }
        }
        if let Some(result) = list_outcome {
            self.library_list_rx = None;
            self.library_list_handle = None;
            self.library_loading = false;
            match result {
                Ok(data) => {
                    self.library_files = data.files;
                    self.library_stores = data.stores;
                    self.library_status = Some(format!(
                        "{} files · {} vector stores",
                        self.library_files.len(),
                        self.library_stores.len()
                    ));
                }
                Err(err) => {
                    self.library_status = Some(format!("Library error: {err}"));
                }
            }
        }
        let mut action_outcome: Option<Result<String, String>> = None;
        if let Some(rx) = &self.library_action_rx {
            match rx.try_recv() {
                Ok(result) => action_outcome = Some(result),
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    action_outcome = Some(Err("Library action ended unexpectedly".into()));
                }
            }
        }
        if let Some(result) = action_outcome {
            self.library_action_rx = None;
            self.library_action_handle = None;
            match result {
                Ok(message) => {
                    self.set_toast(message);
                    self.refresh_library();
                }
                Err(err) => {
                    self.library_status = Some(format!("Library error: {err}"));
                    self.report_error(format!("Library action failed: {err}"));
                }
            }
        }
    }

    // ----- Background jobs -----

    pub fn open_jobs(&mut self) {
        self.jobs_open = true;
        self.refresh_jobs();
    }

    fn refresh_jobs(&mut self) {
        match self.store.list_background_jobs() {
            Ok(jobs) => self.jobs = jobs,
            Err(err) => self.report_error(format!("Could not load background jobs: {err}")),
        }
    }

    pub fn start_background_job(&mut self) {
        if self.job_start_rx.is_some() {
            self.report_error("A background job is already starting. Please wait for it.");
            return;
        }
        let prompt = self.job_prompt.trim().to_string();
        if prompt.is_empty() {
            self.report_error("Enter a prompt for the background job");
            return;
        }
        let Some(key) = self.api_key() else {
            self.report_error(
                "No OpenAI API key configured. Set OPENAI_API_KEY or add a key in Settings.",
            );
            return;
        };
        let settings = self.settings.clone();
        let model = settings.model_id.trim().to_string();
        if model.is_empty() {
            self.report_error("Select an OpenAI model in Settings.");
            return;
        }
        let now = now_ms();
        let job = BackgroundJob {
            id: new_id(),
            response_id: None,
            conversation_id: self.current.as_ref().map(|c| c.id.clone()),
            title: title_from_text(&prompt),
            prompt: prompt.clone(),
            model: model.clone(),
            status: "starting".into(),
            result_text: String::new(),
            error: None,
            created_at: now,
            updated_at: now,
        };
        if let Err(err) = self.store.save_background_job(&job) {
            self.report_error(format!("Could not save background job: {err}"));
            return;
        }
        self.jobs.insert(0, job.clone());
        self.job_prompt.clear();
        let vector_ids: Vec<String> = settings
            .file_search_vector_store_id
            .split(',')
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .collect();
        let mcp_servers: Vec<_> = self
            .mcp_request_servers()
            .into_iter()
            .filter(|server| server.require_approval == "never")
            .collect();
        let request = ProviderRequest {
            provider: ProviderKind::OpenAi,
            conversation_id: job.id.clone(),
            model_id: model,
            prompt,
            history: Vec::new(),
            attachments: Vec::new(),
            approval_responses: Vec::new(),
            previous_response_id: None,
            system_prompt: settings.system_prompt,
            reasoning_effort: settings.reasoning_effort,
            attempt: 0,
            web_search: settings.web_search,
            image_generation: settings.image_generation,
            code_interpreter: settings.code_interpreter,
            code_tool: settings.code_tool,
            file_search_vector_store_ids: vector_ids,
            mcp_servers,
            store: true,
            base_url: self.effective_base_url(),
            api_key: Some(key),
        };
        let (tx, rx) = mpsc::channel();
        let handle = jobs::spawn_create(request, tx);
        self.job_start_rx = Some(rx);
        self.job_start_handle = Some(handle);
        self.job_start_local_id = Some(job.id);
    }

    fn apply_job_snapshot(&mut self, local_id: &str, result: Result<BackgroundSnapshot, String>) {
        let result = match result {
            Ok(mut snapshot) => {
                snapshot.error = snapshot.error.map(|error| self.redact_for_request(&error));
                Ok(snapshot)
            }
            Err(err) => Err(self.redact_for_request(&err)),
        };
        match result {
            Ok(snapshot) => {
                let mut completed = false;
                let mut failed = false;
                if let Some(job) = self.jobs.iter_mut().find(|job| job.id == local_id) {
                    job.response_id = Some(snapshot.response_id.clone());
                    job.status = snapshot.status.clone();
                    if !snapshot.result_text.is_empty() {
                        job.result_text = snapshot.result_text.clone();
                    }
                    job.error = snapshot.error.clone();
                    job.updated_at = now_ms();
                    completed = snapshot.status == "completed";
                    failed = snapshot.status == "failed";
                    let saved = job.clone();
                    if let Err(err) = self.store.save_background_job(&saved) {
                        self.report_error(format!("Could not save background job: {err}"));
                    }
                }
                if completed {
                    let title = self
                        .jobs
                        .iter()
                        .find(|job| job.id == local_id)
                        .map(|job| job.title.clone())
                        .unwrap_or_else(|| "Background job".to_string());
                    self.notify_desktop(
                        "Background job completed",
                        &format!("“{title}” is ready."),
                    );
                    self.set_toast("Background job completed");
                }
                if failed {
                    let title = self
                        .jobs
                        .iter()
                        .find(|job| job.id == local_id)
                        .map(|job| job.title.clone())
                        .unwrap_or_else(|| "Background job".to_string());
                    self.notify_desktop(
                        "Background job failed",
                        &format!("“{title}” did not complete."),
                    );
                    let error_text = self
                        .jobs
                        .iter()
                        .find(|job| job.id == local_id)
                        .and_then(|job| job.error.clone())
                        .unwrap_or_else(|| "unknown error".to_string());
                    self.report_error(format!("Background job failed: {error_text}"));
                }
            }
            Err(err) => {
                if let Some(job) = self.jobs.iter_mut().find(|job| job.id == local_id) {
                    job.status = "failed".into();
                    job.error = Some(err.clone());
                    job.updated_at = now_ms();
                    let saved = job.clone();
                    if let Err(save_err) = self.store.save_background_job(&saved) {
                        self.report_error(format!(
                            "Could not save background job failure: {save_err}"
                        ));
                    }
                }
                self.report_error(format!("Background job error: {err}"));
            }
        }
    }

    fn cancel_background_job(&mut self, id: &str) {
        if self.job_cancel_rx.is_some() {
            self.report_error("Another job cancellation is still pending.");
            return;
        }
        let Some(job) = self.jobs.iter().find(|job| job.id == id).cloned() else {
            return;
        };
        if !job_is_active(&job.status) {
            self.report_error("The job is not active.");
            return;
        }
        if job.status == "cancelling" {
            self.report_error("This job is already being cancelled.");
            return;
        }
        let Some(response_id) = job.response_id.clone() else {
            self.report_error("The job has not started yet");
            return;
        };
        let Some(key) = self.api_key() else {
            self.report_error(
                "No OpenAI API key configured. Set OPENAI_API_KEY or add a key in Settings.",
            );
            return;
        };
        let previous_status = job.status.clone();
        if let Some(entry) = self.jobs.iter_mut().find(|job| job.id == id) {
            entry.status = "cancelling".into();
            entry.updated_at = now_ms();
            let saved = entry.clone();
            if let Err(err) = self.store.save_background_job(&saved) {
                self.report_error(format!("Could not save job cancellation state: {err}"));
            }
        }
        let (tx, rx) = mpsc::channel();
        let handle = jobs::spawn_cancel(self.effective_base_url(), Some(key), response_id, tx);
        self.job_cancel_rx = Some(rx);
        self.job_cancel_handle = Some(handle);
        self.job_cancel_local_id = Some(id.to_string());
        self.job_cancel_previous_status = Some(previous_status);
    }

    fn delete_background_job(&mut self, id: &str) {
        if self.job_start_local_id.as_deref() == Some(id) {
            self.report_error("Wait for the background job to finish starting before deleting it.");
            return;
        }
        if self.job_cancel_local_id.as_deref() == Some(id) {
            self.report_error(
                "Wait for the cancellation request to finish before deleting the job.",
            );
            return;
        }
        if let Some(job) = self.jobs.iter().find(|job| job.id == id)
            && job_is_active(&job.status)
            && job.response_id.is_some()
        {
            self.cancel_background_job(id);
        }
        if let Err(err) = self.store.delete_background_job(id) {
            self.report_error(format!("Could not delete background job: {err}"));
        }
        self.jobs.retain(|job| job.id != id);
    }

    fn poll_jobs_channels(&mut self) {
        let mut start_outcome: Option<Result<BackgroundSnapshot, String>> = None;
        if let Some(rx) = &self.job_start_rx {
            match rx.try_recv() {
                Ok(result) => start_outcome = Some(result),
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    start_outcome = Some(Err("Background job request ended unexpectedly".into()));
                }
            }
        }
        if let Some(result) = start_outcome {
            self.job_start_rx = None;
            self.job_start_handle = None;
            if let Some(local_id) = self.job_start_local_id.take() {
                self.apply_job_snapshot(&local_id, result);
            }
        }
        let mut cancel_outcome: Option<Result<BackgroundSnapshot, String>> = None;
        if let Some(rx) = &self.job_cancel_rx {
            match rx.try_recv() {
                Ok(result) => cancel_outcome = Some(result),
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    cancel_outcome = Some(Err("Cancel request ended unexpectedly".into()));
                }
            }
        }
        if let Some(result) = cancel_outcome {
            self.job_cancel_rx = None;
            self.job_cancel_handle = None;
            let previous_status = self.job_cancel_previous_status.take();
            if let Some(local_id) = self.job_cancel_local_id.take() {
                match result {
                    Ok(snapshot) => self.apply_job_snapshot(&local_id, Ok(snapshot)),
                    Err(err) => {
                        if let Some(job) = self.jobs.iter_mut().find(|job| job.id == local_id) {
                            job.status =
                                previous_status.unwrap_or_else(|| "in_progress".to_string());
                            job.error = Some(err.clone());
                            job.updated_at = now_ms();
                            let saved = job.clone();
                            if let Err(save_err) = self.store.save_background_job(&saved) {
                                self.report_error(format!(
                                    "Could not save job cancel failure: {save_err}"
                                ));
                            }
                        }
                        self.report_error(format!("Could not cancel job: {err}"));
                    }
                }
            }
        }
        let poll_keys: Vec<String> = self.job_polls.keys().cloned().collect();
        for key in poll_keys {
            let mut outcome: Option<Result<BackgroundSnapshot, String>> = None;
            if let Some((rx, _)) = self.job_polls.get(&key) {
                match rx.try_recv() {
                    Ok(result) => outcome = Some(result),
                    Err(TryRecvError::Empty) => {}
                    Err(TryRecvError::Disconnected) => {
                        outcome = Some(Err("Background poll ended unexpectedly".into()));
                    }
                }
            }
            if let Some(result) = outcome {
                self.job_polls.remove(&key);
                self.apply_job_snapshot(&key, result);
            }
        }
        let active_jobs: Vec<(String, String)> = self
            .jobs
            .iter()
            .filter(|job| job_is_active(&job.status))
            .filter_map(|job| {
                job.response_id
                    .clone()
                    .map(|response_id| (job.id.clone(), response_id))
            })
            .collect();
        if active_jobs.is_empty() {
            return;
        }
        let due = self
            .job_last_poll
            .is_none_or(|last| last.elapsed() >= Duration::from_millis(1000));
        if !due {
            return;
        }
        let Some(key) = self.api_key() else {
            const MESSAGE: &str = "No OpenAI API key configured. Add a key in Settings to resume background job polling.";
            let mut save_errors = Vec::new();
            for job in &mut self.jobs {
                if job_is_active(&job.status)
                    && job.response_id.is_some()
                    && job.error.as_deref() != Some(MESSAGE)
                {
                    job.error = Some(MESSAGE.to_string());
                    job.updated_at = now_ms();
                    let saved = job.clone();
                    if let Err(err) = self.store.save_background_job(&saved) {
                        save_errors.push(format!("Could not save background job status: {err}"));
                    }
                }
            }
            for error in save_errors {
                self.report_error(error);
            }
            return;
        };
        self.job_last_poll = Some(Instant::now());
        for (local_id, response_id) in active_jobs {
            if self.job_polls.contains_key(&local_id) {
                continue;
            }
            let (tx, rx) = mpsc::channel();
            let handle = jobs::spawn_poll(
                self.effective_base_url(),
                Some(key.clone()),
                response_id,
                tx,
            );
            self.job_polls.insert(local_id, (rx, handle));
        }
    }

    fn jobs_active(&self) -> bool {
        self.job_start_rx.is_some()
            || self.job_cancel_rx.is_some()
            || (self.api_key().is_some()
                && self
                    .jobs
                    .iter()
                    .any(|job| job_is_active(&job.status) && job.response_id.is_some()))
    }

    // ----- MCP servers -----

    pub fn open_mcp_modal(&mut self) {
        self.mcp_open = true;
        self.refresh_mcp_servers();
    }

    fn refresh_mcp_servers(&mut self) {
        match self.store.list_mcp_servers() {
            Ok(servers) => self.mcp_servers = servers,
            Err(err) => self.report_error(format!("Could not load MCP servers: {err}")),
        }
    }

    fn edit_mcp_server(&mut self, id: &str) {
        if let Some(server) = self.mcp_servers.iter().find(|server| server.id == id) {
            self.mcp_editing_id = Some(id.to_string());
            self.mcp_label = server.label.clone();
            self.mcp_url = server.url.clone();
            self.mcp_approval = server.require_approval.clone();
            self.mcp_auth_input.clear();
            self.mcp_note = Some("Leave authorization blank to keep the saved token.".into());
        }
    }

    fn reset_mcp_form(&mut self) {
        self.mcp_editing_id = None;
        self.mcp_label.clear();
        self.mcp_url.clear();
        self.mcp_approval = "never".to_string();
        self.mcp_auth_input.clear();
        self.mcp_note = None;
    }

    fn save_mcp_server(&mut self) {
        let label = self.mcp_label.trim().to_string();
        let url = self.mcp_url.trim().to_string();
        let approval = self.mcp_approval.clone();
        let previous_url = self
            .mcp_editing_id
            .as_ref()
            .and_then(|id| self.mcp_servers.iter().find(|server| &server.id == id))
            .map(|server| server.url.clone());
        let saved = match self.mcp_editing_id.clone() {
            Some(id) => self
                .store
                .update_mcp_server(&id, &label, &url, &approval, true),
            None => self.store.create_mcp_server(&label, &url, &approval),
        };
        match saved {
            Ok(server) => {
                let auth = self.mcp_auth_input.trim();
                if !auth.is_empty() {
                    if let Err(err) =
                        config::save_mcp_authorization(&self.data_dir, &server.id, Some(auth))
                    {
                        self.mcp_note = Some(format!("Could not save authorization: {err}"));
                        return;
                    }
                } else if previous_url.as_deref().is_some_and(|old| old != server.url) {
                    if let Err(err) =
                        config::save_mcp_authorization(&self.data_dir, &server.id, None)
                    {
                        self.mcp_note = Some(format!(
                            "URL changed, but saved authorization could not be cleared: {err}"
                        ));
                        return;
                    }
                    self.mcp_note = Some(
                        "Server URL changed; re-enter authorization to send it to the new endpoint."
                            .into(),
                    );
                }
                self.reset_mcp_form();
                self.refresh_mcp_servers();
                self.set_toast("MCP server saved");
            }
            Err(err) => {
                self.mcp_note = Some(format!("Could not save MCP server: {err}"));
            }
        }
    }

    fn delete_mcp_server(&mut self, id: &str) {
        if let Err(err) = config::save_mcp_authorization(&self.data_dir, id, None) {
            self.report_error(format!("Could not clear MCP authorization: {err}"));
        }
        match self.store.delete_mcp_server(id) {
            Ok(()) => {
                if self.mcp_editing_id.as_deref() == Some(id) {
                    self.reset_mcp_form();
                }
                self.refresh_mcp_servers();
                self.set_toast("MCP server deleted");
            }
            Err(err) => self.mcp_note = Some(format!("Could not delete MCP server: {err}")),
        }
    }

    fn clear_mcp_authorization(&mut self) {
        let Some(id) = self.mcp_editing_id.clone() else {
            return;
        };
        match config::save_mcp_authorization(&self.data_dir, &id, None) {
            Ok(()) => {
                self.mcp_auth_input.clear();
                self.mcp_note = Some("Saved authorization cleared".into());
            }
            Err(err) => {
                self.mcp_note = Some(format!("Could not clear authorization: {err}"));
            }
        }
    }

    fn poll_voice_channels(&mut self) {
        let mut speech_outcome: Option<Result<Vec<u8>, String>> = None;
        if let Some(rx) = &self.speech_rx {
            match rx.try_recv() {
                Ok(result) => speech_outcome = Some(result),
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    speech_outcome = Some(Err("Speech worker ended unexpectedly".into()));
                }
            }
        }
        if let Some(result) = speech_outcome {
            self.speech_rx = None;
            self.speech_handle = None;
            self.speech_loading = false;
            match result {
                Ok(wav) => {
                    match audio::decode_wav_to_mono(&wav)
                        .and_then(|(samples, rate)| AudioPlayback::play_mono(samples, rate))
                    {
                        Ok(player) => {
                            self.audio_player = Some(player);
                            self.speech_paused = false;
                        }
                        Err(err) => {
                            self.speech_message_id = None;
                            self.report_error(format!("Read aloud failed: {err}"));
                        }
                    }
                }
                Err(err) => {
                    self.speech_message_id = None;
                    self.report_error(format!("Read aloud failed: {err}"));
                }
            }
        }
        if self
            .audio_player
            .as_ref()
            .is_some_and(|player| player.is_finished())
        {
            self.audio_player = None;
            self.speech_message_id = None;
            self.speech_paused = false;
        }
        let mut stt_outcome: Option<Result<String, String>> = None;
        if let Some(rx) = &self.stt_rx {
            match rx.try_recv() {
                Ok(result) => stt_outcome = Some(result),
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    stt_outcome = Some(Err("Transcription worker ended unexpectedly".into()));
                }
            }
        }
        if let Some(result) = stt_outcome {
            self.stt_rx = None;
            self.stt_handle = None;
            self.stt_loading = false;
            match result {
                Ok(text) => self.apply_transcription_text(&text),
                Err(err) => self.report_error(format!("Dictation failed: {err}")),
            }
        }
        if let Some(started) = self.recording_started
            && started.elapsed().as_secs() >= audio::MAX_RECORDING_SECONDS as u64
        {
            self.stop_dictation();
            self.set_toast("Dictation stopped at the length limit");
        }
        self.poll_realtime();
    }

    fn poll_model_fetch(&mut self) {
        let Some(receiver) = self.model_fetch.as_ref() else {
            return;
        };
        let outcome = receiver.try_recv();
        match outcome {
            Ok(Ok(models)) => {
                self.model_fetch = None;
                self.model_fetch_handle = None;
                self.models_loading = false;
                self.models = models;
                self.models_note = Some(format!(
                    "Connected · {} models available",
                    self.models.len()
                ));
                if self.settings.model_id.is_empty()
                    && let Some(pick) = choose_default_model(&self.models)
                {
                    self.settings.model_id = pick.clone();
                    if let Err(err) = self.store.save_settings(&self.settings) {
                        self.report_error(format!("Could not save default model: {err}"));
                    }
                    if let Some(current) = self.current.clone()
                        && current.provider == "openai"
                        && current.model_id.is_empty()
                    {
                        if let Err(err) = self.store.set_conversation_config(
                            &current.id,
                            &pick,
                            &current.reasoning_effort,
                            &current.system_prompt,
                            current.web_search,
                            current.image_generation,
                            current.code_interpreter,
                        ) {
                            self.report_error(format!("Could not save default chat model: {err}"));
                        }
                        let _ = self.sync_current();
                        self.refresh_lists();
                    }
                }
            }
            Ok(Err(err)) => {
                self.model_fetch = None;
                self.model_fetch_handle = None;
                self.models_loading = false;
                let message = err.user_message();
                self.models_note = Some(format!("Model refresh failed: {message}"));
                self.report_error(format!("Could not load models: {message}"));
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => {
                self.model_fetch = None;
                self.model_fetch_handle = None;
                self.models_loading = false;
                self.models_note = Some("Model request ended unexpectedly".into());
                self.report_error("Model list request ended unexpectedly");
            }
        }
    }

    fn set_toast(&mut self, text: impl Into<String>) {
        self.toast = Some(Toast {
            text: text.into(),
            until: Instant::now() + Duration::from_millis(2600),
        });
    }

    fn report_error(&mut self, message: impl Into<String>) {
        self.error_banner = Some(message.into());
    }

    pub fn refresh_lists(&mut self) {
        match self.store.list_projects() {
            Ok(projects) => {
                self.projects = projects;
                if let Some(project_id) = self.selected_project.clone()
                    && !self.projects.iter().any(|p| p.id == project_id)
                {
                    self.selected_project = None;
                }
            }
            Err(err) => self.report_error(format!("Could not load projects: {err}")),
        }
        match self
            .store
            .list_conversations(self.selected_project.as_deref())
        {
            Ok(list) => self.conversations = list,
            Err(err) => self.report_error(format!("Could not load chats: {err}")),
        }
        self.refresh_search();
    }

    pub fn refresh_search(&mut self) {
        if self.search_query.trim().is_empty() {
            self.search_hits.clear();
            self.search_error = None;
            return;
        }
        match self.store.search(&self.search_query) {
            Ok(hits) => {
                self.search_hits = hits;
                self.search_error = None;
            }
            Err(err) => {
                self.search_hits.clear();
                self.search_error = Some(err.to_string());
                self.report_error(format!("Search failed: {err}"));
            }
        }
    }

    fn recompute_active_path(&mut self) {
        let leaf = self
            .current
            .as_ref()
            .and_then(|conv| conv.active_leaf_id.clone());
        self.active_path = thread_path(&self.messages, leaf.as_deref());
    }

    fn sync_current(&mut self) -> bool {
        if let Some(current) = self.current.clone() {
            match self.store.get_conversation(&current.id) {
                Ok(fresh) => {
                    self.current = Some(fresh);
                    self.recompute_active_path();
                    true
                }
                Err(err) => {
                    self.report_error(format!("Could not refresh chat: {err}"));
                    false
                }
            }
        } else {
            self.recompute_active_path();
            true
        }
    }

    fn set_active_leaf(&mut self, leaf: Option<String>) -> bool {
        let Some(current) = self.current.clone() else {
            return false;
        };
        match self.store.set_active_leaf(&current.id, leaf.as_deref()) {
            Ok(()) => self.sync_current(),
            Err(err) => {
                self.report_error(format!("Could not switch branch: {err}"));
                false
            }
        }
    }

    pub fn open_conversation(&mut self, id: &str) {
        if let Err(err) = self.open_conversation_result(id) {
            self.report_error(err);
        }
    }

    fn open_conversation_result(&mut self, id: &str) -> Result<(), String> {
        if self
            .current
            .as_ref()
            .is_some_and(|current| current.id == id)
            && self.active_stream.is_none()
        {
            return Ok(());
        }
        let leaving_temporary = self
            .current
            .as_ref()
            .is_some_and(|current| current.temporary && current.id != id);
        if leaving_temporary && self.temporary_has_content() {
            self.temp_leave_confirm = Some(PendingTempLeave::OpenConversation(id.to_string()));
            return Ok(());
        }
        if leaving_temporary {
            self.discard_current_temporary_if_any();
        }
        if self.active_stream.is_some() {
            self.stop_stream();
        }
        self.cancel_pending_transcription();
        self.temp_new_chat = false;
        self.active_assistant_name = None;
        let mut conversation = self
            .store
            .get_conversation(id)
            .map_err(|err| format!("Could not open chat: {err}"))?;
        let mut messages = self
            .store
            .list_messages(&conversation.id)
            .map_err(|err| format!("Could not load messages: {err}"))?;
        let mut warning: Option<String> = None;
        for message in &mut messages {
            if message.status == MessageStatus::Streaming {
                message.status = MessageStatus::Stopped;
                if let Err(err) =
                    self.store
                        .update_message(&message.id, &message.content, MessageStatus::Stopped)
                {
                    warning = Some(format!("Could not settle interrupted reply: {err}"));
                }
            }
        }
        let leaf = conversation
            .active_leaf_id
            .clone()
            .filter(|leaf| messages.iter().any(|m| &m.id == leaf))
            .or_else(|| messages.last().map(|m| m.id.clone()));
        if conversation.active_leaf_id != leaf {
            self.store
                .set_active_leaf(&conversation.id, leaf.as_deref())
                .map_err(|err| format!("Could not repair chat branch: {err}"))?;
            conversation.active_leaf_id = leaf;
        }
        let stored_attachments = self
            .store
            .list_attachments(&conversation.id)
            .map_err(|err| format!("Could not load attachments: {err}"))?;
        let mut loaded_attachments: HashMap<String, Vec<Attachment>> = HashMap::new();
        for attachment in stored_attachments {
            if let Some(message_id) = attachment.message_id.clone() {
                loaded_attachments
                    .entry(message_id)
                    .or_default()
                    .push(attachment);
            }
        }
        let loaded_citations: HashMap<String, Vec<(String, String)>> = self
            .store
            .list_citations_for_conversation(&conversation.id)
            .map_err(|err| format!("Could not load citations: {err}"))?
            .into_iter()
            .collect();
        let loaded_tools: HashMap<String, Vec<ToolTrace>> = self
            .store
            .list_tools_for_conversation(&conversation.id)
            .map_err(|err| format!("Could not load tool traces: {err}"))?
            .into_iter()
            .collect();
        let loaded_approvals: HashMap<String, Vec<ApprovalRecord>> = self
            .store
            .list_approvals_for_conversation(&conversation.id)
            .map_err(|err| format!("Could not load approvals: {err}"))?
            .into_iter()
            .collect();
        self.clear_pending_attachments();
        self.current = Some(conversation);
        self.messages = messages;
        self.attachments = loaded_attachments;
        self.citations = loaded_citations;
        self.recompute_active_path();
        self.composer_text.clear();
        self.editing_message_id = None;
        self.scroll_to_message = None;
        self.focus_composer = false;
        self.live_tools.clear();
        self.live_citations.clear();
        self.tool_traces = loaded_tools;
        self.approvals = loaded_approvals;
        if let Some(warning) = warning {
            self.report_error(warning);
        }
        Ok(())
    }

    pub fn new_chat(&mut self) {
        if self.temporary_has_content() && self.temp_leave_confirm.is_none() {
            self.temp_leave_confirm = Some(PendingTempLeave::NewChat);
            return;
        }
        self.new_chat_internal();
    }

    fn new_chat_internal(&mut self) {
        if self.active_stream.is_some() {
            self.stop_stream();
        }
        self.discard_current_temporary_if_any();
        self.reset_new_chat_state();
    }

    fn clear_pending_attachments(&mut self) {
        for attachment in self.pending_attachments.drain(..) {
            attachments::remove_attachment_file(&attachment);
        }
    }

    pub fn pending_attachments(&self) -> &[Attachment] {
        &self.pending_attachments
    }

    pub fn message_attachments(&self, message_id: &str) -> &[Attachment] {
        self.attachments
            .get(message_id)
            .map(Vec::as_slice)
            .unwrap_or(&[])
    }

    pub fn attach_file(&mut self, path: &Path) -> Result<(), String> {
        if self.pending_attachments.len() >= attachments::MAX_PENDING_ATTACHMENTS {
            return Err(format!(
                "You can attach up to {} files per message",
                attachments::MAX_PENDING_ATTACHMENTS
            ));
        }
        let attachment = attachments::prepare_attachment(&self.data_dir, path)?;
        self.pending_attachments.push(attachment);
        Ok(())
    }

    pub fn remove_pending_attachment(&mut self, id: &str) {
        if let Some(position) = self
            .pending_attachments
            .iter()
            .position(|attachment| attachment.id == id)
        {
            let attachment = self.pending_attachments.remove(position);
            attachments::remove_attachment_file(&attachment);
        }
    }

    fn attach_from_dialog(&mut self) {
        let picked = rfd::FileDialog::new()
            .add_filter(
                "Supported files",
                &[
                    "png", "jpg", "jpeg", "webp", "gif", "pdf", "txt", "md", "markdown", "csv",
                    "tsv", "json", "log", "toml", "yaml", "yml", "xml", "rs", "py", "js", "ts",
                    "tsx", "jsx", "html", "css", "sql", "sh",
                ],
            )
            .pick_files();
        if let Some(paths) = picked {
            for path in paths {
                if let Err(err) = self.attach_file(&path) {
                    self.report_error(err);
                    break;
                }
            }
        }
    }

    fn paste_clipboard_image(&mut self) {
        if self.pending_attachments.len() >= attachments::MAX_PENDING_ATTACHMENTS {
            self.report_error(format!(
                "You can attach up to {} files per message",
                attachments::MAX_PENDING_ATTACHMENTS
            ));
            return;
        }
        let mut clipboard = match arboard::Clipboard::new() {
            Ok(clipboard) => clipboard,
            Err(err) => {
                self.report_error(format!("Clipboard is unavailable: {err}"));
                return;
            }
        };
        let image = match clipboard.get_image() {
            Ok(image) => image,
            Err(_) => {
                self.report_error("The clipboard does not contain an image");
                return;
            }
        };
        match attachments::save_clipboard_image(
            &self.data_dir,
            image.width,
            image.height,
            image.bytes.as_ref(),
        ) {
            Ok(attachment) => self.pending_attachments.push(attachment),
            Err(err) => self.report_error(err),
        }
    }

    fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let dropped = ctx.input(|input| input.raw.dropped_files.clone());
        if dropped.is_empty() {
            return;
        }
        for file in dropped {
            let path = file.path().to_path_buf();
            if !path.as_os_str().is_empty() {
                if let Err(err) = self.attach_file(&path) {
                    self.report_error(err);
                }
                continue;
            }
            match file.bytes() {
                Ok(bytes) => {
                    let name = path
                        .file_name()
                        .and_then(|value| value.to_str())
                        .filter(|value| !value.is_empty())
                        .unwrap_or("dropped-attachment");
                    let mut temp_name = format!("drop-{}", uuid::Uuid::new_v4());
                    if let Some(extension) = std::path::Path::new(name)
                        .extension()
                        .and_then(|value| value.to_str())
                    {
                        temp_name.push('.');
                        temp_name.push_str(extension);
                    }
                    let temp_path = self.data_dir.join(temp_name);
                    if let Err(err) = std::fs::write(&temp_path, &bytes) {
                        self.report_error(format!("Could not stage dropped file: {err}"));
                        continue;
                    }
                    let result = self.attach_file(&temp_path);
                    let _ = std::fs::remove_file(&temp_path);
                    if let Err(err) = result {
                        self.report_error(err);
                    }
                }
                Err(err) => self.report_error(format!("Could not read dropped file: {err}")),
            }
        }
        ctx.input_mut(|input| input.raw.dropped_files.clear());
    }

    fn attach_pending_to_message(
        &mut self,
        conversation_id: &str,
        message_id: &str,
    ) -> Result<(), String> {
        let pending = std::mem::take(&mut self.pending_attachments);
        if pending.is_empty() {
            return Ok(());
        }
        match self
            .store
            .add_message_attachments(conversation_id, message_id, &pending)
        {
            Ok(()) => {
                self.attachments
                    .entry(message_id.to_string())
                    .or_default()
                    .extend(pending);
                Ok(())
            }
            Err(err) => {
                self.pending_attachments = pending;
                Err(format!("Could not save attachments: {err}"))
            }
        }
    }

    fn mcp_request_servers(&mut self) -> Vec<McpServerConfig> {
        let servers = match self.store.list_mcp_servers() {
            Ok(servers) => servers,
            Err(err) => {
                self.report_error(format!("Could not load MCP servers: {err}"));
                return Vec::new();
            }
        };
        let tokens = config::load_mcp_authorizations(&self.data_dir);
        servers
            .into_iter()
            .filter(|server| server.enabled)
            .map(|server| McpServerConfig {
                authorization: tokens.get(&server.id).cloned(),
                label: server.label,
                url: server.url,
                require_approval: server.require_approval,
            })
            .collect()
    }

    fn provider_ready_for(&mut self, provider: ProviderKind, model_hint: &str) -> bool {
        if provider == ProviderKind::Stub {
            return true;
        }
        if self.api_key().is_none() {
            self.report_error(
                "No OpenAI API key configured. Set OPENAI_API_KEY or add a key in Settings.",
            );
            return false;
        }
        let model = if model_hint.trim().is_empty() {
            self.settings.model_id.trim()
        } else {
            model_hint.trim()
        };
        if model.is_empty() {
            self.report_error("Select or refresh an OpenAI model in Settings.");
            if !self.models_loading {
                self.refresh_models();
            }
            return false;
        }
        true
    }

    pub fn submit_composer(&mut self) {
        if self.active_stream.is_some() {
            return;
        }
        let text = self.composer_text.trim().to_string();
        if text.is_empty() && self.pending_attachments.is_empty() {
            return;
        }
        let target_provider = self
            .current
            .as_ref()
            .and_then(|c| ProviderKind::from_db(&c.provider))
            .unwrap_or(self.settings.provider);
        let target_model = self
            .current
            .as_ref()
            .map(|c| c.model_id.clone())
            .unwrap_or_else(|| self.settings.model_id.clone());
        if !self.provider_ready_for(target_provider, &target_model) {
            return;
        }
        let mut created_new = false;
        if self.current.is_none() {
            let project_id = self.selected_project.clone();
            let options = ConversationOptions {
                provider: self.settings.provider.as_str().to_string(),
                model_id: if self.settings.model_id.trim().is_empty() {
                    crate::providers::stub::DEFAULT_MODEL_ID.to_string()
                } else {
                    self.settings.model_id.clone()
                },
                reasoning_effort: self.settings.reasoning_effort.clone(),
                system_prompt: self.settings.system_prompt.clone(),
                web_search: self.settings.web_search,
                image_generation: self.settings.image_generation,
                code_interpreter: self.settings.code_interpreter,
                temporary: self.temp_new_chat,
            };
            match self
                .store
                .create_conversation_with_options(None, project_id.as_deref(), options)
            {
                Ok(conversation) => {
                    self.temp_new_chat = false;
                    self.current = Some(conversation);
                    self.messages.clear();
                    self.active_path.clear();
                    created_new = true;
                }
                Err(err) => {
                    self.report_error(format!("Could not start chat: {err}"));
                    return;
                }
            }
        }
        let Some(conversation) = self.current.clone() else {
            return;
        };

        if let Some(edit_id) = self.editing_message_id.clone() {
            let parent_id = self
                .messages
                .iter()
                .find(|m| m.id == edit_id)
                .and_then(|m| m.parent_id.clone());
            match self.store.create_message_activated(
                &conversation.id,
                parent_id.as_deref(),
                Role::User,
                &text,
                MessageStatus::Complete,
                None,
                0,
            ) {
                Ok(user) => {
                    if let Err(err) = self.attach_pending_to_message(&conversation.id, &user.id) {
                        self.report_error(err);
                        if let Err(cleanup) = self.store.delete_message(&user.id) {
                            self.report_error(format!("Could not roll back edit: {cleanup}"));
                        }
                        return;
                    }
                    self.messages.push(user.clone());
                    self.editing_message_id = None;
                    self.composer_text.clear();
                    if !self.sync_current() {
                        self.refresh_lists();
                        return;
                    }
                    self.refresh_lists();
                    self.start_stream(&user.id, &text, 0);
                }
                Err(err) => self.report_error(format!("Could not save edit: {err}")),
            }
            return;
        }

        let parent_id = conversation.active_leaf_id.clone();
        match self.store.create_message_activated(
            &conversation.id,
            parent_id.as_deref(),
            Role::User,
            &text,
            MessageStatus::Complete,
            None,
            0,
        ) {
            Ok(user) => {
                if let Err(err) = self.attach_pending_to_message(&conversation.id, &user.id) {
                    self.report_error(err);
                    if let Err(cleanup) = self.store.delete_message(&user.id) {
                        self.report_error(format!("Could not roll back message: {cleanup}"));
                    }
                    if created_new {
                        let _ = self.store.delete_conversation(&conversation.id);
                        self.current = None;
                        self.messages.clear();
                        self.active_path.clear();
                    }
                    self.refresh_lists();
                    return;
                }
                self.messages.push(user.clone());
                self.composer_text.clear();
                let should_title =
                    conversation.title == "New chat" || conversation.title.trim().is_empty();
                if should_title {
                    let title = if !text.is_empty() {
                        title_from_text(&text)
                    } else {
                        self.message_attachments(&user.id)
                            .first()
                            .map(|attachment| title_from_text(&attachment.filename))
                            .filter(|title| !title.trim().is_empty())
                            .unwrap_or_else(|| "Attachment chat".to_string())
                    };
                    if let Err(err) = self.store.rename_conversation(&conversation.id, &title) {
                        self.report_error(format!("Could not title chat: {err}"));
                    }
                }
                if !self.sync_current() {
                    self.refresh_lists();
                    return;
                }
                self.refresh_lists();
                self.start_stream(&user.id, &text, 0);
            }
            Err(err) => {
                self.report_error(format!("Could not send message: {err}"));
                if created_new {
                    if let Some(current) = self.current.clone() {
                        let _ = self.store.delete_conversation(&current.id);
                    }
                    self.current = None;
                    self.messages.clear();
                    self.active_path.clear();
                    self.refresh_lists();
                }
            }
        }
    }

    fn start_stream(&mut self, parent_user_id: &str, prompt: &str, attempt: u32) {
        let history_len = self.active_path.len();
        self.start_assistant_stream(parent_user_id, prompt, attempt, history_len);
    }

    fn start_assistant_stream(
        &mut self,
        parent_user_id: &str,
        prompt: &str,
        attempt: u32,
        history_len: usize,
    ) {
        let Some(conversation) = self.current.clone() else {
            return;
        };
        let provider =
            ProviderKind::from_db(&conversation.provider).unwrap_or(ProviderKind::OpenAi);
        if provider == ProviderKind::OpenAi {
            self.start_live_assistant_stream(conversation, parent_user_id, prompt, attempt);
            return;
        }
        let model_id = if crate::providers::is_valid_model(&conversation.model_id) {
            conversation.model_id.clone()
        } else if crate::providers::is_valid_model(&self.settings.model_id) {
            self.settings.model_id.clone()
        } else {
            crate::providers::stub::DEFAULT_MODEL_ID.to_string()
        };
        let request = GenerationRequest {
            conversation_id: conversation.id.clone(),
            model_id: model_id.clone(),
            prompt: prompt.to_string(),
            attempt,
            history_len,
        };
        let chunks = self.provider.stream(&request);
        let empty = chunks.is_empty();
        let status = if empty {
            MessageStatus::Error
        } else {
            MessageStatus::Streaming
        };
        match self.store.create_message_activated(
            &conversation.id,
            Some(parent_user_id),
            Role::Assistant,
            "",
            status,
            Some(&model_id),
            attempt,
        ) {
            Ok(assistant) => {
                self.messages.push(assistant.clone());
                if !self.sync_current() {
                    if !empty {
                        let _ = self
                            .store
                            .update_message(&assistant.id, "", MessageStatus::Error);
                    }
                    self.refresh_lists();
                    return;
                }
                self.refresh_lists();
                if empty {
                    self.report_error("The local responder returned an empty reply.");
                    return;
                }
                let next_emit_ms = self.elapsed_ms() + self.stream_interval_ms;
                self.active_stream = Some(ActiveStream {
                    message_id: assistant.id,
                    conversation_id: conversation.id,
                    kind: StreamKind::Stub {
                        chunks: chunks.into(),
                        next_emit_ms,
                    },
                });
            }
            Err(err) => self.report_error(format!("Could not start reply: {err}")),
        }
    }

    fn start_live_assistant_stream(
        &mut self,
        conversation: Conversation,
        parent_user_id: &str,
        prompt: &str,
        attempt: u32,
    ) {
        let Some(key) = self.api_key() else {
            self.report_error(
                "No OpenAI API key configured. Set OPENAI_API_KEY or add a key in Settings.",
            );
            return;
        };
        let settings = self.settings.clone();
        let model_id = if !conversation.model_id.trim().is_empty() {
            conversation.model_id.clone()
        } else if !settings.model_id.trim().is_empty() {
            settings.model_id.clone()
        } else {
            self.report_error("Select an OpenAI model in Settings.");
            return;
        };
        let history_messages = history_before(&self.messages, parent_user_id);
        let previous_response_id = if conversation.temporary {
            None
        } else {
            previous_response_before(&self.messages, parent_user_id)
        };
        let history: Vec<ChatTurn> = if previous_response_id.is_some() {
            Vec::new()
        } else {
            history_messages
                .iter()
                .filter(|m| !m.content.trim().is_empty())
                .map(|m| ChatTurn {
                    role: m.role,
                    content: m.content.clone(),
                })
                .collect()
        };
        let system_prompt = self.effective_system_prompt(Some(&conversation));
        let reasoning_effort = if conversation.reasoning_effort.trim().is_empty() {
            settings.reasoning_effort.clone()
        } else {
            conversation.reasoning_effort.clone()
        };
        let vector_ids: Vec<String> = settings
            .file_search_vector_store_id
            .split(',')
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .collect();
        let mut mcp_servers = self.mcp_request_servers();
        if conversation.temporary {
            mcp_servers.retain(|server| server.require_approval == "never");
        }
        let parent_attachments = self
            .attachments
            .get(parent_user_id)
            .cloned()
            .unwrap_or_default();
        let provider_attachments = attachments::provider_inputs(&parent_attachments);
        let effective_prompt = if prompt.trim().is_empty() && !provider_attachments.is_empty() {
            "Please examine the attached content.".to_string()
        } else {
            prompt.to_string()
        };
        let request = ProviderRequest {
            provider: ProviderKind::OpenAi,
            conversation_id: conversation.id.clone(),
            model_id: model_id.clone(),
            prompt: effective_prompt,
            history,
            attachments: provider_attachments,
            approval_responses: Vec::new(),
            previous_response_id,
            system_prompt,
            reasoning_effort,
            attempt,
            web_search: conversation.web_search,
            image_generation: conversation.image_generation,
            code_interpreter: conversation.code_interpreter,
            code_tool: settings.code_tool.clone(),
            file_search_vector_store_ids: vector_ids,
            mcp_servers: mcp_servers.clone(),
            store: !conversation.temporary,
            base_url: self.effective_base_url(),
            api_key: Some(key),
        };
        let (tx, rx) = mpsc::channel();
        match self.store.create_message_activated(
            &conversation.id,
            Some(parent_user_id),
            Role::Assistant,
            "",
            MessageStatus::Streaming,
            Some(&model_id),
            attempt,
        ) {
            Ok(assistant) => {
                self.messages.push(assistant.clone());
                if !self.sync_current() {
                    let _ = self.store.update_message_result(
                        &assistant.id,
                        "",
                        MessageStatus::Error,
                        None,
                        "",
                        0,
                        0,
                        Some("Could not refresh chat"),
                    );
                    self.refresh_lists();
                    return;
                }
                self.refresh_lists();
                self.live_tools.clear();
                self.live_citations.clear();
                let handle = openai::spawn_generation(request, tx);
                self.active_stream = Some(ActiveStream {
                    message_id: assistant.id,
                    conversation_id: conversation.id,
                    kind: StreamKind::Live {
                        rx,
                        handle,
                        response_id: None,
                        usage_input: 0,
                        usage_output: 0,
                        citations: Vec::new(),
                        tool_traces: Vec::new(),
                    },
                });
            }
            Err(err) => self.report_error(format!("Could not start reply: {err}")),
        }
    }

    /// Emit at most one streamed chunk/event; returns true if progress was made.
    pub fn pump_stream_once(&mut self) -> bool {
        let is_stub = self
            .active_stream
            .as_ref()
            .is_some_and(|stream| matches!(stream.kind, StreamKind::Stub { .. }));
        if !is_stub {
            if self.active_stream.is_some() {
                self.drain_live_events();
                return true;
            }
            return false;
        }
        let popped = match self.active_stream.as_mut() {
            Some(ActiveStream {
                message_id,
                kind: StreamKind::Stub { chunks, .. },
                ..
            }) => match chunks.pop_front() {
                Some(chunk) => {
                    let is_last = chunks.is_empty();
                    Some((chunk, message_id.clone(), is_last))
                }
                None => None,
            },
            _ => None,
        };
        let Some((chunk, message_id, is_last)) = popped else {
            if let Some(stream) = self.active_stream.take() {
                let mut update: Option<(String, MessageStatus)> = None;
                if let Some(message) = self.messages.iter_mut().find(|m| m.id == stream.message_id)
                {
                    message.status = MessageStatus::Error;
                    update = Some((message.content.clone(), MessageStatus::Error));
                }
                if let Some((content, status)) = update {
                    let _ = self
                        .store
                        .update_message(&stream.message_id, &content, status);
                }
                self.recompute_active_path();
                self.report_error("The local responder returned an empty reply.");
            }
            return false;
        };

        let mut update: Option<(String, MessageStatus)> = None;
        if let Some(message) = self.messages.iter_mut().find(|m| m.id == message_id) {
            message.content.push_str(&chunk);
            message.updated_at = now_ms();
            if is_last {
                message.status = MessageStatus::Complete;
            }
            update = Some((message.content.clone(), message.status));
        }
        if let Some((content, status)) = update
            && let Err(err) = self.store.update_message(&message_id, &content, status)
        {
            if let Some(message) = self.messages.iter_mut().find(|m| m.id == message_id) {
                message.status = MessageStatus::Error;
            }
            self.active_stream = None;
            self.recompute_active_path();
            self.report_error(format!("Could not save reply: {err}"));
            return true;
        }
        if is_last {
            self.active_stream = None;
            self.recompute_active_path();
            self.refresh_lists();
        } else {
            self.recompute_active_path();
        }
        true
    }

    fn drain_live_events(&mut self) {
        let mut events = Vec::new();
        let mut disconnected = false;
        let mut is_live = false;
        if let Some(stream) = self.active_stream.as_mut()
            && let StreamKind::Live { rx, .. } = &stream.kind
        {
            is_live = true;
            loop {
                match rx.try_recv() {
                    Ok(event) => events.push(event),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
        }
        if !is_live {
            return;
        }
        for event in events {
            self.apply_live_event(event);
            if self.active_stream.is_none() {
                return;
            }
        }
        if disconnected && self.active_stream.is_some() {
            self.finish_live_with_error("Connection to the provider ended unexpectedly".into());
        }
    }

    fn apply_live_event(&mut self, event: ProviderEvent) {
        let Some(stream) = self.active_stream.as_ref() else {
            return;
        };
        let message_id = stream.message_id.clone();
        match event {
            ProviderEvent::TextDelta(delta) => {
                if let Some(message) = self.messages.iter_mut().find(|m| m.id == message_id) {
                    message.content.push_str(&delta);
                    message.updated_at = now_ms();
                }
                self.recompute_active_path();
            }
            ProviderEvent::ReasoningDelta(delta) => {
                if let Some(message) = self.messages.iter_mut().find(|m| m.id == message_id) {
                    message.reasoning.push_str(&delta);
                    message.updated_at = now_ms();
                }
            }
            ProviderEvent::Tool(mut trace) => {
                trace.detail = self.redact_for_request(&trace.detail);
                if let Some(ActiveStream {
                    kind: StreamKind::Live { tool_traces, .. },
                    ..
                }) = self.active_stream.as_mut()
                {
                    tool_traces.push(trace.clone());
                }
                self.live_tools.push(trace.clone());
                self.tool_traces
                    .entry(message_id.clone())
                    .or_default()
                    .push(trace);
            }
            ProviderEvent::ApprovalRequest {
                id,
                name,
                arguments,
            } => {
                let name = self.redact_for_request(&name);
                let arguments = self.redact_for_request(&arguments);
                self.approvals
                    .entry(message_id.clone())
                    .or_default()
                    .push(ApprovalRecord {
                        id,
                        name,
                        arguments,
                        status: "pending".to_string(),
                    });
            }
            ProviderEvent::Citation { title, url } => {
                if let Some(ActiveStream {
                    kind: StreamKind::Live { citations, .. },
                    ..
                }) = self.active_stream.as_mut()
                {
                    citations.push((title.clone(), url.clone()));
                }
                self.live_citations.push((title, url));
            }
            ProviderEvent::Image {
                base64,
                revised_prompt,
            } => {
                self.save_generated_image(&message_id, &base64, revised_prompt.as_deref());
            }
            ProviderEvent::Usage {
                input_tokens,
                output_tokens,
            } => {
                if let Some(ActiveStream {
                    kind:
                        StreamKind::Live {
                            usage_input,
                            usage_output,
                            ..
                        },
                    ..
                }) = self.active_stream.as_mut()
                {
                    *usage_input = input_tokens;
                    *usage_output = output_tokens;
                }
            }
            ProviderEvent::Completed { response_id } => self.complete_live_stream(response_id),
            ProviderEvent::Error { message } => {
                self.finish_live_with_error(self.redact_for_request(&message))
            }
        }
    }

    fn save_generated_image(
        &mut self,
        message_id: &str,
        encoded: &str,
        revised_prompt: Option<&str>,
    ) {
        use base64::Engine as _;
        let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(encoded) else {
            self.report_error("Could not decode generated image data");
            return;
        };
        let attachment =
            match attachments::save_generated_image(&self.data_dir, &bytes, revised_prompt) {
                Ok(attachment) => attachment,
                Err(err) => {
                    self.report_error(format!("Could not save generated image: {err}"));
                    return;
                }
            };
        let conversation_id = self
            .active_stream
            .as_ref()
            .map(|stream| stream.conversation_id.clone())
            .or_else(|| self.current.as_ref().map(|c| c.id.clone()))
            .unwrap_or_default();
        if let Err(err) = self.store.add_message_attachments(
            &conversation_id,
            message_id,
            std::slice::from_ref(&attachment),
        ) {
            attachments::remove_attachment_file(&attachment);
            self.report_error(format!("Could not record generated image: {err}"));
            return;
        }
        self.attachments
            .entry(message_id.to_string())
            .or_default()
            .push(attachment.clone());
        let note = match revised_prompt {
            Some(prompt) if !prompt.trim().is_empty() => format!(
                "\n\n_[Generated image: {} — {}]_\n",
                attachment.filename,
                prompt.trim()
            ),
            _ => format!("\n\n_[Generated image: {}]_\n", attachment.filename),
        };
        if let Some(message) = self.messages.iter_mut().find(|m| m.id == message_id) {
            message.content.push_str(&note);
            message.updated_at = now_ms();
        }
        self.recompute_active_path();
    }

    fn complete_live_stream(&mut self, response_id: Option<String>) {
        let Some(stream) = self.active_stream.take() else {
            return;
        };
        let message_id = stream.message_id.clone();
        let (citations, usage_input, usage_output) = match stream.kind {
            StreamKind::Stub { .. } => (Vec::new(), 0, 0),
            StreamKind::Live {
                citations,
                usage_input,
                usage_output,
                ..
            } => (citations, usage_input, usage_output),
        };
        let mut content_for_store = String::new();
        let mut reasoning_for_store = String::new();
        if let Some(message) = self.messages.iter_mut().find(|m| m.id == message_id) {
            message.status = MessageStatus::Complete;
            message.response_id = response_id.clone();
            message.usage_input = usage_input;
            message.usage_output = usage_output;
            message.error = None;
            message.updated_at = now_ms();
            content_for_store = message.content.clone();
            reasoning_for_store = message.reasoning.clone();
        }
        let persisted = self.store.update_message_result(
            &message_id,
            &content_for_store,
            MessageStatus::Complete,
            response_id.as_deref(),
            &reasoning_for_store,
            usage_input,
            usage_output,
            None,
        );
        if let Err(err) = persisted {
            if let Some(message) = self.messages.iter_mut().find(|m| m.id == message_id) {
                message.status = MessageStatus::Error;
                message.error = Some(format!("Could not save reply: {err}"));
            }
            self.report_error(format!("Could not save reply: {err}"));
        }
        if !citations.is_empty()
            && let Err(err) = self
                .store
                .replace_message_citations(&message_id, &citations)
        {
            self.report_error(format!("Could not save sources: {err}"));
        } else if !citations.is_empty() {
            self.citations.insert(message_id.clone(), citations);
        }
        let tools = self
            .tool_traces
            .get(&message_id)
            .cloned()
            .unwrap_or_default();
        if !tools.is_empty()
            && let Err(err) = self.store.replace_message_tools(&message_id, &tools)
        {
            self.report_error(format!("Could not save tool traces: {err}"));
        }
        let approvals = self.approvals.get(&message_id).cloned().unwrap_or_default();
        if !approvals.is_empty()
            && let Err(err) = self
                .store
                .replace_message_approvals(&message_id, &approvals)
        {
            self.report_error(format!("Could not save approvals: {err}"));
        }
        self.recompute_active_path();
        self.refresh_lists();
    }

    fn finish_live_with_error(&mut self, error_message: String) {
        let Some(stream) = self.active_stream.take() else {
            return;
        };
        let (usage_input, usage_output, response_id) = match stream.kind {
            StreamKind::Stub { .. } => (0, 0, None),
            StreamKind::Live {
                usage_input,
                usage_output,
                response_id,
                ..
            } => (usage_input, usage_output, response_id),
        };
        let mut content = String::new();
        let mut reasoning = String::new();
        if let Some(message) = self.messages.iter_mut().find(|m| m.id == stream.message_id) {
            message.status = MessageStatus::Error;
            message.error = Some(error_message.clone());
            message.updated_at = now_ms();
            content = message.content.clone();
            reasoning = message.reasoning.clone();
        }
        if let Err(err) = self.store.update_message_result(
            &stream.message_id,
            &content,
            MessageStatus::Error,
            response_id.as_deref(),
            &reasoning,
            usage_input,
            usage_output,
            Some(&error_message),
        ) {
            self.report_error(format!("Could not save error state: {err}"));
        }
        self.recompute_active_path();
        self.refresh_lists();
        self.report_error(format!("Provider error: {error_message}"));
    }

    /// Emit all chunks whose scheduled time is due, finishing the reply when exhausted.
    pub fn tick_stream(&mut self, now_ms: u64) {
        if self
            .active_stream
            .as_ref()
            .is_some_and(|stream| matches!(stream.kind, StreamKind::Live { .. }))
        {
            self.drain_live_events();
            return;
        }
        let interval = self.stream_interval_ms;
        loop {
            let due = match self.active_stream.as_ref() {
                Some(ActiveStream {
                    kind: StreamKind::Stub { next_emit_ms, .. },
                    ..
                }) => now_ms >= *next_emit_ms,
                _ => false,
            };
            if !due {
                break;
            }
            if let Some(ActiveStream {
                kind: StreamKind::Stub { next_emit_ms, .. },
                ..
            }) = self.active_stream.as_mut()
            {
                *next_emit_ms = next_emit_ms.saturating_add(interval);
            }
            if !self.pump_stream_once() {
                break;
            }
        }
    }

    pub fn stop_stream(&mut self) {
        let Some(stream) = self.active_stream.take() else {
            return;
        };
        let ActiveStream {
            message_id,
            conversation_id: _,
            kind,
        } = stream;
        let (response_id, usage_input, usage_output) = match kind {
            StreamKind::Stub { .. } => (None, 0, 0),
            StreamKind::Live {
                mut handle,
                response_id,
                usage_input,
                usage_output,
                ..
            } => {
                handle.cancel();
                (response_id, usage_input, usage_output)
            }
        };
        let mut update: Option<(String, String)> = None;
        if let Some(message) = self.messages.iter_mut().find(|m| m.id == message_id) {
            message.status = MessageStatus::Stopped;
            message.updated_at = now_ms();
            update = Some((message.content.clone(), message.reasoning.clone()));
        }
        let persisted = match update {
            Some((content, reasoning)) => self.store.update_message_result(
                &message_id,
                &content,
                MessageStatus::Stopped,
                response_id.as_deref(),
                &reasoning,
                usage_input,
                usage_output,
                None,
            ),
            None => Ok(()),
        };
        self.recompute_active_path();
        self.refresh_lists();
        match persisted {
            Ok(()) => self.set_toast("Stopped"),
            Err(err) => self.report_error(format!("Could not save stopped reply: {err}")),
        }
    }

    pub fn begin_edit(&mut self, message_id: &str) {
        let Some(message) = self
            .messages
            .iter()
            .find(|m| m.id == message_id && m.role == Role::User)
            .cloned()
        else {
            return;
        };
        if self.active_stream.is_some() {
            self.stop_stream();
        }
        self.composer_text = message.content;
        self.editing_message_id = Some(message.id);
        self.focus_composer = true;
    }

    pub fn cancel_edit(&mut self) {
        self.editing_message_id = None;
        self.composer_text.clear();
    }

    pub fn regenerate_message(&mut self, message_id: &str) {
        if self.active_stream.is_some() {
            self.stop_stream();
        }
        let Some(target) = self
            .messages
            .iter()
            .find(|m| m.id == message_id && m.role == Role::Assistant)
            .cloned()
        else {
            self.report_error("Could not find the reply to regenerate.");
            return;
        };
        if self.current.is_none() {
            self.report_error("No chat is open.");
            return;
        }
        let Some(parent_id) = target.parent_id.clone() else {
            self.report_error("Could not find the message to regenerate from.");
            return;
        };
        let Some(parent_message) = self.messages.iter().find(|m| m.id == parent_id).cloned() else {
            self.report_error("Could not find the message to regenerate from.");
            return;
        };
        if self.editing_message_id.is_some() {
            self.cancel_edit();
        }
        let attempt = self
            .messages
            .iter()
            .filter(|m| m.parent_id == target.parent_id && m.role == Role::Assistant)
            .map(|m| m.attempt)
            .max()
            .unwrap_or(0)
            .saturating_add(1);
        let history_len = ancestor_count(&self.messages, &parent_id);
        self.start_assistant_stream(&parent_id, &parent_message.content, attempt, history_len);
    }

    pub fn switch_branch(&mut self, message_id: &str, delta: i32) {
        if self.active_stream.is_some() {
            self.stop_stream();
        }
        if self.editing_message_id.is_some() {
            self.cancel_edit();
        }
        let group = siblings(&self.messages, message_id);
        if group.len() < 2 {
            return;
        }
        let Some(index) = group.iter().position(|m| m.id == message_id) else {
            return;
        };
        let len = group.len() as i32;
        let target_index = ((index as i32 + delta).rem_euclid(len)) as usize;
        let chosen = &group[target_index];
        let leaf = deepest_leaf(&self.messages, &chosen.id);
        let _ = self.set_active_leaf(Some(leaf));
    }

    // ----- Projects / conversation management -----

    pub fn select_project(&mut self, project_id: Option<String>) {
        self.selected_project = project_id;
        self.refresh_lists();
    }

    pub fn create_project(&mut self, name: &str) -> Result<Project, String> {
        let result = self.store.create_project(name).map_err(|e| e.to_string());
        if result.is_ok() {
            self.refresh_lists();
        }
        result
    }

    pub fn rename_project(&mut self, id: &str, name: &str) -> Result<(), String> {
        self.store
            .rename_project(id, name)
            .map_err(|e| e.to_string())?;
        self.refresh_lists();
        Ok(())
    }

    pub fn delete_project(&mut self, id: &str) -> Result<(), String> {
        self.store.delete_project(id).map_err(|e| e.to_string())?;
        if self.selected_project.as_deref() == Some(id) {
            self.selected_project = None;
        }
        self.refresh_lists();
        self.sync_current();
        Ok(())
    }

    pub fn rename_current(&mut self, title: &str) -> Result<(), String> {
        let Some(current) = self.current.clone() else {
            return Err("No open conversation".into());
        };
        self.store
            .rename_conversation(&current.id, title)
            .map_err(|e| e.to_string())?;
        let _ = self.sync_current();
        self.refresh_lists();
        Ok(())
    }

    pub fn toggle_pin_current(&mut self) {
        let Some(current) = self.current.clone() else {
            return;
        };
        if let Err(err) = self.store.set_pinned(&current.id, !current.pinned) {
            self.report_error(format!("Could not update pin: {err}"));
            return;
        }
        let synced = self.sync_current();
        self.refresh_lists();
        if synced {
            self.set_toast(if current.pinned { "Unpinned" } else { "Pinned" });
        }
    }

    pub fn move_current_to_project(&mut self, project_id: Option<&str>) -> Result<(), String> {
        let Some(current) = self.current.clone() else {
            return Err("No open conversation".into());
        };
        self.store
            .set_conversation_project(&current.id, project_id)
            .map_err(|e| e.to_string())?;
        let _ = self.sync_current();
        self.refresh_lists();
        Ok(())
    }

    pub fn delete_current(&mut self) -> Result<(), String> {
        let Some(current) = self.current.clone() else {
            return Err("No open conversation".into());
        };
        self.delete_conversation_by_id(&current.id)
    }

    fn delete_conversation_by_id(&mut self, id: &str) -> Result<(), String> {
        if self.current.as_ref().is_some_and(|c| c.id == id) && self.active_stream.is_some() {
            self.stop_stream();
        }
        let attachments = self.store.list_attachments(id).unwrap_or_default();
        self.store
            .delete_conversation(id)
            .map_err(|e| e.to_string())?;
        for attachment in &attachments {
            attachments::remove_attachment_file(attachment);
            self.attachment_textures.remove(&attachment.id);
        }
        if self.current.as_ref().is_some_and(|c| c.id == id) {
            self.current = None;
            self.messages.clear();
            self.active_path.clear();
            self.attachments.clear();
            self.citations.clear();
            self.editing_message_id = None;
            self.composer_text.clear();
        }
        self.refresh_lists();
        Ok(())
    }

    pub fn set_model_for_current(&mut self, model_id: &str) -> Result<(), String> {
        let model_id = model_id.trim();
        let provider = self
            .current
            .as_ref()
            .and_then(|c| ProviderKind::from_db(&c.provider))
            .unwrap_or(self.settings.provider);
        let valid = if provider == ProviderKind::Stub {
            crate::providers::is_valid_model(model_id)
        } else {
            !model_id.is_empty()
        };
        if !valid {
            return Err(if provider == ProviderKind::Stub {
                "Unknown stub model".into()
            } else {
                "Model id cannot be empty".into()
            });
        }
        let mut settings = self.settings.clone();
        settings.model_id = model_id.to_string();
        if let Some(current) = self.current.clone() {
            if provider == ProviderKind::Stub {
                self.store
                    .set_conversation_model(&current.id, model_id)
                    .map_err(|e| e.to_string())?;
            } else {
                self.store
                    .set_conversation_config(
                        &current.id,
                        model_id,
                        &current.reasoning_effort,
                        &current.system_prompt,
                        current.web_search,
                        current.image_generation,
                        current.code_interpreter,
                    )
                    .map_err(|e| e.to_string())?;
            }
            self.store
                .save_settings(&settings)
                .map_err(|e| e.to_string())?;
            self.settings = settings;
            if !self.sync_current() {
                self.refresh_lists();
                return Err("Model updated, but the chat could not be refreshed".into());
            }
            self.refresh_lists();
        } else {
            self.store
                .save_settings(&settings)
                .map_err(|e| e.to_string())?;
            self.settings = settings;
        }
        Ok(())
    }

    pub fn set_settings(&mut self, settings: Settings) -> bool {
        let settings = settings.sanitized();
        match self.store.save_settings(&settings) {
            Ok(()) => {
                let realtime_disabled = !settings.realtime_enabled;
                self.settings = settings;
                if realtime_disabled {
                    self.stop_realtime_session();
                    self.voice_modal_open = false;
                }
                true
            }
            Err(err) => {
                self.report_error(format!("Could not save settings: {err}"));
                false
            }
        }
    }

    fn current_model_id(&self) -> String {
        let provider = self
            .current
            .as_ref()
            .and_then(|c| ProviderKind::from_db(&c.provider))
            .unwrap_or(self.settings.provider);
        self.current
            .as_ref()
            .map(|c| c.model_id.clone())
            .filter(|id| {
                !id.trim().is_empty()
                    && (provider != ProviderKind::Stub || crate::providers::is_valid_model(id))
            })
            .unwrap_or_else(|| self.settings.model_id.clone())
    }

    // ----- Export / import -----

    fn default_export_path(&self, title: &str, format: ExportFormat) -> String {
        let mut slug: String = title
            .to_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        while slug.contains("--") {
            slug = slug.replace("--", "-");
        }
        let slug = slug.trim_matches('-');
        let slug = if slug.is_empty() { "chat" } else { slug };
        self.data_dir
            .join("exports")
            .join(format!("{slug}.{}", format.extension()))
            .display()
            .to_string()
    }

    pub fn export_conversation_to(
        &self,
        conversation_id: &str,
        format: ExportFormat,
        path: &Path,
    ) -> Result<(), String> {
        let content = match format {
            ExportFormat::Markdown => export_markdown(&self.store, conversation_id),
            ExportFormat::Json => export_json(&self.store, conversation_id),
        }
        .map_err(|err| err.to_string())?;
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent).map_err(|err| err.to_string())?;
        }
        std::fs::write(path, content).map_err(|err| err.to_string())
    }

    pub fn import_from_file(&mut self, path: &Path) -> Result<Conversation, String> {
        let text = std::fs::read_to_string(path).map_err(|err| err.to_string())?;
        let is_json = path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
            || text.trim_start().starts_with('{');
        let conversation = if is_json {
            import_json(&mut self.store, &text)
        } else {
            import_markdown(&mut self.store, &text)
        }
        .map_err(|err| err.to_string())?;
        self.refresh_lists();
        if let Err(err) = self.open_conversation_result(&conversation.id) {
            return Err(format!("Imported, but could not open the chat: {err}"));
        }
        Ok(conversation)
    }

    // ----- Theme and shortcuts -----

    fn sync_theme(&mut self, ctx: &egui::Context) {
        let dark = resolve_dark(ctx, self.settings.theme);
        let key = (self.settings.theme, dark, self.settings.font_scale);
        if self.applied_style != Some(key) {
            self.palette = Palette::for_dark(dark);
            theme::apply(ctx, &self.palette, self.settings.font_scale, dark);
            self.applied_style = Some(key);
        }
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        let new_chat = ctx.input_mut(|input| {
            input.consume_key(egui::Modifiers::COMMAND, egui::Key::N)
                || input.consume_key(egui::Modifiers::CTRL, egui::Key::N)
        });
        let focus_search = ctx.input_mut(|input| {
            input.consume_key(egui::Modifiers::COMMAND, egui::Key::K)
                || input.consume_key(egui::Modifiers::CTRL, egui::Key::K)
        });
        let command_palette = ctx.input_mut(|input| {
            input.consume_key(
                egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                egui::Key::P,
            )
        });
        let escape = ctx.input(|input| input.key_pressed(egui::Key::Escape));
        let modal_open = self.command_palette_open
            || self.settings_open
            || self.export_dialog.is_some()
            || self.import_dialog.is_some()
            || self.project_dialog.is_some()
            || self.rename_dialog.is_some()
            || self.assign_dialog.is_some()
            || self.delete_confirm.is_some()
            || self.voice_modal_open
            || self.code_confirm.is_some()
            || self.library_open
            || self.jobs_open
            || self.mcp_open
            || self.memory_open
            || self.assistants_open
            || self.automations_open
            || self.chat_instructions_open
            || self.temp_leave_confirm.is_some();
        if !modal_open {
            if new_chat {
                self.new_chat();
            }
            if focus_search {
                self.focus_search = true;
            }
            if command_palette {
                self.open_command_palette();
            }
        }
        if escape {
            self.handle_escape();
        }
    }

    fn handle_escape(&mut self) {
        if self.command_palette_open {
            self.command_palette_open = false;
            self.command_query.clear();
            self.command_selected = 0;
        } else if self.code_confirm.is_some() {
            self.code_confirm = None;
        } else if self.mcp_open {
            self.mcp_open = false;
        } else if self.memory_open {
            self.memory_open = false;
        } else if self.assistants_open {
            self.assistants_open = false;
        } else if self.automations_open {
            self.automations_open = false;
        } else if self.chat_instructions_open {
            self.chat_instructions_open = false;
        } else if self.temp_leave_confirm.is_some() {
            self.temp_leave_confirm = None;
        } else if self.jobs_open {
            self.jobs_open = false;
        } else if self.library_open {
            self.library_open = false;
        } else if self.voice_modal_open {
            self.stop_realtime_session();
            self.voice_modal_open = false;
        } else if self.delete_confirm.is_some() {
            self.delete_confirm = None;
        } else if self.assign_dialog.is_some() {
            self.assign_dialog = None;
        } else if self.rename_dialog.is_some() {
            self.rename_dialog = None;
        } else if self.project_dialog.is_some() {
            self.project_dialog = None;
        } else if self.export_dialog.is_some() {
            self.export_dialog = None;
        } else if self.import_dialog.is_some() {
            self.import_dialog = None;
        } else if self.settings_open {
            self.settings_open = false;
        } else if self.canvas_open {
            self.canvas_open = false;
        } else if self.editing_message_id.is_some() {
            self.cancel_edit();
        }
    }

    // ----- Root rendering -----

    pub fn render_ui(&mut self, ui: &mut Ui) {
        self.sync_theme(ui.ctx());
        self.handle_shortcuts(ui.ctx());
        self.handle_dropped_files(ui.ctx());
        self.poll_desktop_events(ui.ctx());
        self.poll_model_fetch();
        self.poll_voice_channels();
        self.poll_library_channels();
        self.poll_jobs_channels();
        self.poll_container_download();
        self.poll_automation_runs();
        self.tick_automations(ui.ctx());
        if self.voice_active()
            || self.library_loading
            || self.library_action_rx.is_some()
            || self.jobs_active()
            || self.container_download_rx.is_some()
            || self.model_fetch.is_some()
        {
            ui.ctx().request_repaint_after(Duration::from_millis(60));
        }
        let has_live = self
            .active_stream
            .as_ref()
            .is_some_and(|stream| matches!(stream.kind, StreamKind::Live { .. }));
        if has_live {
            self.drain_live_events();
            ui.ctx().request_repaint_after(Duration::from_millis(24));
        } else if self.auto_tick_stream {
            let now = self.elapsed_ms();
            self.tick_stream(now);
            if self.active_stream.is_some() {
                ui.ctx().request_repaint_after(Duration::from_millis(16));
            }
        }
        let pal = self.palette;
        egui::Panel::left("hearth-sidebar")
            .exact_size(284.0)
            .resizable(false)
            .frame(
                Frame::new()
                    .fill(pal.bg_sidebar)
                    .inner_margin(Margin::symmetric(12, 12)),
            )
            .show(ui, |ui| self.sidebar_ui(ui));
        if self.canvas_open {
            egui::Panel::right("hearth-canvas")
                .exact_size(410.0)
                .resizable(false)
                .frame(
                    Frame::new()
                        .fill(pal.bg_sidebar)
                        .inner_margin(Margin::symmetric(12, 12)),
                )
                .show(ui, |ui| self.canvas_panel_ui(ui));
        }
        egui::CentralPanel::default()
            .frame(Frame::new().fill(pal.bg_main))
            .show(ui, |ui| self.main_ui(ui));
        self.modals_ui(ui.ctx());
        self.toast_ui(ui.ctx());
        self.screenshot_ui(ui.ctx());
    }

    fn sidebar_ui(&mut self, ui: &mut Ui) {
        let pal = self.palette;
        let scale = self.settings.font_scale;
        let projects = self.projects.clone();
        let conversations = self.conversations.clone();
        let hits = self.search_hits.clone();
        let search_error = self.search_error.clone();
        let current_id = self.current.as_ref().map(|c| c.id.clone());
        let selected_project = self.selected_project.clone();
        let mut actions: Vec<SidebarAction> = Vec::new();

        ui.horizontal(|ui| {
            widgets::mark(ui, 26.0, &pal);
            ui.add_space(2.0);
            ui.label(
                RichText::new("Hearth")
                    .size(16.5 * scale)
                    .color(pal.text_primary),
            );
        });
        ui.add_space(10.0);

        let new_chat = ui.add_sized(
            [ui.available_width(), 36.0],
            egui::Button::new(
                RichText::new("+  New chat")
                    .size(13.5 * scale)
                    .color(pal.text_primary),
            )
            .fill(pal.bg_elevated)
            .stroke(Stroke::new(1.0, pal.border))
            .corner_radius(10),
        );
        if new_chat.clicked() {
            actions.push(SidebarAction::NewChat);
        }
        ui.add_space(4.0);
        let temp_chat = ui.add_sized(
            [ui.available_width(), 30.0],
            egui::Button::new(
                RichText::new("Temporary chat")
                    .size(12.5 * scale)
                    .color(pal.text_secondary),
            )
            .fill(Color32::TRANSPARENT)
            .stroke(Stroke::new(1.0, pal.border))
            .corner_radius(9),
        );
        if temp_chat.clicked() {
            actions.push(SidebarAction::NewTemporaryChat);
        }
        ui.add_space(6.0);

        let search_resp = ui.add(
            TextEdit::singleline(&mut self.search_query)
                .id(Id::unique("hearth-search"))
                .hint_text("Search chats")
                .desired_width(f32::INFINITY)
                .margin(Margin::symmetric(10, 7))
                .frame(
                    Frame::new()
                        .fill(pal.bg_elevated)
                        .stroke(Stroke::new(1.0, pal.border))
                        .corner_radius(10),
                )
                .text_color(pal.text_primary),
        );
        if search_resp.changed() {
            actions.push(SidebarAction::SearchChanged);
        }
        if self.focus_search {
            search_resp.request_focus();
            self.focus_search = false;
        }
        ui.add_space(10.0);

        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Projects")
                    .size(11.5 * scale)
                    .color(pal.text_muted),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let add = ui.add(
                    egui::Button::new(
                        RichText::new("+ New project")
                            .size(11.5 * scale)
                            .color(pal.text_secondary),
                    )
                    .fill(Color32::TRANSPARENT)
                    .stroke(Stroke::NONE)
                    .corner_radius(6),
                );
                if add.clicked() {
                    actions.push(SidebarAction::OpenCreateProject);
                }
            });
        });
        if widgets::sidebar_row(ui, "All chats", "", selected_project.is_none(), &pal, scale)
            .clicked()
        {
            actions.push(SidebarAction::SelectProject(None));
        }
        for project in &projects {
            let selected = selected_project.as_deref() == Some(project.id.as_str());
            if widgets::sidebar_row(ui, &project.name, "", selected, &pal, scale).clicked() {
                actions.push(SidebarAction::SelectProject(Some(project.id.clone())));
            }
        }
        if let Some(project_id) = &selected_project {
            ui.horizontal(|ui| {
                if widgets::small_button(ui, "Rename project", &pal, true).clicked() {
                    actions.push(SidebarAction::OpenRenameProject(project_id.clone()));
                }
                if widgets::small_button(ui, "Delete project", &pal, true).clicked() {
                    actions.push(SidebarAction::AskDeleteProject(project_id.clone()));
                }
            });
        }
        ui.add_space(6.0);
        ui.separator();
        ui.add_space(4.0);

        let footer_height = 56.0;
        let scroll_height = (ui.available_height() - footer_height).max(80.0);
        let query_active = !self.search_query.trim().is_empty();
        if query_active {
            ui.label(
                RichText::new("Search results")
                    .size(11.5 * scale)
                    .color(pal.text_muted),
            );
            if let Some(error) = &search_error {
                ui.add_space(6.0);
                ui.label(
                    RichText::new(format!("Search failed: {error}"))
                        .size(12.0 * scale)
                        .color(pal.danger),
                );
            } else if hits.is_empty() {
                ui.add_space(6.0);
                ui.label(
                    RichText::new("No results found")
                        .size(12.5 * scale)
                        .color(pal.text_muted),
                );
            } else {
                ScrollArea::vertical()
                    .id_salt("hearth-search-results")
                    .auto_shrink([false, false])
                    .max_height(scroll_height)
                    .show(ui, |ui| {
                        for hit in &hits {
                            let title = ui.add(
                                egui::Button::new(
                                    RichText::new(&hit.conversation_title)
                                        .size(12.5 * scale)
                                        .color(pal.text_primary),
                                )
                                .fill(Color32::TRANSPARENT)
                                .stroke(Stroke::NONE)
                                .corner_radius(6)
                                .min_size(vec2(ui.available_width(), 24.0)),
                            );
                            if title.clicked() {
                                actions.push(SidebarAction::OpenHit(hit.clone()));
                            }
                            ui.label(
                                RichText::new(&hit.snippet)
                                    .size(11.0 * scale)
                                    .color(pal.text_muted),
                            );
                            ui.add_space(4.0);
                        }
                    });
            }
        } else {
            ScrollArea::vertical()
                .id_salt("hearth-history")
                .auto_shrink([false, false])
                .max_height(scroll_height)
                .show(ui, |ui| {
                    let now_ts = now_ms();
                    let pinned: Vec<&Conversation> =
                        conversations.iter().filter(|c| c.pinned).collect();
                    if !pinned.is_empty() {
                        ui.label(
                            RichText::new("Pinned")
                                .size(11.0 * scale)
                                .color(pal.text_muted),
                        );
                        for conversation in pinned {
                            let selected = current_id.as_deref() == Some(conversation.id.as_str());
                            if widgets::sidebar_row(
                                ui,
                                &conversation.title,
                                &format_date(conversation.updated_at),
                                selected,
                                &pal,
                                scale,
                            )
                            .clicked()
                            {
                                actions
                                    .push(SidebarAction::OpenConversation(conversation.id.clone()));
                            }
                        }
                        ui.add_space(6.0);
                    }
                    for group in [
                        HistoryGroup::Today,
                        HistoryGroup::Yesterday,
                        HistoryGroup::Previous7Days,
                        HistoryGroup::Older,
                    ] {
                        let group_conversations: Vec<&Conversation> = conversations
                            .iter()
                            .filter(|c| !c.pinned && group_for(c.updated_at, now_ts) == group)
                            .collect();
                        if group_conversations.is_empty() {
                            continue;
                        }
                        ui.label(
                            RichText::new(group.label())
                                .size(11.0 * scale)
                                .color(pal.text_muted),
                        );
                        for conversation in group_conversations {
                            let selected = current_id.as_deref() == Some(conversation.id.as_str());
                            let meta = format_date(conversation.updated_at);
                            if widgets::sidebar_row(
                                ui,
                                &conversation.title,
                                &meta,
                                selected,
                                &pal,
                                scale,
                            )
                            .clicked()
                            {
                                actions
                                    .push(SidebarAction::OpenConversation(conversation.id.clone()));
                            }
                        }
                        ui.add_space(6.0);
                    }
                    if conversations.is_empty() {
                        ui.label(
                            RichText::new("No chats yet")
                                .size(12.0 * scale)
                                .color(pal.text_muted),
                        );
                    }
                });
        }

        ui.horizontal(|ui| {
            if widgets::small_button(ui, "Settings", &pal, true).clicked() {
                actions.push(SidebarAction::OpenSettings);
            }
            if widgets::small_button(ui, "Import", &pal, true).clicked() {
                actions.push(SidebarAction::OpenImport);
            }
            if widgets::small_button(ui, "Commands", &pal, true)
                .on_hover_text("Command palette · Ctrl+Shift+P")
                .clicked()
            {
                actions.push(SidebarAction::OpenCommands);
            }
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let status = match self.settings.provider {
                ProviderKind::Stub => "Offline stub".to_string(),
                ProviderKind::OpenAi => {
                    if self.api_key().is_some() {
                        "OpenAI API".to_string()
                    } else {
                        "OpenAI · no key".to_string()
                    }
                }
            };
            ui.label(
                RichText::new(status)
                    .size(10.5 * scale)
                    .color(pal.text_muted),
            );
        });

        for action in actions {
            self.apply_sidebar_action(action);
        }
    }

    fn apply_sidebar_action(&mut self, action: SidebarAction) {
        match action {
            SidebarAction::NewChat => self.new_chat(),
            SidebarAction::NewTemporaryChat => self.new_temporary_chat(),
            SidebarAction::OpenCommands => self.open_command_palette(),
            SidebarAction::SearchChanged => self.refresh_search(),
            SidebarAction::OpenCreateProject => {
                self.project_dialog = Some(ProjectDialog {
                    mode: ProjectDialogMode::Create,
                    name: String::new(),
                    error: None,
                });
            }
            SidebarAction::SelectProject(project_id) => self.select_project(project_id),
            SidebarAction::OpenRenameProject(id) => {
                let name = self
                    .projects
                    .iter()
                    .find(|p| p.id == id)
                    .map(|p| p.name.clone())
                    .unwrap_or_default();
                self.project_dialog = Some(ProjectDialog {
                    mode: ProjectDialogMode::Rename { id },
                    name,
                    error: None,
                });
            }
            SidebarAction::AskDeleteProject(id) => {
                let name = self
                    .projects
                    .iter()
                    .find(|p| p.id == id)
                    .map(|p| p.name.clone())
                    .unwrap_or_default();
                self.delete_confirm = Some(DeleteTarget::Project { id, name });
            }
            SidebarAction::OpenConversation(id) => self.open_conversation(&id),
            SidebarAction::OpenHit(hit) => {
                if let Err(err) = self.open_conversation_result(&hit.conversation_id) {
                    self.report_error(err);
                    return;
                }
                if let Some(message_id) = &hit.message_id {
                    if let Some(target) = self.messages.iter().find(|m| &m.id == message_id) {
                        let leaf = deepest_leaf(&self.messages, &target.id);
                        if !self.set_active_leaf(Some(leaf)) {
                            return;
                        }
                    }
                    self.scroll_to_message = Some(message_id.clone());
                }
            }
            SidebarAction::OpenSettings => self.settings_open = true,
            SidebarAction::OpenImport => {
                self.import_dialog = Some(ImportDialog {
                    path: String::new(),
                    error: None,
                });
            }
        }
    }

    fn main_ui(&mut self, ui: &mut Ui) {
        let pal = self.palette;
        let scale = self.settings.font_scale;
        self.header_ui(ui);
        if self.is_temporary_chat() {
            let mut leave = false;
            Frame::new()
                .fill(pal.bg_hover)
                .stroke(Stroke::new(1.0, pal.accent))
                .corner_radius(10)
                .inner_margin(Margin::symmetric(14, 7))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(
                                "Temporary chat — never saved to history. Starting a new chat, switching chats, or closing Hearth discards it.",
                            )
                            .size(12.0 * scale)
                            .color(pal.text_secondary),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if widgets::small_button(ui, "Leave", &pal, true).clicked() {
                                leave = true;
                            }
                        });
                    });
                });
            if leave {
                if self.temporary_has_content() {
                    self.temp_leave_confirm = Some(PendingTempLeave::NewChat);
                } else {
                    self.new_chat_internal();
                }
            }
            ui.add_space(4.0);
        }
        if let Some(error) = self.error_banner.clone() {
            let mut dismiss = false;
            Frame::new()
                .fill(pal.bg_hover)
                .stroke(Stroke::new(1.0, pal.danger))
                .corner_radius(10)
                .inner_margin(Margin::symmetric(14, 8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(error).size(12.5 * scale).color(pal.danger));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if widgets::small_button(ui, "Dismiss", &pal, true).clicked() {
                                dismiss = true;
                            }
                        });
                    });
                });
            if dismiss {
                self.error_banner = None;
            }
            ui.add_space(4.0);
        }
        self.voice_bar_ui(ui);
        ui.separator();

        if self.active_path.is_empty() {
            let available = ui.available_height();
            ui.add_space((available * 0.12).max(16.0));
            let mut starter_prompt: Option<&'static str> = None;
            ui.vertical_centered(|ui| {
                widgets::mark(ui, 56.0, &pal);
                ui.add_space(14.0);
                ui.label(
                    RichText::new("What shall we explore?")
                        .size(24.0 * scale)
                        .color(pal.text_primary),
                );
                ui.add_space(6.0);
                let provider = self.settings.provider;
                let has_key = self.api_key().is_some();
                let mut open_settings_from_empty = false;
                if provider == ProviderKind::Stub {
                    ui.label(
                        RichText::new(
                            "Offline replies from a local deterministic responder. Your chats stay on this device.",
                        )
                        .size(13.0 * scale)
                        .color(pal.text_secondary),
                    );
                } else if !has_key {
                    ui.label(
                        RichText::new(
                            "Connect the official OpenAI API with your own API key to get live replies. Chats stay on this device.",
                        )
                        .size(13.0 * scale)
                        .color(pal.text_secondary),
                    );
                    ui.add_space(8.0);
                    if widgets::secondary_button(ui, "Open Settings", &pal).clicked() {
                        open_settings_from_empty = true;
                    }
                } else {
                    let model = self.current_model_id();
                    let text = if model.trim().is_empty() {
                        "Connected to the OpenAI API. Refresh or choose a model in Settings, then ask anything."
                    } else {
                        "Live replies from the official OpenAI API. Your chats are stored locally."
                    };
                    ui.label(
                        RichText::new(text)
                            .size(13.0 * scale)
                            .color(pal.text_secondary),
                    );
                }
                if open_settings_from_empty {
                    self.settings_open = true;
                }
                ui.add_space(14.0);
                ui.label(
                    RichText::new("Try a starter")
                        .size(11.0 * scale)
                        .color(pal.text_muted),
                );
                ui.add_space(3.0);
                let total = ui.available_width();
                let starter_width = 840.0_f32.min((total - 48.0).max(320.0));
                ui.allocate_ui_with_layout(
                    vec2(starter_width, 0.0),
                    Layout::top_down(Align::Center),
                    |ui| {
                        ui.set_width(starter_width);
                        ui.horizontal_wrapped(|ui| {
                            for starter in commands::PROMPT_STARTERS.iter().take(4) {
                                if widgets::secondary_button(ui, starter.title, &pal).clicked() {
                                    starter_prompt = Some(starter.prompt);
                                }
                            }
                        });
                    },
                );
                ui.add_space(14.0);
                let width = starter_width;
                ui.allocate_ui_with_layout(vec2(width, 0.0), Layout::top_down(Align::LEFT), |ui| {
                    ui.set_width(width);
                    self.composer_ui(ui);
                });
            });
            if let Some(prompt) = starter_prompt {
                self.composer_text = prompt.to_string();
                self.focus_composer = true;
            }
        } else {
            let reserve = 178.0
                + if self.editing_message_id.is_some() {
                    34.0
                } else {
                    0.0
                }
                + if self.canvas_open { 34.0 } else { 0.0 };
            let transcript_height = (ui.available_height() - reserve).max(120.0);
            ui.horizontal(|ui| {
                let total = ui.available_width();
                let width = 840.0_f32.min((total - 32.0).max(320.0));
                let left = ((total - width) / 2.0).max(16.0);
                ui.add_space(left);
                ui.vertical(|ui| {
                    ui.set_width(width);
                    ui.set_height(transcript_height);
                    ScrollArea::vertical()
                        .id_salt("hearth-transcript")
                        .auto_shrink([false, false])
                        .stick_to_bottom(true)
                        .max_height(transcript_height)
                        .show(ui, |ui| self.transcript_ui(ui));
                });
            });
            ui.horizontal(|ui| {
                let total = ui.available_width();
                let width = 840.0_f32.min((total - 32.0).max(320.0));
                let left = ((total - width) / 2.0).max(16.0);
                ui.add_space(left);
                ui.vertical(|ui| {
                    ui.set_width(width);
                    self.composer_ui(ui);
                });
            });
        }
    }

    fn voice_bar_ui(&mut self, ui: &mut Ui) {
        let pal = self.palette;
        let scale = self.settings.font_scale;
        let loading = self.speech_loading;
        let speaking = self.audio_player.is_some();
        let paused = self.speech_paused;
        if !loading && !speaking {
            return;
        }
        let mut pause_toggle = false;
        let mut stop = false;
        Frame::new()
            .fill(pal.bg_elevated)
            .stroke(Stroke::new(1.0, pal.border))
            .corner_radius(10)
            .inner_margin(Margin::symmetric(14, 6))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let text = if loading {
                        "Preparing audio…"
                    } else if paused {
                        "Read aloud · paused"
                    } else {
                        "Reading aloud…"
                    };
                    ui.label(
                        RichText::new(text)
                            .size(12.0 * scale)
                            .color(pal.text_secondary),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if widgets::small_button(ui, "Stop", &pal, true).clicked() {
                            stop = true;
                        }
                        if speaking
                            && widgets::small_button(
                                ui,
                                if paused { "Resume" } else { "Pause" },
                                &pal,
                                true,
                            )
                            .clicked()
                        {
                            pause_toggle = true;
                        }
                    });
                });
            });
        if pause_toggle {
            self.toggle_speech_pause();
        }
        if stop {
            self.stop_speech();
        }
        ui.add_space(4.0);
    }

    fn header_ui(&mut self, ui: &mut Ui) {
        let pal = self.palette;
        let scale = self.settings.font_scale;
        let current = self.current.clone();
        let projects = self.projects.clone();
        let selected_project = self.selected_project.clone();
        let mut actions: Vec<HeaderAction> = Vec::new();
        Frame::new()
            .fill(pal.bg_main)
            .inner_margin(Margin::symmetric(18, 10))
            .show(ui, |ui| {
                let compact = ui.available_width() < 760.0;
                let action_buttons = |ui: &mut Ui, actions: &mut Vec<HeaderAction>| {
                    if let Some(conversation) = &current {
                        if widgets::small_button(ui, "Delete", &pal, true).clicked() {
                            actions.push(HeaderAction::AskDelete);
                        }
                        if widgets::small_button(ui, "Export", &pal, true).clicked() {
                            actions.push(HeaderAction::OpenExport);
                        }
                        if widgets::small_button(ui, "Move", &pal, true).clicked() {
                            actions.push(HeaderAction::OpenMove);
                        }
                        if widgets::small_button(ui, "Rename", &pal, true).clicked() {
                            actions.push(HeaderAction::OpenRename);
                        }
                        let pin_label = if conversation.pinned { "Unpin" } else { "Pin" };
                        if widgets::small_button(ui, pin_label, &pal, true).clicked() {
                            actions.push(HeaderAction::TogglePin);
                        }
                        if widgets::small_button(ui, "Instructions", &pal, true).clicked() {
                            actions.push(HeaderAction::OpenInstructions);
                        }
                    }
                };
                ui.horizontal(|ui| {
                    let title = match &current {
                        Some(conversation) => conversation.title.clone(),
                        None => match selected_project
                            .as_ref()
                            .and_then(|id| projects.iter().find(|p| &p.id == id))
                        {
                            Some(project) => format!("New chat in {}", project.name),
                            None => "New chat".to_string(),
                        },
                    };
                    ui.label(
                        RichText::new(title)
                            .size(15.5 * scale)
                            .color(pal.text_primary),
                    );
                    if let Some(conversation) = &current
                        && let Some(project_id) = &conversation.project_id
                        && let Some(project) = projects.iter().find(|p| &p.id == project_id)
                    {
                        widgets::chip(ui, &project.name, &pal);
                    }
                    if let Some(conversation) = &current
                        && conversation.temporary
                    {
                        widgets::chip(ui, "Temporary", &pal);
                    }
                    if self.temp_new_chat {
                        widgets::chip(ui, "Temporary", &pal);
                    }
                    let memory_count = self.enabled_memory_count();
                    if memory_count > 0 {
                        widgets::chip(ui, &format!("Memory · {memory_count}"), &pal);
                    }
                    if let Some(name) = &self.active_assistant_name {
                        widgets::chip(ui, &format!("Assistant · {name}"), &pal);
                    }
                    if !compact {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            action_buttons(ui, &mut actions);
                        });
                    }
                });
                if compact && current.is_some() {
                    ui.horizontal(|ui| {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            action_buttons(ui, &mut actions);
                        });
                    });
                }
            });
        for action in actions {
            match action {
                HeaderAction::TogglePin => self.toggle_pin_current(),
                HeaderAction::OpenRename => {
                    if let Some(conversation) = self.current.clone() {
                        self.rename_dialog = Some(RenameDialog {
                            title: conversation.title,
                            error: None,
                        });
                    }
                }
                HeaderAction::OpenMove => {
                    if self.current.is_some() {
                        self.assign_dialog = Some(AssignDialog);
                    }
                }
                HeaderAction::OpenExport => {
                    if let Some(conversation) = self.current.clone() {
                        let format = ExportFormat::Markdown;
                        let path = self.default_export_path(&conversation.title, format);
                        self.export_dialog = Some(ExportDialog {
                            conversation_id: conversation.id,
                            format,
                            path,
                            error: None,
                        });
                    }
                }
                HeaderAction::OpenInstructions => self.open_chat_instructions_modal(),
                HeaderAction::AskDelete => {
                    if let Some(conversation) = self.current.clone() {
                        self.delete_confirm = Some(DeleteTarget::Conversation {
                            id: conversation.id,
                            title: conversation.title,
                        });
                    }
                }
            }
        }
    }

    fn transcript_ui(&mut self, ui: &mut Ui) {
        let pal = self.palette;
        let scale = self.settings.font_scale;
        let path = self.active_path.clone();
        let all_messages = self.messages.clone();
        let attachments_map = self.attachments.clone();
        let citations_map = self.citations.clone();
        let approvals_map = self.approvals.clone();
        let streaming_id = self.active_stream.as_ref().map(|s| s.message_id.clone());
        let scroll_target = self.scroll_to_message.clone();
        let ctx = ui.ctx().clone();
        let mut actions: Vec<TranscriptAction> = Vec::new();

        for message in &path {
            let group = siblings(&all_messages, &message.id);
            let version_index = group.iter().position(|m| m.id == message.id).unwrap_or(0);
            let is_streaming = streaming_id.as_deref() == Some(message.id.as_str());
            let response = ui
                .scope(|ui| {
                    match message.role {
                        Role::User => {
                            let message_attachments = attachments_map
                                .get(&message.id)
                                .map(Vec::as_slice)
                                .unwrap_or(&[]);
                            render_user_message(
                                ui,
                                message,
                                &pal,
                                scale,
                                version_index,
                                group.len(),
                                message_attachments,
                                &mut self.attachment_textures,
                                &mut actions,
                            );
                        }
                        Role::Assistant => {
                            let traces = self
                                .tool_traces
                                .get(&message.id)
                                .map(Vec::as_slice)
                                .unwrap_or(&[]);
                            let message_attachments = attachments_map
                                .get(&message.id)
                                .map(Vec::as_slice)
                                .unwrap_or(&[]);
                            let message_citations = citations_map
                                .get(&message.id)
                                .map(Vec::as_slice)
                                .unwrap_or(&[]);
                            let message_approvals = approvals_map
                                .get(&message.id)
                                .map(Vec::as_slice)
                                .unwrap_or(&[]);
                            render_assistant_message(
                                ui,
                                message,
                                &pal,
                                scale,
                                version_index,
                                group.len(),
                                is_streaming,
                                streaming_id.is_none(),
                                traces,
                                message_attachments,
                                message_citations,
                                message_approvals,
                                &mut self.attachment_textures,
                                &mut actions,
                            );
                        }
                    }
                    ui.add_space(8.0);
                })
                .response;
            if scroll_target.as_deref() == Some(message.id.as_str()) {
                response.scroll_to_me(Some(Align::Center));
            }
        }
        self.scroll_to_message = None;

        for action in actions {
            match action {
                TranscriptAction::Copy(content) => {
                    ctx.copy_text(content);
                    self.set_toast("Copied to clipboard");
                }
                TranscriptAction::Edit(id) => self.begin_edit(&id),
                TranscriptAction::Regenerate(id) => self.regenerate_message(&id),
                TranscriptAction::Speak(id, content) => self.start_speech(&id, &content),
                TranscriptAction::Approval(message_id, approval_id, approve) => {
                    self.respond_to_approval(&message_id, &approval_id, approve);
                }
                TranscriptAction::SwitchBranch(id, delta) => self.switch_branch(&id, delta),
                TranscriptAction::SaveContainerFile(title, container_id, file_id) => {
                    self.download_container_file(&title, &container_id, &file_id);
                }
                TranscriptAction::OpenInCanvas(content) => self.open_message_in_canvas(&content),
                TranscriptAction::Toast(text) => self.set_toast(text),
            }
        }
    }

    fn composer_ui(&mut self, ui: &mut Ui) {
        let pal = self.palette;
        let scale = self.settings.font_scale;
        let streaming = self.active_stream.is_some();
        let editing = self.editing_message_id.is_some();
        let model_id = self.current_model_id();
        let provider = self
            .current
            .as_ref()
            .and_then(|c| ProviderKind::from_db(&c.provider))
            .unwrap_or(self.settings.provider);
        let settings = self.settings.clone();
        let current = self.current.clone();
        let discovered = self.models.clone();
        let has_key = self.api_key().is_some();
        let send_on_enter = settings.send_on_enter;
        let mut send_clicked = false;
        let mut stop_clicked = false;
        let mut new_model: Option<String> = None;
        let mut cancel_edit = false;
        let mut reasoning_choice: Option<String> = None;
        let mut web_toggle: Option<bool> = None;
        let mut image_toggle: Option<bool> = None;
        let mut code_toggle: Option<bool> = None;
        let mut open_settings = false;
        let mut attach_clicked = false;
        let mut paste_clicked = false;
        let mut remove_attachment: Option<String> = None;
        let pending_snapshot = self.pending_attachments.clone();
        let has_pending = !pending_snapshot.is_empty();
        let recording_info = self.recorder.as_ref().map(|recorder| {
            (
                recorder.level(),
                self.recording_started
                    .map(|started| started.elapsed().as_secs_f32())
                    .unwrap_or(0.0),
            )
        });
        let stt_loading = self.stt_loading;
        let realtime_enabled = settings.realtime_enabled;
        let mut dictate_clicked = false;
        let mut voice_clicked = false;
        let mut code_confirm_requested = false;
        let mut library_clicked = false;
        let mut jobs_clicked = false;
        let mut mcp_clicked = false;
        let mut memory_clicked = false;
        let mut assistants_clicked = false;
        let mut canvas_clicked = false;
        let mut automations_clicked = false;
        let narrow = self.canvas_open;

        Frame::new()
            .fill(pal.bg_input)
            .stroke(Stroke::new(1.0, pal.border))
            .corner_radius(18)
            .inner_margin(Margin::symmetric(14, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                if editing {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("Editing message")
                                .size(11.5 * scale)
                                .color(pal.accent),
                        );
                        if widgets::small_button(ui, "Cancel", &pal, true).clicked() {
                            cancel_edit = true;
                        }
                    });
                }

                if has_pending {
                    ui.horizontal_wrapped(|ui| {
                        for attachment in &pending_snapshot {
                            Frame::new()
                                .fill(pal.bg_elevated)
                                .stroke(Stroke::new(1.0, pal.border))
                                .corner_radius(8)
                                .inner_margin(Margin::symmetric(8, 4))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(format!(
                                                "{} · {}",
                                                attachment.filename,
                                                attachments::format_size(attachment.size_bytes)
                                            ))
                                            .size(10.5 * scale)
                                            .color(pal.text_secondary),
                                        );
                                        if widgets::small_button(ui, "Remove", &pal, true)
                                            .on_hover_text("Remove attachment")
                                            .clicked()
                                        {
                                            remove_attachment = Some(attachment.id.clone());
                                        }
                                    });
                                });
                        }
                    });
                    ui.add_space(4.0);
                }

                ui.horizontal_wrapped(|ui| {
                    if widgets::small_button(ui, "Attach", &pal, true)
                        .on_hover_text("Attach an image, PDF, or text file")
                        .clicked()
                    {
                        attach_clicked = true;
                    }
                    if widgets::small_button(ui, "Paste image", &pal, true)
                        .on_hover_text("Paste an image from the clipboard")
                        .clicked()
                    {
                        paste_clicked = true;
                    }
                    if let Some((level, elapsed)) = recording_info {
                        ui.label(
                            RichText::new(format!(
                                "Recording {}:{:02}",
                                (elapsed as u64) / 60,
                                (elapsed as u64) % 60
                            ))
                            .size(11.0 * scale)
                            .color(pal.accent),
                        );
                        ui.add(
                            egui::ProgressBar::new(level.clamp(0.0, 1.0))
                                .desired_width(54.0)
                                .desired_height(6.0),
                        );
                        if widgets::small_button(ui, "Stop dictation", &pal, true).clicked() {
                            dictate_clicked = true;
                        }
                    } else if stt_loading {
                        ui.label(
                            RichText::new("Transcribing…")
                                .size(11.0 * scale)
                                .color(pal.accent),
                        );
                    } else if widgets::small_button(ui, "Dictate", &pal, true)
                        .on_hover_text("Record and transcribe speech into the composer")
                        .clicked()
                    {
                        dictate_clicked = true;
                    }
                    if realtime_enabled
                        && widgets::small_button(ui, "Voice mode", &pal, true)
                            .on_hover_text("Open the Realtime voice conversation panel")
                            .clicked()
                    {
                        voice_clicked = true;
                    }
                    if widgets::small_button(ui, "Library", &pal, true)
                        .on_hover_text("Manage files and vector stores for file search")
                        .clicked()
                    {
                        library_clicked = true;
                    }
                    if widgets::small_button(ui, "Jobs", &pal, true)
                        .on_hover_text("Background research and agent jobs")
                        .clicked()
                    {
                        jobs_clicked = true;
                    }
                    if widgets::small_button(ui, "MCP", &pal, true)
                        .on_hover_text("Manage remote MCP connectors")
                        .clicked()
                    {
                        mcp_clicked = true;
                    }
                    if widgets::small_button(ui, "Memory", &pal, true)
                        .on_hover_text("Manage memories injected into chats")
                        .clicked()
                    {
                        memory_clicked = true;
                    }
                    if widgets::small_button(ui, "Assistants", &pal, true)
                        .on_hover_text("Custom assistant presets")
                        .clicked()
                    {
                        assistants_clicked = true;
                    }
                    if widgets::small_button(ui, "Canvas", &pal, true)
                        .on_hover_text("Open the documents side panel")
                        .clicked()
                    {
                        canvas_clicked = true;
                    }
                    if widgets::small_button(ui, "Automate", &pal, true)
                        .on_hover_text("Local scheduled automations")
                        .clicked()
                    {
                        automations_clicked = true;
                    }
                });
                ui.add_space(2.0);

                let mut enter_send = false;
                let can_send_before =
                    (!self.composer_text.trim().is_empty() || has_pending) && !streaming;
                if self.composer_focused && can_send_before {
                    if send_on_enter {
                        enter_send = ui.ctx().input_mut(|input| {
                            input.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
                        });
                    } else {
                        enter_send = ui.ctx().input_mut(|input| {
                            input.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter)
                                || input.consume_key(egui::Modifiers::CTRL, egui::Key::Enter)
                        });
                    }
                }
                let edit_response = ui.add(
                    TextEdit::multiline(&mut self.composer_text)
                        .id(Id::unique("hearth-composer"))
                        .hint_text("Message Hearth…")
                        .desired_width(f32::INFINITY)
                        .desired_rows(2)
                        .frame(Frame::new().fill(Color32::TRANSPARENT).stroke(Stroke::NONE))
                        .text_color(pal.text_primary)
                        .margin(Margin::symmetric(2, 4)),
                );
                self.composer_focused = edit_response.has_focus();
                if self.focus_composer {
                    edit_response.request_focus();
                    self.composer_focused = true;
                    self.focus_composer = false;
                }
                let can_send = (!self.composer_text.trim().is_empty() || has_pending) && !streaming;
                if enter_send && can_send {
                    send_clicked = true;
                }

                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    if provider == ProviderKind::Stub {
                        let model_label = ui.label(
                            RichText::new("Model")
                                .size(11.0 * scale)
                                .color(pal.text_muted),
                        );
                        ComboBox::from_id_salt("hearth-model-picker")
                            .selected_text(
                                RichText::new(model_name(&model_id))
                                    .size(12.0 * scale)
                                    .color(pal.text_secondary),
                            )
                            .width(140.0)
                            .show_ui(ui, |ui| {
                                for profile in model_profiles() {
                                    if ui
                                        .selectable_label(profile.id == model_id, profile.name)
                                        .on_hover_text(profile.description)
                                        .clicked()
                                    {
                                        new_model = Some(profile.id.to_string());
                                    }
                                }
                            })
                            .response
                            .labelled_by(model_label.id);
                    } else {
                        let model_text = if model_id.trim().is_empty() {
                            "No model".to_string()
                        } else {
                            model_id.clone()
                        };
                        let model_label = ui.label(
                            RichText::new("Model")
                                .size(11.0 * scale)
                                .color(pal.text_muted),
                        );
                        ComboBox::from_id_salt("hearth-model-picker")
                            .selected_text(
                                RichText::new(model_text)
                                    .size(12.0 * scale)
                                    .color(pal.text_secondary),
                            )
                            .width(if narrow { 120.0 } else { 160.0 })
                            .show_ui(ui, |ui| {
                                if discovered.is_empty() {
                                    ui.label(
                                        RichText::new("No models loaded")
                                            .size(11.5 * scale)
                                            .color(pal.text_muted),
                                    );
                                } else {
                                    for id in &discovered {
                                        if ui.selectable_label(id == &model_id, id).clicked() {
                                            new_model = Some(id.clone());
                                        }
                                    }
                                }
                                ui.separator();
                                if widgets::small_button(ui, "Manage models…", &pal, true).clicked()
                                {
                                    open_settings = true;
                                }
                            })
                            .response
                            .labelled_by(model_label.id);

                        let reasoning = current
                            .as_ref()
                            .map(|c| c.reasoning_effort.clone())
                            .filter(|value| !value.trim().is_empty())
                            .unwrap_or_else(|| settings.reasoning_effort.clone());
                        ui.add_space(2.0);
                        let reasoning_lbl = ui.label(
                            RichText::new("Reasoning")
                                .size(11.0 * scale)
                                .color(pal.text_muted),
                        );
                        ComboBox::from_id_salt("hearth-reasoning-picker")
                            .selected_text(
                                RichText::new(reasoning_label(&reasoning))
                                    .size(12.0 * scale)
                                    .color(pal.text_secondary),
                            )
                            .width(if narrow { 66.0 } else { 78.0 })
                            .show_ui(ui, |ui| {
                                for (value, label) in REASONING_CHOICES {
                                    if ui.selectable_label(reasoning == value, label).clicked() {
                                        reasoning_choice = Some(value.to_string());
                                    }
                                }
                            })
                            .response
                            .labelled_by(reasoning_lbl.id);

                        let web_on = current
                            .as_ref()
                            .map(|c| c.web_search)
                            .unwrap_or(settings.web_search);
                        let image_on = current
                            .as_ref()
                            .map(|c| c.image_generation)
                            .unwrap_or(settings.image_generation);
                        let code_on = current
                            .as_ref()
                            .map(|c| c.code_interpreter)
                            .unwrap_or(settings.code_interpreter);
                        ui.add_space(4.0);
                        if ui
                            .selectable_label(
                                web_on,
                                RichText::new("Web").size(11.5 * scale).color(if web_on {
                                    pal.accent
                                } else {
                                    pal.text_muted
                                }),
                            )
                            .on_hover_text("Hosted web search")
                            .clicked()
                        {
                            web_toggle = Some(!web_on);
                        }
                        if ui
                            .selectable_label(
                                image_on,
                                RichText::new("Images")
                                    .size(11.5 * scale)
                                    .color(if image_on { pal.accent } else { pal.text_muted }),
                            )
                            .on_hover_text("Hosted image generation")
                            .clicked()
                        {
                            image_toggle = Some(!image_on);
                        }
                        if ui
                            .selectable_label(
                                code_on,
                                RichText::new("Code").size(11.5 * scale).color(if code_on {
                                    pal.accent
                                } else {
                                    pal.text_muted
                                }),
                            )
                            .on_hover_text("Hosted code or shell tool (requires confirmation)")
                            .clicked()
                        {
                            if code_on {
                                code_toggle = Some(false);
                            } else {
                                code_confirm_requested = true;
                            }
                        }
                        if !has_key
                            && widgets::small_button(ui, "Add API key", &pal, true).clicked()
                        {
                            open_settings = true;
                        }
                    }

                    let hint = if send_on_enter {
                        "Enter to send · Shift+Enter for a new line"
                    } else {
                        "Ctrl+Enter to send"
                    };
                    if !narrow {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if streaming {
                                if widgets::primary_button(ui, "Stop", &pal, true)
                                    .on_hover_text(hint)
                                    .clicked()
                                {
                                    stop_clicked = true;
                                }
                            } else if widgets::primary_button(ui, "Send", &pal, can_send)
                                .on_hover_text(hint)
                                .clicked()
                            {
                                send_clicked = true;
                            }
                        });
                    }
                });
                if narrow {
                    let hint = if send_on_enter {
                        "Enter to send · Shift+Enter for a new line"
                    } else {
                        "Ctrl+Enter to send"
                    };
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if streaming {
                            if widgets::primary_button(ui, "Stop", &pal, true)
                                .on_hover_text(hint)
                                .clicked()
                            {
                                stop_clicked = true;
                            }
                        } else if widgets::primary_button(ui, "Send", &pal, can_send)
                            .on_hover_text(hint)
                            .clicked()
                        {
                            send_clicked = true;
                        }
                    });
                }
            });

        if open_settings {
            self.settings_open = true;
        }
        if attach_clicked {
            self.attach_from_dialog();
        }
        if paste_clicked {
            self.paste_clipboard_image();
        }
        if let Some(id) = remove_attachment {
            self.remove_pending_attachment(&id);
        }
        if dictate_clicked {
            if self.recorder.is_some() {
                self.stop_dictation();
            } else {
                self.start_dictation();
            }
        }
        if voice_clicked {
            self.voice_modal_open = true;
        }
        if code_confirm_requested {
            self.code_confirm = Some(CodeConfirmTarget::Chat);
        }
        if library_clicked {
            self.open_library();
        }
        if jobs_clicked {
            self.open_jobs();
        }
        if mcp_clicked {
            self.open_mcp_modal();
        }
        if memory_clicked {
            self.open_memory_modal();
        }
        if assistants_clicked {
            self.open_assistants_modal();
        }
        if canvas_clicked {
            if self.canvas_open {
                self.canvas_open = false;
            } else {
                self.open_canvas();
            }
        }
        if automations_clicked {
            self.open_automations();
        }
        if cancel_edit {
            self.cancel_edit();
        }
        if stop_clicked {
            self.stop_stream();
        }
        if send_clicked {
            self.submit_composer();
        }
        if let Some(model) = new_model
            && let Err(err) = self.set_model_for_current(&model)
        {
            self.report_error(err);
        }
        if reasoning_choice.is_some()
            || web_toggle.is_some()
            || image_toggle.is_some()
            || code_toggle.is_some()
        {
            self.set_live_options(
                reasoning_choice.as_deref(),
                web_toggle,
                image_toggle,
                code_toggle,
            );
        }
    }

    fn set_live_options(
        &mut self,
        reasoning: Option<&str>,
        web: Option<bool>,
        image: Option<bool>,
        code: Option<bool>,
    ) {
        let settings = self.settings.clone();
        let provider = self
            .current
            .as_ref()
            .and_then(|c| ProviderKind::from_db(&c.provider))
            .unwrap_or(settings.provider);
        if provider != ProviderKind::OpenAi {
            return;
        }
        if let Some(current) = self.current.clone() {
            let new_reasoning = reasoning.map(str::to_string).unwrap_or_else(|| {
                if current.reasoning_effort.trim().is_empty() {
                    settings.reasoning_effort.clone()
                } else {
                    current.reasoning_effort.clone()
                }
            });
            let new_web = web.unwrap_or(current.web_search);
            let new_image = image.unwrap_or(current.image_generation);
            let new_code = code.unwrap_or(current.code_interpreter);
            if let Err(err) = self.store.set_conversation_config(
                &current.id,
                &current.model_id,
                &new_reasoning,
                &current.system_prompt,
                new_web,
                new_image,
                new_code,
            ) {
                self.report_error(format!("Could not update chat options: {err}"));
                return;
            }
            if !self.sync_current() {
                self.refresh_lists();
                return;
            }
            self.refresh_lists();
        } else {
            let mut updated = settings;
            if let Some(value) = reasoning {
                updated.reasoning_effort = value.to_string();
            }
            if let Some(value) = web {
                updated.web_search = value;
            }
            if let Some(value) = image {
                updated.image_generation = value;
            }
            if let Some(value) = code {
                updated.code_interpreter = value;
            }
            let _ = self.set_settings(updated);
        }
    }

    // ----- Modals -----

    fn settings_modal_ui(&mut self, ctx: &egui::Context) {
        let pal = self.palette;
        let scale = self.settings.font_scale;
        let modal_frame = Frame::new()
            .fill(pal.bg_elevated)
            .stroke(Stroke::new(1.0, pal.border))
            .corner_radius(16)
            .inner_margin(Margin::symmetric(22, 18));
        let data_dir = self.data_dir.display().to_string();
        let desktop_status = self.desktop_status.clone();
        let key_source = config::api_key_source(&self.data_dir);
        let stored_key = config::load_stored_key(&self.data_dir);
        let env_base = config::env_base_url();
        let discovered = self.models.clone();
        let models_loading = self.models_loading;
        let models_note = self.models_note.clone();
        let mut key_input = std::mem::take(&mut self.api_key_input);
        let mut draft = self.settings.clone();
        let mut changed = false;
        let mut close = false;
        let mut save_key = false;
        let mut clear_key = false;
        let mut refresh_models = false;
        let mut tab = self.settings_tab;
        let mut code_confirm_requested = false;
        let mut manage_library = false;

        Modal::new(Id::unique("hearth-settings-modal"))
            .frame(modal_frame)
            .show(ctx, |ui| {
                ui.set_min_width(540.0);
                ui.label(
                    RichText::new("Settings")
                        .size(20.0 * scale)
                        .color(pal.text_primary),
                );
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if ui
                        .selectable_label(tab == SettingsTab::General, "General")
                        .clicked()
                    {
                        tab = SettingsTab::General;
                    }
                    if ui
                        .selectable_label(tab == SettingsTab::Voice, "Voice & audio")
                        .clicked()
                    {
                        tab = SettingsTab::Voice;
                    }
                });
                ui.add_space(6.0);
                ScrollArea::vertical()
                    .id_salt("hearth-settings-scroll")
                    .max_height(580.0)
                    .show(ui, |ui| {
                        if tab == SettingsTab::Voice {
                            ui.add_space(8.0);
                            ui.separator();
                            ui.label(
                                RichText::new("Voice & audio")
                                    .size(12.0 * scale)
                                    .color(pal.text_secondary),
                            );
                            if ui
                                .checkbox(
                                    &mut draft.realtime_enabled,
                                    "Enable Realtime voice mode (experimental)",
                                )
                                .changed()
                            {
                                changed = true;
                            }
                            let tts_voice_label = ui.label(
                                RichText::new("Read-aloud voice")
                                    .size(11.0 * scale)
                                    .color(pal.text_secondary),
                            );
                            ComboBox::from_id_salt("hearth-settings-tts-voice")
                                .selected_text(voice_label(&draft.tts_voice))
                                .width(160.0)
                                .show_ui(ui, |ui| {
                                    for (value, label) in VOICE_CHOICES {
                                        if ui
                                            .selectable_label(draft.tts_voice == value, label)
                                            .clicked()
                                        {
                                            draft.tts_voice = value.to_string();
                                            changed = true;
                                        }
                                    }
                                })
                                .response
                                .labelled_by(tts_voice_label.id);
                            let tts_model_label = ui.label(
                                RichText::new("TTS model")
                                    .size(11.0 * scale)
                                    .color(pal.text_secondary),
                            );
                            let tts_response = ui
                                .add(
                                    TextEdit::singleline(&mut draft.tts_model)
                                        .id(Id::unique("hearth-tts-model"))
                                        .hint_text(voice::DEFAULT_TTS_MODEL)
                                        .desired_width(f32::INFINITY),
                                )
                                .labelled_by(tts_model_label.id);
                            if tts_response.changed() {
                                changed = true;
                            }
                            let stt_model_label = ui.label(
                                RichText::new("Speech-to-text model")
                                    .size(11.0 * scale)
                                    .color(pal.text_secondary),
                            );
                            let stt_response = ui
                                .add(
                                    TextEdit::singleline(&mut draft.stt_model)
                                        .id(Id::unique("hearth-stt-model"))
                                        .hint_text(voice::DEFAULT_STT_MODEL)
                                        .desired_width(f32::INFINITY),
                                )
                                .labelled_by(stt_model_label.id);
                            if stt_response.changed() {
                                changed = true;
                            }
                            let realtime_model_label = ui.label(
                                RichText::new("Realtime model")
                                    .size(11.0 * scale)
                                    .color(pal.text_secondary),
                            );
                            let realtime_response = ui
                                .add(
                                    TextEdit::singleline(&mut draft.realtime_model)
                                        .id(Id::unique("hearth-realtime-model"))
                                        .hint_text("gpt-realtime")
                                        .desired_width(f32::INFINITY),
                                )
                                .labelled_by(realtime_model_label.id);
                            if realtime_response.changed() {
                                changed = true;
                            }
                            let realtime_voice_label = ui.label(
                                RichText::new("Realtime voice")
                                    .size(11.0 * scale)
                                    .color(pal.text_secondary),
                            );
                            ComboBox::from_id_salt("hearth-settings-realtime-voice")
                                .selected_text(voice_label(&draft.realtime_voice))
                                .width(160.0)
                                .show_ui(ui, |ui| {
                                    for (value, label) in VOICE_CHOICES {
                                        if ui
                                            .selectable_label(draft.realtime_voice == value, label)
                                            .clicked()
                                        {
                                            draft.realtime_voice = value.to_string();
                                            changed = true;
                                        }
                                    }
                                })
                                .response
                                .labelled_by(realtime_voice_label.id);
                            ui.label(
                                RichText::new(
                                    "Uses your default microphone and speakers for dictation and voice mode.",
                                )
                                .size(10.5 * scale)
                                .color(pal.text_muted),
                            );
                        } else {
                        ui.label(
                            RichText::new("Appearance")
                                .size(12.0 * scale)
                                .color(pal.text_secondary),
                        );
                        ui.horizontal(|ui| {
                            for mode in ThemeMode::ALL {
                                if ui
                                    .selectable_label(draft.theme == mode, mode.label())
                                    .clicked()
                                    && draft.theme != mode
                                {
                                    draft.theme = mode;
                                    changed = true;
                                }
                            }
                        });
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new("Text size")
                                .size(12.0 * scale)
                                .color(pal.text_secondary),
                        );
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(
                                    draft.font_scale > 0.85,
                                    egui::Button::new("A−").min_size(vec2(34.0, 28.0)),
                                )
                                .on_hover_text("Decrease text size")
                                .clicked()
                            {
                                draft.font_scale = (draft.font_scale - 0.05).max(0.85);
                                changed = true;
                            }
                            ui.label(
                                RichText::new(format!("{:.0}%", draft.font_scale * 100.0))
                                    .size(12.5 * scale)
                                    .color(pal.text_primary),
                            );
                            if ui
                                .add_enabled(
                                    draft.font_scale < 1.3,
                                    egui::Button::new("A+").min_size(vec2(34.0, 28.0)),
                                )
                                .on_hover_text("Increase text size")
                                .clicked()
                            {
                                draft.font_scale = (draft.font_scale + 0.05).min(1.3);
                                changed = true;
                            }
                            if widgets::small_button(ui, "Reset", &pal, true).clicked() {
                                draft.font_scale = 1.0;
                                changed = true;
                            }
                        });
                        ui.add_space(6.0);
                        if ui
                            .checkbox(
                                &mut draft.send_on_enter,
                                "Press Enter to send (Shift+Enter for a new line)",
                            )
                            .changed()
                        {
                            changed = true;
                        }

                        ui.add_space(10.0);
                        ui.separator();
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new("Provider")
                                .size(12.0 * scale)
                                .color(pal.text_secondary),
                        );
                        ui.horizontal(|ui| {
                            for kind in ProviderKind::ALL {
                                if ui
                                    .selectable_label(draft.provider == kind, kind.label())
                                    .clicked()
                                    && draft.provider != kind
                                {
                                    draft.provider = kind;
                                    changed = true;
                                }
                            }
                        });

                        if draft.provider == ProviderKind::OpenAi {
                            ui.add_space(8.0);
                            ui.label(
                                RichText::new(format!("API key source: {key_source}"))
                                    .size(12.0 * scale)
                                    .color(if key_source == "not configured" {
                                        pal.text_muted
                                    } else {
                                        pal.accent
                                    }),
                            );
                            if let Some(stored) = &stored_key {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(format!(
                                            "Saved key: {}",
                                            config::mask_key(stored)
                                        ))
                                        .size(11.5 * scale)
                                        .color(pal.text_secondary),
                                    );
                                    if widgets::small_button(ui, "Clear saved key", &pal, true)
                                        .clicked()
                                    {
                                        clear_key = true;
                                    }
                                });
                            }
                            let key_label = ui.label(
                                RichText::new("API key (stored in secrets.json with 0600 permissions)")
                                    .size(12.0 * scale)
                                    .color(pal.text_secondary),
                            );
                            let key_response = ui
                                .add(
                                    TextEdit::singleline(&mut key_input)
                                        .id(Id::unique("hearth-api-key"))
                                        .password(true)
                                        .hint_text("sk-…")
                                        .desired_width(f32::INFINITY),
                                )
                                .labelled_by(key_label.id);
                            let _ = key_response;
                            ui.horizontal(|ui| {
                                let can_save = !key_input.trim().is_empty();
                                if ui
                                    .add_enabled(
                                        can_save,
                                        egui::Button::new(
                                            RichText::new("Save key")
                                                .size(12.0 * scale)
                                                .color(if can_save {
                                                    pal.text_primary
                                                } else {
                                                    pal.text_muted
                                                }),
                                        )
                                        .fill(pal.bg_hover)
                                        .stroke(Stroke::new(1.0, pal.border))
                                        .corner_radius(8),
                                    )
                                    .clicked()
                                {
                                    save_key = true;
                                }
                                if key_source.starts_with("environment") {
                                    ui.label(
                                        RichText::new(
                                            "OPENAI_API_KEY is set and takes precedence over a saved key.",
                                        )
                                        .size(11.0 * scale)
                                        .color(pal.text_muted),
                                    );
                                }
                            });

                            ui.add_space(8.0);
                            ui.label(
                                RichText::new("Models")
                                    .size(12.0 * scale)
                                    .color(pal.text_secondary),
                            );
                            ui.horizontal(|ui| {
                                let refresh_label = if models_loading {
                                    "Refreshing…"
                                } else {
                                    "Refresh models / Test connection"
                                };
                                if ui
                                    .add_enabled(
                                        !models_loading,
                                        egui::Button::new(
                                            RichText::new(refresh_label)
                                                .size(12.0 * scale)
                                                .color(pal.text_primary),
                                        )
                                        .fill(pal.bg_hover)
                                        .stroke(Stroke::new(1.0, pal.border))
                                        .corner_radius(8),
                                    )
                                    .clicked()
                                {
                                    refresh_models = true;
                                }
                                if let Some(note) = &models_note {
                                    ui.label(
                                        RichText::new(note)
                                            .size(11.0 * scale)
                                            .color(pal.text_muted),
                                    );
                                }
                            });
                            let model_label = ui.label(
                                RichText::new("Model id")
                                    .size(12.0 * scale)
                                    .color(pal.text_secondary),
                            );
                            let model_response = ui
                                .add(
                                    TextEdit::singleline(&mut draft.model_id)
                                        .id(Id::unique("hearth-settings-model-id"))
                                        .hint_text("Model id, e.g. gpt-…")
                                        .desired_width(f32::INFINITY),
                                )
                                .labelled_by(model_label.id);
                            if model_response.changed() {
                                changed = true;
                            }
                            if !discovered.is_empty() {
                                let selected = if discovered.iter().any(|id| id == &draft.model_id)
                                {
                                    draft.model_id.clone()
                                } else {
                                    "Choose a discovered model".to_string()
                                };
                                let available_label = ui.label(
                                    RichText::new("Available models")
                                        .size(11.0 * scale)
                                        .color(pal.text_secondary),
                                );
                                ComboBox::from_id_salt("hearth-settings-discovered")
                                .selected_text(selected)
                                .width(300.0)
                                .show_ui(ui, |ui| {
                                    ScrollArea::vertical()
                                        .id_salt("hearth-discovered-list")
                                        .max_height(220.0)
                                        .show(ui, |ui| {
                                            for id in &discovered {
                                                if ui
                                                    .selectable_label(draft.model_id == *id, id)
                                                    .clicked()
                                                {
                                                    draft.model_id = id.clone();
                                                    changed = true;
                                                }
                                            }
                                        });
                                })
                                .response
                                .labelled_by(available_label.id);
                            }
                            ui.add_space(6.0);
                            let reasoning_settings_label = ui.label(
                                RichText::new("Reasoning effort")
                                    .size(11.0 * scale)
                                    .color(pal.text_secondary),
                            );
                            ComboBox::from_id_salt("hearth-settings-reasoning")
                            .selected_text(reasoning_label(&draft.reasoning_effort))
                            .width(160.0)
                            .show_ui(ui, |ui| {
                                for (value, label) in REASONING_CHOICES {
                                    if ui
                                        .selectable_label(draft.reasoning_effort == value, label)
                                        .clicked()
                                    {
                                        draft.reasoning_effort = value.to_string();
                                        changed = true;
                                    }
                                }
                            })
                            .response
                            .labelled_by(reasoning_settings_label.id);

                            ui.add_space(8.0);
                            let base_label = ui.label(
                                RichText::new("API base URL")
                                    .size(12.0 * scale)
                                    .color(pal.text_secondary),
                            );
                            let base_response = ui
                                .add(
                                    TextEdit::singleline(&mut draft.base_url)
                                        .id(Id::unique("hearth-base-url"))
                                        .hint_text(config::DEFAULT_BASE_URL)
                                        .desired_width(f32::INFINITY),
                                )
                                .labelled_by(base_label.id);
                            if base_response.changed() {
                                changed = true;
                            }
                            if let Some(env) = &env_base {
                                ui.label(
                                    RichText::new(format!(
                                        "OPENAI_BASE_URL is set and overrides this: {env}"
                                    ))
                                    .size(11.0 * scale)
                                    .color(pal.text_muted),
                                );
                            }

                            ui.add_space(8.0);
                            ui.label(
                                RichText::new("Tools")
                                    .size(12.0 * scale)
                                    .color(pal.text_secondary),
                            );
                            if ui
                                .checkbox(&mut draft.web_search, "Web search (hosted)")
                                .changed()
                            {
                                changed = true;
                            }
                            if ui
                                .checkbox(&mut draft.image_generation, "Image generation")
                                .changed()
                            {
                                changed = true;
                            }
                            if ui
                                .checkbox(&mut draft.code_interpreter, "Hosted code tool")
                                .changed()
                            {
                                changed = true;
                                if draft.code_interpreter {
                                    draft.code_interpreter = false;
                                    code_confirm_requested = true;
                                }
                            }
                            let code_tool_label = ui.label(
                                RichText::new("Code tool")
                                    .size(11.0 * scale)
                                    .color(pal.text_secondary),
                            );
                            ComboBox::from_id_salt("hearth-settings-code-tool")
                            .selected_text(draft.code_tool.clone())
                            .width(160.0)
                            .show_ui(ui, |ui| {
                                for option in ["code_interpreter", "shell"] {
                                    if ui
                                        .selectable_label(draft.code_tool == option, option)
                                        .clicked()
                                    {
                                        draft.code_tool = option.to_string();
                                        changed = true;
                                    }
                                }
                            })
                            .response
                            .labelled_by(code_tool_label.id);
                            let vs_label = ui.label(
                                RichText::new("File search vector store ids (comma-separated)")
                                    .size(12.0 * scale)
                                    .color(pal.text_secondary),
                            );
                            let vs_response = ui
                                .add(
                                    TextEdit::singleline(&mut draft.file_search_vector_store_id)
                                        .id(Id::unique("hearth-vector-store-id"))
                                        .hint_text("vs_…")
                                        .desired_width(f32::INFINITY),
                                )
                                .labelled_by(vs_label.id);
                            if vs_response.changed() {
                                changed = true;
                            }
                            if widgets::secondary_button(
                                ui,
                                "Manage files & vector stores…",
                                &pal,
                            )
                            .clicked()
                            {
                                manage_library = true;
                            }

                            ui.add_space(8.0);
                            if ui
                                .checkbox(
                                    &mut draft.memory_enabled,
                                    "Use saved memories in chats",
                                )
                                .changed()
                            {
                                changed = true;
                            }
                            let instr_label = ui.label(
                                RichText::new("Global instructions")
                                    .size(12.0 * scale)
                                    .color(pal.text_secondary),
                            );
                            let instr_response = ui
                                .add(
                                    TextEdit::multiline(&mut draft.system_prompt)
                                        .id(Id::unique("hearth-system-prompt"))
                                        .hint_text("Custom instructions sent with new chats")
                                        .desired_rows(3)
                                        .desired_width(f32::INFINITY),
                                )
                                .labelled_by(instr_label.id);
                            if instr_response.changed() {
                                changed = true;
                            }

                        } else {
                            ui.add_space(8.0);
                            let stub_model_label = ui.label(
                                RichText::new("Stub model")
                                    .size(11.0 * scale)
                                    .color(pal.text_secondary),
                            );
                            ComboBox::from_id_salt("hearth-settings-model")
                            .selected_text(model_name(&draft.model_id))
                            .width(200.0)
                            .show_ui(ui, |ui| {
                                for profile in model_profiles() {
                                    if ui
                                        .selectable_label(
                                            profile.id == draft.model_id,
                                            profile.name,
                                        )
                                        .on_hover_text(profile.description)
                                        .clicked()
                                    {
                                        draft.model_id = profile.id.to_string();
                                        changed = true;
                                    }
                                }
                            })
                            .response
                            .labelled_by(stub_model_label.id);
                        }

                        ui.add_space(12.0);
                        ui.separator();
                        let status = if draft.provider == ProviderKind::OpenAi {
                            format!(
                                "OpenAI API · {}",
                                env_base.clone().unwrap_or_else(|| draft.base_url.clone())
                            )
                        } else {
                            "Offline stub · No network".to_string()
                        };
                        ui.label(
                            RichText::new(status)
                                .size(12.0 * scale)
                                .color(pal.text_secondary),
                        );
                        ui.label(
                            RichText::new(format!("Data folder: {data_dir}"))
                                .size(11.0 * scale)
                                .color(pal.text_muted),
                        );
                        for line in &desktop_status {
                            ui.label(
                                RichText::new(line)
                                    .size(10.5 * scale)
                                    .color(pal.text_muted),
                            );
                        }
                        }
                    });
                ui.add_space(12.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if widgets::primary_button(ui, "Done", &pal, true).clicked() {
                        close = true;
                    }
                });
            });
        self.settings_tab = tab;
        self.api_key_input = key_input;
        if code_confirm_requested {
            self.code_confirm = Some(CodeConfirmTarget::Settings);
        }
        if manage_library {
            self.settings_open = false;
            self.open_library();
        }

        if changed {
            match config::normalize_base_url(&draft.base_url) {
                Ok(url) => {
                    draft.base_url = url;
                    let _ = self.set_settings(draft);
                }
                Err(err) => self.report_error(format!("Invalid API base URL: {err}")),
            }
        }
        if save_key {
            let key = self.api_key_input.trim().to_string();
            if !key.is_empty() {
                match config::save_stored_key(&self.data_dir, Some(&key)) {
                    Ok(()) => {
                        self.api_key_input.clear();
                        self.set_toast("API key saved");
                        self.refresh_models();
                    }
                    Err(err) => self.report_error(format!("Could not save API key: {err}")),
                }
            }
        }
        if clear_key {
            match config::save_stored_key(&self.data_dir, None) {
                Ok(()) => {
                    self.models.clear();
                    self.models_note = Some("Saved API key cleared".into());
                    self.set_toast("Saved API key cleared");
                }
                Err(err) => self.report_error(format!("Could not clear API key: {err}")),
            }
        }
        if refresh_models {
            self.refresh_models();
        }
        if close {
            self.settings_open = false;
        }
    }

    fn voice_modal_ui(&mut self, ctx: &egui::Context) {
        let pal = self.palette;
        let scale = self.settings.font_scale;
        let modal_frame = Frame::new()
            .fill(pal.bg_elevated)
            .stroke(Stroke::new(1.0, pal.border))
            .corner_radius(16)
            .inner_margin(Margin::symmetric(22, 18));
        let model = self.settings.realtime_model.clone();
        let voice = self.settings.realtime_voice.clone();
        let (status, input_transcript, output_transcript, error, active, has_state) =
            match &self.realtime {
                Some(rt) => (
                    rt.status.clone(),
                    rt.input_transcript.clone(),
                    rt.output_transcript.clone(),
                    rt.error.clone(),
                    rt.handle.is_some(),
                    true,
                ),
                None => (
                    "Not connected".to_string(),
                    String::new(),
                    String::new(),
                    None,
                    false,
                    false,
                ),
            };
        let mut start = false;
        let mut interrupt = false;
        let mut end = false;
        let mut close = false;
        Modal::new(Id::unique("hearth-voice-modal"))
            .frame(modal_frame)
            .show(ctx, |ui| {
                ui.set_min_width(480.0);
                ui.label(
                    RichText::new("Voice mode")
                        .size(20.0 * scale)
                        .color(pal.text_primary),
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new(format!("Model: {model} · Voice: {voice}"))
                        .size(11.5 * scale)
                        .color(pal.text_muted),
                );
                ui.add_space(6.0);
                ui.label(
                    RichText::new(format!("Status: {status}"))
                        .size(12.5 * scale)
                        .color(if active { pal.accent } else { pal.text_secondary }),
                );
                if let Some(error) = &error {
                    ui.add_space(4.0);
                    ui.label(RichText::new(error).size(12.0 * scale).color(pal.danger));
                }
                if has_state
                    && (!input_transcript.trim().is_empty()
                        || !output_transcript.trim().is_empty())
                {
                    ui.add_space(8.0);
                    ScrollArea::vertical()
                        .id_salt("hearth-voice-transcript")
                        .max_height(220.0)
                        .show(ui, |ui| {
                            if !input_transcript.trim().is_empty() {
                                ui.label(
                                    RichText::new("You")
                                        .size(11.0 * scale)
                                        .color(pal.text_muted),
                                );
                                ui.label(
                                    RichText::new(input_transcript.trim())
                                        .size(12.5 * scale)
                                        .color(pal.text_primary),
                                );
                                ui.add_space(6.0);
                            }
                            if !output_transcript.trim().is_empty() {
                                ui.label(
                                    RichText::new("Hearth")
                                        .size(11.0 * scale)
                                        .color(pal.text_muted),
                                );
                                ui.label(
                                    RichText::new(output_transcript.trim())
                                        .size(12.5 * scale)
                                        .color(pal.text_primary),
                                );
                            }
                        });
                }
                ui.add_space(8.0);
                ui.label(
                    RichText::new(
                        "Uses your default microphone and speakers. Server VAD detects turns; Interrupt cancels the current reply.",
                    )
                    .size(11.0 * scale)
                    .color(pal.text_muted),
                );
                ui.add_space(12.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if active {
                        if widgets::primary_button(ui, "End session", &pal, true).clicked() {
                            end = true;
                        }
                        if widgets::secondary_button(ui, "Interrupt", &pal).clicked() {
                            interrupt = true;
                        }
                    } else if widgets::primary_button(ui, "Start voice session", &pal, true)
                        .clicked()
                    {
                        start = true;
                    }
                    if widgets::secondary_button(ui, "Close", &pal).clicked() {
                        close = true;
                    }
                });
            });
        if start {
            self.start_realtime_session();
        }
        if interrupt {
            self.interrupt_realtime();
        }
        if end {
            self.stop_realtime_session();
        }
        if close {
            self.stop_realtime_session();
            self.voice_modal_open = false;
        }
    }

    fn code_confirm_modal_ui(&mut self, ctx: &egui::Context) {
        let Some(target) = self.code_confirm else {
            return;
        };
        let pal = self.palette;
        let scale = self.settings.font_scale;
        let modal_frame = Frame::new()
            .fill(pal.bg_elevated)
            .stroke(Stroke::new(1.0, pal.border))
            .corner_radius(16)
            .inner_margin(Margin::symmetric(22, 18));
        let tool_name = if self.settings.code_tool.eq_ignore_ascii_case("shell") {
            "shell tool"
        } else {
            "code interpreter"
        };
        let mut confirm = false;
        let mut cancel = false;
        Modal::new(Id::unique("hearth-code-confirm-modal"))
            .frame(modal_frame)
            .show(ctx, |ui| {
                ui.set_min_width(460.0);
                ui.label(
                    RichText::new("Enable hosted code tool?")
                        .size(19.0 * scale)
                        .color(pal.text_primary),
                );
                ui.add_space(8.0);
                ui.label(
                    RichText::new(format!(
                        "The hosted {tool_name} runs on OpenAI infrastructure and can execute code or shell commands with access to the files included in this request."
                    ))
                    .size(12.5 * scale)
                    .color(pal.text_secondary),
                );
                ui.add_space(6.0);
                ui.label(
                    RichText::new(
                        "Hosted tools are opt-in. You can turn this off at any time from the composer or the Settings code-tool controls.",
                    )
                    .size(11.0 * scale)
                    .color(pal.text_muted),
                );
                ui.add_space(12.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if widgets::primary_button(ui, "Enable hosted code", &pal, true).clicked() {
                        confirm = true;
                    }
                    if widgets::secondary_button(ui, "Cancel", &pal).clicked() {
                        cancel = true;
                    }
                });
            });
        if confirm {
            match target {
                CodeConfirmTarget::Settings => {
                    let mut settings = self.settings.clone();
                    settings.code_interpreter = true;
                    let _ = self.set_settings(settings);
                }
                CodeConfirmTarget::Chat => {
                    self.set_live_options(None, None, None, Some(true));
                }
            }
        }
        if confirm || cancel {
            self.code_confirm = None;
        }
    }

    fn library_modal_ui(&mut self, ctx: &egui::Context) {
        let pal = self.palette;
        let scale = self.settings.font_scale;
        let modal_frame = Frame::new()
            .fill(pal.bg_elevated)
            .stroke(Stroke::new(1.0, pal.border))
            .corner_radius(16)
            .inner_margin(Margin::symmetric(22, 18));
        let files = self.library_files.clone();
        let stores = self.library_stores.clone();
        let status = self.library_status.clone();
        let action_enabled =
            self.api_key().is_some() && !self.library_loading && self.library_action_rx.is_none();
        let active_store = self.settings.file_search_vector_store_id.clone();
        let mut store_name = self.library_store_name.clone();
        let mut selected_file = self.library_selected_file.clone().unwrap_or_default();
        let mut close = false;
        let mut refresh = false;
        let mut upload = false;
        let mut create = false;
        let mut delete_file: Option<String> = None;
        let mut delete_store: Option<String> = None;
        let mut use_store: Option<String> = None;
        let mut clear_search = false;
        Modal::new(Id::unique("hearth-library-modal"))
            .frame(modal_frame)
            .show(ctx, |ui| {
                ui.set_min_width(580.0);
                ui.label(
                    RichText::new("Files & vector stores")
                        .size(20.0 * scale)
                        .color(pal.text_primary),
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new("Upload documents for file search, group them in vector stores, and choose the active store for chats.")
                        .size(11.5 * scale)
                        .color(pal.text_muted),
                );
                ui.add_space(6.0);
                if let Some(status) = &status {
                    ui.label(
                        RichText::new(status)
                            .size(11.5 * scale)
                            .color(pal.text_secondary),
                    );
                }
                ui.horizontal(|ui| {
                    if widgets::secondary_button(ui, "Refresh", &pal).clicked() {
                        refresh = true;
                    }
                    if widgets::primary_button(ui, "Upload file…", &pal, action_enabled)
                        .clicked()
                    {
                        upload = true;
                    }
                });
                ui.add_space(6.0);
                ScrollArea::vertical()
                    .id_salt("hearth-library-scroll")
                    .max_height(600.0)
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(format!("Files ({})", files.len()))
                                .size(12.0 * scale)
                                .color(pal.text_secondary),
                        );
                        if files.is_empty() {
                            ui.label(
                                RichText::new("No files uploaded yet.")
                                    .size(11.5 * scale)
                                    .color(pal.text_muted),
                            );
                        }
                        for file in &files {
                            Frame::new()
                                .fill(pal.bg_hover)
                                .corner_radius(8)
                                .inner_margin(Margin::symmetric(8, 5))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(&file.filename)
                                                .size(12.0 * scale)
                                                .color(pal.text_primary),
                                        );
                                        ui.label(
                                            RichText::new(format!(
                                                "{} · {}",
                                                file.id,
                                                attachments::format_size(file.bytes)
                                            ))
                                            .size(10.5 * scale)
                                            .color(pal.text_muted),
                                        );
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                if widgets::small_button(
                                                    ui,
                                                    "Delete file",
                                                    &pal,
                                                    action_enabled,
                                                )
                                                .clicked()
                                                {
                                                    delete_file = Some(file.id.clone());
                                                }
                                            },
                                        );
                                    });
                                });
                            ui.add_space(2.0);
                        }
                        ui.add_space(6.0);
                        ui.separator();
                        ui.label(
                            RichText::new(format!("Vector stores ({})", stores.len()))
                                .size(12.0 * scale)
                                .color(pal.text_secondary),
                        );
                        if stores.is_empty() {
                            ui.label(
                                RichText::new("No vector stores yet.")
                                    .size(11.5 * scale)
                                    .color(pal.text_muted),
                            );
                        }
                        for store in &stores {
                            Frame::new()
                                .fill(pal.bg_hover)
                                .corner_radius(8)
                                .inner_margin(Margin::symmetric(8, 5))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(&store.name)
                                                .size(12.0 * scale)
                                                .color(pal.text_primary),
                                        );
                                        ui.label(
                                            RichText::new(format!(
                                                "{} · {} files · {}",
                                                store.id, store.file_count, store.status
                                            ))
                                            .size(10.5 * scale)
                                            .color(pal.text_muted),
                                        );
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                if widgets::small_button(
                                                    ui,
                                                    "Delete store",
                                                    &pal,
                                                    action_enabled,
                                                )
                                                .clicked()
                                                {
                                                    delete_store = Some(store.id.clone());
                                                }
                                                if active_store == store.id {
                                                    widgets::chip(
                                                        ui,
                                                        "Active for file search",
                                                        &pal,
                                                    );
                                                } else if widgets::small_button(
                                                    ui,
                                                    "Use for file search",
                                                    &pal,
                                                    true,
                                                )
                                                .clicked()
                                                {
                                                    use_store = Some(store.id.clone());
                                                }
                                            },
                                        );
                                    });
                                });
                            ui.add_space(2.0);
                        }
                        if !active_store.is_empty()
                            && widgets::small_button(ui, "Clear file search", &pal, true).clicked()
                        {
                            clear_search = true;
                        }
                        ui.add_space(8.0);
                        ui.separator();
                        ui.label(
                            RichText::new("Create vector store")
                                .size(12.0 * scale)
                                .color(pal.text_secondary),
                        );
                        let name_label = ui.label(
                            RichText::new("Store name")
                                .size(11.0 * scale)
                                .color(pal.text_secondary),
                        );
                        let name_response = ui
                            .add(
                                TextEdit::singleline(&mut store_name)
                                    .id(Id::unique("hearth-store-name"))
                                    .hint_text("Research notes")
                                    .desired_width(f32::INFINITY),
                            )
                            .labelled_by(name_label.id);
                        let _ = name_response;
                        let include_label = ui.label(
                            RichText::new("Include file (optional)")
                                .size(11.0 * scale)
                                .color(pal.text_secondary),
                        );
                        let selected_text = files
                            .iter()
                            .find(|file| file.id == selected_file)
                            .map(|file| file.filename.clone())
                            .unwrap_or_else(|| "No file".to_string());
                        ComboBox::from_id_salt("hearth-store-file")
                            .selected_text(selected_text)
                            .width(260.0)
                            .show_ui(ui, |ui| {
                                if ui
                                    .selectable_label(selected_file.is_empty(), "No file")
                                    .clicked()
                                {
                                    selected_file.clear();
                                }
                                for file in &files {
                                    if ui
                                        .selectable_label(
                                            selected_file == file.id,
                                            &file.filename,
                                        )
                                        .clicked()
                                    {
                                        selected_file = file.id.clone();
                                    }
                                }
                            })
                            .response
                            .labelled_by(include_label.id);
                        if widgets::primary_button(ui, "Create store", &pal, action_enabled)
                            .clicked()
                        {
                            create = true;
                        }
                    });
                ui.add_space(10.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if widgets::secondary_button(ui, "Close", &pal).clicked() {
                        close = true;
                    }
                });
            });
        self.library_store_name = store_name;
        self.library_selected_file = if selected_file.is_empty() {
            None
        } else {
            Some(selected_file)
        };
        if refresh {
            self.refresh_library();
        }
        if upload {
            self.library_pick_upload();
        }
        if let Some(id) = delete_file {
            self.delete_library_file(&id);
        }
        if let Some(id) = delete_store {
            self.delete_library_store(&id);
        }
        if let Some(id) = use_store {
            self.set_file_search_store(Some(&id));
        }
        if clear_search {
            self.set_file_search_store(None);
        }
        if create {
            self.create_library_store();
        }
        if close {
            self.library_open = false;
        }
    }

    fn jobs_modal_ui(&mut self, ctx: &egui::Context) {
        let pal = self.palette;
        let scale = self.settings.font_scale;
        let modal_frame = Frame::new()
            .fill(pal.bg_elevated)
            .stroke(Stroke::new(1.0, pal.border))
            .corner_radius(16)
            .inner_margin(Margin::symmetric(22, 18));
        let jobs = self.jobs.clone();
        let active = self.jobs_active();
        let start_pending = self.job_start_rx.is_some();
        let cancel_pending = self.job_cancel_rx.is_some();
        let mut prompt = self.job_prompt.clone();
        let mut close = false;
        let mut start = false;
        let mut cancel_job: Option<String> = None;
        let mut delete_job: Option<String> = None;
        let mut copy_result: Option<String> = None;
        Modal::new(Id::unique("hearth-jobs-modal"))
            .frame(modal_frame)
            .show(ctx, |ui| {
                ui.set_min_width(580.0);
                ui.label(
                    RichText::new("Background jobs")
                        .size(20.0 * scale)
                        .color(pal.text_primary),
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new("Deep research and agent runs execute with background: true, persist locally, and can be polled or cancelled.")
                        .size(11.5 * scale)
                        .color(pal.text_muted),
                );
                ui.add_space(6.0);
                let prompt_label = ui.label(
                    RichText::new("Background prompt")
                        .size(11.5 * scale)
                        .color(pal.text_secondary),
                );
                ui.add(
                    TextEdit::multiline(&mut prompt)
                        .id(Id::unique("hearth-job-prompt"))
                        .hint_text("Research this topic and prepare a detailed brief…")
                        .desired_rows(3)
                        .desired_width(f32::INFINITY),
                )
                .labelled_by(prompt_label.id);
                ui.horizontal(|ui| {
                    if widgets::primary_button(ui, "Start background job", &pal, !start_pending)
                        .clicked()
                    {
                        start = true;
                    }
                    if active {
                        ui.label(
                            RichText::new("Job active in background…")
                                .size(11.0 * scale)
                                .color(pal.accent),
                        );
                    }
                });
                ui.add_space(6.0);
                ScrollArea::vertical()
                    .id_salt("hearth-jobs-scroll")
                    .max_height(400.0)
                    .show(ui, |ui| {
                        if jobs.is_empty() {
                            ui.label(
                                RichText::new("No background jobs yet.")
                                    .size(11.5 * scale)
                                    .color(pal.text_muted),
                            );
                        }
                        for job in &jobs {
                            Frame::new()
                                .fill(pal.bg_hover)
                                .stroke(Stroke::new(1.0, pal.border))
                                .corner_radius(10)
                                .inner_margin(Margin::symmetric(10, 8))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(&job.title)
                                            .size(12.5 * scale)
                                            .color(pal.text_primary),
                                    );
                                    ui.label(
                                        RichText::new(format!(
                                            "{} · {} · {}",
                                            job.model,
                                            job.status,
                                            format_date(job.created_at)
                                        ))
                                        .size(10.5 * scale)
                                        .color(pal.text_muted),
                                    );
                                    if let Some(response_id) = &job.response_id {
                                        ui.label(
                                            RichText::new(format!("Response id: {response_id}"))
                                                .size(10.0 * scale)
                                                .color(pal.text_muted),
                                        );
                                    }
                                    if let Some(error) = &job.error {
                                        ui.label(
                                            RichText::new(error)
                                                .size(11.0 * scale)
                                                .color(pal.danger),
                                        );
                                    }
                                    if !job.result_text.trim().is_empty() {
                                        egui::CollapsingHeader::new(
                                            RichText::new("Result")
                                                .size(11.5 * scale)
                                                .color(pal.accent),
                                        )
                                        .id_salt(("hearth-job-result", job.id.as_str()))
                                        .default_open(true)
                                        .show(ui, |ui| {
                                            ScrollArea::vertical()
                                                .id_salt((
                                                    "hearth-job-result-scroll",
                                                    job.id.as_str(),
                                                ))
                                                .max_height(170.0)
                                                .show(ui, |ui| {
                                                    ui.label(
                                                        RichText::new(
                                                            job.result_text.trim(),
                                                        )
                                                        .size(12.0 * scale)
                                                        .color(pal.text_primary),
                                                    );
                                                });
                                        });
                                    }
                                    ui.horizontal(|ui| {
                                        if matches!(job.status.as_str(), "queued" | "in_progress")
                                            && job.response_id.is_some()
                                            && !cancel_pending
                                            && widgets::small_button(
                                                ui,
                                                "Cancel job",
                                                &pal,
                                                true,
                                            )
                                            .clicked()
                                        {
                                            cancel_job = Some(job.id.clone());
                                        }
                                        if !job.result_text.trim().is_empty()
                                            && widgets::small_button(
                                                ui,
                                                "Copy result",
                                                &pal,
                                                true,
                                            )
                                            .clicked()
                                        {
                                            copy_result = Some(job.result_text.clone());
                                        }
                                        if widgets::small_button(ui, "Delete job", &pal, true)
                                            .clicked()
                                        {
                                            delete_job = Some(job.id.clone());
                                        }
                                    });
                                });
                            ui.add_space(4.0);
                        }
                    });
                ui.add_space(10.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if widgets::secondary_button(ui, "Close", &pal).clicked() {
                        close = true;
                    }
                });
            });
        self.job_prompt = prompt;
        if start {
            self.start_background_job();
        }
        if let Some(id) = cancel_job {
            self.cancel_background_job(&id);
        }
        if let Some(id) = delete_job {
            self.delete_background_job(&id);
        }
        if let Some(text) = copy_result {
            ctx.copy_text(text);
            self.set_toast("Copied result to clipboard");
        }
        if close {
            self.jobs_open = false;
        }
    }

    fn mcp_modal_ui(&mut self, ctx: &egui::Context) {
        let pal = self.palette;
        let scale = self.settings.font_scale;
        let modal_frame = Frame::new()
            .fill(pal.bg_elevated)
            .stroke(Stroke::new(1.0, pal.border))
            .corner_radius(16)
            .inner_margin(Margin::symmetric(22, 18));
        let servers = self.mcp_servers.clone();
        let tokens = config::load_mcp_authorizations(&self.data_dir);
        let mut editing = self.mcp_editing_id.clone();
        let mut label = self.mcp_label.clone();
        let mut url = self.mcp_url.clone();
        let mut approval = self.mcp_approval.clone();
        let mut auth_input = self.mcp_auth_input.clone();
        let note = self.mcp_note.clone();
        let mut close = false;
        let mut save = false;
        let mut new_form = false;
        let mut clear_auth = false;
        let mut edit_server: Option<String> = None;
        let mut delete_server: Option<String> = None;
        Modal::new(Id::unique("hearth-mcp-modal"))
            .frame(modal_frame)
            .show(ctx, |ui| {
                ui.set_min_width(680.0);
                ui.label(
                    RichText::new("MCP connectors")
                        .size(20.0 * scale)
                        .color(pal.text_primary),
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new("Connect remote MCP servers through the Responses mcp tool. Authorization headers are stored in secrets.json (0600) and never shown in logs.")
                        .size(11.5 * scale)
                        .color(pal.text_muted),
                );
                ui.add_space(6.0);
                ScrollArea::vertical()
                    .id_salt("hearth-mcp-scroll")
                    .max_height(480.0)
                    .show(ui, |ui| {
                        if servers.is_empty() {
                            ui.label(
                                RichText::new("No MCP servers configured.")
                                    .size(11.5 * scale)
                                    .color(pal.text_muted),
                            );
                        }
                        for server in &servers {
                            Frame::new()
                                .fill(pal.bg_hover)
                                .stroke(Stroke::new(1.0, pal.border))
                                .corner_radius(8)
                                .inner_margin(Margin::symmetric(8, 5))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(&server.label)
                                                .size(12.0 * scale)
                                                .color(pal.text_primary),
                                        );
                                        ui.label(
                                            RichText::new(&server.url)
                                                .size(10.5 * scale)
                                                .color(pal.text_muted),
                                        );
                                        widgets::chip(
                                            ui,
                                            if server.require_approval == "always" {
                                                "Always ask"
                                            } else {
                                                "Never ask"
                                            },
                                            &pal,
                                        );
                                        if tokens.contains_key(&server.id) {
                                            widgets::chip(ui, "Authorization saved", &pal);
                                        }
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                if widgets::small_button(
                                                    ui,
                                                    "Delete server",
                                                    &pal,
                                                    true,
                                                )
                                                .clicked()
                                                {
                                                    delete_server = Some(server.id.clone());
                                                }
                                                if widgets::small_button(
                                                    ui,
                                                    "Edit server",
                                                    &pal,
                                                    true,
                                                )
                                                .clicked()
                                                {
                                                    edit_server = Some(server.id.clone());
                                                }
                                            },
                                        );
                                    });
                                });
                            ui.add_space(2.0);
                        }
                        ui.add_space(6.0);
                        ui.separator();
                        ui.label(
                            RichText::new(if editing.is_some() {
                                "Edit MCP server"
                            } else {
                                "Add MCP server"
                            })
                            .size(12.0 * scale)
                            .color(pal.text_secondary),
                        );
                        let label_field = ui.label(
                            RichText::new("Server label")
                                .size(11.0 * scale)
                                .color(pal.text_secondary),
                        );
                        let label_response = ui
                            .add(
                                TextEdit::singleline(&mut label)
                                    .id(Id::unique("hearth-mcp-label"))
                                    .hint_text("Docs")
                                    .desired_width(f32::INFINITY),
                            )
                            .labelled_by(label_field.id);
                        let _ = label_response;
                        let url_field = ui.label(
                            RichText::new("Server URL")
                                .size(11.0 * scale)
                                .color(pal.text_secondary),
                        );
                        let url_response = ui
                            .add(
                                TextEdit::singleline(&mut url)
                                    .id(Id::unique("hearth-mcp-url"))
                                    .hint_text("https://mcp.example.com/mcp")
                                    .desired_width(f32::INFINITY),
                            )
                            .labelled_by(url_field.id);
                        let _ = url_response;
                        ui.label(
                            RichText::new("Approval policy")
                                .size(11.0 * scale)
                                .color(pal.text_secondary),
                        );
                        let approval_label = ui.label(
                            RichText::new(if approval == "always" {
                                "Always ask (per-call approval)"
                            } else {
                                "Never ask"
                            })
                            .size(12.0 * scale)
                            .color(pal.text_secondary),
                        );
                        ComboBox::from_id_salt("hearth-mcp-approval")
                            .selected_text(if approval == "always" {
                                "Always ask (per-call approval)"
                            } else {
                                "Never ask"
                            })
                            .width(240.0)
                            .show_ui(ui, |ui| {
                                if ui
                                    .selectable_label(approval == "never", "Never ask")
                                    .clicked()
                                {
                                    approval = "never".into();
                                }
                                if ui
                                    .selectable_label(
                                        approval == "always",
                                        "Always ask (per-call approval)",
                                    )
                                    .clicked()
                                {
                                    approval = "always".into();
                                }
                            })
                            .response
                            .labelled_by(approval_label.id);
                        let auth_field = ui.label(
                            RichText::new("Authorization header (optional)")
                                .size(11.0 * scale)
                                .color(pal.text_secondary),
                        );
                        let auth_response = ui
                            .add(
                                TextEdit::singleline(&mut auth_input)
                                    .id(Id::unique("hearth-mcp-auth"))
                                    .password(true)
                                    .hint_text("Bearer …")
                                    .desired_width(f32::INFINITY),
                            )
                            .labelled_by(auth_field.id);
                        let _ = auth_response;
                        if let Some(id) = &editing
                            && tokens.contains_key(id)
                            && widgets::small_button(
                                ui,
                                "Clear saved authorization",
                                &pal,
                                true,
                            )
                            .clicked()
                        {
                            clear_auth = true;
                        }
                        if let Some(note) = &note {
                            ui.label(
                                RichText::new(note)
                                    .size(11.0 * scale)
                                    .color(pal.text_secondary),
                            );
                        }
                        ui.horizontal(|ui| {
                            if widgets::primary_button(ui, "Save server", &pal, true).clicked() {
                                save = true;
                            }
                            if widgets::secondary_button(ui, "New server", &pal).clicked() {
                                new_form = true;
                            }
                        });
                    });
                ui.add_space(10.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if widgets::secondary_button(ui, "Close", &pal).clicked() {
                        close = true;
                    }
                });
            });
        if let Some(id) = edit_server {
            self.edit_mcp_server(&id);
        } else {
            self.mcp_editing_id = editing.clone();
            self.mcp_label = label;
            self.mcp_url = url;
            self.mcp_approval = approval;
            self.mcp_auth_input = auth_input;
            self.mcp_note = note;
            if new_form {
                self.reset_mcp_form();
            }
            if clear_auth {
                self.clear_mcp_authorization();
            }
            if save {
                self.save_mcp_server();
            }
        }
        if let Some(id) = delete_server {
            self.delete_mcp_server(&id);
        }
        if close {
            self.mcp_open = false;
        }
        let _ = &mut editing;
    }

    fn temp_leave_modal_ui(&mut self, ctx: &egui::Context) {
        let Some(action) = self.temp_leave_confirm.clone() else {
            return;
        };
        let pal = self.palette;
        let scale = self.settings.font_scale;
        let modal_frame = Frame::new()
            .fill(pal.bg_elevated)
            .stroke(Stroke::new(1.0, pal.border))
            .corner_radius(16)
            .inner_margin(Margin::symmetric(22, 18));
        let mut discard = false;
        let mut stay = false;
        Modal::new(Id::unique("hearth-temp-leave-modal"))
            .frame(modal_frame)
            .show(ctx, |ui| {
                ui.set_min_width(440.0);
                ui.label(
                    RichText::new("Discard temporary chat?")
                        .size(20.0 * scale)
                        .color(pal.text_primary),
                );
                ui.add_space(6.0);
                ui.label(
                    RichText::new(
                        "This temporary chat is never saved to history. Leaving now permanently deletes its messages and attachments.",
                    )
                    .size(12.5 * scale)
                    .color(pal.text_secondary),
                );
                ui.add_space(12.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if widgets::primary_button(ui, "Discard", &pal, true).clicked() {
                        discard = true;
                    }
                    if widgets::secondary_button(ui, "Stay", &pal).clicked() {
                        stay = true;
                    }
                });
            });
        if discard {
            self.discard_temporary_and(action);
        } else if stay {
            self.temp_leave_confirm = None;
        }
    }

    fn chat_instructions_modal_ui(&mut self, ctx: &egui::Context) {
        if !self.chat_instructions_open {
            return;
        }
        let pal = self.palette;
        let scale = self.settings.font_scale;
        let modal_frame = Frame::new()
            .fill(pal.bg_elevated)
            .stroke(Stroke::new(1.0, pal.border))
            .corner_radius(16)
            .inner_margin(Margin::symmetric(22, 18));
        let mut text = self.chat_instructions_text.clone();
        let mut save = false;
        let mut close = false;
        Modal::new(Id::unique("hearth-chat-instructions-modal"))
            .frame(modal_frame)
            .show(ctx, |ui| {
                ui.set_min_width(540.0);
                ui.label(
                    RichText::new("Chat instructions")
                        .size(20.0 * scale)
                        .color(pal.text_primary),
                );
                ui.add_space(6.0);
                ui.label(
                    RichText::new(
                        "Instructions for this chat override global instructions. Leave blank to use the global default.",
                    )
                    .size(12.0 * scale)
                    .color(pal.text_secondary),
                );
                ui.add_space(8.0);
                let field_label = ui.label(
                    RichText::new("Instructions for this chat")
                        .size(11.5 * scale)
                        .color(pal.text_secondary),
                );
                ui.add(
                    TextEdit::multiline(&mut text)
                        .id(Id::unique("hearth-chat-instructions"))
                        .hint_text("e.g. Reply like a patient tutor and cite sources")
                        .desired_rows(5)
                        .desired_width(f32::INFINITY),
                )
                .labelled_by(field_label.id);
                ui.add_space(12.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if widgets::primary_button(ui, "Save instructions", &pal, true).clicked() {
                        save = true;
                    }
                    if widgets::secondary_button(ui, "Cancel", &pal).clicked() {
                        close = true;
                    }
                });
            });
        self.chat_instructions_text = text;
        if save {
            self.save_chat_instructions();
        } else if close {
            self.chat_instructions_open = false;
        }
    }

    fn memory_modal_ui(&mut self, ctx: &egui::Context) {
        let pal = self.palette;
        let scale = self.settings.font_scale;
        let modal_frame = Frame::new()
            .fill(pal.bg_elevated)
            .stroke(Stroke::new(1.0, pal.border))
            .corner_radius(16)
            .inner_margin(Margin::symmetric(22, 18));
        let memories = self.memories.clone();
        let editing_id = self.memory_editing_id.clone();
        let mut edit_text = self.memory_edit_text.clone();
        let mut input = self.memory_input.clone();
        let mut memory_enabled = self.settings.memory_enabled;
        let mut close = false;
        let mut add = false;
        let mut edit_click: Option<String> = None;
        let mut cancel_edit = false;
        let mut save_edit: Option<(String, String, bool)> = None;
        let mut toggle: Option<(String, bool)> = None;
        let mut delete_click: Option<String> = None;
        Modal::new(Id::unique("hearth-memory-modal"))
            .frame(modal_frame)
            .show(ctx, |ui| {
                ui.set_min_width(600.0);
                ui.label(
                    RichText::new("Memory")
                        .size(20.0 * scale)
                        .color(pal.text_primary),
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new(
                        "Saved memories are injected into new replies when Memory is on. They stay on this device and can be toggled or deleted at any time.",
                    )
                    .size(11.5 * scale)
                    .color(pal.text_muted),
                );
                ui.add_space(6.0);
                ui.checkbox(&mut memory_enabled, "Use saved memories in chats");
                ui.add_space(6.0);
                ScrollArea::vertical()
                    .id_salt("hearth-memory-scroll")
                    .max_height(300.0)
                    .show(ui, |ui| {
                        if memories.is_empty() {
                            ui.label(
                                RichText::new("No memories yet.")
                                    .size(12.0 * scale)
                                    .color(pal.text_muted),
                            );
                        }
                        for memory in &memories {
                            Frame::new()
                                .fill(pal.bg_hover)
                                .corner_radius(8)
                                .inner_margin(Margin::symmetric(8, 5))
                                .show(ui, |ui| {
                                    let editing =
                                        editing_id.as_deref() == Some(memory.id.as_str());
                                    ui.horizontal(|ui| {
                                        let mut checked = memory.enabled;
                                        if ui.checkbox(&mut checked, "Enabled").changed() {
                                            toggle = Some((memory.id.clone(), checked));
                                        }
                                        if editing {
                                            let edit_label = ui.label(
                                                RichText::new("Edit memory")
                                                    .size(10.5 * scale)
                                                    .color(pal.text_secondary),
                                            );
                                            ui.add(
                                                TextEdit::multiline(&mut edit_text)
                                                    .id(Id::unique((
                                                        "hearth-memory-edit",
                                                        memory.id.as_str(),
                                                    )))
                                                    .desired_rows(2)
                                                    .desired_width(320.0),
                                            )
                                            .labelled_by(edit_label.id);
                                        } else {
                                            ui.label(
                                                RichText::new(&memory.content)
                                                    .size(12.0 * scale)
                                                    .color(pal.text_primary),
                                            );
                                        }
                                        ui.with_layout(
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                if editing {
                                                    if widgets::small_button(
                                                        ui,
                                                        "Save memory",
                                                        &pal,
                                                        true,
                                                    )
                                                    .clicked()
                                                    {
                                                        save_edit = Some((
                                                            memory.id.clone(),
                                                            edit_text.clone(),
                                                            memory.enabled,
                                                        ));
                                                    }
                                                    if widgets::small_button(
                                                        ui, "Cancel", &pal, true,
                                                    )
                                                    .clicked()
                                                    {
                                                        cancel_edit = true;
                                                    }
                                                } else {
                                                    if widgets::small_button(
                                                        ui,
                                                        "Delete memory",
                                                        &pal,
                                                        true,
                                                    )
                                                    .clicked()
                                                    {
                                                        delete_click =
                                                            Some(memory.id.clone());
                                                    }
                                                    if widgets::small_button(
                                                        ui, "Edit memory", &pal, true,
                                                    )
                                                    .clicked()
                                                    {
                                                        edit_click = Some(memory.id.clone());
                                                    }
                                                }
                                            },
                                        );
                                    });
                                });
                            ui.add_space(2.0);
                        }
                    });
                ui.add_space(6.0);
                ui.separator();
                ui.label(
                    RichText::new("Add memory")
                        .size(12.0 * scale)
                        .color(pal.text_secondary),
                );
                let input_label = ui.label(
                    RichText::new("New memory")
                        .size(11.0 * scale)
                        .color(pal.text_secondary),
                );
                ui.add(
                    TextEdit::multiline(&mut input)
                        .id(Id::unique("hearth-memory-input"))
                        .hint_text("e.g. Remember that I prefer concise answers…")
                        .desired_rows(2)
                        .desired_width(f32::INFINITY),
                )
                .labelled_by(input_label.id);
                ui.add_space(6.0);
                if widgets::primary_button(ui, "Add memory", &pal, true).clicked() {
                    add = true;
                }
                ui.add_space(8.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if widgets::secondary_button(ui, "Close", &pal).clicked() {
                        close = true;
                    }
                });
            });
        self.memory_input = input;
        self.memory_edit_text = edit_text;
        if memory_enabled != self.settings.memory_enabled {
            self.set_memory_enabled(memory_enabled);
        }
        if let Some(id) = edit_click
            && let Some(memory) = memories.iter().find(|memory| memory.id == id)
        {
            self.memory_editing_id = Some(id);
            self.memory_edit_text = memory.content.clone();
        }
        if cancel_edit {
            self.memory_editing_id = None;
            self.memory_edit_text.clear();
        }
        if let Some((id, content, enabled)) = save_edit {
            self.update_memory(&id, &content, enabled);
        }
        if let Some((id, enabled)) = toggle
            && let Some(memory) = memories.iter().find(|memory| memory.id == id)
        {
            self.update_memory(&id, &memory.content, enabled);
        }
        if let Some(id) = delete_click {
            self.delete_memory(&id);
        }
        if add {
            let content = self.memory_input.clone();
            self.add_memory(&content);
        }
        if close {
            self.memory_open = false;
        }
    }

    fn assistants_modal_ui(&mut self, ctx: &egui::Context) {
        let pal = self.palette;
        let scale = self.settings.font_scale;
        let modal_frame = Frame::new()
            .fill(pal.bg_elevated)
            .stroke(Stroke::new(1.0, pal.border))
            .corner_radius(16)
            .inner_margin(Margin::symmetric(22, 18));
        let assistants = self.assistants.clone();
        let editing = self.assistant_editing_id.clone();
        let note = self.assistant_note.clone();
        let mut name = self.assistant_name.clone();
        let mut description = self.assistant_description.clone();
        let mut instructions = self.assistant_instructions.clone();
        let mut model_id = self.assistant_model_id.clone();
        let mut reasoning = self.assistant_reasoning.clone();
        let mut web_search = self.assistant_web_search;
        let mut image_generation = self.assistant_image_generation;
        let mut code_interpreter = self.assistant_code_interpreter;
        let mut code_tool = self.assistant_code_tool.clone();
        let mut vector_store_id = self.assistant_vector_store_id.clone();
        let mut close = false;
        let mut save = false;
        let mut new_form = false;
        let mut import = false;
        let mut use_id: Option<String> = None;
        let mut edit_id: Option<String> = None;
        let mut duplicate_id: Option<String> = None;
        let mut export_id: Option<String> = None;
        let mut delete_id: Option<String> = None;
        Modal::new(Id::unique("hearth-assistants-modal"))
            .frame(modal_frame)
            .show(ctx, |ui| {
                ui.set_min_width(660.0);
                ui.label(
                    RichText::new("Assistants")
                        .size(20.0 * scale)
                        .color(pal.text_primary),
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new(
                        "Local assistant presets bundle instructions, model defaults, tools, and a vector store. Use one to configure a chat or the defaults for the next chat.",
                    )
                    .size(11.5 * scale)
                    .color(pal.text_muted),
                );
                ui.add_space(6.0);
                ScrollArea::vertical()
                    .id_salt("hearth-assistants-scroll")
                    .max_height(540.0)
                    .show(ui, |ui| {
                        if assistants.is_empty() {
                            ui.label(
                                RichText::new("No assistants yet.")
                                    .size(12.0 * scale)
                                    .color(pal.text_muted),
                            );
                        }
                        for assistant in &assistants {
                            Frame::new()
                                .fill(pal.bg_hover)
                                .stroke(Stroke::new(1.0, pal.border))
                                .corner_radius(8)
                                .inner_margin(Margin::symmetric(8, 6))
                                .show(ui, |ui| {
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label(
                                            RichText::new(&assistant.name)
                                                .size(12.5 * scale)
                                                .color(pal.text_primary),
                                        );
                                        if !assistant.description.is_empty() {
                                            ui.label(
                                                RichText::new(&assistant.description)
                                                    .size(10.5 * scale)
                                                    .color(pal.text_muted),
                                            );
                                        }
                                    });
                                    ui.horizontal_wrapped(|ui| {
                                        if widgets::small_button(
                                            ui,
                                            "Use assistant",
                                            &pal,
                                            true,
                                        )
                                        .clicked()
                                        {
                                            use_id = Some(assistant.id.clone());
                                        }
                                        if widgets::small_button(
                                            ui,
                                            "Edit assistant",
                                            &pal,
                                            true,
                                        )
                                        .clicked()
                                        {
                                            edit_id = Some(assistant.id.clone());
                                        }
                                        if widgets::small_button(
                                            ui,
                                            "Duplicate assistant",
                                            &pal,
                                            true,
                                        )
                                        .clicked()
                                        {
                                            duplicate_id = Some(assistant.id.clone());
                                        }
                                        if widgets::small_button(
                                            ui,
                                            "Export assistant",
                                            &pal,
                                            true,
                                        )
                                        .clicked()
                                        {
                                            export_id = Some(assistant.id.clone());
                                        }
                                        if widgets::small_button(
                                            ui,
                                            "Delete assistant",
                                            &pal,
                                            true,
                                        )
                                        .clicked()
                                        {
                                            delete_id = Some(assistant.id.clone());
                                        }
                                    });
                                });
                            ui.add_space(3.0);
                        }
                        ui.add_space(4.0);
                        ui.separator();
                        ui.label(
                            RichText::new(if editing.is_some() {
                                "Edit assistant"
                            } else {
                                "New assistant"
                            })
                            .size(12.0 * scale)
                            .color(pal.text_secondary),
                        );
                        let name_label = ui.label(
                            RichText::new("Assistant name")
                                .size(11.0 * scale)
                                .color(pal.text_secondary),
                        );
                        ui.add(
                            TextEdit::singleline(&mut name)
                                .id(Id::unique("hearth-assistant-name"))
                                .hint_text("Research helper")
                                .desired_width(f32::INFINITY),
                        )
                        .labelled_by(name_label.id);
                        let desc_label = ui.label(
                            RichText::new("Assistant description")
                                .size(11.0 * scale)
                                .color(pal.text_secondary),
                        );
                        ui.add(
                            TextEdit::singleline(&mut description)
                                .id(Id::unique("hearth-assistant-description"))
                                .hint_text("What this assistant is for")
                                .desired_width(f32::INFINITY),
                        )
                        .labelled_by(desc_label.id);
                        let instr_label = ui.label(
                            RichText::new("Assistant instructions")
                                .size(11.0 * scale)
                                .color(pal.text_secondary),
                        );
                        ui.add(
                            TextEdit::multiline(&mut instructions)
                                .id(Id::unique("hearth-assistant-instructions"))
                                .hint_text("You are a careful research assistant…")
                                .desired_rows(2)
                                .desired_width(f32::INFINITY),
                        )
                        .labelled_by(instr_label.id);
                        ui.horizontal(|ui| {
                            let model_label = ui.label(
                                RichText::new("Assistant model")
                                    .size(11.0 * scale)
                                    .color(pal.text_secondary),
                            );
                            ui.add(
                                TextEdit::singleline(&mut model_id)
                                    .id(Id::unique("hearth-assistant-model"))
                                    .hint_text("Current model")
                                    .desired_width(250.0),
                            )
                            .labelled_by(model_label.id);
                            let reasoning_lbl = ui.label(
                                RichText::new("Assistant reasoning")
                                    .size(11.0 * scale)
                                    .color(pal.text_secondary),
                            );
                            ComboBox::from_id_salt("hearth-assistant-reasoning")
                                .selected_text(reasoning_label(&reasoning))
                                .width(110.0)
                                .show_ui(ui, |ui| {
                                    for (value, label) in REASONING_CHOICES {
                                        if ui
                                            .selectable_label(reasoning == value, label)
                                            .clicked()
                                        {
                                            reasoning = value.to_string();
                                        }
                                    }
                                })
                                .response
                                .labelled_by(reasoning_lbl.id);
                        });
                        ui.horizontal(|ui| {
                            ui.checkbox(&mut web_search, "Web search");
                            ui.checkbox(&mut image_generation, "Image generation");
                            ui.checkbox(&mut code_interpreter, "Hosted code");
                        });
                        ui.horizontal(|ui| {
                            let code_tool_label = ui.label(
                                RichText::new("Code tool")
                                    .size(11.0 * scale)
                                    .color(pal.text_secondary),
                            );
                            ComboBox::from_id_salt("hearth-assistant-code-tool")
                                .selected_text(code_tool.clone())
                                .width(150.0)
                                .show_ui(ui, |ui| {
                                    for option in ["code_interpreter", "shell"] {
                                        if ui
                                            .selectable_label(code_tool == option, option)
                                            .clicked()
                                        {
                                            code_tool = option.to_string();
                                        }
                                    }
                                })
                                .response
                                .labelled_by(code_tool_label.id);
                            let vs_label = ui.label(
                                RichText::new("Vector store id")
                                    .size(11.0 * scale)
                                    .color(pal.text_secondary),
                            );
                            ui.add(
                                TextEdit::singleline(&mut vector_store_id)
                                    .id(Id::unique("hearth-assistant-vector-store"))
                                    .hint_text("vs_…")
                                    .desired_width(190.0),
                            )
                            .labelled_by(vs_label.id);
                        });
                        if let Some(note) = &note {
                            ui.label(
                                RichText::new(note)
                                    .size(11.0 * scale)
                                    .color(pal.text_secondary),
                            );
                        }
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            if widgets::primary_button(ui, "Save assistant", &pal, true).clicked()
                            {
                                save = true;
                            }
                            if widgets::secondary_button(ui, "New assistant", &pal).clicked() {
                                new_form = true;
                            }
                            if widgets::secondary_button(ui, "Import assistant…", &pal).clicked()
                            {
                                import = true;
                            }
                        });
                    });
                ui.add_space(8.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if widgets::secondary_button(ui, "Close", &pal).clicked() {
                        close = true;
                    }
                });
            });
        self.assistant_name = name;
        self.assistant_description = description;
        self.assistant_instructions = instructions;
        self.assistant_model_id = model_id;
        self.assistant_reasoning = reasoning;
        self.assistant_web_search = web_search;
        self.assistant_image_generation = image_generation;
        self.assistant_code_interpreter = code_interpreter;
        self.assistant_code_tool = code_tool;
        self.assistant_vector_store_id = vector_store_id;
        if new_form {
            self.reset_assistant_form();
        }
        if let Some(id) = edit_id {
            self.edit_assistant(&id);
        }
        if let Some(id) = duplicate_id {
            self.duplicate_assistant(&id);
        }
        if let Some(id) = export_id
            && let Err(err) = self.export_assistant(&id)
        {
            self.report_error(err);
        }
        if let Some(id) = delete_id {
            self.delete_assistant(&id);
        }
        if import {
            self.import_assistant_dialog();
        }
        if save {
            self.save_assistant();
        }
        if let Some(id) = use_id {
            self.apply_assistant(&id);
        }
        if close {
            self.assistants_open = false;
        }
    }

    fn canvas_panel_ui(&mut self, ui: &mut Ui) {
        let pal = self.palette;
        let scale = self.settings.font_scale;
        let documents = self.documents.clone();
        let editing_id = self.canvas_editing_id.clone();
        let status = self.canvas_status.clone();
        let mut title = self.canvas_title.clone();
        let mut language = self.canvas_language.clone();
        let mut content = self.canvas_content.clone();
        let mut close = false;
        let mut new_doc = false;
        let mut select_doc: Option<String> = None;
        let mut save = false;
        let mut copy = false;
        let mut export = false;
        let mut delete_doc = false;
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Canvas")
                    .size(17.0 * scale)
                    .color(pal.text_primary),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if widgets::small_button(ui, "Close canvas", &pal, true).clicked() {
                    close = true;
                }
            });
        });
        ui.label(
            RichText::new("Draft Markdown or code documents locally, then copy or export them.")
                .size(11.0 * scale)
                .color(pal.text_muted),
        );
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if widgets::secondary_button(ui, "New document", &pal).clicked() {
                new_doc = true;
            }
            let picker_label = ui.label(
                RichText::new("Document")
                    .size(11.0 * scale)
                    .color(pal.text_secondary),
            );
            let selected = documents
                .iter()
                .find(|document| Some(&document.id) == editing_id.as_ref())
                .map(|document| document.title.clone())
                .unwrap_or_else(|| "Unsaved document".to_string());
            ComboBox::from_id_salt("hearth-canvas-picker")
                .selected_text(selected)
                .width(200.0)
                .show_ui(ui, |ui| {
                    for document in &documents {
                        if ui
                            .selectable_label(
                                Some(&document.id) == editing_id.as_ref(),
                                &document.title,
                            )
                            .clicked()
                        {
                            select_doc = Some(document.id.clone());
                        }
                    }
                })
                .response
                .labelled_by(picker_label.id);
        });
        ui.add_space(6.0);
        let title_label = ui.label(
            RichText::new("Document title")
                .size(11.0 * scale)
                .color(pal.text_secondary),
        );
        ui.add(
            TextEdit::singleline(&mut title)
                .id(Id::unique("hearth-canvas-title"))
                .desired_width(f32::INFINITY),
        )
        .labelled_by(title_label.id);
        let language_label = ui.label(
            RichText::new("Language (markdown, rust, json, …)")
                .size(11.0 * scale)
                .color(pal.text_secondary),
        );
        ui.add(
            TextEdit::singleline(&mut language)
                .id(Id::unique("hearth-canvas-language"))
                .desired_width(f32::INFINITY),
        )
        .labelled_by(language_label.id);
        ui.add_space(4.0);
        let content_label = ui.label(
            RichText::new("Document content")
                .size(11.0 * scale)
                .color(pal.text_secondary),
        );
        ScrollArea::vertical()
            .id_salt("hearth-canvas-editor")
            .max_height(430.0)
            .show(ui, |ui| {
                ui.add(
                    TextEdit::multiline(&mut content)
                        .id(Id::unique("hearth-canvas-content"))
                        .code_editor()
                        .hint_text("Write Markdown or code…")
                        .desired_rows(18)
                        .desired_width(f32::INFINITY),
                )
                .labelled_by(content_label.id);
            });
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            if widgets::primary_button(ui, "Save document", &pal, true).clicked() {
                save = true;
            }
            if widgets::secondary_button(ui, "Copy document", &pal).clicked() {
                copy = true;
            }
            if widgets::secondary_button(ui, "Export document", &pal).clicked() {
                export = true;
            }
            if widgets::secondary_button(ui, "Delete document", &pal).clicked() {
                delete_doc = true;
            }
        });
        if let Some(status) = &status {
            ui.add_space(4.0);
            ui.label(
                RichText::new(status)
                    .size(11.0 * scale)
                    .color(pal.text_secondary),
            );
        }
        self.canvas_title = title;
        self.canvas_language = language;
        self.canvas_content = content;
        if let Some(id) = select_doc {
            self.select_canvas_document(&id);
        }
        if new_doc {
            self.new_canvas_document();
        }
        if save {
            self.save_canvas_document();
        }
        if copy {
            ui.ctx().copy_text(self.canvas_content.clone());
            self.set_toast("Copied document to clipboard");
        }
        if export && let Err(err) = self.export_canvas_document() {
            self.canvas_status = Some(format!("Export failed: {err}"));
            self.report_error(err);
        }
        if delete_doc {
            if let Some(id) = self.canvas_editing_id.clone() {
                self.delete_canvas_document(&id);
            } else {
                self.new_canvas_document();
            }
        }
        if close {
            self.canvas_open = false;
        }
    }

    fn automations_modal_ui(&mut self, ctx: &egui::Context) {
        let pal = self.palette;
        let scale = self.settings.font_scale;
        let modal_frame = Frame::new()
            .fill(pal.bg_elevated)
            .stroke(Stroke::new(1.0, pal.border))
            .corner_radius(16)
            .inner_margin(Margin::symmetric(22, 18));
        let automations = self.automations.clone();
        let runs_map = self.automation_runs.clone();
        let running_ids: Vec<String> = self.automation_running.keys().cloned().collect();
        let editing = self.automation_editing_id.clone();
        let note = self.automation_note.clone();
        let mut name = self.automation_name.clone();
        let mut prompt = self.automation_prompt.clone();
        let mut interval = self.automation_interval.clone();
        let mut model_id = self.automation_model_id.clone();
        let mut web_search = self.automation_web_search;
        let mut image_generation = self.automation_image_generation;
        let mut code_interpreter = self.automation_code_interpreter;
        let mut enabled = self.automation_enabled;
        let mut close = false;
        let mut save = false;
        let mut new_form = false;
        let mut edit_id: Option<String> = None;
        let mut delete_id: Option<String> = None;
        let mut toggle_id: Option<String> = None;
        let mut run_now_id: Option<String> = None;
        let now = now_ms();
        Modal::new(Id::unique("hearth-automations-modal"))
            .frame(modal_frame)
            .show(ctx, |ui| {
                ui.set_min_width(680.0);
                ui.label(
                    RichText::new("Automations")
                        .size(20.0 * scale)
                        .color(pal.text_primary),
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new(
                        "Scheduled prompts run while Hearth is open using the OpenAI background Responses API. No background daemon is installed.",
                    )
                    .size(11.5 * scale)
                    .color(pal.text_muted),
                );
                ui.add_space(6.0);
                ScrollArea::vertical()
                    .id_salt("hearth-automations-scroll")
                    .max_height(230.0)
                    .show(ui, |ui| {
                        if automations.is_empty() {
                            ui.label(
                                RichText::new("No automations yet.")
                                    .size(12.0 * scale)
                                    .color(pal.text_muted),
                            );
                        }
                        for automation in &automations {
                            let running = running_ids.contains(&automation.id);
                            Frame::new()
                                .fill(pal.bg_hover)
                                .stroke(Stroke::new(1.0, pal.border))
                                .corner_radius(8)
                                .inner_margin(Margin::symmetric(8, 6))
                                .show(ui, |ui| {
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label(
                                            RichText::new(&automation.name)
                                                .size(12.5 * scale)
                                                .color(pal.text_primary),
                                        );
                                        widgets::chip(
                                            ui,
                                            if automation.enabled {
                                                "Enabled"
                                            } else {
                                                "Paused"
                                            },
                                            &pal,
                                        );
                                        widgets::chip(
                                            ui,
                                            &format!("Every {} min", automation.interval_minutes),
                                            &pal,
                                        );
                                        if running {
                                            widgets::chip(ui, "Running…", &pal);
                                        }
                                        let next_text = if running {
                                            "Running…".to_string()
                                        } else if !automation.enabled {
                                            String::new()
                                        } else if let Some(next) = automation.next_run_at {
                                            let secs = ((next - now).max(0) / 1000) as u64;
                                            if secs >= 60 {
                                                format!("Next run in {} min", secs.div_ceil(60))
                                            } else {
                                                format!("Next run in {secs} s")
                                            }
                                        } else {
                                            "Scheduled".to_string()
                                        };
                                        if !next_text.is_empty() {
                                            ui.label(
                                                RichText::new(next_text)
                                                    .size(10.5 * scale)
                                                    .color(pal.text_muted),
                                            );
                                        }
                                    });
                                    ui.label(
                                        RichText::new(&automation.prompt)
                                            .size(11.5 * scale)
                                            .color(pal.text_secondary),
                                    );
                                    let mut tools = Vec::new();
                                    if automation.web_search {
                                        tools.push("Web");
                                    }
                                    if automation.image_generation {
                                        tools.push("Images");
                                    }
                                    if automation.code_interpreter {
                                        tools.push("Code");
                                    }
                                    let model_label = if automation.model_id.trim().is_empty() {
                                        "default model".to_string()
                                    } else {
                                        automation.model_id.clone()
                                    };
                                    ui.label(
                                        RichText::new(format!(
                                            "Model: {model_label} · Tools: {}",
                                            if tools.is_empty() {
                                                "none".to_string()
                                            } else {
                                                tools.join(", ")
                                            }
                                        ))
                                        .size(10.5 * scale)
                                        .color(pal.text_muted),
                                    );
                                    ui.horizontal_wrapped(|ui| {
                                        if widgets::secondary_button(
                                            ui,
                                            "Run now",
                                            &pal,
                                        )
                                        .clicked()
                                        {
                                            run_now_id = Some(automation.id.clone());
                                        }
                                        if widgets::small_button(
                                            ui,
                                            "Edit automation",
                                            &pal,
                                            true,
                                        )
                                        .clicked()
                                        {
                                            edit_id = Some(automation.id.clone());
                                        }
                                        if widgets::small_button(
                                            ui,
                                            if automation.enabled {
                                                "Disable automation"
                                            } else {
                                                "Enable automation"
                                            },
                                            &pal,
                                            true,
                                        )
                                        .clicked()
                                        {
                                            toggle_id = Some(automation.id.clone());
                                        }
                                        if widgets::small_button(
                                            ui,
                                            "Delete automation",
                                            &pal,
                                            true,
                                        )
                                        .clicked()
                                        {
                                            delete_id = Some(automation.id.clone());
                                        }
                                    });
                                    if let Some(runs) = runs_map.get(&automation.id) {
                                        for run in runs.iter().take(3) {
                                            let status_label = match run.status.as_str() {
                                                "completed" => "Completed",
                                                "running" => "Running",
                                                "cancelled" => "Cancelled",
                                                "error" => "Error",
                                                "failed" => "Failed",
                                                other => other,
                                            };
                                            ui.label(
                                                RichText::new(format!(
                                                    "{} · {}",
                                                    status_label,
                                                    format_date(run.started_at)
                                                ))
                                                .size(10.5 * scale)
                                                .color(if run.status == "completed" {
                                                    pal.text_muted
                                                } else {
                                                    pal.danger
                                                }),
                                            );
                                            if !run.result_text.trim().is_empty() {
                                                ui.label(
                                                    RichText::new(run.result_text.trim())
                                                        .size(11.0 * scale)
                                                        .color(pal.text_secondary),
                                                );
                                            }
                                            if let Some(error) = &run.error {
                                                ui.label(
                                                    RichText::new(error)
                                                        .size(10.5 * scale)
                                                        .color(pal.danger),
                                                );
                                            }
                                        }
                                    }
                                });
                            ui.add_space(3.0);
                        }
                    });
                    ui.add_space(6.0);
                    ui.separator();
                    ui.label(
                            RichText::new(if editing.is_some() {
                                "Edit automation"
                            } else {
                                "New automation"
                            })
                            .size(12.0 * scale)
                            .color(pal.text_secondary),
                        );
                        let name_label = ui.label(
                            RichText::new("Automation name")
                                .size(11.0 * scale)
                                .color(pal.text_secondary),
                        );
                        ui.add(
                            TextEdit::singleline(&mut name)
                                .id(Id::unique("hearth-automation-name"))
                                .hint_text("Morning briefing")
                                .desired_width(f32::INFINITY),
                        )
                        .labelled_by(name_label.id);
                        let prompt_label = ui.label(
                            RichText::new("Automation prompt")
                                .size(11.0 * scale)
                                .color(pal.text_secondary),
                        );
                        ui.add(
                            TextEdit::multiline(&mut prompt)
                                .id(Id::unique("hearth-automation-prompt"))
                                .hint_text("Summarize the latest updates on…")
                                .desired_rows(3)
                                .desired_width(f32::INFINITY),
                        )
                        .labelled_by(prompt_label.id);
                        ui.horizontal(|ui| {
                            let interval_label = ui.label(
                                RichText::new("Interval (minutes)")
                                    .size(11.0 * scale)
                                    .color(pal.text_secondary),
                            );
                            ui.add(
                                TextEdit::singleline(&mut interval)
                                    .id(Id::unique("hearth-automation-interval"))
                                    .desired_width(80.0),
                            )
                            .labelled_by(interval_label.id);
                            let model_label = ui.label(
                                RichText::new("Automation model")
                                    .size(11.0 * scale)
                                    .color(pal.text_secondary),
                            );
                            ui.add(
                                TextEdit::singleline(&mut model_id)
                                    .id(Id::unique("hearth-automation-model"))
                                    .hint_text("Default model")
                                    .desired_width(200.0),
                            )
                            .labelled_by(model_label.id);
                        });
                        ui.horizontal(|ui| {
                            ui.checkbox(&mut web_search, "Web search");
                            ui.checkbox(&mut image_generation, "Image generation");
                            ui.checkbox(&mut code_interpreter, "Hosted code");
                            ui.checkbox(&mut enabled, "Enabled");
                        });
                        if let Some(note) = &note {
                            ui.label(
                                RichText::new(note)
                                    .size(11.0 * scale)
                                    .color(pal.text_secondary),
                            );
                        }
                        ui.add_space(6.0);
                        ui.horizontal(|ui| {
                            if widgets::primary_button(ui, "Save automation", &pal, true)
                                .clicked()
                            {
                                save = true;
                            }
                            if widgets::secondary_button(ui, "New automation", &pal).clicked() {
                                new_form = true;
                            }
                        });
                ui.add_space(8.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if widgets::secondary_button(ui, "Close", &pal).clicked() {
                        close = true;
                    }
                });
            });
        self.automation_name = name;
        self.automation_prompt = prompt;
        self.automation_interval = interval;
        self.automation_model_id = model_id;
        self.automation_web_search = web_search;
        self.automation_image_generation = image_generation;
        self.automation_code_interpreter = code_interpreter;
        self.automation_enabled = enabled;
        if new_form {
            self.reset_automation_form();
        }
        if let Some(id) = edit_id {
            self.edit_automation(&id);
        }
        if toggle_id.is_some() || delete_id.is_some() {
            // apply form locals first so editing state is not lost
            if let Some(id) = toggle_id {
                self.toggle_automation_enabled(&id);
            }
            if let Some(id) = delete_id {
                self.delete_automation(&id);
            }
        }
        if save {
            self.save_automation();
        }
        if let Some(id) = run_now_id {
            self.start_automation_run(&id, false);
        }
        if close {
            self.automations_open = false;
        }
    }

    fn command_palette_modal_ui(&mut self, ctx: &egui::Context) {
        if !self.command_palette_open {
            return;
        }
        let pal = self.palette;
        let scale = self.settings.font_scale;
        let modal_frame = Frame::new()
            .fill(pal.bg_elevated)
            .stroke(Stroke::new(1.0, pal.border))
            .corner_radius(16)
            .inner_margin(Margin::symmetric(22, 18));
        let mut query = self.command_query.clone();
        let mut selected = self.command_selected;
        let mut entries = commands::palette_entries(&query);
        let visible_count = entries.len().min(12);
        if selected >= visible_count {
            selected = visible_count.saturating_sub(1);
        }
        let mut chosen: Option<PaletteAction> = None;
        Modal::new(Id::unique("hearth-command-palette"))
            .frame(modal_frame)
            .show(ctx, |ui| {
                ui.set_min_width(560.0);
                ui.label(
                    RichText::new("Command palette")
                        .size(20.0 * scale)
                        .color(pal.text_primary),
                );
                ui.add_space(2.0);
                let down = ui.input_mut(|input| {
                    input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown)
                });
                let up = ui.input_mut(|input| {
                    input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp)
                });
                let enter = ui
                    .input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
                let visible_count = entries.len().min(12);
                if down && visible_count > 0 {
                    selected = (selected + 1).min(visible_count - 1);
                }
                if up {
                    selected = selected.saturating_sub(1);
                }
                if enter && let Some(entry) = entries.get(selected) {
                    chosen = Some(entry.action.clone());
                }
                let search_label = ui.label(
                    RichText::new("Search commands and prompts")
                        .size(11.0 * scale)
                        .color(pal.text_secondary),
                );
                let field = ui
                    .add(
                        TextEdit::singleline(&mut query)
                            .id(Id::unique("hearth-command-query"))
                            .hint_text("Type a command or prompt…")
                            .desired_width(f32::INFINITY),
                    )
                    .labelled_by(search_label.id);
                if !field.has_focus() && chosen.is_none() {
                    field.request_focus();
                }
                if field.changed() {
                    selected = 0;
                    entries = commands::palette_entries(&query);
                }
                let visible_count = entries.len().min(12);
                if selected >= visible_count {
                    selected = visible_count.saturating_sub(1);
                }
                ui.add_space(4.0);
                ScrollArea::vertical()
                    .id_salt("hearth-palette-list")
                    .max_height(300.0)
                    .show(ui, |ui| {
                        if entries.is_empty() {
                            ui.label(
                                RichText::new("No matching commands or prompts")
                                    .size(12.0 * scale)
                                    .color(pal.text_muted),
                            );
                        }
                        for (index, entry) in entries.iter().take(12).enumerate() {
                            let response = ui.selectable_label(
                                selected == index,
                                RichText::new(&entry.title).size(12.5 * scale).color(
                                    if selected == index {
                                        pal.accent
                                    } else {
                                        pal.text_primary
                                    },
                                ),
                            );
                            if response.clicked() {
                                chosen = Some(entry.action.clone());
                            }
                            ui.label(
                                RichText::new(&entry.hint)
                                    .size(10.5 * scale)
                                    .color(pal.text_muted),
                            );
                        }
                    });
                ui.add_space(4.0);
                ui.label(
                    RichText::new("Up/Down to navigate · Enter to run · Esc to close")
                        .size(10.5 * scale)
                        .color(pal.text_muted),
                );
            });
        self.command_query = query;
        self.command_selected = selected;
        if let Some(action) = chosen {
            self.execute_palette_action(action);
        }
    }

    fn modals_ui(&mut self, ctx: &egui::Context) {
        let pal = self.palette;
        let scale = self.settings.font_scale;
        let modal_frame = Frame::new()
            .fill(pal.bg_elevated)
            .stroke(Stroke::new(1.0, pal.border))
            .corner_radius(16)
            .inner_margin(Margin::symmetric(22, 18));

        if self.command_palette_open {
            self.command_palette_modal_ui(ctx);
        }
        if self.settings_open {
            self.settings_modal_ui(ctx);
        }
        if self.voice_modal_open {
            if self.settings.realtime_enabled {
                self.voice_modal_ui(ctx);
            } else {
                self.stop_realtime_session();
                self.voice_modal_open = false;
            }
        }
        self.code_confirm_modal_ui(ctx);
        if self.library_open {
            self.library_modal_ui(ctx);
        }
        if self.jobs_open {
            self.jobs_modal_ui(ctx);
        }
        if self.mcp_open {
            self.mcp_modal_ui(ctx);
        }
        if self.memory_open {
            self.memory_modal_ui(ctx);
        }
        if self.assistants_open {
            self.assistants_modal_ui(ctx);
        }
        if self.automations_open {
            self.automations_modal_ui(ctx);
        }
        if self.chat_instructions_open {
            self.chat_instructions_modal_ui(ctx);
        }
        self.temp_leave_modal_ui(ctx);

        if let Some(dialog) = self.export_dialog.as_mut() {
            let mut export_request: Option<(String, ExportFormat, String)> = None;
            let mut close = false;
            Modal::new(Id::unique("hearth-export-modal"))
                .frame(modal_frame)
                .show(ctx, |ui| {
                    ui.set_min_width(440.0);
                    ui.label(
                        RichText::new("Export chat")
                            .size(20.0 * scale)
                            .color(pal.text_primary),
                    );
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        for format in [ExportFormat::Markdown, ExportFormat::Json] {
                            if ui
                                .selectable_label(dialog.format == format, format.label())
                                .clicked()
                                && dialog.format != format
                            {
                                dialog.format = format;
                                dialog.path = swap_extension(&dialog.path, format.extension());
                            }
                        }
                    });
                    ui.add_space(8.0);
                    let path_label = ui.label(
                        RichText::new("File path")
                            .size(12.0 * scale)
                            .color(pal.text_secondary),
                    );
                    let _ = ui
                        .add(
                            TextEdit::singleline(&mut dialog.path)
                                .id(Id::unique("hearth-export-path"))
                                .hint_text("File path")
                                .desired_width(f32::INFINITY),
                        )
                        .labelled_by(path_label.id);
                    if let Some(error) = &dialog.error {
                        ui.add_space(4.0);
                        ui.label(RichText::new(error).size(12.0 * scale).color(pal.danger));
                    }
                    ui.add_space(12.0);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if widgets::primary_button(ui, "Save file", &pal, true).clicked() {
                            export_request = Some((
                                dialog.conversation_id.clone(),
                                dialog.format,
                                dialog.path.clone(),
                            ));
                        }
                        if widgets::secondary_button(ui, "Cancel", &pal).clicked() {
                            close = true;
                        }
                    });
                });
            if close {
                self.export_dialog = None;
            }
            if let Some((conversation_id, format, path)) = export_request {
                match self.export_conversation_to(
                    &conversation_id,
                    format,
                    Path::new(path.as_str()),
                ) {
                    Ok(()) => {
                        self.export_dialog = None;
                        self.set_toast(format!("Exported to {path}"));
                    }
                    Err(err) => {
                        if let Some(dialog) = self.export_dialog.as_mut() {
                            dialog.error = Some(err);
                        }
                    }
                }
            }
        }

        if let Some(dialog) = self.import_dialog.as_mut() {
            let mut import_request: Option<String> = None;
            let mut close = false;
            Modal::new(Id::unique("hearth-import-modal"))
                .frame(modal_frame)
                .show(ctx, |ui| {
                    ui.set_min_width(440.0);
                    ui.label(
                        RichText::new("Import chat")
                            .size(20.0 * scale)
                            .color(pal.text_primary),
                    );
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new("Enter a path to a Hearth JSON or Markdown export.")
                            .size(12.0 * scale)
                            .color(pal.text_secondary),
                    );
                    ui.add_space(8.0);
                    let path_label = ui.label(
                        RichText::new("File path")
                            .size(12.0 * scale)
                            .color(pal.text_secondary),
                    );
                    let _ = ui
                        .add(
                            TextEdit::singleline(&mut dialog.path)
                                .id(Id::unique("hearth-import-path"))
                                .hint_text("/path/to/chat.json or .md")
                                .desired_width(f32::INFINITY),
                        )
                        .labelled_by(path_label.id);
                    if let Some(error) = &dialog.error {
                        ui.add_space(4.0);
                        ui.label(RichText::new(error).size(12.0 * scale).color(pal.danger));
                    }
                    ui.add_space(12.0);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if widgets::primary_button(ui, "Import file", &pal, true).clicked() {
                            import_request = Some(dialog.path.clone());
                        }
                        if widgets::secondary_button(ui, "Cancel", &pal).clicked() {
                            close = true;
                        }
                    });
                });
            if close {
                self.import_dialog = None;
            }
            if let Some(path) = import_request {
                match self.import_from_file(Path::new(path.as_str())) {
                    Ok(conversation) => {
                        self.import_dialog = None;
                        self.set_toast(format!("Imported “{}”", conversation.title));
                    }
                    Err(err) => {
                        if let Some(dialog) = self.import_dialog.as_mut() {
                            dialog.error = Some(err);
                        }
                    }
                }
            }
        }

        if let Some(dialog) = self.project_dialog.as_mut() {
            let mut submit = false;
            let mut close = false;
            let (heading, button_label) = match &dialog.mode {
                ProjectDialogMode::Create => ("New project", "Create"),
                ProjectDialogMode::Rename { .. } => ("Rename project", "Save"),
            };
            Modal::new(Id::unique("hearth-project-modal"))
                .frame(modal_frame)
                .show(ctx, |ui| {
                    ui.set_min_width(400.0);
                    ui.label(
                        RichText::new(heading)
                            .size(20.0 * scale)
                            .color(pal.text_primary),
                    );
                    ui.add_space(8.0);
                    let name_label = ui.label(
                        RichText::new("Project name")
                            .size(12.0 * scale)
                            .color(pal.text_secondary),
                    );
                    let response = ui
                        .add(
                            TextEdit::singleline(&mut dialog.name)
                                .id(Id::unique("hearth-project-name"))
                                .hint_text("Project name")
                                .desired_width(f32::INFINITY),
                        )
                        .labelled_by(name_label.id);
                    if response.lost_focus() && ui.ctx().input(|i| i.key_pressed(egui::Key::Enter))
                    {
                        submit = true;
                    }
                    if let Some(error) = &dialog.error {
                        ui.add_space(4.0);
                        ui.label(RichText::new(error).size(12.0 * scale).color(pal.danger));
                    }
                    ui.add_space(12.0);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if widgets::primary_button(ui, button_label, &pal, true).clicked() {
                            submit = true;
                        }
                        if widgets::secondary_button(ui, "Cancel", &pal).clicked() {
                            close = true;
                        }
                    });
                });
            if close {
                self.project_dialog = None;
            }
            if submit {
                let (rename_id, name) = match self.project_dialog.as_ref() {
                    Some(dialog) => (
                        match &dialog.mode {
                            ProjectDialogMode::Create => None,
                            ProjectDialogMode::Rename { id } => Some(id.clone()),
                        },
                        dialog.name.clone(),
                    ),
                    None => (None, String::new()),
                };
                let result = match rename_id {
                    None => self.create_project(&name).map(|_| ()),
                    Some(id) => self.rename_project(&id, &name),
                };
                match result {
                    Ok(()) => {
                        self.project_dialog = None;
                        self.set_toast("Project saved");
                    }
                    Err(err) => {
                        if let Some(dialog) = self.project_dialog.as_mut() {
                            dialog.error = Some(err);
                        }
                    }
                }
            }
        }

        if let Some(dialog) = self.rename_dialog.as_mut() {
            let mut submit = false;
            let mut close = false;
            Modal::new(Id::unique("hearth-rename-modal"))
                .frame(modal_frame)
                .show(ctx, |ui| {
                    ui.set_min_width(400.0);
                    ui.label(
                        RichText::new("Rename chat")
                            .size(20.0 * scale)
                            .color(pal.text_primary),
                    );
                    ui.add_space(8.0);
                    let title_label = ui.label(
                        RichText::new("Chat title")
                            .size(12.0 * scale)
                            .color(pal.text_secondary),
                    );
                    let response = ui
                        .add(
                            TextEdit::singleline(&mut dialog.title)
                                .id(Id::unique("hearth-rename-title"))
                                .hint_text("Add a title…")
                                .desired_width(f32::INFINITY),
                        )
                        .labelled_by(title_label.id);
                    if response.lost_focus() && ui.ctx().input(|i| i.key_pressed(egui::Key::Enter))
                    {
                        submit = true;
                    }
                    if let Some(error) = &dialog.error {
                        ui.add_space(4.0);
                        ui.label(RichText::new(error).size(12.0 * scale).color(pal.danger));
                    }
                    ui.add_space(12.0);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if widgets::primary_button(ui, "Save", &pal, true).clicked() {
                            submit = true;
                        }
                        if widgets::secondary_button(ui, "Cancel", &pal).clicked() {
                            close = true;
                        }
                    });
                });
            if close {
                self.rename_dialog = None;
            }
            if submit {
                let title = self
                    .rename_dialog
                    .as_ref()
                    .map(|d| d.title.clone())
                    .unwrap_or_default();
                match self.rename_current(&title) {
                    Ok(()) => {
                        self.rename_dialog = None;
                        self.set_toast("Chat renamed");
                    }
                    Err(err) => {
                        if let Some(dialog) = self.rename_dialog.as_mut() {
                            dialog.error = Some(err);
                        }
                    }
                }
            }
        }

        if self.assign_dialog.is_some() {
            let project_list = self.projects.clone();
            let current_project = self.current.as_ref().and_then(|c| c.project_id.clone());
            let mut choice: Option<Option<String>> = None;
            let mut close = false;
            Modal::new(Id::unique("hearth-move-modal"))
                .frame(modal_frame)
                .show(ctx, |ui| {
                    ui.set_min_width(380.0);
                    ui.label(
                        RichText::new("Move to project")
                            .size(20.0 * scale)
                            .color(pal.text_primary),
                    );
                    ui.add_space(8.0);
                    if ui
                        .selectable_label(current_project.is_none(), "No project")
                        .clicked()
                    {
                        choice = Some(None);
                    }
                    for project in &project_list {
                        if ui
                            .selectable_label(
                                current_project.as_deref() == Some(project.id.as_str()),
                                &project.name,
                            )
                            .clicked()
                        {
                            choice = Some(Some(project.id.clone()));
                        }
                    }
                    if project_list.is_empty() {
                        ui.label(
                            RichText::new("No projects yet. Create one from the sidebar.")
                                .size(12.0 * scale)
                                .color(pal.text_muted),
                        );
                    }
                    ui.add_space(12.0);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if widgets::secondary_button(ui, "Cancel", &pal).clicked() {
                            close = true;
                        }
                    });
                });
            if close {
                self.assign_dialog = None;
            }
            if let Some(project_id) = choice {
                match self.move_current_to_project(project_id.as_deref()) {
                    Ok(()) => {
                        self.assign_dialog = None;
                        self.set_toast("Chat moved");
                    }
                    Err(err) => self.report_error(err),
                }
            }
        }

        if let Some(target) = self.delete_confirm.take() {
            let mut confirm = false;
            let mut close = false;
            let (heading, body) = match &target {
                DeleteTarget::Conversation { title, .. } => (
                    "Delete chat?".to_string(),
                    format!("This will permanently delete “{title}”. This can’t be undone."),
                ),
                DeleteTarget::Project { name, .. } => (
                    "Delete project?".to_string(),
                    format!(
                        "This will delete the project “{name}”. Its chats are kept and moved out of the project."
                    ),
                ),
            };
            Modal::new(Id::unique("hearth-delete-modal"))
                .frame(modal_frame)
                .show(ctx, |ui| {
                    ui.set_min_width(400.0);
                    ui.label(
                        RichText::new(heading)
                            .size(20.0 * scale)
                            .color(pal.text_primary),
                    );
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(body)
                            .size(13.0 * scale)
                            .color(pal.text_secondary),
                    );
                    ui.add_space(14.0);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let delete = ui.add(
                            egui::Button::new(
                                RichText::new("Delete permanently")
                                    .color(Color32::WHITE)
                                    .size(13.5),
                            )
                            .fill(pal.danger)
                            .stroke(Stroke::NONE)
                            .corner_radius(18)
                            .min_size(vec2(130.0, 34.0)),
                        );
                        if delete.clicked() {
                            confirm = true;
                        }
                        if widgets::secondary_button(ui, "Cancel", &pal).clicked() {
                            close = true;
                        }
                    });
                });
            if confirm {
                let result = match &target {
                    DeleteTarget::Conversation { id, .. } => self.delete_conversation_by_id(id),
                    DeleteTarget::Project { id, .. } => self.delete_project(id),
                };
                match result {
                    Ok(()) => self.set_toast("Deleted"),
                    Err(err) => {
                        self.report_error(err);
                        self.delete_confirm = Some(target);
                    }
                }
            } else if !close {
                self.delete_confirm = Some(target);
            }
        }
    }

    fn screenshot_ui(&mut self, ctx: &egui::Context) {
        let Some(path) = self.screenshot_path.clone() else {
            return;
        };
        if self.screenshot_frames < 14 {
            self.screenshot_frames += 1;
            ctx.request_repaint();
        } else if self.screenshot_frames == 14 {
            self.screenshot_frames = 15;
            let done = self.screenshot_done.clone();
            let ctx_for_cb = ctx.clone();
            let path_for_cb = path;
            ctx.request_screenshot(move |image| {
                if let Err(err) = write_ppm(&path_for_cb, &image) {
                    eprintln!("Hearth screenshot failed: {err}");
                }
                done.store(true, Ordering::SeqCst);
                ctx_for_cb.request_repaint();
            });
        } else if self.exit_after_screenshot && self.screenshot_done.load(Ordering::SeqCst) {
            self.screenshot_frames = 16;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn toast_ui(&mut self, ctx: &egui::Context) {
        let Some(toast) = &self.toast else {
            return;
        };
        if Instant::now() >= toast.until {
            self.toast = None;
            return;
        }
        ctx.request_repaint_after(Duration::from_millis(120));
        let pal = self.palette;
        let scale = self.settings.font_scale;
        egui::Area::new(Id::unique("hearth-toast"))
            .anchor(Align2::CENTER_BOTTOM, vec2(0.0, -24.0))
            .order(egui::Order::Foreground)
            .interactable(false)
            .show(ctx, |ui| {
                Frame::new()
                    .fill(pal.bg_elevated)
                    .stroke(Stroke::new(1.0, pal.border))
                    .corner_radius(10)
                    .inner_margin(Margin::symmetric(14, 8))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(&toast.text)
                                .size(12.5 * scale)
                                .color(pal.text_primary),
                        );
                    });
            });
    }
}

impl eframe::App for HearthApp {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.render_ui(ui);
    }
}

fn write_ppm(path: &Path, image: &egui::ColorImage) -> std::io::Result<()> {
    let [width, height] = image.resolution();
    let mut out = Vec::with_capacity(width * height * 3 + 32);
    out.extend_from_slice(format!("P6\n{width} {height}\n255\n").as_bytes());
    for pixel in image.pixels() {
        out.push(pixel.r());
        out.push(pixel.g());
        out.push(pixel.b());
    }
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, out)
}

fn swap_extension(path: &str, new_ext: &str) -> String {
    let p = Path::new(path);
    if let Some(ext) = p.extension().and_then(|e| e.to_str())
        && (ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("json"))
        && let Some(stem) = p.with_extension(new_ext).to_str()
    {
        return stem.to_string();
    }
    format!("{path}.{new_ext}")
}

fn ancestor_count(messages: &[Message], start_id: &str) -> usize {
    let mut count = 0usize;
    let mut cursor = Some(start_id.to_string());
    while let Some(id) = cursor {
        let Some(message) = messages.iter().find(|m| m.id == id) else {
            break;
        };
        count += 1;
        cursor = message.parent_id.clone();
        if count > messages.len() {
            break;
        }
    }
    count
}

const VOICE_CHOICES: [(&str, &str); 11] = [
    ("alloy", "Alloy"),
    ("ash", "Ash"),
    ("ballad", "Ballad"),
    ("coral", "Coral"),
    ("echo", "Echo"),
    ("fable", "Fable"),
    ("onyx", "Onyx"),
    ("nova", "Nova"),
    ("sage", "Sage"),
    ("shimmer", "Shimmer"),
    ("verse", "Verse"),
];

fn voice_label(value: &str) -> &str {
    let value = value.trim().to_lowercase();
    VOICE_CHOICES
        .iter()
        .find(|(id, _)| *id == value)
        .map(|(_, label)| *label)
        .unwrap_or("Custom")
}

const REASONING_CHOICES: [(&str, &str); 4] = [
    ("", "Default"),
    ("low", "Low"),
    ("medium", "Medium"),
    ("high", "High"),
];

fn reasoning_label(value: &str) -> &str {
    match value.trim().to_lowercase().as_str() {
        "low" => "Low",
        "medium" => "Medium",
        "high" => "High",
        "minimal" => "Minimal",
        "xhigh" => "Extra high",
        _ => "Default",
    }
}

fn job_is_active(status: &str) -> bool {
    !jobs::is_terminal_status(status)
}

fn history_before(messages: &[Message], prompt_user_id: &str) -> Vec<Message> {
    let Some(prompt) = messages.iter().find(|m| m.id == prompt_user_id) else {
        return Vec::new();
    };
    let mut chain = Vec::new();
    let mut cursor = prompt.parent_id.clone();
    let mut guard = 0usize;
    while let Some(id) = cursor {
        guard += 1;
        if guard > messages.len() + 1 {
            break;
        }
        let Some(message) = messages.iter().find(|m| m.id == id) else {
            break;
        };
        chain.push(message.clone());
        cursor = message.parent_id.clone();
    }
    chain.reverse();
    chain
}

fn previous_response_before(messages: &[Message], prompt_user_id: &str) -> Option<String> {
    history_before(messages, prompt_user_id)
        .into_iter()
        .rev()
        .find(|m| m.role == Role::Assistant)
        .and_then(|m| m.response_id)
}

fn choose_default_model(models: &[String]) -> Option<String> {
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
    let candidates: Vec<&String> = models
        .iter()
        .filter(|id| {
            let lower = id.to_lowercase();
            !excluded.iter().any(|word| lower.contains(word))
        })
        .collect();
    for prefix in ["gpt-6.3-astra", "gpt-6", "gpt-5", "gpt-4"] {
        if let Some(found) = candidates
            .iter()
            .rev()
            .find(|id| id.to_lowercase().starts_with(prefix))
        {
            return Some((*found).clone());
        }
    }
    candidates.first().map(|id| (*id).clone())
}

fn deepest_leaf(messages: &[Message], start_id: &str) -> String {
    let mut current = start_id.to_string();
    let mut guard = 0;
    while guard < messages.len() {
        guard += 1;
        let children: Vec<&Message> = messages
            .iter()
            .filter(|m| m.parent_id.as_deref() == Some(current.as_str()))
            .collect();
        if children.is_empty() {
            break;
        }
        let next = children
            .iter()
            .rev()
            .find(|m| m.role == Role::Assistant)
            .or_else(|| children.last())
            .unwrap();
        current = next.id.clone();
    }
    current
}

#[allow(clippy::too_many_arguments)]
fn render_user_message(
    ui: &mut Ui,
    message: &Message,
    pal: &Palette,
    scale: f32,
    version_index: usize,
    version_count: usize,
    attachments: &[Attachment],
    textures: &mut HashMap<String, egui::TextureHandle>,
    actions: &mut Vec<TranscriptAction>,
) {
    ui.add_space(6.0);
    for attachment in attachments {
        if attachment.is_image() {
            let (width, height) = match (attachment.width, attachment.height) {
                (Some(w), Some(h)) if w > 0 && h > 0 => (w as f32, h as f32),
                _ => (260.0, 200.0),
            };
            let factor = (260.0 / width).min(200.0 / height).min(1.0);
            let tile_width = (width * factor).max(24.0);
            ui.horizontal(|ui| {
                let space = (ui.available_width() - tile_width).max(0.0);
                ui.add_space(space);
                render_attachment_tiles(ui, std::slice::from_ref(attachment), pal, scale, textures);
            });
        } else {
            ui.allocate_ui_with_layout(
                vec2(ui.available_width(), 28.0),
                Layout::right_to_left(Align::Center),
                |ui| {
                    render_attachment_tiles(
                        ui,
                        std::slice::from_ref(attachment),
                        pal,
                        scale,
                        textures,
                    );
                },
            );
        }
    }
    if !attachments.is_empty() {
        ui.add_space(2.0);
    }
    if !message.content.is_empty() || attachments.is_empty() {
        ui.with_layout(Layout::right_to_left(Align::TOP), |ui| {
            Frame::new()
                .fill(pal.bg_user_bubble)
                .corner_radius(CornerRadius::same(14))
                .inner_margin(Margin::symmetric(14, 10))
                .show(ui, |ui| {
                    ui.set_max_width(520.0);
                    let content = if message.content.is_empty() {
                        "…"
                    } else {
                        message.content.as_str()
                    };
                    ui.add(
                        egui::Label::new(
                            RichText::new(content)
                                .size(14.5 * scale)
                                .color(pal.text_primary),
                        )
                        .wrap(),
                    );
                });
        });
    }
    ui.add_space(2.0);
    ui.allocate_ui_with_layout(
        vec2(ui.available_width(), 24.0),
        Layout::right_to_left(Align::Center),
        |ui| {
            if widgets::small_button(ui, "Copy", pal, true).clicked() {
                actions.push(TranscriptAction::Copy(message.content.clone()));
            }
            if widgets::small_button(ui, "Edit", pal, true).clicked() {
                actions.push(TranscriptAction::Edit(message.id.clone()));
            }
            if version_count > 1 {
                if widgets::small_button(ui, "Next ›", pal, true).clicked() {
                    actions.push(TranscriptAction::SwitchBranch(message.id.clone(), 1));
                }
                ui.label(
                    RichText::new(format!("{} / {}", version_index + 1, version_count))
                        .size(11.5 * scale)
                        .color(pal.text_muted),
                );
                if widgets::small_button(ui, "‹ Prev", pal, true).clicked() {
                    actions.push(TranscriptAction::SwitchBranch(message.id.clone(), -1));
                }
            }
        },
    );
    ui.add_space(4.0);
}

#[allow(clippy::too_many_arguments)]
fn render_assistant_message(
    ui: &mut Ui,
    message: &Message,
    pal: &Palette,
    scale: f32,
    version_index: usize,
    version_count: usize,
    is_streaming: bool,
    can_regenerate: bool,
    tool_traces: &[ToolTrace],
    attachments: &[Attachment],
    citations: &[(String, String)],
    approvals: &[ApprovalRecord],
    textures: &mut HashMap<String, egui::TextureHandle>,
    actions: &mut Vec<TranscriptAction>,
) {
    ui.add_space(6.0);
    ui.horizontal_top(|ui| {
        widgets::mark(ui, 26.0, pal);
        ui.add_space(4.0);
        ui.vertical(|ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Hearth")
                        .size(12.5 * scale)
                        .color(pal.text_primary),
                );
                if message.status == MessageStatus::Stopped {
                    widgets::chip(ui, "Stopped", pal);
                }
                if message.status == MessageStatus::Error {
                    widgets::chip(ui, "Error", pal);
                }
                if let Some(model) = &message.model_id
                    && !model.trim().is_empty()
                {
                    ui.label(
                        RichText::new(model)
                            .size(10.5 * scale)
                            .color(pal.text_muted),
                    );
                }
                if is_streaming {
                    ui.label(
                        RichText::new("Responding…")
                            .size(11.5 * scale)
                            .color(pal.text_muted),
                    );
                }
            });
            if !message.reasoning.trim().is_empty() {
                ui.add_space(2.0);
                egui::CollapsingHeader::new(
                    RichText::new("Reasoning")
                        .size(11.5 * scale)
                        .color(pal.text_muted),
                )
                .id_salt(("hearth-reasoning", message.id.as_str()))
                .default_open(false)
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(message.reasoning.trim())
                            .size(12.0 * scale)
                            .color(pal.text_secondary),
                    );
                });
            }
            if !tool_traces.is_empty() {
                ui.add_space(2.0);
                Frame::new()
                    .fill(pal.bg_elevated)
                    .stroke(Stroke::new(1.0, pal.border))
                    .corner_radius(8)
                    .inner_margin(Margin::symmetric(8, 5))
                    .show(ui, |ui| {
                        for trace in tool_traces {
                            let detail = if trace.detail.is_empty() {
                                trace.status.clone()
                            } else {
                                format!("{} · {}", trace.status, trace.detail)
                            };
                            ui.label(
                                RichText::new(format!("{} — {}", trace.name, detail))
                                    .size(10.5 * scale)
                                    .color(pal.text_muted),
                            );
                        }
                    });
            }
            ui.add_space(4.0);
            if message.content.is_empty() {
                if is_streaming {
                    ui.label(
                        RichText::new("…")
                            .size(14.5 * scale)
                            .color(pal.text_secondary),
                    );
                }
            } else {
                let blocks = markdown::parse(&message.content);
                if markdown::render(ui, &blocks, pal, scale) {
                    actions.push(TranscriptAction::Toast("Code copied".into()));
                }
            }
            if !attachments.is_empty() {
                ui.add_space(4.0);
                render_attachment_tiles(ui, attachments, pal, scale, textures);
            }
            if !citations.is_empty() {
                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("Sources")
                            .size(11.0 * scale)
                            .color(pal.text_muted),
                    );
                    for (title, url) in citations {
                        if is_safe_link(url) {
                            ui.hyperlink_to(
                                RichText::new(title).size(11.5 * scale).color(pal.accent),
                                url,
                            );
                        } else if let Some((container_id, file_id)) = parse_container_file_ref(url)
                        {
                            ui.label(
                                RichText::new(title)
                                    .size(11.0 * scale)
                                    .color(pal.text_secondary),
                            );
                            if widgets::small_button(ui, &format!("Save {title}"), pal, true)
                                .clicked()
                            {
                                actions.push(TranscriptAction::SaveContainerFile(
                                    title.clone(),
                                    container_id.to_string(),
                                    file_id.to_string(),
                                ));
                            }
                        } else if url.starts_with("container:") {
                            ui.label(
                                RichText::new(format!(
                                    "{title} (generated file — container id missing)"
                                ))
                                .size(11.0 * scale)
                                .color(pal.text_secondary),
                            );
                        } else {
                            ui.label(
                                RichText::new(format!("{title} ({url})"))
                                    .size(11.0 * scale)
                                    .color(pal.text_secondary),
                            );
                        }
                    }
                });
            }
            if !approvals.is_empty() {
                ui.add_space(4.0);
                for approval in approvals {
                    Frame::new()
                        .fill(pal.bg_hover)
                        .stroke(Stroke::new(1.0, pal.border))
                        .corner_radius(8)
                        .inner_margin(Margin::symmetric(9, 6))
                        .show(ui, |ui| {
                            let status_label = match approval.status.as_str() {
                                "approved" => "Approved",
                                "denied" => "Denied",
                                _ => "Approval required",
                            };
                            ui.label(
                                RichText::new(format!("{} · {}", status_label, approval.name))
                                    .size(11.5 * scale)
                                    .color(if approval.status == "pending" {
                                        pal.accent
                                    } else {
                                        pal.text_secondary
                                    }),
                            );
                            if !approval.arguments.trim().is_empty() {
                                ui.label(
                                    RichText::new(approval.arguments.trim())
                                        .size(11.0 * scale)
                                        .color(pal.text_muted),
                                );
                            }
                            if approval.status == "pending" && can_regenerate {
                                ui.horizontal(|ui| {
                                    if widgets::primary_button(ui, "Approve", pal, true).clicked() {
                                        actions.push(TranscriptAction::Approval(
                                            message.id.clone(),
                                            approval.id.clone(),
                                            true,
                                        ));
                                    }
                                    if widgets::secondary_button(ui, "Deny", pal).clicked() {
                                        actions.push(TranscriptAction::Approval(
                                            message.id.clone(),
                                            approval.id.clone(),
                                            false,
                                        ));
                                    }
                                });
                            }
                        });
                    ui.add_space(2.0);
                }
            }
            if let Some(error) = &message.error
                && !error.trim().is_empty()
            {
                ui.add_space(4.0);
                Frame::new()
                    .fill(pal.bg_hover)
                    .stroke(Stroke::new(1.0, pal.danger))
                    .corner_radius(8)
                    .inner_margin(Margin::symmetric(9, 6))
                    .show(ui, |ui| {
                        ui.label(
                            RichText::new(format!("Error: {error}"))
                                .size(12.0 * scale)
                                .color(pal.danger),
                        );
                    });
            }
            if message.usage_input > 0 || message.usage_output > 0 {
                ui.label(
                    RichText::new(format!(
                        "{} in · {} out tokens",
                        message.usage_input, message.usage_output
                    ))
                    .size(10.5 * scale)
                    .color(pal.text_muted),
                );
            }
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                if widgets::small_button(ui, "Copy", pal, true).clicked() {
                    actions.push(TranscriptAction::Copy(message.content.clone()));
                }
                if widgets::small_button(
                    ui,
                    "Read aloud",
                    pal,
                    can_regenerate && !message.content.trim().is_empty(),
                )
                .clicked()
                {
                    actions.push(TranscriptAction::Speak(
                        message.id.clone(),
                        message.content.clone(),
                    ));
                }
                if widgets::small_button(ui, "Regenerate", pal, can_regenerate).clicked() {
                    actions.push(TranscriptAction::Regenerate(message.id.clone()));
                }
                if widgets::small_button(
                    ui,
                    "Open in canvas",
                    pal,
                    can_regenerate && !message.content.trim().is_empty(),
                )
                .clicked()
                {
                    actions.push(TranscriptAction::OpenInCanvas(message.content.clone()));
                }
                if version_count > 1 {
                    if widgets::small_button(ui, "Next ›", pal, true).clicked() {
                        actions.push(TranscriptAction::SwitchBranch(message.id.clone(), 1));
                    }
                    ui.label(
                        RichText::new(format!("{} / {}", version_index + 1, version_count))
                            .size(11.5 * scale)
                            .color(pal.text_muted),
                    );
                    if widgets::small_button(ui, "‹ Prev", pal, true).clicked() {
                        actions.push(TranscriptAction::SwitchBranch(message.id.clone(), -1));
                    }
                }
            });
        });
    });
    ui.add_space(4.0);
}

fn is_safe_link(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://")
}

fn parse_container_file_ref(url: &str) -> Option<(&str, &str)> {
    let rest = url.strip_prefix("container:")?;
    let (container_id, file_id) = rest.split_once(':')?;
    let container_id = container_id.trim();
    let file_id = file_id.trim();
    (!container_id.is_empty() && !file_id.is_empty()).then_some((container_id, file_id))
}

fn canvas_extension(language: &str) -> &'static str {
    match language.trim().to_lowercase().as_str() {
        "markdown" | "md" => "md",
        "rust" | "rs" => "rs",
        "python" | "py" => "py",
        "json" => "json",
        "html" => "html",
        "css" => "css",
        "javascript" | "js" => "js",
        "typescript" | "ts" => "ts",
        "toml" => "toml",
        "yaml" | "yml" => "yml",
        "sql" => "sql",
        "shell" | "bash" | "sh" => "sh",
        _ => "txt",
    }
}

fn sanitize_download_name(title: &str) -> String {
    let base = title.rsplit(['/', '\\']).next().unwrap_or(title).trim();
    let mut cleaned = String::new();
    for ch in base.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_') {
            cleaned.push(ch);
        } else {
            cleaned.push('_');
        }
    }
    let cleaned = cleaned.trim_matches('.').to_string();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        "download.bin".to_string()
    } else {
        cleaned
    }
}

fn unique_download_path(dir: &std::path::Path, filename: &str) -> PathBuf {
    let candidate = dir.join(filename);
    if !candidate.exists() {
        return candidate;
    }
    let path = std::path::Path::new(filename);
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("download");
    let ext = path.extension().and_then(|ext| ext.to_str());
    for index in 1..10_000 {
        let name = match ext {
            Some(ext) => format!("{stem}-{index}.{ext}"),
            None => format!("{stem}-{index}"),
        };
        let candidate = dir.join(name);
        if !candidate.exists() {
            return candidate;
        }
    }
    dir.join(format!("{stem}-{}-{}", now_ms(), ext.unwrap_or("bin")))
}

fn render_attachment_tiles(
    ui: &mut Ui,
    items: &[Attachment],
    pal: &Palette,
    scale: f32,
    textures: &mut HashMap<String, egui::TextureHandle>,
) {
    for attachment in items {
        if attachment.is_image() {
            if !textures.contains_key(&attachment.id) {
                match attachments::load_rgba_image(Path::new(&attachment.path), 640) {
                    Ok((width, height, rgba)) => {
                        let color =
                            egui::ColorImage::from_rgba_unmultiplied([width, height], &rgba);
                        let texture = ui.ctx().load_texture(
                            format!("hearth-attachment-{}", attachment.id),
                            color,
                            egui::TextureOptions::LINEAR,
                        );
                        textures.insert(attachment.id.clone(), texture);
                    }
                    Err(err) => {
                        ui.label(
                            RichText::new(format!("{} ({err})", attachment.filename))
                                .size(11.0 * scale)
                                .color(pal.danger),
                        );
                        continue;
                    }
                }
            }
            if let Some(texture) = textures.get(&attachment.id) {
                let own = texture.resolution_vec2();
                let (width, height) = match (attachment.width, attachment.height) {
                    (Some(w), Some(h)) if w > 0 && h > 0 => (w as f32, h as f32),
                    _ => (own.x.max(1.0), own.y.max(1.0)),
                };
                let max_width = 260.0_f32;
                let max_height = 200.0_f32;
                let factor = (max_width / width).min(max_height / height).min(1.0);
                let size = vec2((width * factor).max(24.0), (height * factor).max(24.0));
                ui.add(egui::Image::new(egui::load::SizedTexture::new(
                    texture.id(),
                    size,
                )));
                if attachment.is_generated_image() {
                    ui.label(
                        RichText::new(format!("Generated image · {}", attachment.filename))
                            .size(10.5 * scale)
                            .color(pal.text_muted),
                    );
                }
                ui.add_space(2.0);
            }
        } else {
            Frame::new()
                .fill(pal.bg_elevated)
                .stroke(Stroke::new(1.0, pal.border))
                .corner_radius(8)
                .inner_margin(Margin::symmetric(8, 4))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new(format!(
                            "{} · {} · {}",
                            attachment.kind.to_uppercase(),
                            attachment.filename,
                            attachments::format_size(attachment.size_bytes)
                        ))
                        .size(11.0 * scale)
                        .color(pal.text_secondary),
                    );
                });
            ui.add_space(2.0);
        }
    }
}

impl Drop for HearthApp {
    fn drop(&mut self) {
        self.clear_pending_attachments();
        if let Some(state) = self.last_window_state
            && let Err(err) = desktop::save_window_state(&self.data_dir, state)
        {
            eprintln!("hearth: could not save window state: {err}");
        }
        match self.store.list_temporary_conversation_ids() {
            Ok(ids) => {
                for id in ids {
                    let files = self.store.list_attachments(&id).unwrap_or_default();
                    if let Err(err) = self.store.delete_conversation(&id) {
                        eprintln!("hearth: could not delete temporary chat {id}: {err}");
                        continue;
                    }
                    for file in &files {
                        attachments::remove_attachment_file(file);
                    }
                }
            }
            Err(err) => eprintln!("hearth: could not list temporary chats for cleanup: {err}"),
        }
    }
}

fn forward_desktop_events(
    raw: Receiver<DesktopEvent>,
    ctx: egui::Context,
) -> Receiver<DesktopEvent> {
    let (tx, rx) = mpsc::channel();
    let _ = std::thread::Builder::new()
        .name("hearth-desktop-wake".into())
        .spawn(move || {
            while let Ok(event) = raw.recv() {
                let _ = tx.send(event);
                ctx.request_repaint();
            }
        });
    rx
}

fn forward_instance_messages(raw: Receiver<String>, ctx: egui::Context) -> Receiver<String> {
    let (tx, rx) = mpsc::channel();
    let _ = std::thread::Builder::new()
        .name("hearth-instance-wake".into())
        .spawn(move || {
            while let Ok(line) = raw.recv() {
                let _ = tx.send(line);
                ctx.request_repaint();
            }
        });
    rx
}
