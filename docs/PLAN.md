# Hearth — Step-by-step Plan

Living plan derived from the approved plan. Gates are backed by command output, test logs, or
screenshots recorded in `docs/JOURNAL.md` (`E#` entries).

| Milestone | Status | Gate evidence |
|---|---|---|
| M0 — Governance and runnable skeleton | Done | E001 |
| M1 — REA evidence and behavioral spec | Done | E002 |
| M2 — Domain model, SQLite store, StubProvider | Done | E003 |
| M3 — Native UI shell and chat core | Done | E004 |
| M4 — History, projects, search, settings, export | Done | E005 |
| M5 — Verification, clean-room audit, documentation | Done | E006 |
| M6 — Rules update, network core, real streaming chat | Done | E007 |
| M7 — Multimodal attachments, vision, web search, image generation, visual polish | Done | E008 |
| M8 — Voice and audio | Done | E009 |
| M9 — Retrieval, hosted tools, background research, MCP | Done | E010 |
| M10 — Memory, custom instructions, temporary chats, assistants, canvas, automations | Done | E011 |
| M11 — Desktop shell and UX parity | Done | E012 |
| M12 — Security audit, full verification, documentation, parity matrix | Done | E013 |

## Milestone details

### M0 — Governance and runnable skeleton
- Project skeleton (`Cargo.toml`, `.gitignore`, `src/lib.rs`, `src/main.rs`, original icon asset).
- `CLAUDE.md`, `docs/{JOURNAL,PLAN,DESIGN,SPEC}.md`, evidence dirs, `tools/cleanroom-check.sh`.
- Hearth section appended to global `~/.claude/CLAUDE.md`.
- **Gate:** offline build/tests/clippy/fmt, isolated launch screenshot, cleanroom check; **E001**.

### M1 — REA evidence and behavioral spec
- Static REA inventory/analysis of `/usr/lib/chatgpt/resources/app.asar` and selected webview sources;
  raw outputs in `~/.cache/hearth-rea/`.
- Isolated unauthenticated runtime observation (snapshot real profile dirs before/after; unchanged).
- Original-wording `docs/SPEC.md` tagged Observed/Inferred/Design choice/Unknown; evidence summary and
  equivalent obligation ledger under `docs/evidence/rea/`.
- **Gate:** 24 requirements tagged and mapped; real profiles untouched; clean room intact; **E002**.

### M2 — Domain model, SQLite store, StubProvider (TDD)
- Domain types/thread helpers; SQLite migrations/CRUD/FTS5+LIKE search/settings; deterministic
  `StubProvider` with varied Markdown/code templates and attempt-dependent regeneration; JSON/Markdown
  export/import.
- **Gate:** TDD red confirmed, 20 tests green offline, clippy/fmt clean; **E003**.

### M3 — Native UI shell and chat core
- eframe layout (sidebar, header, hero, transcript, composer, settings modal), light/dark themes,
  Markdown AST renderer with syntect code blocks + Copy code, streaming/stop/regenerate/edit/branch flows.
- **Gate:** kittest flows + isolated real-launch screenshots, cleanroom/fmt/clippy clean; **E004**.

### M4 — History, projects, search, settings, export
- Pinned + recency history groups; project CRUD/filter/assignment; search with snippets/jump/empty state;
  settings persistence; Markdown/JSON export/import; delete confirmations; keyboard shortcuts.
- **Gate:** 29 total tests incl. 6 kittest UI tests, restart persistence, cleanroom/audit clean; **E005**.

### M5 — Verification, clean-room audit, documentation
- Full test/lint/cleanroom gates; release build + isolated launch; visual inspection of screenshots;
  ECC review agents (`ecc:rust-reviewer`, `ecc:silent-failure-hunter`) and fixes; dependency audit; REA
  obligation review (equivalent ledger; tool limitation documented); final docs and global CLAUDE.md
  check.
- **Gate:** all checks green; every SPEC obligation verified/deferred/unresolved; final **E006**.


## Expansion milestones (approved plan)

Phased expansion to an OpenAI-backed desktop client (official API with the user's own key; Hearth
branding; Rust-only). Full milestone detail and gates live in `docs/JOURNAL.md` and the approved plan.

### M6 — Rules update, network core, real streaming chat (Done, E007)
- Governance/cleanroom updates for network + secret policy; online crates (reqwest rustls, tokio,
  futures-util, base64, mime_guess, image); config/secrets module; OpenAI Responses SSE client + model
  discovery; provider-event streaming with Stop cancellation; branch-aware history/previous_response_id;
  secure Settings UI and provider-aware composer; mock HTTP/SSE integration and kittest tests; real
  stub/mock launches with screenshots; opt-in live tests (skipped, no key).
- **Gate:** 63 tests passed, clippy/fmt/cleanroom clean, screenshots recorded; **E007**.

### M7 — Multimodal attachments, vision, web search, image generation, visual polish (Done, E008)
- File picker/drag-drop/paste images; validation/size limits; copy into `<data-dir>/attachments/`;
  composer chips, transcript thumbnails, delete cleanup; Responses `input_image` / `input_file`.
- Web search citations rendered as clickable source chips/links; image generation saved locally and
  shown inline with actions; visual polish under Hearth palette/branding.
- **Gate:** mock vision/web/image tests + kittest + screenshots; clippy/fmt/cleanroom; JOURNAL.

### M8 — Voice and audio (Done, E009)
- Read-aloud TTS (`/v1/audio/speech`) with play/pause/stop and voice selection; dictation STT
  (`/v1/audio/transcriptions`) into composer with record/stop controls; Realtime WebSocket voice
  conversation mode behind a toggle; fixture/mock tests; graceful fallback with no audio device.
- **Gate:** tests/clippy/fmt, hardware checks recorded honestly, JOURNAL.

### M9 — Retrieval, hosted tools, background research, MCP
- Files/vector stores UI and `file_search`; hosted shell/code tool opt-in with confirmation and outputs;
  background Responses jobs list/status/cancel with persistence and notifications; remote MCP connectors
  with secure headers/auth, approval UI, and tool trace view.
- **Gate:** mock tests for citations/shell/jobs/MCP approvals, clippy/fmt/cleanroom, JOURNAL.

### M10 — Memory, instructions, temporary chats, assistants, canvas, automations
- Local memory store/UI injected per user control; global/per-chat instructions; temporary chats
  (`store:false`, excluded from history, warning); custom assistants CRUD; canvas/document side panel;
  local scheduled tasks/automations with run history.
- **Gate:** tests + screenshots + JOURNAL.

### M11 — Desktop shell and UX parity
- Tray/menu, native notifications, global shortcut, single instance, `hearth://` deep links, window state
  restore, drag/drop/paste across app; command palette, prompt starters/library, full keyboard/a11y,
  theme/error/loading/empty polish.
- **Gate:** headless tests + Linux desktop verification/screenshots + JOURNAL.

### M12 — Security audit, full verification, documentation, parity matrix
- Full gates; updated cleanroom/secret checks; ECC review agents and fixes; opt-in live smoke recorded or
  explicitly skipped; SPEC/DESIGN/README/JOURNAL/global CLAUDE.md updated; unsupported ChatGPT-app
  surfaces documented (account/subscription login, cloud sync, shared links, GPT store, billing,
  server-side memory, product-only features not in the public API).
- **Gate:** all automated gates green, live results or skips recorded, docs complete.
