# Hearth — Architecture

Status: final V1 (M0–M5). Updated 2026-12-21.

## Stack

- Rust 2024 edition, single Cargo package `hearth` (library + binary), built offline from cached crates.
- UI: `eframe`/`egui` 0.38 with glow OpenGL backend, AccessKit, clipboard, Wayland/X11; `egui_extras`
  for syntect syntax highlighting. No webview, JS/TS, Python runtime, HTML frontend, or HTTP client.
- Persistence: SQLite via bundled `rusqlite` (FTS5 enabled); versioned migrations in code. Data root
  from `--data-dir`, then `HEARTH_DATA_DIR`, else XDG data dir `~/.local/share/hearth/`; database
  `hearth.db`.
- Markdown: `pulldown-cmark` → small block AST → egui layout jobs + syntax-highlighted code frames.
  Tight-list inline runs, tables, quotes, fenced code copy, `<br>` inline HTML and gated strikethrough are
  supported; bold uses a stronger text color plus a slight size bump (egui default fonts have no bold face).
- Branding/icon: original `assets/hearth.svg`, rendered via `resvg` for the window icon; original vector
  mark drawn in `widgets.rs` (no copied fonts/images/icons).
- Model stand-in: `providers::ModelProvider` trait + offline deterministic `StubProvider`, seeded by
  conversation/model/prompt/attempt/history length. No network, telemetry, API keys, or model weights.

## Module map

| Module | Responsibility |
|---|---|
| `main` / `lib` | CLI flags (`--data-dir`, `--screenshot`, `--exit-after-screenshot`, `--demo`, `--dark`, `--open-settings`), data-dir resolution, SVG icon, eframe launch |
| `app` | `HearthApp` state, layout, actions, streaming driver, dialogs, export/import dialogs, screenshots |
| `theme` | Light/dark `Palette`, system-theme resolution, egui `Visuals`/typography/spacing application |
| `widgets` | Original Hearth mark painter, accessible sidebar rows, primary/secondary/small buttons, chips |
| `models` | Project, Conversation, Message tree, Settings, SearchHit, HistoryGroup, thread helpers |
| `store` | SQLite migrations, CRUD, branching message tree, FTS5 + LIKE search, settings, transactions |
| `search` | Snippet construction and SQL `LIKE` escaping |
| `providers` | `GenerationRequest`, `ModelProvider` trait, model profiles, deterministic `StubProvider` |
| `markdown` | Markdown AST parser and egui renderer (headings, lists, tables, quotes, code + copy) |
| `export` | Versioned JSON export/import (active thread) and Markdown export/import |
| `demo` | Original sample data used only by `--demo` when the store is empty |

## Data model and invariants

- `projects(id, name, created_at, updated_at)`.
- `conversations(id, title, project_id, pinned, model_id, active_leaf_id, created_at, updated_at)`.
- `messages(id, conversation_id, parent_id, role, content, status, model_id, attempt, created_at, updated_at)`
  — a tree per conversation. The displayed transcript is the root→leaf path from `conversation.active_leaf_id`.
  - Editing a user message creates a new user sibling under the same parent + a new assistant reply.
  - Regenerating creates a new assistant sibling under the same user message with `attempt = max + 1`.
  - `siblings()` preserves insertion order; branch switcher walks `‹ Prev` / `Next ›`, choosing the
    deepest latest assistant descendant as the new active leaf.
  - Deleting a project unassigns its conversations (`project_id = NULL`) and keeps all chats.
  - Conversation delete cascades messages; FTS rows for those messages are removed explicitly.
- `settings(key, value)` stores one sanitized `Settings` JSON document (theme, font scale 0.85–1.3,
  send-on-enter, selected stub model).
- Leftover `streaming` messages found on reopen are normalized to `stopped`.

## Search

- `messages_fts` (FTS5 `unicode61`) is created when bundled SQLite supports it (it does here) and rebuilt
  transactionally on open; message insert/update/delete keep it in sync inside transactions. Queries quote
  each whitespace token as an FTS phrase with prefix matching, so punctuation (`don't`, `foo-bar`) works.
- Conversation titles are matched case-insensitively in Rust (`to_lowercase().contains`), preserving Unicode.
- If FTS5 creation fails, a query errors, or FTS returns no message hits, message search falls back to
  `LIKE` with the same snippets (covers substrings). Failures are logged to stderr.
