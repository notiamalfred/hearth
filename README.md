# Hearth

Hearth is a **clean-room, Rust-only native desktop AI chat client** with an original brand. It connects
to the **official OpenAI API** with the user's own API key for real streaming model replies, and keeps a
deterministic offline `StubProvider` for tests/demo. It collects no telemetry and shares no code, assets,
fonts, or copy with any existing product.

Built with `eframe`/`egui` 0.38, SQLite (`rusqlite` bundled), `reqwest` (rustls) + tokio for streaming,
`pulldown-cmark`, and `syntect`.

## Highlights

- Native desktop window (Wayland/X11, glow), no webview or JavaScript runtime.
- Conversations stored locally in SQLite; conversations form a message tree so edits/regenerations create
  switchable branches.
- Live streaming replies from OpenAI models via the Responses API (SSE), with reasoning summaries,
  web/image/code tool toggles, citations, token usage, Stop cancellation, model discovery, and branch-aware
  `previous_response_id` history.
- Secure API key handling: `OPENAI_API_KEY` env var takes precedence over a `0600` local `secrets.json`;
  keys are masked, redacted from errors, and never logged.
- Deterministic streaming replies from an in-process `StubProvider` (offline, no network).
- Markdown rendering: headings, bold/italic, inline code, lists, tables, blockquotes, rules, and fenced
  code blocks with syntax highlighting and **Copy code**.
- Message actions: Copy, Edit user message, Regenerate assistant reply, and branch switcher (`‹ Prev` /
  `Next ›`), plus Stop while a reply streams.
- Sidebar with New chat, full-text search, projects/folders, pinned + recency-grouped history, and project
  assignment.
- Settings: Light/Dark/System appearance, text size (85–130%), Enter-to-send toggle, provider
  (OpenAI API / Offline stub), API key save/clear, base URL, model refresh + picker/manual id, reasoning
  effort, system instructions, tool toggles, code tool, vector store ids, stub model profile.
- Multimodal attachments: native picker (`Attach`), clipboard `Paste image`, drag/drop, image
  thumbnails, PDF/text chips, attachment-only sends, and local cleanup on delete.
- Clickable `Sources` chips for web/URL citations; generated images saved locally and rendered inline
  with captions; exports include attachment metadata (no local paths).
- Voice features: **Read aloud** (OpenAI TTS with Pause/Resume/Stop and voice selection), **Dictate**
  (mic recording → OpenAI STT inserted into the composer with timer/level hint), and an experimental
  **Voice mode** Realtime WebSocket conversation panel (server VAD, transcripts, Interrupt/barge-in)
  enabled from Settings → Voice & audio. Uses system audio devices via miniaudio; missing devices/keys
  show clear errors.
- Retrieval & hosted tools: **Library** modal for Files/Vector Stores (upload/delete files, create
  vector stores, pick the active `file_search` store), persisted tool-trace rows (file search, shell,
  code interpreter, MCP), generated-file **Save** actions for `container_file_citation` downloads, and
  an explicit confirmation before enabling hosted code/shell.
- Background jobs: run deep-research/agent prompts with Responses `background: true`, track
  queued/in-progress/completed/cancelled status, poll results, cancel, copy/delete, and persist jobs
  locally with completion toast.
- Remote MCP connectors: add/edit/delete servers with approval policy and optional authorization
  header (token stored only in `0600` `secrets.json`, sent verbatim to the configured server), plus
  in-transcript Approve/Deny cards that continue the response via `mcp_approval_response`.
- Markdown + JSON export and Markdown/JSON import.
- Memory & instructions: local memories with per-item and master toggles injected into requests
  (with a header `Memory · N` indicator), global instructions in Settings, and per-chat instructions
  from the header **Instructions** dialog.
- Temporary chats: **Temporary chat** entry with warning banner/chip, `store:false` requests, hidden
  from history/search, discard confirmation, and cleanup on leave/exit/startup.
