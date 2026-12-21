# M1 — REA evidence summary

Date: 2026-12-21 (UTC). Raw REA evidence bundles and extracted files stay outside the repo in
`~/.cache/hearth-rea/`. This file records only Evidence IDs, artifact digests, behavioral observations,
inferences, and limitations.

## Artifact identities and REA Evidence IDs

| Subject | Identity | REA Evidence |
|---|---|---|
| `/usr/lib/chatgpt/resources/app.asar` (Electron main) | sha256 `af95efd6dc50abdb2cf284793127733388e6ebc701081539f0faeb5505b0d533`; 876 entries, ~30 MB | Static analysis parent `ev_b952d38751bea23f75a021bb0be8cd20098ba05684246607372001bda2a94ff8`; summary view `ev_a546d176549a462a9855eaf41082550dbfbbf9a6b6b7e58db07724e03a59b6f1`; extraction parent `ev_90698fa6c9930ff6d5564684d5eadd09e4ec45b87801fccc6ff46c6bab0f7259` / summary `ev_c20b2e442ca8ea41ee58968700f23ebc3e4907332bd217f12f998d38a25180b5` |
| `/usr/lib/chatgpt/resources/webview.asar` (web UI) | sha256 `02cf699dd39059a61d8abeee1baefc7dfd691222edd4ecc83ebcb33189404679`; 15,328 entries, ~439 MB | Extraction parent `ev_5460f35a70f0fea2bbb9ae23304190695c9f81b3af0898730309323501d3b35b` / summary `ev_2d937ba47abf018c3f80dd893e174575abd568ac7efd5c7e1abf5eaf6ac735b5` |
| Extracted webview core (7 selected paths: `index.html`, 6 async JS chunks) | directory sha256 `a1c142aff563e4177c757abfdc6e6b397a6e12ce607bfcf3e72c55df2997d920` | Static analysis parent `ev_0d482f3e447b3f80086a26c91ce831a149b2e77d43e4b4c9a325035eef9af440`; summary view `ev_deea93fe876dd5fec29c2525677adde36b0849246db72202b1f88085e405021f` |
| `/usr/lib/chatgpt/ChatGPT` (Electron ELF) | sha256 `0ad5250cb32d013ed4f1d02151c3966060e478abdd24014eee416faa254a68dd` | Electron fuses `ev_583ae419eb7186df79446e4759841199355db01bc40ba68a8dd3a5594a1327b6` |

REA Evidence IDs above are citations; full bundles live in `~/.cache/hearth-rea/` (e.g.
`app-asar.evidence.json`, `webview-core.evidence.json`).

## Observed facts (static REA evidence)

- **F1 — Main-process architecture (Observed, `ev_b952…` / `ev_a546…`).** Electron main entry is
  `.vite/build/early-bootstrap.js` resolved from `package.json:main`. Inventory covers 607 ASAR entries,
  804 modules; 6 selected main-process sources parsed (7.0 MB text, 601,321 AST nodes, 1,763 findings).
  The main process bundles `better-sqlite3` (local SQLite), `node-pty`, `@parcel/watcher`, worker
  bundles for SQLite writing, chat search, and document search, and an app-server host. Literal IPC
  channels observed between renderer/preload and main include `codex_desktop:connect-app-server-manager`,
  `codex_desktop:connect-app-host`, `codex_desktop:connect-app-data-worker`,
  `codex_desktop:connect-git-worker`, `codex_desktop:app-server-window-port`,
  `codex_desktop:message-for-view`, `codex_desktop:get-preload-bootstrap-info`. The preload exposes an
  `electronBridge` contextBridge API with 17 observed members.
- **F2 — Local persistence/search (Observed, `ev_b952…`, keyword scan of selected sources; source text
  itself not copied).** `sqlite-writer.js` contains versioned schema migrations, SQL DDL for local
  thread/conversation catalogs, and event names such as `thread/search/partial`, `thread/name/updated`,
  `thread/project/updated`, `thread/readState/changed`; `chat-search-worker.js` contains search query
  schemas and thread search handling. This supports a local SQLite store with conversation/message tree
  and project association, and a search index/worker surface.
- **F3 — Web UI bundle shape (Observed, `ev_5460…` / `ev_deea…`).** `webview/index.html` loads 24
  top-level ES module entry scripts and one main CSS bundle (`assets/4ee1ff793df8.css`, 1.77 MB); the
  rest of the UI is split across async JS chunks (9,634 JS files in the extracted tree; no source maps).
  The main app chunk `assets/async/749749.1f4c123a04.js` (9.84 MB) and sidebar/composer/settings chunks
  contain the core UI (`sidebar`, `composer`, `Settings`, `Projects`, `Pin`, `Archive`, `Rename`,
  `Export`). Static route inventory reported 0 grounded routes (single-page app with dynamic routing).
- **F4 — Sidebar/navigation controls (Observed, `ev_deea…`, i18n labels in core chunks).** Controls and
  labels include: New chat; Search chats; New project; project sections; Pinned and Projects sidebar
  sections; Pin chat / Unpin chat; Rename chat (dialog with title "Rename chat" and input placeholder);
  Delete chat (confirmation dialog "Delete chat?"); Archive chat / unarchive; Mark as unread; Copy as
  Markdown; Toggle sidebar; Show/Hide sidebar; organize/sort/filter sidebar (By project / In one list,
  Sort by, Filter by, Archived chats). Sidebar rows surface previews and last-updated metadata.