- Snippets collapse whitespace and center on the first query term (`search::make_snippet`).
- `delete_message` cleans FTS rows for cascaded descendants and repairs `active_leaf_id` transactionally.

## Streaming state machine

1. `submit_composer` creates the user message, titles a `New chat` from the first prompt, creates a
   `Streaming` assistant message under it, and sets the active leaf to that assistant message.
2. `StubProvider::stream` returns deterministic chunks for the request.
3. `pump_stream_once` pops one chunk, appends it to the in-memory message, persists content/status, and
   finalizes to `Complete` when the queue empties (also refreshing sidebar lists).
4. In eframe, `tick_stream(elapsed_ms)` emits due chunks every 16 ms and requests repaint; tests drive
   `tick_stream(u64::MAX)` or `pump_stream_once()` deterministically without sleeping.
5. `stop_stream` keeps partial text and marks the message `Stopped`; `recompute_active_path` updates the
   transcript.
6. Persistence failures during streaming/stop mark the message `Error` and surface a persistent error banner;
   an empty provider reply becomes an `Error` message rather than a stuck stream. Message creation, active-leaf
   updates, user sends, and streams use `Store::create_message_activated` (single transaction).
7. `HearthApp::with_manual_stream()` pauses wall-clock ticking for deterministic kittest runs; production
   ticks every 16 ms.

## UI layout

- Left `Panel` sidebar (284 px, non-resizable): Hearth mark/title, `+ New chat`, search input, Projects
  (`All chats`, project rows, selected-project Rename/Delete), history groups (`Pinned`, `Today`,
  `Yesterday`, `Previous 7 days`, `Older`), footer (`Settings`, `Import`, `Offline`). Sidebar titles clip
  before right-aligned date metadata; search errors show an inline "Search failed" message instead of
  "No results found".
- Main `CentralPanel`: context header (title, project chip, `Pin/Unpin`, `Rename`, `Move`, `Export`,
  `Delete`), dismissible persistent error banner when an operation fails, + either centered hero/composer
  or scrollable transcript + bottom composer.
- Transcript: user bubbles right-aligned with Copy/Edit and optional version controls; assistant messages
  with original Hearth mark, name/status, Markdown rendering, Copy/Regenerate and version controls.
- Composer: multiline text input (Enter to send / Shift+Enter newline by default; configurable), model
  picker, Send or Stop button, shortcut hint, editing banner with Cancel.
- Modals: Settings, Export, Import, New/Rename project, Rename chat, Move to project, Delete confirmation
  (`Delete permanently`, targeting the captured conversation id; restored on failure). Modal TextEdits are
  linked via `labelled_by`; errors surface inline or in the persistent error banner.
- Themes: Light and Dark palettes (warm neutral surfaces, ember accent `#C96442` light / `#E08A63` dark)
  with System detection; original visuals close in layout/spacing to the observed desktop feel.
- Keyboard: Ctrl/Cmd+N new chat, Ctrl/Cmd+K focus search, Esc closes the top dialog / cancels editing.
  Global shortcuts are ignored while a modal is open; Enter is consumed for sending only when sending is
  possible (empty/streaming drafts still accept newlines).
- Accessibility: widgets carry labels; modal TextEdits are linked to visible labels via `labelled_by`;
  ComboBoxes use `ComboBox::new(id, label)`; kittest accessibility checks run on every UI test.

## Export / import

- JSON: `{format:"hearth-export", version:1, exported_at, title, pinned, messages:[{role, content, status, created_at}]}`
  for the current active thread. Import validates format/version/size/message count/non-empty messages, maps
  `streaming`→`stopped`, preserves pinned + timestamps, and creates the conversation plus all messages in one
  transaction (`create_conversation_with_messages`); invalid imports leave conversations unchanged.
- Markdown: `# Title`, then `## You` / `## Hearth` sections; export escapes content lines equal to section
  markers, and import tracks fenced code blocks + unescapes markers and rejects unexpected preamble. Invalid
  imports leave conversations unchanged.

## Data locations and QA flags

- `HEARTH_DATA_DIR` / `--data-dir` override the data root (tests and isolated runs).
- Default: `~/.local/share/hearth/hearth.db`; exports default to `<data-root>/exports/<slug>.<ext>`.
- Demo/QA: `--demo` seeds original sample chats when empty; `--dark` selects the dark theme;
  `--open-settings` opens the settings dialog; `--screenshot FILE.ppm [--exit-after-screenshot]` captures
  the eframe viewport via `Context::request_screenshot`.