- Custom assistants: local presets (instructions, model/reasoning, tools, vector store) with
  Use/Edit/Duplicate/Export/Import from the **Assistants** dialog.
- Canvas side panel: local Markdown/code documents with picker, editor, Save/Copy/Export/Delete, and
  **Open in canvas** on assistant replies.
- Local automations: interval-scheduled prompts with model/tool options, enable/disable, Run now,
  and persisted run history while Hearth is open (no daemon).
- Markdown + JSON export and Markdown/JSON import.
- Desktop shell: `hearth://` deep links, single-instance forwarding via a `0600` Unix socket,
  persisted window geometry, StatusNotifier tray menu with the original Hearth icon, native
  notifications on background job/automation completion (best effort), and an X11 global shortcut
  (`Ctrl+Alt+Space`) that opens the command palette; availability is reported in Settings.
- Command palette (`Ctrl+Shift+P`, sidebar **Commands**, `hearth://palette`) with 15 commands and six
  original prompt starters; empty-state starter buttons fill the composer.
- Markdown + JSON export and Markdown/JSON import.
- Keyboard shortcuts: `Ctrl/Cmd+N` new chat, `Ctrl/Cmd+K` focus search, `Ctrl/Cmd+Shift+P` command
  palette (global `Ctrl+Alt+Space` on X11), `Esc` close dialog/cancel edit, `Enter` send /
  `Shift+Enter` newline (or `Ctrl+Enter` when configured).

## Screenshots

| Empty state | Chat (light) |
|---|---|
| ![Empty state](docs/evidence/screenshots/m3_empty_hero.png) | ![Chat light](docs/evidence/screenshots/m3_chat_light.png) |

| Chat (dark) | Settings (V1) |
|---|---|
| ![Chat dark](docs/evidence/screenshots/m3_chat_dark.png) | ![Settings](docs/evidence/screenshots/m3_chat_settings.png) |

| OpenAI connected (mock launch) | OpenAI settings & model discovery |
|---|---|
| ![OpenAI connected](docs/evidence/screenshots/m6_mock_connected.png) | ![OpenAI settings](docs/evidence/screenshots/m6_mock_settings.png) |

| Attachment & vision UI | Generated image, sources & reasoning (dark) |
|---|---|
| ![User attachment](docs/evidence/screenshots/m7_user_attachment.png) | ![Generated image dark](docs/evidence/screenshots/m7_attachments_dark.png) |

| Voice mode panel | Voice & audio settings |
|---|---|
| ![Voice modal](docs/evidence/screenshots/m8_voice_modal.png) | ![Voice settings](docs/evidence/screenshots/m8_voice_settings.png) |

| Files & vector stores | Background jobs |
|---|---|
| ![Library](docs/evidence/screenshots/m9_library.png) | ![Jobs](docs/evidence/screenshots/m9_jobs.png) |

| MCP connectors | Hosted code confirmation |
|---|---|
| ![MCP](docs/evidence/screenshots/m9_mcp.png) | ![Code confirm](docs/evidence/screenshots/m9_code_confirm.png) |

| Tool traces, sources & MCP approval |
|---|
| ![Tools and approval](docs/evidence/screenshots/m9_tools_approval.png) |

| Memory | Chat instructions |
|---|---|
| ![Memory](docs/evidence/screenshots/m10_memory.png) | ![Chat instructions](docs/evidence/screenshots/m10_instructions.png) |

| Assistants | Canvas side panel |
|---|---|
| ![Assistants](docs/evidence/screenshots/m10_assistants.png) | ![Canvas](docs/evidence/screenshots/m10_canvas.png) |

| Automations | Temporary chat |
|---|---|
| ![Automations](docs/evidence/screenshots/m10_automations.png) | ![Temporary chat](docs/evidence/screenshots/m10_temporary_chat.png) |

| Command palette | Prompt starters |
|---|---|
| ![Command palette](docs/evidence/screenshots/m11_palette.png) | ![Prompt starters](docs/evidence/screenshots/m11_starters.png) |

