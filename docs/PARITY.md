# Hearth — Feature Parity Matrix

Hearth is an original Rust-only native desktop AI chat client inspired by the desktop chat
experience. It connects only to the **official OpenAI API** with the user's own API key (or to a
user-configured compatible base URL for proxies/tests), plus the offline deterministic
`StubProvider`. It is not affiliated with or endorsed by OpenAI and ships no OpenAI code, assets,
fonts, or copy.

Legend: **Implemented** = working in Hearth and covered by automated tests and/or real isolated
launches; **Partial** = useful subset implemented with documented gaps; **Unsupported** =
intentionally not implemented because it requires ChatGPT account/private-backend access, a
different product surface, or a platform not targeted here.

Automated gate evidence lives in `docs/JOURNAL.md` (E001–E012). Live API tests are opt-in
(`HEARTH_LIVE_OPENAI_TEST=1` + `OPENAI_API_KEY`) and were skipped in this environment because no
`OPENAI_API_KEY` was present; all network paths below are covered by mock HTTP/SSE/WebSocket tests.

## Core chat and organization

| Surface | Status | Hearth behavior / notes | Verification |
|---|---|---|---|
| Native desktop chat window | Implemented | `eframe`/`egui` window with original Hearth mark, light/dark/system themes, font scale, Enter-to-send option | H-001, H-015, H-016; V1 screenshots |
| Streaming model replies | Implemented | OpenAI Responses API SSE (`POST /v1/responses`), text/reasoning deltas, usage, completion | H-026, H-027; `tests/mock_openai.rs` |
| Models discovery and selection | Implemented | `GET /v1/models`, sorted chat-model preference, manual model id fallback, per-chat model/reasoning | H-027; `mock_openai` UI tests |
| Conversations, branching, edit/regenerate | Implemented | SQLite message tree, sibling branches (`Prev`/`Next`), edit user message, regenerate assistant | H-009, H-011; store + UI tests |
| Streaming stop/cancel | Implemented | `Stop` cancels the worker promptly; partial reply kept as `Stopped` | H-009, H-026; cancel tests |
| Search, pin, rename, projects | Implemented | SQLite FTS5 with LIKE fallback, title/message search, project assignment/filter, pinning, confirm delete | H-013, H-014, H-019 |
| Export / import | Implemented | Markdown + JSON export with attachment metadata (no paths); JSON import + best-effort Markdown import | H-017; `tests/export_tests.rs` |
| Offline deterministic stub | Implemented | `StubProvider` available in Settings; normal tests never spend API credits | H-031; `tests/stub_tests.rs` |

## Multimodal input and output

| Surface | Status | Hearth behavior / notes | Verification |
|---|---|---|---|
| Image, PDF, and text attachments | Implemented | Native picker (`Attach`), clipboard image paste, drag/drop; 10 MB/file, 5 pending, 200 KB text; copied to local attachment store; sent as `input_image`/`input_file`/fenced text; attachment-only sends supported | H-033; `mock_openai` attachment kittest flows |
| Inline image generation | Implemented | `image_generation` hosted tool toggle; generated PNGs saved locally, linked to message, rendered inline with caption | H-034; `mock_openai` image event/kittest |
| Web search and citations | Implemented | `web_search` hosted tool toggle; URL/file/container citations persisted and rendered; http(s) links clickable; container files offer `Save <filename>` download to `<data-dir>/downloads/` | H-034, H-039; `mock_openai` |
| Earlier-turn attachment resend | Partial | Uses stored `previous_response_id` for non-temporary chats; if a stateless fallback is needed, earlier attachments are not re-uploaded (text history only) | F43; documented limitation |
| Generated file save actions | Implemented | `container_file_citation` uses `GET /containers/{container_id}/files/{file_id}/content`, sanitized unique local filename, 100 MB cap | H-039; `mock_openai` |

## Hosted tools, retrieval, and background work