## Clean-room notes

No third-party source, assets, copy, fonts, or trademarks are used in the app or repo. REA Evidence IDs
and behavioral summaries live in `docs/JOURNAL.md`, `docs/SPEC.md`, and `docs/evidence/rea/`; raw extracts
stay outside the repo in `~/.cache/hearth-rea/`.


## Expansion architecture (M6+)

### Providers and streaming

- `src/providers/mod.rs` defines `ProviderKind` (`openai` default, `stub`), `ProviderRequest` (model,
  prompt, history turns, `previous_response_id`, system prompt, reasoning effort, tool toggles, vector
  store ids, MCP server configs, `store`, base URL, API key), `ProviderEvent` (`TextDelta`,
  `ReasoningDelta`, `Tool`, `Citation`, `Image`, `Usage`, `Completed`, `Error`), `GenerationHandle`
  (oneshot cancel; cancel on drop) and `spawn_generation`.
- `src/providers/openai.rs` runs one current-thread tokio runtime per worker thread; posts to
  `{base}/responses` via reqwest rustls and parses SSE blocks from a byte buffer. Model discovery uses
  `GET {base}/models`. HTTP/network errors are mapped with status hints, `Retry-After`, body message and
  redaction. No automatic retry of billed generation. `build_responses_body` is pure and unit-tested;
  MCP authorization tokens are sent verbatim and never logged.
- `src/providers/stub.rs` remains the deterministic offline responder; the app drives stub chunks
  synchronously (`StreamKind::Stub`) while live provider events arrive over an mpsc channel
  (`StreamKind::Live`) and are drained each frame.

### Config and secrets (`src/config.rs`)

- `OPENAI_API_KEY` env var takes precedence over stored key; `OPENAI_BASE_URL` overrides base URL.
- Stored key lives in `<data-dir>/secrets.json` written atomically (temp + rename) with `0600`; blank
  saves fail; clearing removes the file. `mask_key` shows only the last four characters.
- `normalize_base_url` requires HTTPS except loopback (`127.0.0.1`, `localhost`, `[::1]`) for tests;
  `redact_secrets` removes the configured key plus generic `sk-…` and `Bearer …` tokens from errors.

### Data model / store migration v2

- `conversations` adds `provider`, `reasoning_effort`, `system_prompt`, `web_search`,
  `image_generation`, `code_interpreter`, `temporary`. `ConversationOptions` carries these on creation
  (`create_conversation_with_options`); `set_conversation_config` updates them together.
- `messages` adds `response_id`, `reasoning`, `usage_input`, `usage_output`, `error`.
  `update_message_result` persists the full result atomically with FTS content sync.
- `Settings` adds `provider`, `model_id`, `reasoning_effort`, `system_prompt`, `base_url`, `web_search`,
  `image_generation`, `code_interpreter`, `code_tool`, `file_search_vector_store_id`; `sanitized`
  trims/clamps and normalizes stub model ids. `ProviderKind` serializes as `openai`/`stub` (accepts
  legacy `open_ai`).
- Attachments directory `<data-dir>/attachments/` is created lazily (generated images saved there in
  M6; richer attachment metadata follows in M7).

### Live chat flow

1. `submit_composer` resolves provider/model; OpenAI requires a configured key and non-empty model
   (missing key/model reports an error before clearing the composer). New chats use
   `ConversationOptions` from settings; edits/regenerates reuse the branch tree.
2. `start_live_assistant_stream` builds history from the branch chain before the user prompt; uses
   `previous_response_id` from the nearest ancestor assistant when the chat is non-temporary, otherwise
   sends full history; temporary chats set `store=false`. It creates the assistant `Streaming` row and
   starts `openai::spawn_generation`.
3. `render_ui` polls the model fetch receiver and drains live events (requesting repaint while active).
   Deltas update in-memory message content/reasoning; tool traces are recorded per message; citations are
   accumulated; images are decoded and saved as PNGs; usage is captured; completion appends a Sources
   Markdown block and persists via `update_message_result`; errors mark the message `Error`, persist the
   error text and show banner + inline error.
4. Stop cancels the worker, keeps partial text, persists `Stopped` with any response id/usage.
5. The transcript renders model id, collapsible reasoning, tool trace box, Markdown content, inline error,
   token usage, and action row.

### UI updates

