# Hearth Journal

Living, append-only record of findings, hypotheses, the step-by-step plan, reasoning/decisions, open
questions, skills/plugins used, and test evidence. Conventions: `F#` finding, `H#` hypothesis (+ verdict),
`D#` decision, `E#` evidence entry, `OQ#` open question. Dates are UTC.

## Current status

| Milestone | Status | Gate evidence |
|---|---|---|
| M0 Governance and runnable skeleton | Done | E001 |
| M1 REA evidence and behavioral spec | Done | E002 |
| M2 Domain model, SQLite store, StubProvider | Done | E003 |
| M3 Native UI shell and chat core | Done | E004 |
| M4 History, projects, search, settings, export | Done | E005 |
| M5 Verification, clean-room audit, docs | Done | E006 |

---

## 2026-12-21 — Initial research, plan, and M0 start

### User request and clarified constraints

- Use REA to rebuild the ChatGPT app **without the AI models**, making substantial use of other Claude
  Code skills/plugins, asking until clear, creating a global `CLAUDE.md`, and recording every finding,
  hypothesis, step-by-step plan, and reasoning step.
- Clarified decisions: **Rust-only**; **eframe/egui native desktop**; **core chat client** scope;
  **deterministic in-process StubProvider**; **close visual replica with own assets/copy/brand**;
  **isolated, unauthenticated REA runtime capture only**; original brand **Hearth** at
  the Hearth project directory.

### Findings

- **F1 — Target artifact.** Installed Debian package `chatgpt` version `26.1215.41732`
  (`/usr/lib/chatgpt`, owner OpenAI) is an Electron/Codex-derived desktop app:
  `/usr/lib/chatgpt/resources/app.asar` (~30 MB, 876 entries) holds the main process
  (`early-bootstrap.js`, `app-server-host.js`, `preload.js`, `sqlite-writer.js`,
  `chat-search-worker.js`, `document-search-worker.js`, native modules) and
  `/usr/lib/chatgpt/resources/webview.asar` (~439 MB, 15,328 entries) holds the production web UI
  (`webview/index.html`, `webview/assets/...`). The launcher `/usr/bin/chatgpt` symlinks to
  `/usr/lib/chatgpt/codex-launcher`, which execs `/usr/lib/chatgpt/ChatGPT`. *(Observed by package
  metadata and ASAR header inspection; to be formalized with REA Evidence IDs in M1.)*
- **F2 — Existing user data locations.** `~/.config/Codex` and `~/.codex` contain the user's real app
  profile/state. They are off-limits and must never be read or modified by this project. *(Observed from
  directory listings only; no contents inspected.)*
- **F3 — Environment.** Linux/Wayland (`DISPLAY=:0`, `WAYLAND_DISPLAY=wayland-0`); rustc/cargo 1.99.1;
  Node 26.15.1; Python 3.14.7; Chrome and Playwright browsers present; `spectacle`/`import` available for
  screenshots. REA 7.2.0 installed; JS/Electron/web tools available; Ghidra 12.0.4 is too old for REA's
  native provider but native decompilation is not needed. Wakaru is not installed, so REA JS source
  recovery is unavailable without separate approval.
- **F4 — Offline crate cache.** Cargo registry cache already contains eframe/egui/egui_extras 0.38.1,
  egui_kittest 0.38.1, rusqlite 0.44.0, pulldown-cmark 0.13.6, syntect 5.3.0, resvg 0.51.0,
  tiny-skia 0.12.0, serde/serde_json, uuid, thiserror, anyhow, clap, dirs, time, tempfile. No network
  crate is needed.
- **F5 — Local Rust precedent.** `~/cairn` (read-only reference, not modified or copied) uses the same
  governance shape: `CLAUDE.md`, `docs/{JOURNAL,PLAN,DESIGN,SPEC}.md`, `tools/cleanroom-check.sh`,
  eframe/egui + rusqlite + deterministic stub. Hearth mirrors the conventions but is an independent,
  original codebase.

### Hypotheses

- **H1 — REA static analysis will be sufficient for core UX structure.** The Electron main bundle and the
  webview JS/CSS bundles should expose enough routes/components/strings/persistence facts to specify the
  core chat, history, projects, search, and settings surfaces. Verdict: pending M1.
- **H2 — Signed-in surfaces are not directly observable without credentials.** We expect the installed app
  to show a sign-in/onboarding wall in an isolated profile. If so, sign-in-gated details will come from
  static evidence and be marked inferred/unknown rather than guessed. Verdict: pending M1.
- **H3 — rusqlite bundled SQLite may or may not include FTS5.** The store will attempt FTS5 and fall back
  to `LIKE` search while keeping behavior identical; this will be tested in M2. Verdict: pending M2.

### Decisions

- **D1 — Rust-only native desktop.** Single Cargo package `hearth`, edition 2024, eframe/egui 0.38
  (glow) with AccessKit, clipboard, Wayland/X11 support; no webview, JS/TS, Python runtime, or HTML
  frontend. *Reason: user requirement + cached crates + native desktop match.*
- **D2 — Original brand and visuals.** App name **Hearth**, original SVG/vector mark and copy, close
  layout/spacing/feel inspired by observed ChatGPT desktop UI, with no OpenAI assets/text/code/fonts/logo
  imported. *Reason: user selected "close visual replica, own assets"; clean-room rule.*
- **D3 — Offline deterministic responder.** `ModelProvider` trait plus in-process `StubProvider` seeded
  by prompt/conversation/attempt, emitting chunked stream events; no network crates, telemetry, API keys,
  or model weights. *Reason: user requirement "without the AI models" + Rust-only + offline.*
- **D4 — Core chat scope for V1.** Conversations, streaming stub replies, Markdown + highlighted code
  blocks + copy, edit/regenerate/stop/branch, sidebar history, projects/folders, search, settings/theme,
  SQLite persistence, Markdown/JSON export/import. Desktop shell extras (tray, notifications, global
  shortcuts, deep links, attachments), agent/workspace, canvas, and voice are out of scope for V1.
  *Reason: user selected core chat client scope.*
- **D5 — REA evidence-only boundary.** Raw REA extracts/evidence bundles live in `~/.cache/hearth-rea/`;
  repo keeps only summaries, Evidence IDs, and minimal identifiers. Runtime observation may launch the
  installed app only with throwaway profile/XDG dirs and no sign-in; real profile dirs are snapshotted
  before/after and no writes are tolerated. *Reason: clean-room + user-approved runtime boundary.*
- **D6 — Data model choice (proposed).** SQLite via bundled `rusqlite`; data root from `HEARTH_DATA_DIR`,
  else XDG data dir `~/.local/share/hearth/`; `hearth.db` holds projects, conversations, messages
  (parent-linked tree for edit/regenerate/branch versions), and settings. *Reason: local persistence,
  test isolation, mirrors precedent.*
- **D7 — Governance docs and global entry.** Project `CLAUDE.md` + `docs/{JOURNAL,PLAN,DESIGN,SPEC}.md` +
  `docs/evidence/` + `tools/cleanroom-check.sh`; append "Hearth project" section to
  `~/.claude/CLAUDE.md`. *Reason: user request to create global CLAUDE.md and record every finding,
  hypothesis, plan step, and reasoning.*

### Open questions

- **OQ1 — Exact layout, wording, and control inventory of signed-in UI.** Pending M1 static REA evidence;
  any unobserved detail will be tagged inferred/unknown in `docs/SPEC.md`.
- **OQ2 — Whether `capture_electron_scenario` can launch the installed app with an isolated profile on
  this Wayland host.** Pending M1 runtime attempt; fallback is static-only with documented limitation.
- **OQ3 — Whether bundled SQLite includes FTS5.** Pending M2 test; fallback LIKE search planned.

### Evidence

- **E000 — Plan approval.** Approved plan saved at
  the local approved expansion plan on 2026-12-21.
- **E001 — M0 gate (2026-12-21).** `cargo build --offline` succeeded; `cargo test --offline --all` passed 2/2 unit tests (data-dir override, SVG icon render); `cargo clippy --offline --all-targets -- -D warnings` clean; `cargo fmt --check` clean after `cargo fmt`; `tools/cleanroom-check.sh` PASSED (no forbidden identifiers, Rust-only src/assets, no webview/network/TLS crates, no raw target artifacts). Launched `HEARTH_DATA_DIR=$(mktemp -d) ./target/debug/hearth` and captured `docs/evidence/screenshots/m0_skeleton.png` showing the Hearth window and offline copy. Note: initial `egui_kittest` dev-dependency features (`eframe`,`wgpu`) required uncached `pollster`; reduced to default feature set (headless `new_ui_state`) so offline build works. Global `~/.claude/CLAUDE.md` Hearth section appended (note: `~/cairn` section was concurrently appended by another session; both remain intact). Skills/plugins used so far: `reverse-engineer-anything` (loaded for REA target selection), plan-mode clarification workflow.

---

## 2026-12-21 — M1: REA evidence and behavioral spec

Full evidence summary: `docs/evidence/rea/M1-summary.md`; requirement mapping: `docs/SPEC.md` +
`docs/evidence/rea/obligations.json`. Raw REA bundles/extracts stay in `~/.cache/hearth-rea/`.

### Findings

- **F12 — REA static analysis completed for both ASARs.** `app.asar` (sha256 `af95efd6…`) metadata graph
  proves Electron main entry `.vite/build/early-bootstrap.js`, bundled `better-sqlite3`, `node-pty`,
  watcher, worker bundles (`sqlite-writer`, `chat-search-worker`, `document-search-worker`), app-server
  host, and literal IPC channels between preload/main (Evidence `ev_b952…` / `ev_a546…`). `webview.asar`
  (sha256 `02cf699d…`) was inventoried and extracted with REA; 7 selected core paths were analyzed
  (`ev_0d48…` / `ev_deea…`). Evidence summary: `docs/evidence/rea/M1-summary.md`.
- **F13 — Main-process persistence/search architecture.** `sqlite-writer.js` contains versioned schema
  migrations and local thread/conversation event names (`thread/search/partial`, `thread/name/updated`,
  `thread/project/updated`, `thread/readState/changed`); chat/document search workers and IPC channels
  back local search. Hearth adopts a local SQLite tree/project/search model as original design (D6).
- **F14 — Sidebar/chat/projects/search/settings controls observed in UI bundles.** Core chunks expose
  New chat, Search chats, New project, Pinned/Projects sections, Pin/Unpin, Rename chat dialog, Delete
  chat confirmation, Archive, Mark as unread, Copy as Markdown, Toggle sidebar, organize/sort/filter;
  composer Send/Stop, model/project pickers; message Edit/Regenerate/Copy and code Copy; search
  placeholder/empty state; Create/Delete project and assign/remove chat; appearance light/dark/system,
  send shortcut/enter behavior, font-size overrides, keyboard shortcuts (Evidence `ev_deea…`).