| Surface | Status | Hearth behavior / notes | Verification |
|---|---|---|---|
| Files & vector stores library | Implemented | List/upload/delete files (`purpose=assistants`, 50 MB cap), create/list/delete vector stores, choose active store for `file_search`, render file citations | H-038, H-042; `mock_openai` |
| Hosted code interpreter / shell | Implemented | Off by default; explicit confirmation modal before enabling; `code_interpreter` or `shell` tool; traces render status + commands/arguments/output | H-039; `mock_openai` kittest/screenshot |
| Tool trace display | Implemented | Persists file search, shell, code interpreter, MCP, and function call traces per assistant message; reopens with chat | H-042; `mock_openai` |
| Background Responses jobs | Implemented | `background:true`, `store:true`, `stream:false`; Jobs modal starts, polls, cancels, copies/deletes, persists locally; completion/failure notifications when desktop integration is available | H-040; `mock_openai` |
| Remote MCP connectors | Implemented | Add/edit/delete server label/URL/approval policy; optional authorization header stored only in `0600` `secrets.json::mcp_authorizations` and sent verbatim to the configured server; approval cards Approve/Deny continue with `mcp_approval_response` + `previous_response_id` | H-041; `mock_openai` |
| Local stdio MCP servers | Unsupported | Hearth sends the Responses `mcp` remote-tool config; it does not host local stdio MCP processes | F58 |
| Hosted browser/computer-use operators | Unsupported | No browser automation or computer-use tool surface is implemented | Scope decision |

## Voice and audio

| Surface | Status | Hearth behavior / notes | Verification |
|---|---|---|---|
| Read aloud (TTS) | Implemented | `POST /audio/speech` WAV chunks (≤3800 chars), merged and played via miniaudio; Pause/Resume/Stop; voice/model settings | H-036; `tests/mock_voice.rs`; manual audio check |
| Dictation (STT) | Implemented | 16 kHz recording (120 s cap), `POST /audio/transcriptions` multipart, text appended to composer; timer and level bar | H-036; `tests/mock_voice.rs`; manual audio check |
| Realtime voice mode | Implemented (experimental) | WebSocket `gpt-realtime`, session config, PCM16 audio streaming, server VAD, transcripts, Interrupt and RMS barge-in (`response.cancel`); requires API/model access and audio devices | H-037; `tests/mock_voice.rs`; manual device check |
| Live TTS/STT/Realtime calls | Untested live here | Skipped without `OPENAI_API_KEY`; mock protocol tests pass | E012; live test skips |

## Memory, customization, and local productivity

| Surface | Status | Hearth behavior / notes | Verification |
|---|---|---|---|
| Saved memory | Implemented (local) | SQLite memories with per-item enable + master toggle; enabled memories injected into instructions; header `Memory · N` indicator; add/edit/delete in Memory modal | H-044; `mock_openai` |
| Server-side ChatGPT memory | Unsupported | Memory is local to Hearth and only sent with requests; Hearth does not use a ChatGPT account memory store | Scope decision |
| Global custom instructions | Implemented | Settings **Global instructions**; copied into new chats and used for automations | H-045; `mock_openai` |
| Per-chat instructions | Implemented | Header **Instructions** modal; non-empty chat instructions override global instructions | H-045; `mock_openai` |
| Temporary chats | Partial (ephemeral behavior) | Hidden from history/search, requests use `store:false` with no `previous_response_id`/full history, warning banner/chip, discard confirmation, purge on leave/exit/startup including files. Active temporary rows exist transiently in local SQLite while the session is open for branching/attachment machinery | H-046; store + `mock_openai` |
| Custom assistants | Implemented (local presets) | Name/description/instructions/model/reasoning/tools/code tool/vector store; Use applies to current chat or defaults; edit/duplicate/delete/JSON export/import | H-047; `mock_openai` |
| Custom GPT store / sharing | Unsupported | Assistants are local JSON-exportable presets, not published GPTs or a directory | Scope decision |
| Canvas / documents | Implemented (local) | Right-side panel with persisted Markdown/code documents, picker, editor, Save/Copy/Export/Delete, **Open in canvas** from replies; export to `<data-dir>/exports/` | H-048; `mock_openai`; screenshot |
| Live collaborative canvas / version history | Unsupported | Local single-user documents only; no cloud sync, comments, or version timeline | Scope decision |
| Scheduled automations | Partial | Interval-based local prompts (1–10080 min) with model override, tool toggles, enable/disable, Run now, persisted run history via background Responses API. Runs only while Hearth is open; no daemon, cron expressions, or wall-clock time-of-day scheduling | H-049; `mock_openai` |

## Desktop integration and UX