- Sidebar footer shows provider status (`OpenAI API`, `OpenAI · no key`, or `Offline stub`).
- Empty state guides setup when OpenAI is selected without a key (`Open Settings`), or shows live-ready
  copy once configured; stub copy remains offline.
- Provider-aware composer: stub profile picker or discovered OpenAI model picker + reasoning effort +
  Web/Images/Code toggles + Add API key when missing; Send/Stop hint moved to hover tooltip.
- Settings modal (scrollable) adds provider selector, key status/masked key/password input/save/clear,
  model refresh + note + discovered picker + manual model id, reasoning, base URL (env override note),
  tool toggles/code tool/vector stores, system instructions, stub model picker.
- ComboBox labels are visually separate and linked via `labelled_by` for accessibility; kittest checks
  accessible names on every test.

### Testing (M6)

- `tests/mock_openai.rs` implements a local TCP mock server (full + chunked HTTP responses) and covers
  provider events, errors/redaction, cancellation, model discovery, network failure and four kittest UI
  flows (live streaming/persistence, error rendering, Stop cancel, settings key save/clear + model
  refresh). `tests/live_openai.rs` holds opt-in ignored live tests gated by `HEARTH_LIVE_OPENAI_TEST=1`
  and `OPENAI_API_KEY`. `tests/ui_kittest.rs` saves stub settings so existing flows stay offline.


### M7 additions: attachments, citations, image generation

- `src/attachments.rs`: `Attachment` metadata (`image`/`pdf`/`text`/`generated_image`), validation and
  storage under `<data-dir>/attachments/`, clipboard RGBA→PNG encoding, generated-image saving,
  `provider_inputs` and RGBA loading for UI textures, size formatting. Limits: 10 MB/file, 5 pending
  files, 200 KB text.
- Store migration v3: `attachments` (cascades with conversation/message) and `message_citations`
  (ordered `(title,url)` per message). CRUD: `add_message_attachments`, `list_attachments`,
  `list_message_attachments`, `replace_message_citations`, `list_message_citations`,
  `list_citations_for_conversation`.
- Provider: `ProviderRequest.attachments: Vec<AttachmentInput>` builds Responses content parts
  (`input_text`, `input_image` data URL, `input_file` PDF `file_data`, fenced text). Image-generation
  output items emit `ProviderEvent::Image`.
- App: `pending_attachments` in composer with Attach/Paste image/drag-drop/remove; user messages link
  pending rows transactionally on send (rollback deletes message/conversation and restores pending files
  on failure); attachment-only sends use a fallback prompt and filename title. `attachments` and
  `citations` maps load per conversation; transcript renders right-aligned user thumbnails/chips,
  assistant generated images with captions, clickable http(s) source chips, and bounded-height action
  rows. Generated image events save files, insert attachment rows, and append a caption note.
  Delete conversation removes attachment files; deletion of current chat clears maps. Exports include
  attachment metadata (no paths).
- Tests: `attachments` unit tests; store/export attachment/citation tests; mock OpenAI multimodal body
  and image-event tests; kittest flows for attachment send/delete cleanup, attachment-only send, and
  generated-image persistence/rendering.


### M8 additions: audio and voice

- `src/audio.rs`: WAV decode/encode (hound), linear resampling, PCM16 conversion, Markdown→speech
  cleanup, speech chunking, `AudioPlayback` (miniaudio playback device, 24 kHz stereo f32 callback over
  shared mono queue; one-shot or streaming with pause/resume/clear), `AudioRecorder` (miniaudio capture,
  mono f32 at requested rate, RMS level, drain buffer, 120 s cap), device enumeration and ignored manual
  hardware tests.
- `src/voice.rs`: `spawn_speech` (`/audio/speech`, chunked WAV merge, cancellable worker) and
  `spawn_transcription` (`/audio/transcriptions` multipart, JSON text, cancellable worker) sharing
  redacted error mapping.
- `src/providers/realtime.rs`: `realtime_url`, `RealtimeConfig`, `RealtimeCommand`
  (AppendAudio/Interrupt/Stop), `RealtimeEvent` (Status/OutputAudio/OutputTranscriptDelta/
  InputTranscript/Error/Closed), `spawn` worker with WebSocket connect/session.update/pcm16 audio
  streaming/playback/transcripts/server-VAD + local RMS barge-in; audio devices owned by worker when
  `enable_audio` is true.
- Settings: `tts_model`, `tts_voice`, `stt_model`, `realtime_model`, `realtime_voice`,
  `realtime_enabled`; settings modal tabs General / Voice & audio.