- **F15 — Visual tokens observed.** CSS + computed styles on the unauthenticated screen: base text 14px,
  radius-lg `.625rem`, dark surface `#181818`, secondary `#141414`, text `#dfdfdf`, accent `#339cff`,
  sans font stack; login screen is a centered single-column card with rounded pill primary/secondary
  buttons (Evidence `ev_deea…`, supplemental F10). Hearth recreates layout/feel with an original warm
  "Hearth" palette/accent and original copy/mark rather than copying these exact assets/strings.
- **F16 — Electron fuses and runtime capture.** Fuses (`ev_583a…`): RunAsNode disabled, CLI inspect
  args disabled, embedded ASAR integrity enabled, OnlyLoadAppFromAsar enabled. REA
  `capture_electron_scenario` timed out in `rea-playwright-electron-active` (no REA runtime Evidence).
  A manual isolated launch (throwaway `HOME`/`XDG_*`/`CODEX_HOME`/`--user-data-dir`, unreachable proxy,
  **without** `--no-sandbox`; auto mode blocked `--no-sandbox` earlier and it was not retried) loaded the
  unauthenticated sign-in screen; CDP screenshot/DOM kept only in `~/.cache/hearth-rea/`. Real profile
  metadata hash of `~/.config/Codex` + `~/.codex` was identical before and after (`3ae68eda…`).
- **F17 — Analysis limitations.** Webview analysis is partial: 9,758 files outside selected scope, main
  9.84 MB chunk exceeded the 1024 MiB analyzer heap, primitive-string/member-alias budgets reached,
  no source maps, 0 grounded routes. Signed-in runtime screens remain unobserved. These are recorded
  in `docs/SPEC.md` and `docs/evidence/rea/M1-summary.md` rather than treated as absent behavior.

### Hypotheses (verdicts)

- **H1 — REA static analysis sufficient for core UX structure.** **Supported, partially.** Static
  analysis + i18n/CSS evidence gives enough to specify control inventory, data model, and visual
  tokens for V1; exact signed-in geometry remains inferred. Large chunks were only partially analyzed
  due to resource limits.
- **H2 — Signed-in surfaces not observable without credentials.** **Confirmed.** Isolated launch shows
  only the sign-in wall; signed-in details are tagged Inferred in `docs/SPEC.md`.
- **H3 — FTS5 availability in bundled SQLite.** Still pending M2.

### Decisions

- **D8 — Equivalent obligation ledger.** REA `build-reconstruction-obligation-ledger` requires a reviewed
  obligation manifest bound to graph node IDs; producing that reviewed manifest was not completed in M1,
  so `docs/evidence/rea/obligations.json` + `docs/SPEC.md` serve as the equivalent fail-closed ledger
  mapping each requirement to a milestone and test. Limitation recorded; revisit in M5.
- **D9 — Runtime observation fallback.** After REA's Electron launch timed out, use the already-approved
  isolated unauthenticated launch + CDP screenshot only as supplemental visual observation kept in
  `~/.cache/hearth-rea/`; do not copy screenshots/strings into the repo and do not treat supplemental
  capture as an REA Evidence ID. Signed-in screens are not guessed at runtime.
- **D10 — Hearth visual system.** Recreate the observed layout hierarchy (docked sidebar, main chat pane,
  centered hero/composer, rounded cards, pill buttons, 14px base, 10–12px radii, light/dark) with an
  original warm-neutral palette and ember accent; no copying of observed CSS, fonts, logo, or copy.
- **D11 — Search backend (refined).** Implement SQLite search with an FTS5 table when bundled SQLite
  supports it, otherwise a deterministic `LIKE` fallback; tests assert identical result semantics.

### Open questions

- **OQ1 (updated)** — Signed-in geometry remains inferred; static control inventory resolved. No blocking
  question for V1 because the user selected core chat scope.
- **OQ2 (resolved)** — `capture_electron_scenario` did not complete on this host; manual isolated
  unauthenticated CDP observation used instead, verified real profiles untouched.
- **OQ3** — FTS5 support pending M2 runtime test.

### Evidence

- **E002 — M1 gate (2026-12-21).** REA static evidence collected: app.asar analysis/extract,
  webview.asar extract + core analysis, Electron fuses (`ev_b952…`, `ev_a546…`, `ev_9069…`, `ev_5460…`,
  `ev_2d93…`, `ev_0d48…`, `ev_deea…`, `ev_583a…`). `docs/SPEC.md` has 24 numbered requirements, each
  Observed/Inferred/Design choice/Unknown and mapped in `obligations.json`; `docs/evidence/rea/M1-summary.md`
  written. Real `~/.config/Codex` and `~/.codex` metadata hash unchanged before/after runtime attempt
  (`3ae68eda99657c9d95b7d6b37d36a84072d596df54bd198e2d406d2a697ff5b4`). Raw extracts only in
  `~/.cache/hearth-rea/`; repo has no target assets/source. Skills/plugins used: `reverse-engineer-anything`
  (REA CLI `analyze-javascript-application`, `extract-artifact`, `inspect-electron-fuses`,
  `list-electron-targets`, `list-browser-targets`, `capture-electron-scenario`).


---

## 2026-12-21 — M2: domain model, SQLite store, StubProvider

### Findings

- **F18 — Bundled SQLite includes FTS5.** `libsqlite3-sys` bundled build enables `SQLITE_ENABLE_FTS5`;
  `Store::fts_enabled()` is true in tests and `messages_fts` (unicode61) is used for message search,
  with LIKE fallback code retained for portability (Evidence E003; JSON/Markdown export tests pass).
- **F19 — Conversation tree model works as intended.** Messages are parent-linked; editing a user
  message or regenerating creates a sibling branch; `thread_path` resolves root→leaf and `siblings`
  preserves insertion order; persistence across reopen verified (E003).

### Hypotheses (verdicts)

- **H3 — FTS5 availability.** **Confirmed available**; FTS5 index initialized and exercised; fallback
  LIKE path remains in code and is used if FTS5 creation/query fails.

### Decisions

- **D12 — Module/API shape.** `models` holds domain types + tree helpers; `search` holds snippet/LIKE
  escaping; `store` owns migrations/CRUD/FTS/settings; `providers` owns trait + deterministic stub;
  `export` owns JSON/Markdown conversion. Structured errors use `thiserror`; tests use temp dirs.
- **D13 — Stub template variety.** Balanced model chooses among four Markdown templates seeded by
  request hash; code-intent prompts select fenced code templates; code model alternates code templates;
  quick model uses a concise template; attempt always changes the reply so Regenerate is observable.

### Evidence

- **E003 — M2 gate (2026-12-21).** `cargo test --offline --all`: 20 tests passed (5 unit + 3 export + 7
  store + 5 stub); `cargo clippy --offline --all-targets -- -D warnings` clean; `cargo fmt --check` clean.
  TDD red was confirmed first (unresolved `hearth::models/providers/export/store` imports). Tests cover
  reopen persistence, branching/edit/regenerate tree, projects CRUD/assignment, pin/delete, search
  (FTS5), validation errors, history grouping, stub determinism/attempt/model/code fences, JSON and
  Markdown round-trips, and invalid import rejection. Skills/plugins used: `ecc:rust-patterns`,
  `ecc:rust-testing` (loaded; applied error-handling, module layout, TDD/test-isolation patterns).


---

## 2026-12-21 — M3: native UI shell and chat core

### Findings

- **F20 — egui 0.38 root-UI/panel API.** eframe 0.38 uses `App::ui(&mut Ui, &mut Frame)` (not
  `update(ctx, …)`); side panels are `egui::Panel::left(id).exact_size(…)` (no `SidePanel`), and
  `Modal::new(Id::unique(..))` replaces popup windows for dialogs. The original skeleton was updated
  accordingly and compiles offline.
- **F21 — kittest accessibility enforces names.** `egui_kittest` refused to run when the model ComboBox
  had no accessible name. Fixed by `ComboBox::new(id_salt, label)`; modal TextEdits link visible labels
  with `Response::labelled_by`; custom sidebar rows emit `WidgetInfo::selected(Role::Button, …)`. All UI
  tests pass the harness accessibility check.
- **F22 — Markdown rendering issues found via screenshots.** The first real-window screenshot showed
  table cells wrapping vertically and the settings font-size slider rendering awkwardly. Fixed tables by
  using `TextWrapMode::Extend` inside a horizontal `ScrollArea` with a minimum column width, and replaced
  the slider with accessible `A−` / `A+` / `Reset` controls + percentage label. Re-captured screenshots
  (`docs/evidence/screenshots/m3_chat_*.png`) confirm tables, code header, and settings modal render
  cleanly.
- **F23 — Wayland screenshots via compositor are unreliable.** `spectacle` captured whichever window was
  active (not Hearth). Added an internal `Context::request_screenshot` QA hook
  (`--screenshot FILE.ppm [--exit-after-screenshot]`) that writes the actual eframe viewport; PPMs are
  converted to PNG with ImageMagick for docs. QA flags `--demo`, `--dark`, `--open-settings` support
  deterministic screenshots without external input automation.

### Decisions

- **D14 — Native Markdown renderer.** `pulldown-cmark` AST → egui `LayoutJob`/`Grid`/`Frame` renderer with
  `pulldown-cmark` tables/strikethrough/task lists, inline code/link styling, and `egui_extras::syntect`
  highlighted code blocks with a header + Copy code. Original text rendering only; no HTML execution.
- **D15 — Deterministic stream driving.** `ActiveStream` owns a `VecDeque<String>` of chunks; `pump_stream_once`
  persists each chunk, `tick_stream` advances by a 16 ms logical interval in eframe, and `stop_stream`
  preserves partial text as `Stopped`. Tests call these directly (no sleeps/flakiness).
- **D16 — Original visual system.** Warm neutral light/dark palettes with ember accent (`#C96442` light,
  `#E08A63` dark), 284 px sidebar, rounded composer/bubbles/code cards, original Hearth flame mark and
  wordmark. No observed CSS/fonts/logo/copy imported.
- **D17 — Modal confirm naming.** Delete confirmation uses `Delete permanently` and export/import modals
  use `Save file` / `Import file` so controls are unambiguous to users and accessible queries.

### Evidence

- **E004 — M3 gate (2026-12-21).** `cargo test --offline --all`: 29 tests passed (8 unit + 3 export + 7
  store + 5 stub + 6 `ui_kittest`); `cargo clippy --offline --all-targets -- -D warnings` clean;
  `cargo fmt --check` clean. Real eframe launches under isolated data dirs produced screenshots:
  `docs/evidence/screenshots/m3_empty_hero.png` (hero + composer), `m3_chat_light.png`,
  `m3_chat_dark.png`, `m3_chat_settings.png` (Markdown heading/code/list/quote/table, sidebar history,
  settings modal). kittest flows cover send → stream → complete, Stop, Regenerate, branch switch
  (`‹ Prev`), edit/branch, copy actions, and modal interactions. Skills/plugins used: `ecc:rust-patterns`,
  `ecc:rust-testing`; egui_kittest accessibility harness.