| Surface | Status | Hearth behavior / notes | Verification |
|---|---|---|---|
| `hearth://` deep links | Implemented | `new`, `new?prompt=`, `temporary`, `chat/<id>`, settings/memory/assistants/canvas/automations/jobs/library/mcp/voice/palette; validated/percent-decoded | H-050; `desktop` unit tests + kittest + live proof |
| Single instance | Implemented | `0600` Unix socket `<data-dir>/hearth.sock`; later instances forward `show`/deep link and exit; stale socket replaced; socket cleaned on exit | H-051; unit tests + live two-process verification |
| Window geometry restore | Implemented | `<data-dir>/window.json` inner size + outer position (clamped), saved on exit unless maximized | H-052; tests + live launch |
| System tray | Implemented (best effort) | StatusNotifierItem via `ksni` (`Open Hearth`, `New chat`, `New temporary chat`, `Quit Hearth`, original icon); startup status in Settings; no blocking if host/watcher absent | H-053; tray unit tests + live "active" status |
| Native notifications | Implemented (best effort) | `notify-rust` D-Bus notifications for background job/automation completion/failure using title/name only; errors ignored gracefully; display not visually confirmed here | H-053; code path + live enabled status |
| Global shortcut | Partial (X11 only) | `Ctrl+Alt+Space` grabs on X11 via `x11rb` and opens the command palette; Wayland/headless fall back with a status line. Grab succeeded live; synthetic XTEST events did not trigger passive grabs in this display, so physical keypress was not confirmed interactively | H-053; unit + kittest event path, manual probe recorded |
| Command palette | Implemented | Sidebar **Commands**, `Ctrl+Shift+P`, `hearth://palette`, tray/shortcut; filters 15 commands + 6 prompts by all terms; Up/Down/Enter/Esc/click | H-054; `mock_openai` + `commands` tests + screenshot |
| Prompt starters | Implemented | Four empty-state starter buttons fill/focus composer; six original prompts searchable in palette | H-055; `mock_openai` + screenshot |
| Drag/drop/paste files | Implemented (attachments) | Files dropped anywhere are staged into attachments; clipboard image paste; native picker; not a generic drag-out/document-drop surface | H-033, H-042 |
| Tray/desktop on macOS & Windows | Unsupported | Linux desktop integration targeted (X11/Wayland; shortcut X11-only); other platforms not built/exercised | Host limitation |
| Themes/accessibility | Implemented | Light/Dark/System, font scaling, labelled controls, kittest accessibility checks enabled across UI tests | H-015, H-020, H-035 |

## Account and ChatGPT-app-only surfaces (explicitly unsupported)

These require ChatGPT subscription/account authentication or private backends, which Hearth never
implements, scrapes, or reuses credentials for:

- ChatGPT account/subscription sign-in, login/session management, and credential reuse from any
  installed app.
- Private ChatGPT/account backend endpoints or undocumented web APIs.
- Cloud conversation sync across devices, shared chat links, and public share pages.
- Custom GPT store, GPT discovery/ranking, and hosted GPT publishing.
- Billing, subscription plans, usage/credit dashboards, and account profile management.
- Server-side ChatGPT memory and account-level personalization.
- Product-only experiences not exposed by the public OpenAI API (including any proprietary model
  routing, product-exclusive UI features, and client-only web browsing/scraping).

Hearth also intentionally does **not** include telemetry/analytics, webview/JS/Python runtimes, or
copied OpenAI source, UI art, fonts, audio, logo, or product copy.

## Known minor limitations (post-audit)

- Multiple `mcp_approval_request` items in a single response are each continued with one
  `mcp_approval_response` per continuation rather than batching all decisions.
- Opening a search hit from a temporary chat defers the discard confirmation but does not carry the
  hit's target branch/scroll position into the reopened permanent conversation.
- Active temporary chats use transient local SQLite rows (hidden/purged; see Temporary chats above).

## Live verification status

- `OPENAI_API_KEY` was absent in this environment for M6–M12, so the opt-in live tests printed
  `SKIP: OPENAI_API_KEY is not set` and made no network requests.
- Mock HTTP/SSE/WebSocket tests cover request shapes, streaming events, approvals, file/vector
  store flows, background jobs, voice protocols, realtime protocol, redaction, and error mapping.
- Manual X11 verification covered: startup statuses (single instance listening, tray active,
  shortcut grab accepted, notifications best-effort), window state file creation and socket
  cleanup, two-process single-instance deep link forwarding, command palette and prompt-starter UI,
  and visual layout inspection across milestones M3–M11.
- To run live smoke tests when a key is available:
  `HEARTH_LIVE_OPENAI_TEST=1 OPENAI_API_KEY=... cargo test -j 1 --test live_openai -- --ignored --nocapture`
  (covers model discovery and a streaming response; wider feature smoke remains manual via the app
  with a configured key).