- App: Read aloud action + voice bar (preparing/pause/resume/stop), Dictate recording timer/level bar
  (120 s auto-stop) with transcription append, Voice mode modal (start/status/transcripts/interrupt/
  end/close/errors), graceful missing-key/device errors, composer toolbar layout and 178 px reserve.
- Tests: `tests/mock_voice.rs` (mock HTTP TTS/STT + mock WebSocket Realtime + kittest voice flows);
  ignored manual audio playback/capture check.

### M9 additions: retrieval, hosted tools, background jobs, remote MCP

- `src/retrieval.rs`: cancellable worker threads for Files (`GET/POST/DELETE /files`, multipart
  `purpose=assistants`, 50 MB cap), Vector Stores (`GET/POST/DELETE /vector_stores`, optional
  `file_ids`), and container-generated file download
  (`GET /containers/{container_id}/files/{file_id}/content`, 100 MB cap) saved locally. Resource ids
  are validated (`safe_id`); errors map HTTP/network failures with secret redaction.
- `src/jobs.rs`: background Responses workers — `spawn_create` reuses `openai::build_responses_body`
  with `stream=false`, `background=true`, `store=true`; `spawn_poll` (`GET /responses/{id}`) parses
  status/output/error; `spawn_cancel` (`POST /responses/{id}/cancel`). Result text is extracted from
  message output items.
- Store migration v4: `message_tools`, `message_approvals`, `background_jobs`, `mcp_servers` with CRUD
  and cascade. MCP authorization headers are stored separately in `secrets.json::mcp_authorizations`
  (atomic `0600`, preserved with the OpenAI key) and sent verbatim only in the Responses `mcp` tool.
- Provider: `ProviderRequest.approval_responses` replaces normal input with
  `mcp_approval_response` items alongside `previous_response_id`; `mcp_approval_request` output items
  emit `ProviderEvent::ApprovalRequest` once. Container citations are stored as
  `container:<container_id>:<file_id>` (file citations `file:<file_id>`).
- App: modals for Files & vector stores (list/upload/delete files, create/use/clear/delete stores,
  active store saved in settings), Background jobs (start, poll ~1 s while active, cancel, copy/delete,
  completion toast, persistence), MCP connectors (add/edit/delete, approval policy, password auth
  input, saved-token chip), and hosted-code opt-in confirmation. Transcript renders persisted tool
  trace rows, file/container sources with a **Save <filename>** action for container files (downloads
  to `<data-dir>/downloads/` with sanitized unique names), pending/approved/denied approval cards
  with Approve/Deny, and continuation requests after approval. Launch flags `--open-library`,
  `--open-jobs`, `--open-mcp`, `--confirm-hosted-code`, `--open-conversation` support reproducible QA.
- Tests: `tests/mock_openai.rs` covers retrieval/job/container workers, file-search + shell tool
  traces/citations/save action persistence, MCP approval continuation, library modal active store,
  background job UI completion, hosted-code confirmation, and MCP connector CRUD + protected token;
  provider unit tests cover approval body/events.

### M10 additions: memory, instructions, temporary chats, assistants, canvas, automations

- Store migration v5 adds `memories`, `assistants`, `documents`, `automations`, `automation_runs`
  with CRUD in `Store`; temporary conversations are excluded from `list_conversations` and all
  search paths and can be purged (`list_temporary_conversation_ids`,
  `delete_temporary_conversations`).
- `models.rs`: `Memory`, `Assistant` (serde-default export/import shape), `CanvasDocument`,
  `Automation`, `AutomationRun`; `Settings.memory_enabled`.
- Effective system prompt: non-empty per-chat `system_prompt` overrides global
  `settings.system_prompt`; enabled memories (`settings.memory_enabled` + per-item `enabled`) are
  appended as a saved-memories block for live chat, approval continuation, and automation requests.
- Temporary chats: sidebar entry, banner + header chip, `store:false` requests without
  `previous_response_id`, hidden from history/search, discard confirmation when leaving with
  messages, purge on leave, `Drop`, and startup (`from_store`).
- Assistants modal: local preset CRUD + Use/Edit/Duplicate/Export/Import (JSON in
  `<data-dir>/exports/`); Use updates current chat config or global defaults and shows a header chip.
- Canvas right panel: document picker, title/language/content editor, New/Save/Copy/Export/Delete,
  newest-document auto-select, **Open in canvas** from assistant messages; compact header and narrow
  composer layout when open.