---

## 2026-12-21 — M4: history, projects, search, settings, export

### Findings

- **F24 — History/projects/search/settings/export implemented.** Sidebar shows Pinned + Today / Yesterday /
  Previous 7 days / Older groups with dates; projects support create/rename/delete (chats kept and
  unassigned), select-to-filter, and move-to-project via header modal; search covers titles and message
  bodies (FTS5 with LIKE fallback) with snippets, empty state "No results found", and jump-to-message;
  settings persist theme/font scale/send shortcut/stub model; export/import work with Markdown and JSON
  and validate failures without creating conversations (E005).
- **F25 — UI tests cover each flow.** `tests/ui_kittest.rs` drives the actual egui UI: empty state + send,
  stop/regenerate/edit/branch, project create/select + search, settings dark theme persistence across
  reopen + Markdown export/import, pin/rename/move/delete with confirmation, project rename/delete, and
  Ctrl+K/Ctrl+N shortcuts (all passing, 6 UI tests).

### Decisions

- **D18 — Project deletion keeps chats.** Deleting a project unassigns its conversations rather than
  deleting them; the confirmation copy says so. Chosen as the safer default; differs from the observed
  app's "delete project and all chats" option, which is not needed for V1 scope.
- **D19 — Export scope.** Exports serialize the current active thread only (not inactive branches);
  JSON preserves role/content/status and round-trips; Markdown import is best-effort for Hearth's own
  export headings; invalid files surface an inline error and leave data untouched.
- **D20 — Settings UI.** Appearance segmented labels Light/Dark/System, text-size `A−`/`A+`/`Reset` with
  percentage, Enter-to-send checkbox, stub model picker, offline/data-folder/about text. Changes save
  immediately and apply via `sync_theme` on the next frame.

### Evidence

- **E005 — M4 gate (2026-12-21).** Full `cargo test --offline --all`: 29 tests passed (8 unit + 3 export
  + 7 store + 5 stub + 6 UI); clippy `-D warnings` clean; `cargo fmt --check` clean;
  `tools/cleanroom-check.sh` PASSED (no forbidden identifiers, Rust-only src/assets, no webview/network/TLS
  crates, no raw target artifacts); `cargo tree --offline` audit found no network/TLS/opener crates.
  Screenshots above document rendered UI; `ui_kittest` verifies all flows listed in F25. Skills/plugins
  used: `ecc:rust-patterns`, `ecc:rust-testing`, egui_kittest accessibility checks, `reverse-engineer-anything`
  evidence mapping (SPEC/obligations).


---

## 2026-12-21 — M5: verification, ECC review fixes, clean-room audit

### Findings

- **F26 — ECC review agents found real defects (pre-fix).** `ecc:rust-reviewer` and
  `ecc:silent-failure-hunter` reviewed the codebase read-only and reported:
  - UI test flakiness from wall-clock `tick_stream` in `render_ui` (parallel `cargo test` sometimes auto-emitted
    chunks before manual `pump_stream_once`/Stop steps).
  - Markdown parser bug: tight list items with inline markup (`**bold**`, `` `code` ``, links) were handled
    as unknown block tags and swallowed the rest of the document; task markers/inline code were dropped.
  - `inline_job` set strikethrough unconditionally (all rendered text struck through) and bold had no visual
    difference.
  - Non-transactional multi-statement store writes (`insert_message`, `update_message`, `delete_message`,
    `delete_conversation`); `delete_message` left dangling `active_leaf_id` and stale FTS rows for cascaded
    children; parent/leaf ownership was not validated.
  - Silent error paths: swallowed streaming/Stop persistence errors, `unwrap_or_default` message/project loads,
    `sync_current` clearing the open chat on read failure, failed active-leaf updates still starting streams,
    composer drafts erased on failed sends, settings/model save errors ignored, search errors shown as
    "No results found", import non-atomic with ignored rollback, JSON import dropping `pinned`/timestamps,
    Markdown import splitting inside code fences or on content lines equal to `## You`/`## Hearth`,
    corrupt settings JSON preventing startup, empty provider chunks leaving streaming stuck, stale edit state
    across branch switches, shortcuts firing behind modals, delete confirm not capturing an id, and two
    cleanroom-guard false-pass gaps (case-sensitive grep; ignored `cargo tree` failure).
- **F27 — Fixes applied.** (1) Deterministic tests: `HearthApp::with_manual_stream()` disables wall-clock
  ticking/repaint in kittest builds; tests drive `tick_stream`/`pump_stream_once`. (2) Markdown: block parser now
  collects tight-list inline runs; `InlineHtml` preserved with `<br>` → newline; strikethrough gated; bold uses
  distinct body/strong colors + slight size bump; unique auto scroll IDs. (3) Store: all multi-statement
  mutations use transactions; new `create_message_activated` and `create_conversation_with_messages`;
  parent/leaf ownership validated; `delete_message` cleans FTS and repairs active leaf; corrupt settings fall
  back to defaults; FTS rebuild transactional; FTS errors logged and fallback to LIKE on error/empty;
  punctuation-aware quoted FTS queries; title search uses Unicode lowercase in Rust. (4) App: persistent
  dismissible error banner; `open_conversation_result` propagates load/repair failures and preserves state;
  `sync_current`/`set_active_leaf` return success and keep previous state on failure; streams/stop persist
  errors surface and mark message `Error`; empty provider reply becomes an `Error` message instead of hanging;
  composer/edit state preserved on failed send; settings/model/theme saves checked and rolled back/surfaced;
  search error pane; import propagates open failures; branch switch/regenerate cancel stale edit state and
  regenerate requires its parent prompt; search hit on an inactive branch switches to a leaf under the hit;
  modals block global shortcuts; delete confirm captures conversation id, retries on error; sidebar label
  clipping prevents date overlap; Enter is only consumed when a send is possible. (5) Export/import: JSON
  preserves `pinned` and timestamps through atomic creation; non-empty/size/message-count validation;
  Markdown export escapes section-marker lines and import tracks fences/escapes. (6) Cleanroom guard: `-i`
  brand grep across `src assets tests tools Cargo.toml README.md` (excluding itself/docs), fails if
  `cargo tree --offline` fails, includes `webbrowser`.
- **F28 — Remaining limitations (documented, not blocking V1).** REA's reviewed-obligation ledger /
  `evaluate-reconstruction-coverage` require a reviewed manifest bound to graph node IDs (equivalent repo
  ledger + SPEC/status used; D8). REA runtime `capture_electron_scenario` timed out; signed-in layout remains
  inferred from static evidence. V1 has no models/network/attachments/desktop-shell features by design.
  Deferred minor items: transcript cloning/reparsing each frame and per-chunk FTS rewrite are not optimized
  for very long chats; Markdown link destinations render as styled text (not clickable); demo seeding is not
  a single transaction; screenshot write failures log to stderr without a non-zero exit; FTS snippet byte
  offset uses lowercased index (guarded by char-boundary check); sidebar projects list is not scrollable.

### Decisions

- **D21 — Deterministic UI test clock.** `with_manual_stream()` used by kittest; production keeps 16 ms
  wall-clock ticking. *Reason: eliminates flaky parallel test gates while preserving real streaming feel.*
- **D22 — Error handling contract.** User-visible persistent error banner (`report_error`) + `Result`/bool
  returns on mutating operations; in-memory state never advances to success when persistence fails.
- **D23 — Atomic store operations.** Transactions for message/FTS/timestamp updates, conversation deletes,
  FTS rebuild, message+leaf activation, and conversation-with-messages creation (imports). Validation of
  parent/leaf ownership. *Reason: prevents UI/DB split brain and orphaned search rows.*
- **D24 — Markdown parsing/rendering.** Block/inline parser with tight-list inline runs, fenced-code-aware
  Markdown import, HTML `<br>` handling, gated strikethrough, visual bold approximation (color + size since
  egui default fonts lack a bold face). *Reason: correctness and readable hierarchy.*
- **D25 — Export/import contract.** Active-thread-only (documented), JSON preserves pinned/timestamps/model
  default constant, atomic creation, size/message caps, Markdown section-marker escaping + fence tracking.
- **D26 — Modal/shortcut isolation.** Global shortcuts are ignored while any modal is open; delete
  confirmation targets the captured conversation id.

### Evidence

- **E006 — M5 final gate (2026-12-21).** `cargo test --offline --all`: **41 tests passed** (11 unit + 6
  export + 11 store + 5 stub + 8 kittest UI); UI suite run 5 consecutive times in parallel with all 8 tests
  passing each run; full suite repeated green. `cargo clippy --offline --all-targets -- -D warnings` clean;
  `cargo fmt --check` clean; `tools/cleanroom-check.sh` PASSED (case-insensitive brand grep incl. tests/tools,
  Rust-only src/assets, no webview/network crate in Cargo.toml, dependency-tree audit clean including
  network/TLS/opener crates and failing on cargo-tree errors, no raw target artifacts). Release binary built
  offline (`target/release/hearth`, 23 MB) and launched isolated for final screenshots:
  `docs/evidence/screenshots/m3_empty_hero.png`, `m3_chat_light.png`, `m3_chat_dark.png`,
  `m3_chat_settings.png` (re-captured after fixes; Markdown tables/code/bold/lists render correctly); M0
  screenshot cropped to window (`m0_skeleton.png`). Real profile metadata hash of `~/.config/Codex` +
  `~/.codex` unchanged (`3ae68eda…`); no installed-app processes left running. Manual review of
  `docs/SPEC.md` shows H-001–H-022 verified, H-023/H-024 explicit non-goals; raw REA extracts remain only in
  `~/.cache/hearth-rea/`. Skills/plugins/agents used: `reverse-engineer-anything` (REA static/extract/fuse/
  runtime tools), `ecc:rust-patterns`, `ecc:rust-testing`, inline review agents `ecc:rust-reviewer` and
  `ecc:silent-failure-hunter` (findings applied above), plan-mode clarification workflow.


---

## 2026-12-21 — M6: official OpenAI API provider, network core, secure settings, real streaming

### Findings