| Deep link from second instance (`hearth://memory`) |
|---|
| ![Deep link](docs/evidence/screenshots/m11_deeplink_memory.png) |

## Quick start

```bash
# Build (use -j 1 on low-memory hosts to avoid linker OOM)
cargo build -j 1 --release

# Run with isolated data; add your key in Settings or via env
OPENAI_API_KEY=sk-... HEARTH_DATA_DIR=$(mktemp -d) cargo run -j 1 --release

# Offline stub mode from the UI: Settings → Provider → Offline stub
# Optional demo data / flags
cargo run -j 1 --release -- --data-dir /tmp/hearth-demo --demo
cargo run -j 1 --release -- --data-dir /tmp/hearth-demo --demo --dark
```

`OPENAI_API_KEY` is read from the environment first; alternatively save a key in Settings (stored in
`<data-dir>/secrets.json` with `0600` permissions). `OPENAI_BASE_URL` overrides the default
`https://api.openai.com/v1`. Without a key, Hearth shows setup guidance instead of crashing.

Data lives in `~/.local/share/hearth/hearth.db` by default (override with `--data-dir` or
`HEARTH_DATA_DIR`). Exports are written wherever you choose in the Export dialog; the default path is
`<data-dir>/exports/<title-slug>.md` (or `.json`).

## Development

```bash
cargo test -j 1 --all                              # unit/store/stub/export/mock OpenAI/kittest tests
cargo clippy -j 1 --all-targets -- -D warnings
cargo fmt --check
tools/cleanroom-check.sh                           # brand/secret/dependency guard
# Opt-in live tests (skipped without both env vars):
HEARTH_LIVE_OPENAI_TEST=1 OPENAI_API_KEY=... cargo test -j 1 --test live_openai -- --ignored --nocapture
```

Documentation:

- `docs/JOURNAL.md` — findings, hypotheses, decisions, reasoning, skills/plugins used, gate evidence.
- `docs/SPEC.md` — REA-derived behavioral requirements (Observed/Inferred/Design choice/Unknown).
- `docs/PLAN.md` — milestones and gates.
- `docs/DESIGN.md` — architecture and data model.
- `docs/PARITY.md` — feature parity matrix, partial/unsupported surfaces, and live-test status.
- `docs/evidence/rea/` — REA Evidence IDs, summaries, and obligation ledger (raw extracts stay outside the
  repo in `~/.cache/hearth-rea/`).

## Scope and limitations

Completed through M12: core chat client, branching/search/projects/export, official OpenAI API streaming
provider with model discovery, secure key storage, settings/composer controls, tools toggles, multimodal
attachments/vision, clickable citations, inline image generation, read-aloud TTS, dictation STT,
experimental Realtime voice mode, files/vector stores library, hosted shell/code confirmation and
tool traces, generated-file save actions, background Responses jobs, remote MCP connectors with
approval continuation, local memory and instructions, temporary chats, custom assistants, canvas
documents, local scheduled automations, desktop shell/deep links/single instance/window restore/
tray/notifications/global shortcut, command palette, prompt starters, and mock/kittest coverage.
M12 added security hardening (redirect blocking, URL validation, multi-secret redaction, `0700`/`0600`
local storage, secure delete, streaming download cap), robustness fixes from review agents, and the
`docs/PARITY.md` feature parity matrix. Live API smoke tests remain opt-in and were skipped in this
environment because `OPENAI_API_KEY` was not set; see `docs/PARITY.md` for the full matrix.

Unsupported app-only surfaces (documented, not faked): ChatGPT subscription/account login, private
ChatGPT backends, cloud conversation sync, shared chat links, custom GPT store, billing/plan screens,
server-side ChatGPT memory, and product-only features not in the public API. Live tests are opt-in and
require `OPENAI_API_KEY`; without a key they are explicitly skipped. The signed-in layout of the
reference desktop app was not runtime-observed without credentials; Hearth uses its own palette, mark,
copy, and native rendering.