- Automations modal: interval scheduler (1–10080 min), model override, tool toggles, Run now,
  enable/disable, delete, next-run hint, persisted run history; `jobs::spawn_background_run` creates
  a background Responses run and polls with cancellation; render-time `tick_automations` starts due
  runs and reschedules, skipped cycles when key/model missing to avoid error loops.
- Tests: `tests/store_tests.rs` M10 CRUD/temp-hide; `tests/mock_openai.rs` background-run worker
  polling + 8 kittest flows (memory/instructions injection, memory edit/delete, temporary chat
  store:false + confirm discard, startup purge, assistants CRUD/export/import/apply, canvas
  edit/export/open, automations create/run/toggle/persist, scheduled due-run reschedule).

### M11 additions: desktop shell, deep links, command palette, UX polish

- `src/desktop.rs`: `DesktopLink` parser/formatter (`hearth://new`, `new?prompt=…`, `temporary`,
  `chat/<id>`, `settings`, `memory`, `assistants`, `canvas`, `automations`, `jobs`, `library`,
  `mcp`, `voice`, `palette`), `WindowState` load/save (`<data-dir>/window.json`, clamped),
  `InstanceServer` Unix socket (`<data-dir>/hearth.sock`, mode `0600`, line protocol `show` or
  deep-link URL, stale-socket replacement, cleanup on drop) + `forward_to_running`, `ksni` blocking
  tray (`HearthTray` menu/icon/activate) with `TrayHandle`, `notify-rust` `send_notification`, and
  `x11rb` X11 global shortcut (`Ctrl+Alt+Space`, keycode lookup from keymap, poll thread,
  `ShortcutHandle`).
- `src/commands.rs`: `PaletteAction`, `PaletteEntry`, `PROMPT_STARTERS` (6 original prompts),
  `builtin_commands` (15 commands), `palette_entries(query)` all-term case-insensitive filter.
- App/main: `HearthApp::new` enables desktop integration (status lines shown in Settings and logged
  once), polls instance/tray/shortcut events (focus/show, new/temporary chat, quit, palette),
  forwards background-job/automation notifications, tracks viewport geometry and saves on drop.
  `main` forwards to a running instance before launching, restores window size/position from
  `window.json`, accepts positional `hearth://` URI and `--open-palette`. Sidebar **Commands** and
  `Ctrl+Shift+P` open the command palette modal (arrows/Enter/Esc/click, search input labelled
  "Search commands and prompts"); empty state shows four prompt-starter buttons that fill and focus
  the composer. Footer split into actions + status rows.
- Tests: `src/desktop.rs` + `src/commands.rs` unit tests; `tests/desktop_tests.rs` public window
  state test + ignored manual X11 shortcut probe; `tests/mock_openai.rs` 4 M11 kittest flows.

### M12 additions: security hardening and verification

- Network clients (`openai.rs`, `jobs.rs`, `retrieval.rs`, `voice.rs`) disable HTTP redirects
  (`redirect::Policy::none`) so authenticated request bodies (including MCP authorization headers,
  prompts, uploads) are never replayed to another origin; TLS verification remains rustls defaults.
- `config::normalize_base_url` parses with `reqwest::Url` and rejects credentials, queries,
  fragments, whitespace/control characters, and non-loopback HTTP; `redact_secrets` no longer slices
  non-ASCII byte boundaries and `redact_secrets_many` redacts the API key plus all stored MCP
  authorization values from live errors/tool traces/approvals and background job/automation errors.
- MCP connector edits that change the server URL clear the saved authorization unless a new header
  is entered; container citation markers without container ids render a clear non-clickable fallback.
- Local data protection: data directory `0700`, `hearth.db` `0600`, SQLite `secure_delete=ON`,
  WAL checkpoint on temporary-chat purge, orphan staged attachment cleanup on startup and pending
  attachment cleanup on exit; temporary runs/jobs left unfinished are reconciled on startup.
- Robustness: desktop event wake bridge calls `egui::Context::request_repaint` from tray/shortcut/
  instance threads; runtime service errors/disconnections update status and surface errors;
  background job start/cancel/library actions guard single in-flight channels and disable busy UI;
  active jobs without an API key pause polling with a visible error; due automations report missing
  key/model/incomplete statuses and reschedule; realtime worker send/spawn failures emit errors;
  container download cap is enforced while streaming; library responses validate `data` arrays and
  entries; background response ids are validated before polling.