- **F29 — Online crates and build memory.** Online fetch (`cargo fetch`) succeeded and added pinned
  network crates: `reqwest 0.12.28` (`json`, `stream`, `rustls-tls`, `multipart`; no native OpenSSL),
  `tokio 1.55.0`, `futures-util 0.3`, `base64 0.22.1`, `mime_guess 2.0.5`, `image 0.25.10` (png/jpeg/
  webp/gif decoders for later attachments). `cargo tree --offline` confirms no webview/telemetry crates.
  Parallel linking OOM-killed `ld` on this host (`collect2: fatal error: ld terminated with signal 9`);
  builds/tests must use `-j 1` (same host constraint as the Cairn project). *Hypothesis H27: dedicated
  tokio current-thread worker + reqwest streaming works for SSE and prompt cancellation — confirmed by
  `mock_openai` tests and real mock server launch.*
- **F30 — Responses API client implementation.** `src/providers/openai.rs` sends `POST {base}/responses`
  with `Authorization: Bearer …`, `stream: true`, `store`, optional `instructions`, history-plus-prompt
  input (or prompt-only + `previous_response_id`), `reasoning: {effort, summary:"auto"}`, and requested
  tools (`web_search`, `image_generation`, `file_search` with vector store ids, `code_interpreter` or
  `shell`, `mcp` entries). SSE parsing buffers raw bytes so split multi-byte UTF-8 chunks are not
  corrupted, supports LF/CRLF separators and a trailing block without a final blank line, and maps
  `response.output_text.delta`/`refusal.delta`, `reasoning_summary_text.delta`/`reasoning_text.delta`,
  `output_item.done` (images, tool calls, citations), `response.completed`/`incomplete`, `response.failed`
  and `error` events. Completed responses also emit fallback text from output items when the server sent
  no text deltas. `GET {base}/models` discovers, sorts and deduplicates model ids. HTTP errors map
  401/403/404/429/5xx with `Retry-After`, body `error.message` and secret redaction. `cancel` via
  `tokio::sync::oneshot` stops the stream promptly; dropping the handle cancels too. No automatic retries
  of billed generation requests. *Hypothesis H28: a local mock HTTP/SSE server can deterministically
  cover streaming, reasoning, tools, citations, usage, errors, cancellation and model discovery without
  spending credits — confirmed by `tests/mock_openai.rs`.*
- **F31 — Security defect caught and fixed: MCP authorization redaction.** The initial request builder
  passed MCP `authorization` through `redact_secrets`, which would have sent `[REDACTED]` instead of the
  configured token. Fixed to send the value verbatim to the configured MCP server while keeping it out of
  logs/errors; unit test `mcp_authorization_is_sent_verbatim` covers it. No secrets are logged or echoed;
  errors and network strings are redacted with the configured key plus generic `sk-…` / `Bearer …`
  patterns (tested, including API error bodies that echo a key).
- **F32 — ProviderKind serialization mismatch found by real launch.** `#[serde(rename_all="snake_case")]`
  serialized `OpenAi` as `"open_ai"` while DB values/as_str use `"openai"`. A hand-written settings JSON
  was rejected at launch ("unknown variant `openai`, expected `open_ai` or `stub`") and reset to defaults.
  Fixed with explicit `#[serde(rename = "openai", alias = "open_ai")]` / `"stub"` and a round-trip unit
  test; legacy `"open_ai"` still loads.
- **F33 — UI layout/accessibility findings.** The egui 0.38 `ComboBox::new(id, label)` renders its label
  *next to* the button; with model/reasoning/tools in the composer this overlapped the shortcut hint and
  Send button at 760 px. Fixed by small labels before compact combos (`from_id_salt`) and moving the
  shortcut hint to button hover text. Kittest's accessibility check requires ComboBoxes to have names;
  each combo is linked with `response.labelled_by(label.id)` (verified by all UI tests passing).
- **F34 — Settings/modal behavior verified.** Provider selector (OpenAI API / Offline stub), API key
  source status, masked saved key (`••••••••3456`), password field, save/clear actions, model id field +
  discovered-model picker, Refresh models/Test connection with note/count, reasoning effort, base URL
  (with `OPENAI_BASE_URL` override notice), web/image/code toggles, code tool selector, vector store ids,
  system instructions, stub model picker, appearance/text/enter settings. Clearing a saved key removes
  `secrets.json`; saving refuses blank input; saves are atomic temp file + rename with `0600`. Model
  auto-selection prefers `gpt-6.3-astra` → `gpt-6` → `gpt-5` → `gpt-4`, excluding embedding/audio/image/
  realtime/moderation/search models. Real mock launch hit `/v1/models` twice (settings and normal launch)
  and persisted the selected model `gpt-6.3-astra`.
- **F35 — Streaming integration in the app.** `HearthApp` now has `StreamKind::Stub` and
  `StreamKind::Live`. Live streams drain provider events on every `render_ui`, persist final content,
  `response_id`, reasoning, token usage and errors via transactional `Store::update_message_result`, and
  render reasoning (collapsible), tool trace rows, model id, token usage, inline errors, and appended
  Markdown sources. Stop cancels the worker and saves partial text as `Stopped`. `previous_response_id` is
  used only for non-temporary chats when an ancestor assistant response id exists; temporary chats send
  `store:false` and full history. Missing key/model is reported before clearing the composer. Stub mode
  remains deterministic and all pre-existing tests pass unchanged (harness saves stub settings, preserving
  saved theme on reopen).
- **F36 — Live smoke gated/skipped honestly.** `OPENAI_API_KEY` is not set in this environment;
  `HEARTH_LIVE_OPENAI_TEST=1 cargo test --test live_openai -- --ignored --nocapture` printed
  `SKIP: OPENAI_API_KEY is not set` for both live tests and made no network request. Live results remain
  pending until a key is provided; mock coverage is complete for M6.

### Hypotheses

- **H27 (confirmed)** — A dedicated worker thread with a current-thread tokio runtime, `reqwest` rustls
  streaming and a oneshot cancel channel supports responsive SSE streaming and prompt cancellation in the
  egui app without blocking the UI thread.
- **H28 (confirmed)** — A local `TcpListener` mock HTTP/SSE server (full and chunked replies, split UTF-8
  chunks, errors with Retry-After) exercises the provider and kittest UI deterministically with no real
  API traffic.
- **H29 (accepted with constraint)** — Reusing `previous_response_id` for linear branch ancestors reduces
  payloads; safe only when stored (non-temporary) and superseded by full-history input if no ancestor id
  exists. Response ids are stored per assistant message and follow the branch chain.
- **H30 (confirmed)** — Env key precedence, 0600 local secrets file, atomic write/clear and redaction give
  a workable secure local key flow for a single-user desktop app. (No OS keyring dependency in M6.)

### Decisions

- **D27 — Provider architecture.** Official OpenAI API is the primary provider; `StubProvider` remains
  selectable for offline/tests. `ProviderRequest`/`ProviderEvent`/`GenerationHandle` in
  `src/providers/mod.rs`; worker thread per generation; no shared global runtime.
- **D28 — Secrets policy.** `OPENAI_API_KEY` env wins; optional stored key in `<data-dir>/secrets.json`
  atomic write with `0600`; masked UI; blank saves rejected; clear deletes file; errors/network text
  redacted; Authorization never logged; TLS verification stays on; loopback HTTP allowed only for tests.
- **D29 — Error/retry policy.** Map HTTP/network errors to clear user messages; honor Retry-After display;
  no automatic retry of generation requests; Stop cancels promptly; errors persist on the message and
  render inline plus banner.
- **D30 — Test isolation.** Normal tests only use temp data dirs and local mock servers; test key fixtures
  must use the `sk-test-` sentinel so `tools/cleanroom-check.sh` still fails on real-looking keys. UI tests
  set `StubProvider` settings or point OpenAI chats at the mock server; live tests are `#[ignore]`d and
  opt-in.
- **D31 — Composer/settings controls.** Provider-aware model picker, reasoning effort, Web/Images/Code
  toggles in composer (writes conversation config for active chat, settings for next chat); full provider
  configuration in the scrollable Settings modal. Model list never hardcodes one model; discovery drives
  choices with manual fallback.
- **D32 — Generated image early handling.** Image generation results are saved to
  `<data-dir>/attachments/image-<uuid>.png` and referenced in the message Markdown; inline image rendering
  and thumbnails are planned for M7.

### Evidence

- **E007 — M6 gate (2026-12-21).** `cargo fetch` online succeeded. `cargo test -j 1 --all`: **63 passed**
  (20 lib unit + 6 export + 13 mock_openai incl. 4 kittest OpenAI UI flows + 11 store + 5 stub + 8
  existing kittest UI), **0 failed**, **2 ignored** live tests. Mock tests cover: request shape/auth/body,
  text/reasoning/tool/citation/usage/completion events, previous_response_id + completed-text fallback,
  split UTF-8 chunks + trailing block, 401/429/500 mapping and redaction + Retry-After, prompt cancel,
  model discovery sorting/auth/error, connection failure, missing key/invalid URL, app streaming/persistence
  (`response_id`, reasoning, usage, sources), error persistence without key leakage, Stop cancelling live
  stream, settings modal key save (0600)/masked display/models refresh/auto-select/clear. `cargo clippy -j 1
  --all-targets -- -D warnings` clean; `cargo fmt --check` clean; `tools/cleanroom-check.sh` PASSED (updated
  secret rule with `sk-test-` test sentinel). Real debug launches with isolated data dirs under DISPLAY=:0:
  `docs/evidence/screenshots/m6_openai_no_key.png` (setup guidance, no crash),
  `m6_stub_mode.png` (stub provider regression), `m6_mock_connected.png` (OpenAI mock base URL, sidebar
  `OpenAI API`, connected model picker/reasoning/Web toggle), `m6_mock_settings.png` (saved-key mask,
  refresh/test connection `Connected · 4 models available`, discovered model `gpt-6.3-astra` selected).
  Mock server log confirmed both launches hit only `GET /v1/models` on 127.0.0.1. Live tests skipped (no
  `OPENAI_API_KEY`). Skills/plugins used: `ecc:rust-patterns`, `ecc:rust-testing` (guidance applied),
  plan-mode clarification workflow, official OpenAI API docs consulted earlier via WebFetch/WebSearch.


---

## 2026-12-21 — M7: multimodal attachments, vision, citations, image generation, visual fixes

### Findings

- **F37 — Attachment pipeline.** `src/attachments.rs` validates and copies local files into
  `<data-dir>/attachments/<uuid>-<safe-name>` with a 10 MB per-file limit, max 5 pending files per
  message, images (PNG/JPEG/WebP/GIF) decoded for dimensions, PDFs stored as `application/pdf`, and
  UTF-8 text/code files limited to 200 KB. Unsupported extensions, corrupt images, non-UTF-8 text,
  directories, and oversized files return clear errors. Clipboard RGBA pixels are encoded to PNG;
  generated images (`kind = generated_image`) get dimension metadata. `provider_inputs` reads stored
  files into provider payloads (`data_base64` for images/PDF, text for text).