- **F5 — Chat/composer controls (Observed, `ev_deea…`).** Composer has Send and Stop submit buttons
  (tooltips "Send"/"Stop"), placeholder wording for asking/working, a model picker, and a project/workspace
  picker ("Select your project"/"New project"/"New chat"). Message actions include Edit message,
  Regenerate, Copy, code-block Copy; conversation export includes "Copy as Markdown". Home screen shows a
  centered greeting/hero (several rotating greetings observed) and composer. Temporary chat is described
  as not appearing in conversation history; shared conversations can be read-only.
- **F6 — Search (Observed, `ev_deea…`).** Chat search placeholder "Search chats"; unified command menu
  searches chats, actions, and project files; empty state "No results found"; results are shown with
  conversation context for switching. Search worker/channel evidence in F2 confirms local search plumbing.
- **F7 — Projects (Observed, `ev_deea…`).** "Create project" flow exists; project deletion confirmation
  notes that project chats are permanently deleted (and separate copy for files); chats can be moved to /
  removed from a project; project sidebar sections and "New chat in {projectName}" placeholder; project
  creation via composer project picker ("New project"); local folder/project concepts exist in the app.
- **F8 — Settings/appearance (Observed, `ev_deea…`, i18n + CSS).** Appearance has color mode
  light/dark/system (commands "Switch to dark theme"/"Switch to light theme"); a "send shortcut"/Enter
  behavior setting exists; chat/code font-size overrides exist (`--codex-chat-font-size-override`,
  `--codex-chat-code-font-size-override`); keyboard shortcuts section with shortcut search; reduced-motion
  handling; radius/typography tokens (`--text-base` 14px, `--radius-lg-base` 0.625rem) and theme tokens
  (dark `--color-surface: #181818`, `--color-surface-secondary: #141414`, `--color-text: #dfdfdf`,
  `--color-accent: #339cff`). Keyboard command set includes toggle sidebar, new chat, search chats,
  new project, pin/unpin chat, archive/delete chat, switch theme.
- **F9 — Electron fuses/runtime boundary (Observed, `ev_583a…`).** Fuses: `RunAsNode` disabled,
  `EnableNodeCliInspectArguments` disabled, `EnableEmbeddedAsarIntegrityValidation` enabled,
  `OnlyLoadAppFromAsar` enabled. REA's own `capture_electron_scenario` could not complete: its
  Playwright-Electron launch timed out (`execution_failure`, provider `rea-playwright-electron-active`),
  so no REA runtime capture Evidence ID exists.

## Observed runtime facts (supplemental, isolated unauthenticated launch)

- **F10 — Unauthenticated login screen (supplemental observation, not an REA Evidence ID).** The app was
  launched manually with throwaway `HOME`/`XDG_*`/`CODEX_HOME`/`--user-data-dir` and an unreachable
  loopback proxy, no sign-in, under a wrapper that did not use `--no-sandbox` (an earlier `--no-sandbox`
  attempt was denied by auto mode and not retried). CDP screenshot/DOM saved only under
  `~/.cache/hearth-rea/` (no proprietary image copied to repo). Observed: dark theme (`data-theme=dark`,
  `data-codex-window-type=electron`), 1092×764 CSS px viewport, centered single-column sign-in card on
  `#181818` surface with heading, rounded primary pill button, outlined secondary pill button, and
  centered text link; computed tokens: surface `#181818`, secondary `#141414`, text `#dfdfdf`, accent
  `#339cff`, radius `.625rem`, sans font stack. No sidebar shows before sign-in. Real profile metadata
  hashes of `~/.config/Codex` and `~/.codex` were identical before and after (`3ae68eda…`); no real data
  was opened or written.
- **F11 — Signed-in layout is not runtime-observed.** Because no sign-in was allowed, exact signed-in
  geometry, spacing, and colors are inferred from static CSS/i18n evidence, not observed. Everything
  inferred is marked so in `docs/SPEC.md`.

## Limitations and unknowns

- Webview core analysis: 9,758 inventoried files were outside selected scope; the 9.84 MB main chunk
  exhausted the 1024 MiB analyzer heap during static analysis, and primitive-string/member-alias budgets
  were reached on several chunks. No source maps. Findings from those chunks are partial (Evidence
  `ev_0d48…` limitations).
- REA runtime capture (`capture_electron_scenario`) failed; login-gated surfaces remain unobserved at
  runtime (OQ1/OQ2 in JOURNAL). Supplemental CDP observation is not an REA Evidence ID.
- Static route inventory returned 0 grounded routes; UI structure is derived from bundle modules, CSS
  tokens, and i18n labels rather than executed navigation.
- The app's cloud/model behavior was not exercised and is out of scope (Hearth is offline with no models).

## Behavioral spec and obligation ledger

- `docs/SPEC.md` — numbered requirements with Observed/Inferred/Design choice/Unknown tags.
- `docs/evidence/rea/obligations.json` — equivalent obligation ledger mapping each spec requirement to the
  milestone/test that will verify it. REA's `build_reconstruction_obligation_ledger` requires a
  reviewed-obligation manifest bound to graph node IDs; that reviewed manifest was not produced in M1, so
  the equivalent repo ledger is used and this limitation is recorded (see JOURNAL D8).