- **F38 — Schema v3 and UI integration.** Migration v3 adds `attachments` (FK cascade to conversation
  and message) and `message_citations` (ordered per message). Composer exposes Attach (rfd native
  dialog, xdg-portal), Paste image (arboard), drag/drop files (native path or staged bytes), pending
  chips with Remove, and allows sending attachment-only messages with the fallback model prompt
  "Please examine the attached content." and filename-derived chat title. Transcript renders user
  attachment thumbnails/chips and assistant generated images with captions; conversation deletion
  removes attachment files and texture cache entries. JSON/Markdown export include attachment metadata
  (never local paths); import ignores metadata-only attachments. New deps: `rfd 0.15.4`
  (xdg-portal/tokio, no GTK), `arboard 3`.
- **F39 — Provider multimodal request shape.** `ProviderRequest` gains `AttachmentInput`; the Responses
  body appends to the user content array: `input_text` prompt, `input_image` with
  `image_url: data:<mime>;base64,…`, `input_file` with `filename` + `file_data: data:application/pdf;base64,…`,
  and `input_text` fenced file contents for text attachments. Mock test verifies exact parts and that
  `output_item.done` image_generation_call emits `ProviderEvent::Image`; app saves the PNG, links a
  generated_image attachment row, appends a caption note, and renders the image with a caption.
- **F40 — Citations rendered as clickable chips.** Sources are no longer appended into message
  Markdown; they persist in `message_citations`, load with the conversation, and render as a
  `Sources` row of `ui.hyperlink_to` chips for http(s) URLs (unsafe schemes render as plain text).
  M6 test updated to assert stored citation rows.
- **F41 — Latent layout defect found by screenshots (V1–M6).** A direct top-level
  `ui.with_layout(Layout::right_to_left(Align::Center), …)` for user-message actions expanded to the
  entire remaining transcript height, centering Edit/Copy far below the bubble and pushing content
  down. Fixed with `allocate_ui_with_layout` fixed-height action row; user image thumbnails render
  right-aligned in a left-to-right row (RTL layout with Image painted/clipped incorrectly); non-image
  chips use the same bounded row. Also moved the composer shortcut hint to button hover in M6. This
  fixed severe spacing in multi-turn chats and made the attachment screenshot correct.
- **F42 — Drag/drop API in egui 0.38.** `RawInput.dropped_files` is `Vec<Arc<dyn DroppedFile>>` with
  `path()`, `bytes()`, and native paths; handled both path and bytes fallback.
- **F43 — Limitations recorded.** History fallback resends text only for prior messages; image/PDF
  attachments of earlier turns rely on stored `previous_response_id` (non-temporary chats). Markdown
  links remain styled text (sources row is clickable). File-picker and clipboard behavior need a real
  desktop session; headless tests cover preparation/storage/payload/UI attachment flows directly.
  Live vision/web/image tests remain opt-in and were skipped (no `OPENAI_API_KEY`).

### Decisions

- **D33 — Local attachment store.** Files live under `<data-dir>/attachments/` with generated unique
  names; DB holds metadata and cascade rows; conversation deletion removes files; pending unsent files
  are removed on chat switch/new chat/remove.
- **D34 — Request composition.** Current-prompt attachments are sent as Responses content parts;
  text attachments are fenced inline; images/PDFs are base64 data URLs (no external upload required).
- **D35 — Image generation lifecycle.** Provider image events are decoded, validated as images, saved
  to the attachment store linked to the assistant message, rendered inline with caption, and reflected
  in message text for copy/export awareness.
- **D36 — Source persistence/rendering.** Citations are stored separately in `message_citations` in
  order, loaded per conversation, and displayed as link chips; only http/https URLs are clickable.
- **D37 — Export metadata.** JSON/Markdown export include attachment kind/filename/mime/size/dimensions
  but never local filesystem paths; import keeps messages and ignores metadata-only attachment rows.

### Evidence

- **E008 — M7 gate (2026-12-21).** `cargo test -j 1 --all`: **73 passed** (24 unit incl. 3 attachment
  tests + 7 export + 17 mock_openai incl. direct multimodal/image-event test + 3 M7 kittest flows +
  12 store incl. attachment/citation cascade + 5 stub + 8 existing kittest), 2 ignored live tests,
  0 failed. `cargo clippy -j 1 --all-targets -- -D warnings` clean; `cargo fmt --check` clean;
  `tools/cleanroom-check.sh` PASSED with rfd/arboard added. Real isolated debug launches captured
  `docs/evidence/screenshots/m7_user_attachment.png` (right-aligned image thumbnail, compact actions,
  assistant reply), `m7_attachments_citations.png` and `m7_attachments_dark.png` (generated image
  inline, caption, clickable Sources chips, reasoning header, token usage, light/dark). Skills/plugins
  used: `ecc:rust-patterns`, `ecc:rust-testing`; visual inspection via internal screenshot hook.


---

## 2026-12-21 — M8: voice, dictation, Realtime voice mode, audio I/O

### Findings

- **F44 — Audio backend selection.** `cpal 0.15` could not build on this host because ALSA development
  headers/pkg-config (`alsa.pc`) are absent and `sudo` is unavailable. Switched to the MIT-licensed
  `om-fork-miniaudio 0.12.2` (miniaudio bindings with pre-generated bindings, `default-features=false`
  to avoid the broken old bindgen) which compiles the vendored miniaudio C source with `cc` and uses
  PulseAudio/ALSA via runtime loading; no system dev headers required. Added `hound 3.5` for WAV and
  `tokio-tungstenite 0.24` (rustls, no native TLS) for Realtime WebSocket. Manual device check found
  playback devices (`cAVS Speaker`, HDMI outputs) and capture devices (`cAVS Stereo/Digital Microphone`).
- **F45 — Local audio module.** `src/audio.rs` implements WAV PCM16 encode/decode (int/float input,
  channel downmix), linear resampling, mono→stereo playback helper, PCM16 conversion, Markdown→speech
  cleanup (strips formatting, keeps link/image alt text and code), speech chunking (≤3800 chars),
  `AudioPlayback` (24 kHz stereo f32 callback queue; one-shot for TTS, streaming queue with
  push/pause/resume/clear/is_finished for Realtime), and `AudioRecorder` (mono f32 capture at a given
  rate, RMS level tracking, draining buffer for streaming, capped at 120 s for dictation). Device
  creation/start failures return explicit errors ("No audio output device available", "No audio input
  device available"). Manual hardware test (`--ignored`) verified playback finishes and capture
  produced 3680 samples in ~230 ms at 16 kHz (room level 0.0000; samples discarded).
- **F46 — TTS/STT workers.** `src/voice.rs` spawns cancellable threads: `POST /audio/speech`
  (`model`, `voice`, `input`, `response_format:"wav"`) chunks long text, decodes each WAV, resamples
  mismatched rates, concatenates and re-encodes a single WAV result; `POST /audio/transcriptions`
  sends multipart `file` (dictation.wav, audio/wav), `model`, `response_format:"json"` and parses
  `text`. Both use Bearer auth, redact errors, map 401/403/404/429/5xx, fail cleanly for missing key,
  empty text/audio and cancellation. Mock tests verify multipart fields, WAV bytes, chunking,
  cancellation (<700 ms) and redaction.
- **F47 — Realtime WebSocket protocol.** `src/providers/realtime.rs` derives `ws(s)://…/realtime?model=…`
  from the API base URL (HTTPS→wss; HTTP only allowed for loopback tests), connects with Bearer auth,
  sends `session.update` (`modalities:["audio","text"]`, instructions, voice, `pcm16` input/output,
  `input_audio_transcription`, `server_vad`), streams mic audio as `input_audio_buffer.append`
  (base64 PCM16), plays `response.output_audio.delta` / legacy `response.audio.delta`, collects
  transcript deltas and completed input transcripts, sends `response.cancel` on Interrupt or local
  barge-in (mic RMS > 0.06 while assistant speaking), and maps `error` events with redaction. With
  `enable_audio:false` (protocol tests/headless) it opens no devices; with audio enabled it owns
  playback/recording devices and reports clear errors if unavailable. Mock WebSocket test verified auth
  header, session config, server events, append/cancel client frames, redacted error and close.
- **F48 — App voice UX.** Settings now has General / Voice & audio tabs; Voice tab exposes the
  experimental Realtime toggle, read-aloud voice, TTS model, STT model, Realtime model, Realtime voice.
  Composer toolbar has Attach, Paste image, Dictate/Stop dictation (recording timer + level bar;
  auto-stop at 120 s; Transcribing… state), and Voice mode (when enabled). Assistant messages gained
  **Read aloud**; a global voice bar shows preparing/paused/reading with Pause/Resume and Stop.
  Transcribed text appends to the composer. Voice mode modal shows model/voice, status, transcripts,
  Start voice session / Interrupt / End session / Close and errors. Missing key reports the setup
  guidance before opening devices or making requests. Closing the modal or disabling the setting ends
  the session and stops audio.
- **F49 — Layout fixes and test seams.** Composer grew a toolbar row; transcript reserve height raised
  from 134→178 px so the composer no longer clips below the window. Settings tabs keep the Voice
  controls immediately visible. `error_banner()` accessor added for UI assertions. In kittest, after
  typing into the password field the pointer click on Save key missed (accessibility click works and
  is used in that test); no functional change to real button handling.
- **F50 — Limitations.** Live TTS/STT/Realtime API calls remain opt-in and skipped without
  `OPENAI_API_KEY`. Automated tests do not open physical audio devices; hardware checks are explicitly
  ignored manual tests and passed locally. Realtime uses `pcm16` 24 kHz mono and server VAD; no local
  voice-activity tuning UI or voice-mode chat persistence beyond transcript display. macOS/Windows audio
  backends were not exercised on this Linux host.

### Decisions

- **D38 — Audio stack.** miniaudio (vendored C via `om-fork-miniaudio`) + hound WAV helpers inside a
  Rust-only app; no Python/JS runtime; graceful error if devices are unavailable.
- **D39 — Read-aloud flow.** Strip Markdown client-side, split at 3800 chars, synthesize WAV chunks,
  merge samples and play via one-shot queue; pause/resume/stop managed in-app; no auto-retry.
- **D40 — Dictation flow.** Record 16 kHz mono f32 from the default capture device, encode 16-bit WAV
  in memory, upload multipart, insert recognized text at the composer; recorder stops at 120 s; no
  temp audio files left on disk.
- **D41 — Realtime mode.** Feature-toggle in Settings; WS protocol isolated in `providers::realtime`;
  worker owns audio devices in audio mode; transcript/status events feed a modal; Interrupt and
  RMS-based barge-in send `response.cancel`; session ends on close/disable/app drop.
- **D42 — Voice settings.** Configurable TTS/STT/Realtime models and voices with sane defaults
  (`gpt-4o-mini-tts`, `coral`, `gpt-4o-transcribe`, `gpt-realtime`); empty values sanitized to defaults.

### Evidence

- **E009 — M8 gate (2026-12-21).** `cargo test -j 1 --all`: **85 passed**, **4 ignored**
  (2 live OpenAI + 2 manual audio), 0 failed: 29 lib unit (incl. 3 audio tests + 1 realtime URL test +
  1 voice validation), 7 export, 17 mock_openai, 7 mock_voice (TTS shape/chunking/errors/cancel, STT
  multipart/error, Realtime mock WebSocket protocol, 2 voice kittest UI flows), 12 store, 5 stub,
  8 existing kittest. Manual hardware tests run with `--ignored`: device enumeration listed 4 playback
  + 6 capture devices; playback/capture check passed (3680 samples captured, discarded). `cargo
  clippy -j 1 --all-targets -- -D warnings` clean; `cargo fmt --check` clean; `tools/cleanroom-check.sh`
  PASSED with miniaudio/hound/tungstenite added. Real isolated launches (X11 backend for reliable
  screenshot timing under software GL): `docs/evidence/screenshots/m8_voice_composer.png` (composer
  toolbar Dictate/Voice mode, Read aloud action, image attachment, full composer visible),
  `m8_voice_settings.png` (Voice & audio tab), `m8_voice_modal.png` (Voice mode panel).
  Live TTS/STT/Realtime calls skipped (`OPENAI_API_KEY` absent). Skills/plugins used:
  `ecc:rust-patterns`, `ecc:rust-testing`.


---

## 2026-12-21 — M9: retrieval, hosted tools, background jobs, remote MCP

### Findings

- **F51 — Store migration v4 and protected MCP tokens.** Added tables `message_tools` (ordered trace
  rows: tool id, name, status, detail), `message_approvals` (approval id, name, arguments, status),
  `background_jobs` (response id, title, prompt, model, status, result/error, timestamps), and
  `mcp_servers` (label, URL, approval policy, enabled, timestamps). CRUD covers replacing message
  tools/approvals, updating approval status, saving/listing/deleting jobs, and add/update/delete/list
  MCP servers with HTTPS or loopback-HTTP URL validation and `never`/`always` approval policy.
  `config.rs` now stores remote MCP authorization headers in `secrets.json`'s `mcp_authorizations`
  map (same atomic `0600` write, preserves the OpenAI key and vice versa; clearing one removes only
  that entry). Unit test verifies key+MCP preservation across saves.
- **F52 — Files, vector stores, and container downloads (`src/retrieval.rs`).** Cancellable worker
  threads implement `GET /files?limit=100` + `GET /vector_stores?limit=100` in parallel,
  multipart `POST /files` (`purpose=assistants`, 50 MB cap), `DELETE /files/{id}`, `POST /vector_stores`
  (`name`, optional `file_ids`), `DELETE /vector_stores/{id}`, and
  `GET /containers/{container_id}/files/{file_id}/content` saving bytes (100 MB cap) to a supplied
  path. Resource ids are validated to `[A-Za-z0-9_-]`, errors map 401/403/404/429/5xx/network and are
  redacted, cancellation is honored. Mock tests verify paths, Bearer auth, multipart fields, JSON
  bodies, delete methods, download bytes, invalid-id rejection and redacted errors.
- **F53 — Background Responses jobs (`src/jobs.rs`).** `spawn_create` reuses
  `openai::build_responses_body` with `stream=false`, `background=true`, `store=true`; `spawn_poll`
  calls `GET /responses/{id}` and parses status/result/error; `spawn_cancel` calls
  `POST /responses/{id}/cancel`. Result text is extracted from message output items. The Jobs modal
  starts jobs (persisting local queued rows), polls active jobs about once per second, shows
  result/error/status, supports cancel/copy/delete, persists snapshots, auto-refreshes when reopened,
  and shows an in-app completion toast. Mock tests verify request shape (`background`, `store`,
  `stream`, tools), poll/cancel endpoints and UI completion/persistence.
- **F54 — Remote MCP connectors and approvals (defects found by tests).** Settings UI modal manages
  MCP servers (label, URL, approval policy Never/Always ask, optional authorization password field,
  saved indicator, edit/delete/new). Request builder adds `mcp` tools with verbatim `authorization`
  (never redacted in the outgoing request, never logged). Two missing pieces were caught by the new
  tests and fixed: `handle_output_item` did not emit an approval event for `mcp_approval_request`
  items, and `build_responses_body` did not yet replace normal input with
  `mcp_approval_response` items. Approve/Deny updates `message_approvals` status, starts a
  continuation assistant message under the parent with `previous_response_id = parent.response_id`
  and a single `{"type":"mcp_approval_response","approval_request_id", "approve"}` input item;
  approval cards render Pending/Approved/Denied with Approve/Deny when pending. Unit and kittest tests
  cover event emission/dedup, body shape, continuation request, persistence and redacted/protected
  token handling.
- **F55 — Hosted tools, citations, generated-file save.** `file_search` emits `file:<file_id>`
  citations; `container_file_citation` now records `container:<container_id>:<file_id>` so the app can
  offer a **Save <filename>** action next to generated-file sources. Clicking it downloads through
  `spawn_download_container_file` into `<data-dir>/downloads/` using a sanitized unique filename
  (collision suffix `-1`, `-2`, ...), shows a toast/error, and never overwrites. `file_search_call`,
  `shell_call`, `code_interpreter_call`, `mcp_call`/`mcp_list_tools`/`function_call` items render as
  persisted tool-trace rows with status and summarized query/command/arguments/output. Hosted
  code/shell stays off by default; enabling Code in the composer or Settings opens an explicit
  "Enable hosted code tool?" confirmation modal and only then sends the tool (`shell` or
  `code_interpreter` per setting).
- **F56 — Modals and confirmation UX.** Added Files & vector stores modal (files with size/delete,
  Upload/Refresh, vector stores with active/use/clear/delete, create store with optional file),
  Background jobs modal, MCP connectors modal, and hosted-code confirmation. Composer toolbar gained
  Library / Jobs / MCP; Settings links to the library. Escape/modal guards include all new dialogs.
  Added launch flags `--open-library`, `--open-jobs`, `--open-mcp`, `--confirm-hosted-code`, and
  `--open-conversation ID` for reproducible screenshots/manual QA.
- **F57 — Layout/accessibility issues caught and fixed.** Kittest flagged an unlabeled ComboBox in
  the library modal (fixed with `labelled_by`); the confirmation modal used a `→` glyph absent from
  the bundled fonts and panicked in headless tests (copy reworded to plain text). Real screenshots
  showed the library modal clipping the create-store form (fixed scroll height so the standard
  library fits; larger libraries scroll) and the MCP row crowding "Authorization saved" into
  "Edit server" (modal widened from 580 to 680 px). Re-captured screenshots confirm both fixed.
- **F58 — Limitations.** Live Files/Vector Stores, hosted shell/code, background Responses, MCP and
  container download calls were not exercised against the real API because `OPENAI_API_KEY` is absent;
  all are mock-tested and live tests remain opt-in ignored. The app's remote MCP implementation sends
  the Responses `mcp` tool config; it does not run a local stdio MCP host. File upload uses a native
  picker (`rfd`) and isn't automated headlessly, though upload/delete/list worker requests and modal
  flows are tested. Background jobs only run while Hearth is open (no daemon).

### Hypotheses

- **H31 (confirmed)** — A single mock HTTP server can cover Files/Vector Stores, background job
  create/poll/cancel, container downloads, and UI flows deterministically without API credits;
  confirmed by 9 new M9 tests in `tests/mock_openai.rs` (3 worker tests + 6 kittest flows).
- **H32 (confirmed)** — Persisting MCP authorization headers in the protected `secrets.json` map
  alongside the OpenAI key, while sending them verbatim only in the request, keeps tokens out of the
  DB/logs/errors and survives key updates/clears; confirmed by config and kittest tests and cleanroom
  secret scan.

### Decisions

- **D43 — MCP secret storage and request policy.** MCP configs live in SQLite (no secrets); tokens
  live in `secrets.json::mcp_authorizations` keyed by server id with `0600` perms; request bodies
  include them verbatim; errors never echo them. URLs must be HTTPS (or loopback HTTP for tests).
- **D44 — Approval continuation.** Approving/denying sends a minimal `mcp_approval_response` input
  with the original response id, persists the status before the request, and creates a new assistant
  branch child; no automatic retries.
- **D45 — Background jobs.** Use the public Responses API `background: true` + polling/cancel rather
  than a local daemon; jobs persist locally across restarts, poll only while active, and surface
  results/errors in the Jobs modal with completion toast.
- **D46 — Generated file downloads.** Container-generated files download on demand to
  `<data-dir>/downloads/` with sanitized unique names and a 100 MB cap; container ids and file ids
  are validated before building the request URL.

### Evidence

- **E010 — M9 gate (2026-12-21).** `cargo test -j 1 --all`: **99 passed**, **4 ignored** (2 opt-in
  live OpenAI + 2 manual audio hardware), 0 failed: 34 lib unit (incl. retrieval/jobs/config-MCP/
  approval-body/approval-event tests), 7 export, 26 mock_openai (incl. library/background/container
  workers + 6 M9 kittest flows), 7 mock_voice, 12 store, 5 stub, 8 existing kittest.
  `cargo clippy -j 1 --all-targets -- -D warnings` clean; `cargo fmt --check` clean;
  `tools/cleanroom-check.sh` PASSED. Real isolated X11 launches against a local mock HTTP server
  captured `docs/evidence/screenshots/m9_library.png` (files/vector stores, active store, create
  form fully visible), `m9_jobs.png` (completed/in-progress/cancelled jobs with results/actions),
  `m9_mcp.png` (connectors with approval policy + saved authorization chip, form), `m9_code_confirm.png`
  (hosted code opt-in confirmation), and `m9_tools_approval.png` (tool traces, sources with Save
  report.csv action, pending MCP approval with Approve/Deny, composer toolbar). Live API tests
  skipped (`OPENAI_API_KEY` absent). Skills/plugins used: `ecc:rust-patterns`, `ecc:rust-testing`,
  visual inspection via screenshot hook.


---

## 2026-12-21 — M10: memory, instructions, temporary chats, assistants, canvas, automations

### Findings

- **F59 — Store migration v5 and local M10 entities.** Added tables `memories`, `assistants`,
  `documents`, `automations`, `automation_runs` with CRUD: memory add/edit/toggle/delete; assistant
  create/update/delete/list with field validation (name required, code tool normalized, trimmed
  fields); document create/update/delete/list/get with title fallback `Untitled document` and
  language normalization; automation create/update/delete/list (prompt required, interval clamped
  1–10080 minutes, enabled schedules `next_run_at`, disabled clears it) plus run rows
  (`running` → `completed`/`error`/`cancelled`) with cascade on automation delete. Store tests verify
  CRUD, validation, scheduling fields, run history and cascade.
- **F60 — Memory and instructions injection.** `Settings.memory_enabled` (default true) and per-memory
  `enabled` flags control a `Saved memories (user-provided facts; apply when relevant):` block
  appended to the effective system prompt for live replies, approval continuations and automation
  requests. Per-chat `conversation.system_prompt` overrides global `settings.system_prompt` when
  non-empty. Global instructions remain in Settings (now labeled **Global instructions** with a
  memory checkbox); per-chat instructions open from the header **Instructions** button. The header
  shows a `Memory · N` chip when enabled memories are active. New chats copy the global prompt at
  creation (existing behavior), so the chat-instructions editor shows the inherited text and saving
  replaces it. Tests verify request `instructions` include global + enabled memories, exclude
  disabled memories, switch to chat-only instructions after save, and persist the chat prompt.
- **F61 — Temporary chats.** Sidebar **Temporary chat** starts a temporary chat with a persistent
  banner ("never saved to history…") and header chip. Conversations are created with
  `temporary=true`, excluded from `list_conversations` and all search queries (titles, FTS, LIKE),
  and requests send `store:false`, no `previous_response_id`, and full history (existing behavior now
  tested). Leaving via New chat/opening another conversation with messages shows a **Discard
  temporary chat?** confirmation (Discard/Stay); discarding deletes the conversation, cascading
  messages/attachments and removing attachment files. Startup (`from_store`) purges any stale
  temporary rows/files, and `Drop` deletes temporary conversations on app exit. Implementation note:
  active temporary rows exist transiently in the local SQLite DB while the session is open so all
  existing message/branch/attachment machinery works, but they are hidden from history/search and
  purged on leave, exit, and startup; they are never sent to the API with `store:true`.
- **F62 — Custom assistants.** Local assistant presets store name, description, instructions, model,
  reasoning effort, tool toggles (web/images/code), code tool, and vector store id. The Assistants
  modal lists presets with Use/Edit/Duplicate/Export/Delete and a compact form (Save/New/Import).
  **Use assistant** updates the current chat config (or global defaults when no chat is open),
  applying vector store/code-tool defaults to settings, shows an `Assistant · name` header chip and
  applies model/instructions/tools to the next live request. Export writes JSON to
  `<data-dir>/exports/assistant-<name>.json`; Import reads JSON via native picker or
  `import_assistant_from_path` creating a new local record. Store + kittest tests cover CRUD,
  edit, export contents, apply, delete, import, duplicate, and request injection.
- **F63 — Canvas side panel.** A right-side Canvas panel (fixed 410 px, toggle from composer)
  lists persisted Markdown/code documents in an accessible picker, supports New/Save/Copy/Export/
  Delete, and opens the newest document when opened. Export writes to
  `<data-dir>/exports/<title>.<lang-ext>` (`markdown`→`md`, `rust`→`rs`, etc.) with sanitized unique
  names. Assistant messages gain **Open in canvas**, which saves the reply as a Markdown document
  and opens the panel. When the panel is open the header switches to a compact two-row layout and
  the composer switches to a narrow layout (smaller model/reasoning pickers, separate Send row) so
  controls do not overlap; an extra 34 px transcript reserve keeps the taller two-row toolbar visible.
  Tests cover opening from a reply, creating/editing/exporting/copying a document, and persistence.
- **F64 — Local scheduled automations.** Automations modal manages interval-based prompts
  (name, prompt, interval minutes, model override, web/images/code toggles, enabled) with Run now,
  Edit, Enable/Disable, Delete, next-run hint, and recent run history (status, date, result/error).
  `jobs::spawn_background_run` creates a background Responses request (`background:true`, `store:true`,
  `stream:false`) and polls until a terminal status with cancellation support. The app ticks
  automations on render: due enabled automations start a run, persist a `running` row, advance
  `next_run_at`, and show completion/failure results persisted via `finish_automation_run`; a missing
  key/model or create failure reschedules the next interval to avoid tight error loops. Runs execute
  only while Hearth is open (no daemon). Mock tests cover polling worker, modal create/run/toggle/
  persistence, and automatic due-run rescheduling. (Interval scheduling only; no cron/time-of-day UI.)
- **F65 — Layout defects found in screenshots and fixed.** First M10 capture batch exposed: a red
  model-discovery error banner caused by the stopped screenshot mock server (re-ran against a live
  local mock server); header chips overlapping action buttons when the Canvas panel narrowed the
  main pane (fixed with compact two-row header); composer bottom controls overlapping in narrow
  Canvas layout (fixed narrow widths + separate Send row) and bottom clipping (extra reserve);
  Assistants modal overflowing the window with the form (rewrote compact layout with two-line rows
  and single-row model/reasoning and code-tool/vector-store fields, all inside a 540 px scroll area);
  Automations modal clipping its form (moved form outside list scroll and tightened list height);
  duplicate "Paused" text on disabled automations (suppressed) and lowercase run statuses (labeled);
  empty-state composer wrapping the toolbar at 760 px (widened to 840 px to match transcript).
  Recaptured screenshots confirm all six M10 surfaces render fully.

### Hypotheses

- **H33 (confirmed)** — Extending the existing SQLite migration sequence with M10 tables and keeping
  temporary rows hidden/purged provides durable local memory/assistants/canvas/automations without a
  new storage engine; confirmed by migration v5 tests, store tests and reopen persistence in
  `tests/mock_openai.rs`.
- **H34 (confirmed)** — Reusing `openai::build_responses_body` plus a create-and-poll worker gives
  automations the same background API semantics as Jobs; confirmed by direct worker polling test and
  UI/scheduled-run tests against the local mock server.

### Decisions

- **D47 — Memory injection and control.** Memories are local rows with per-item enable and a global
  Settings toggle; enabled memories are appended to the effective system prompt (never stored on
  OpenAI beyond normal request processing); header chip indicates active count.
- **D48 — Per-chat instructions precedence.** Non-empty conversation instructions override global
  instructions; new chats inherit the global prompt at creation; automation requests use global +
  memory.
- **D49 — Temporary chat lifecycle.** Use a hidden temporary conversation row during the active
  session with `store:false` requests, exclude from history/search, confirm on leaving when messages
  exist, and purge on leave/exit/startup (including attachment files).
- **D50 — Assistants are local presets.** Apply copies their settings into the chat/defaults; export
  JSON contains only local config, never secrets; import creates a fresh id.
- **D51 — Canvas storage/export.** Documents persist in SQLite `documents`; export paths derive from
  sanitized title + language extension with collision suffixing; no external editor/runtime.
- **D52 — Automations run in-process.** Render-time scheduler with background Responses polling;
  interval minutes clamped 1–10080; history rows persisted; no background daemon installed.

### Evidence

- **E011 — M10 gate (2026-12-21).** `cargo test -j 1 --all`: **110 passed**, **4 ignored** (2 opt-in
  live OpenAI + 2 manual audio hardware), 0 failed: 34 lib unit, 7 export, 35 mock_openai (26 M9 +
  1 background-run worker + 8 M10 kittest flows), 7 mock_voice, 14 store (+2 M10 CRUD/temp-hide
  tests), 5 stub, 8 existing kittest. `cargo clippy -j 1 --all-targets -- -D warnings` clean;
  `cargo fmt --check` clean; `tools/cleanroom-check.sh` PASSED. Real isolated X11 launches against a
  local mock HTTP server captured `docs/evidence/screenshots/m10_memory.png`,
  `m10_instructions.png`, `m10_assistants.png`, `m10_canvas.png`, `m10_automations.png`, and
  `m10_temporary_chat.png`. Live API tests skipped (`OPENAI_API_KEY` absent). Skills/plugins used:
  `ecc:rust-patterns`, `ecc:rust-testing`, visual inspection via screenshot hook.


---

## 2026-12-21 — M11: desktop shell, deep links, command palette, UX polish

### Findings

- **F66 — Pure-Rust desktop module (`src/desktop.rs`).** Added original implementations with
  graceful fallbacks: `hearth://` deep-link parser/formatter (`new`, `new?prompt=…` with percent
  encoding/decoding, `temporary`, `chat/<validated id>`, `settings`, `memory`, `assistants`,
  `canvas`, `automations`, `jobs`, `library`, `mcp`, `voice`, `palette`); `WindowState` JSON
  (`<data-dir>/window.json`, atomic write, clamping to 900–4096 px and ±20,000 position); Unix-socket
  single-instance server (`<data-dir>/hearth.sock`, mode `0600`, line protocol `show` or `hearth://…`,
  stale-socket replacement, cleanup on drop) plus `forward_to_running`; `ksni` StatusNotifierItem
  tray (`Open Hearth`, `New chat`, `New temporary chat`, `Quit Hearth`) with ARGB32 icon rendered
  from the original Hearth SVG; `notify-rust` notifications; `x11rb` X11 global shortcut grab
  (`Ctrl+Alt+Space`, Space keycode discovered from the server keymap, non-blocking poll loop,
  graceful error when no X11 display or grab fails). `ksni` blocking feature + `notify-rust` +
  `x11rb` fetched online; cleanroom dependency audit still passes.
- **F67 — App/main integration.** `HearthApp::new` enables desktop integration (instance server,
  tray, shortcut, best-effort notifications) and records availability lines in `desktop_status`,
  shown at the bottom of Settings and echoed once to stderr; kittest `from_store` apps stay free of
  desktop side effects. `main` forwards to a running instance before opening a window, loads saved
  window geometry for the initial viewport, accepts an optional positional `hearth://…` URI, and
  applies it after launch. `render_ui` polls instance/tray/shortcut events: Show focuses/restores
  the window (`Visible(true)`, `Minimized(false)`, `Focus`), GlobalShortcut focuses and opens the
  command palette, New/Temporary chat switch chats, Quit sends `ViewportCommand::Close`; window
  geometry (inner size + outer position when not maximized) is tracked each frame and saved on
  `Drop`. Background job and automation completions/failures send native notifications when
  enabled (title/name only, no message bodies).
- **F68 — Command palette and prompt starters (`src/commands.rs`).** Catalog of 15 commands plus six
  original prompt starters (`Weekly review`, `Explain a concept`, `Draft an email`, `Debug a
  snippet`, `Plan a project`, `Summarize notes`). Palette modal filters commands and prompts by
  every case-insensitive query term, supports Up/Down/Enter/Esc navigation, click execution, and
  opens via sidebar **Commands**, `Ctrl+Shift+P`, `hearth://palette`, tray/shortcut events, or
  `--open-palette`. Actions cover new/temporary chat, settings, memory, assistants, canvas,
  automations, library, jobs, MCP, voice, theme toggle, export/import, search focus, and prompt
  insertion. Empty state shows four starter buttons that fill and focus the composer.
- **F69 — Layout polish from screenshot inspection.** Sidebar footer overlapped "Commands" with the
  provider status; split into actions row + status row with a taller footer reserve. Palette list
  height reduced so entries do not clip mid-row above the footer hint. Empty state composer width
  matches the 840 px transcript width so the toolbar stays on one row.
- **F70 — Manual Linux verification and limitations.** Real isolated X11 launches reported:
  `Single instance: listening on hearth.sock`, `System tray: active`, `Global shortcut:
  Ctrl+Alt+Space opens the palette`, notifications enabled best effort. End-to-end single-instance
  deep link verified: starting the app with `--data-dir /tmp/hearth-m10-shots --screenshot …`, then
  running a second `hearth --data-dir /tmp/hearth-m10-shots hearth://memory` exited 0 immediately
  and the primary screenshot (`m11_deeplink_memory.png`) shows the Memory modal open. Window state
  file `window.json` was written on exit (`{"width":1240,"height":800,"x":279,"y":171}`) and the
  Unix socket was removed. Global shortcut: the X11 grab request succeeded (`SHORTCUT_READY` in the
  ignored probe), but synthetic XTEST `Ctrl+Alt+Space` (and even plain Space) did not trigger a
  passive `XGrabKey` in this display, including in a standalone python ctypes XGrabKey probe, so the
  live physical hotkey press could not be confirmed interactively here; the event path is covered by
  a kittest (`DesktopEvent::GlobalShortcut` opens the palette) and `--open-palette` screenshot. Tray
  registered successfully and menu callbacks are unit-tested, but no desktop panel screenshot was
  available. Native notification delivery was not visually confirmed; notify-rust errors are
  ignored gracefully. Global shortcut is X11-only (Wayland relies on fallback status); all features
  remain optional with Settings status lines.

### Hypotheses

- **H35 (confirmed)** — Pure-Rust desktop crates (`ksni` blocking, `notify-rust`, `x11rb`) integrate
  into the existing eframe app with no webview/JS runtime and no cleanroom violations; confirmed by
  build, clippy, cleanroom audit and real X11 startup statuses.
- **H36 (confirmed)** — A `0600` Unix socket line protocol gives reliable single-instance behavior
  and forwards `hearth://` deep links to the primary window; confirmed by unit tests and the live
  two-process screenshot verification.

### Decisions

- **D53 — Single instance via Unix socket.** `<data-dir>/hearth.sock` with `show` / deep-link lines;
  second instance forwards and exits; stale sockets are replaced; socket mode `0600`.
- **D54 — Deep-link grammar.** `hearth://` URI paths map to app surfaces; conversation ids are
  validated (`[A-Za-z0-9_-]`); `new?prompt=` is percent-decoded.
- **D55 — Window geometry.** Persist inner size and outer position to `window.json` on drop unless
  maximized; clamp on load; Wayland reports no position so only size is restored there.
- **D56 — Command palette and prompt library.** Static original catalog in `commands.rs`, filtered
  by all query terms; modal keyboard/click navigation; starters fill composer rather than sending.
- **D57 — Optional desktop features.** Tray, notifications, shortcut and single-instance failures
  are reported in Settings status and never block chat; global shortcut is X11-only.

### Evidence

- **E012 — M11 gate (2026-12-21).** `cargo test -j 1 --all`: **123 passed**, **5 ignored** (2 opt-in
  live OpenAI + 2 manual audio + 1 manual X11 shortcut probe), 0 failed: 42 lib unit (incl. 6
  desktop + 2 commands tests), 7 export, 39 mock_openai (incl. 4 M11 kittest flows: deep links,
  palette filtering/navigation/prompt execution, starters, desktop events), 7 mock_voice, 14 store,
  5 stub, 8 existing kittest, 1 desktop_tests public window-state test. `cargo clippy -j 1
  --all-targets -- -D warnings` clean; `cargo fmt --check` clean; `tools/cleanroom-check.sh` PASSED
  with ksni/notify-rust/x11rb added. Real isolated launches captured
  `docs/evidence/screenshots/m11_palette.png`, `m11_starters.png`, and `m11_deeplink_memory.png`
  (second-instance deep link proof). Live API tests skipped (`OPENAI_API_KEY` absent). Skills/plugins
  used: `ecc:rust-patterns`, `ecc:rust-testing`, visual inspection via screenshot hook.


---

## 2026-12-21 — M12: security audit, full verification, parity matrix

### Findings

- **F71 — Security hardening from audit + review agents.** Fixed a URL-validation bypass in
  `normalize_base_url`: naive host splitting accepted `http://localhost:80@evil.example/v1`; it now
  parses with `reqwest::Url`, rejects credentials/query/fragment/whitespace/control chars and
  non-loopback HTTP, and accepts bracketed IPv6 loopback (unit tests added). Fixed a UTF-8 slicing
  panic in `redact_secrets` (`rest[..7]` on non-ASCII input) using byte comparison and added
  multi-secret `redact_secrets_many` (API key + stored MCP authorizations + generic `sk-`/Bearer),
  applied to live errors, tool traces, approval arguments/names, background job snapshots, and
  automation errors. Disabled HTTP redirects (`Policy::none`) on all reqwest clients so
  authenticated bodies (including MCP auth tokens) are never replayed cross-origin. MCP connector
  URL edits now clear saved authorization unless a new token is entered. Local data protection:
  data dir `0700`, DB `0600`, SQLite `secure_delete=ON`, WAL checkpoint on temp purge, canonicalized
  orphan-attachment cleanup on startup, pending attachment cleanup on `Drop`; container downloads
  enforce the 100 MB cap while streaming; background response ids are validated with `safe_id`
  before polling.
- **F72 — Robustness/silent-failure fixes.** Desktop tray/shortcut/instance channels now forward
  through wake threads that call `egui::Context::request_repaint`, so idle/minimized windows react
  immediately; runtime service errors/disconnections update status and surface an error banner,
  socket permission failures abort startup, socket messages use bounded `BufReader` line reads,
  and the X11 grab covers Caps/Num-Lock modifier variants. Jobs: start/cancel guards prevent
  overwriting single in-flight channels, busy buttons are disabled, delete is blocked while
  starting/cancelling, missing API key pauses polling with a visible job error instead of spinning,
  terminal statuses share `jobs::is_terminal_status` (including `incomplete`/`expired`), and
  persisted `starting` jobs + `running` automation runs are reconciled as interrupted on startup.
  Library actions are single-flight with disabled buttons/no-key cache clearing and strict `data`
  array parsing; container citations missing a container id render a readable fallback. Scheduled
  automations report missing key/model/incomplete/cancelled outcomes and reschedule; interval edits
  reschedule from now. Realtime worker spawn/write/interrupt failures emit `RealtimeEvent::Error`;
  `poll_realtime` reports unexpected disconnects. Model-fetch keeps a repaint alive; pending
  dictation is cancelled on chat navigation; playback queue drains consumed samples to bound memory.
- **F73 — Additional review fixes.** Per-chat tool flags are now authoritative instead of OR-ing
  global settings (toggling one option no longer flips others). Temporary chats filter out
  approval-requiring MCP servers and reject approval continuation explicitly (stored responses are
  required). Background jobs/automations use only `require_approval == "never"` MCP servers since
  they cannot show approval UI. Command-palette selection clamps to the rendered 12 entries; deep
  links match scheme/`chat/` case-insensitively; title search no longer truncates older chats at
  200 rows before Unicode case-insensitive matching. Known minor limitation documented: multiple
  MCP approval requests in one response still dispatch one decision per continuation; deferred
  search-hit opening across a temporary-chat discard does not preserve the hit scroll/branch.
- **F74 — Verification, review agents and live status.** Full local gates pass after fixes:
  `cargo test -j 1 --all` **124 passed, 5 ignored, 0 failed** (42 lib unit incl. 6 desktop + 2
  commands + hardened config tests; 7 export; 1 desktop_tests public test; 40 mock_openai incl.
  M10/M11 flows + missing-key job pause + MCP token clear/redaction; 7 mock_voice; 14 store;
  5 stub; 8 kittest; ignores = 2 live OpenAI + 2 manual audio + 1 manual X11 shortcut probe).
  `cargo clippy -j 1 --all-targets -- -D warnings` clean; `cargo fmt --check` clean;
  `tools/cleanroom-check.sh` PASSED (Rust-only, no hard-coded secrets, forbidden-dependency tree
  clean); `cargo build -j 1 --release` succeeded. Release isolated smoke verified single-instance
  deep link (`second_exit=0`), desktop startup statuses (single instance listening, tray active,
  shortcut grab accepted, notifications best-effort), `0700` data dir / `0600` db, `window.json`
  saved and socket removed. Opt-in live tests: `HEARTH_LIVE_OPENAI_TEST=1 cargo test -j 1 --test
  live_openai -- --ignored --nocapture` printed `SKIP: OPENAI_API_KEY is not set` for both tests
  (no network requests); live API smoke remains pending for a user-provided key. ECC review agents
  used: `ecc:security-reviewer` (10 findings), `ecc:silent-failure-hunter` (14 findings),
  `ecc:rust-reviewer` (18 findings); high/medium and low-cost findings fixed, remaining minor
  limitations documented. Removed stray `info:-` ImageMagick artifact from repo root. Parity matrix
  published at `docs/PARITY.md`; global/project docs updated.

### Decisions

- **D58 — Defense in depth for local/API data.** No redirects on authenticated clients; strict URL
  parsing; multi-secret redaction; MCP token cleared on URL change; `0700` data dir / `0600` DB /
  `secure_delete` + WAL checkpoint; streaming download cap; validated response ids.
- **D59 — Fail visibly, recover gracefully.** Busy-state guards and disabled controls; reconciling
  orphaned persisted work; desktop wake bridges; runtime service failures surface; per-chat tool
  flags authoritative; temporary chat approval/MCP limitations explicit.

### Evidence

- **E013 — M12 gate (2026-12-21).** Automated gates: **124 passed / 5 ignored / 0 failed**;
  clippy/fmt clean; cleanroom PASSED; release build + isolated release smoke passed. Live tests
  skipped honestly (`SKIP: OPENAI_API_KEY is not set`). All milestones M0–M12 complete; parity
  matrix `docs/PARITY.md` documents implemented/partial/unsupported ChatGPT-app surfaces. Skills/
  agents used: `ecc:security-reviewer`, `ecc:rust-reviewer`, `ecc:silent-failure-hunter`,
  `ecc:rust-patterns`, `ecc:rust-testing`, `tools/cleanroom-check.sh`.
