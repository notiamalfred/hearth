use std::path::Path;

use egui::accesskit::Role;
use egui::{Key, Modifiers};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;
use hearth::app::HearthApp;
use hearth::models::{MessageStatus, Role as MsgRole, Settings, ThemeMode};
use hearth::providers::ProviderKind;
use hearth::store::Store;
use tempfile::TempDir;

fn make_harness(dir: &Path) -> Harness<'static, HearthApp> {
    let mut store = Store::open(dir).unwrap();
    let existing = store.load_settings().unwrap();
    if existing.provider != ProviderKind::Stub
        || !hearth::providers::is_valid_model(&existing.model_id)
    {
        let settings = Settings {
            provider: ProviderKind::Stub,
            model_id: "balanced".to_string(),
            ..existing
        };
        store.save_settings(&settings).unwrap();
    }
    let app = HearthApp::from_store(store, dir.to_path_buf())
        .unwrap()
        .with_manual_stream();
    Harness::builder()
        .with_size([1240.0, 800.0])
        .with_max_steps(64)
        .build_ui_state(|ui, app: &mut HearthApp| app.render_ui(ui), app)
}

fn type_into_labeled_input(h: &mut Harness<'_, HearthApp>, label: &str, text: &str) {
    let node = h.get_by_role_and_label(Role::TextInput, label);
    node.focus();
    node.type_text(text);
    h.run();
}

fn send_message(h: &mut Harness<'_, HearthApp>, text: &str) {
    let composer = h.get_by_role(Role::MultilineTextInput);
    composer.focus();
    composer.type_text(text);
    h.run();
    h.get_by_label("Send").click();
    h.run();
    h.state_mut().tick_stream(u64::MAX);
    h.run();
}

#[test]
fn empty_state_and_send_stream_ui_flow() {
    let dir = TempDir::new().unwrap();
    let mut h = make_harness(dir.path());
    h.run();

    assert!(h.query_by_label("What shall we explore?").is_some());
    assert!(h.query_by_label("New chat").is_some());
    assert!(h.query_by_label("Settings").is_some());

    let composer = h.get_by_role(Role::MultilineTextInput);
    composer.focus();
    composer.type_text("Explain rust ownership");
    h.run();
    h.get_by_label("Send").click();
    h.run();
    h.state_mut().tick_stream(u64::MAX);
    h.run();

    let path = h.state().active_path().to_vec();
    assert_eq!(path.len(), 2);
    assert_eq!(path[0].role, MsgRole::User);
    assert_eq!(path[0].content, "Explain rust ownership");
    assert_eq!(path[1].role, MsgRole::Assistant);
    assert_eq!(path[1].status, MessageStatus::Complete);
    assert!(!path[1].content.is_empty());
    assert_eq!(h.state().conversations().len(), 1);
    assert_eq!(h.state().conversations()[0].title, "Explain rust ownership");
    assert!(h.query_by_label("Regenerate").is_some());
    assert!(h.query_by_label("Edit").is_some());
}

#[test]
fn stop_regenerate_edit_branch_ui_flow() {
    let dir = TempDir::new().unwrap();
    let mut h = make_harness(dir.path());
    h.run();

    let composer = h.get_by_role(Role::MultilineTextInput);
    composer.focus();
    composer.type_text("Write rust code for a stack");
    h.run();
    h.get_by_label("Send").click();
    h.run();

    // Emit one chunk, then stop via the UI.
    assert!(h.state_mut().pump_stream_once());
    h.run();
    let first_assistant_id = h.state().active_path()[1].id.clone();
    let first_user_id = h.state().active_path()[0].id.clone();
    assert!(h.query_by_label("Stop").is_some());
    h.get_by_label("Stop").click();
    h.run();

    let path = h.state().active_path().to_vec();
    assert_eq!(path[1].status, MessageStatus::Stopped);
    assert!(!path[1].content.is_empty());

    // Regenerate creates a second assistant version.
    h.get_by_label("Regenerate").click();
    h.run();
    h.state_mut().tick_stream(u64::MAX);
    h.run();
    let path = h.state().active_path().to_vec();
    assert_eq!(path.len(), 2);
    assert_ne!(path[1].id, first_assistant_id);
    assert_eq!(path[1].status, MessageStatus::Complete);
    assert!(
        h.query_by_label("1 / 2").is_some() || h.query_by_label("2 / 2").is_some(),
        "sibling version indicator should be visible"
    );

    // Switch back to the first assistant version.
    h.get_by_label("‹ Prev").click();
    h.run();
    assert_eq!(h.state().active_path()[1].id, first_assistant_id);
    assert_eq!(h.state().active_path()[1].status, MessageStatus::Stopped);

    // Edit the user message -> new branch under the same root.
    h.get_by_label("Edit").click();
    h.run();
    assert!(h.query_by_label("Editing message").is_some());
    h.state_mut().set_composer_text("Edited rust prompt");
    h.run();
    h.get_by_label("Send").click();
    h.run();
    h.state_mut().tick_stream(u64::MAX);
    h.run();

    let path = h.state().active_path().to_vec();
    assert_eq!(path.len(), 2);
    assert_eq!(path[0].role, MsgRole::User);
    assert_eq!(path[0].content, "Edited rust prompt");
    assert_ne!(path[0].id, first_user_id);
    assert_eq!(path[1].role, MsgRole::Assistant);
    assert!(
        h.query_by_label("1 / 2").is_some() || h.query_by_label("2 / 2").is_some(),
        "sibling indicator should appear for edited branch"
    );
}

#[test]
fn projects_and_search_ui_flow() {
    let dir = TempDir::new().unwrap();
    let mut h = make_harness(dir.path());
    h.run();

    h.get_by_label("+ New project").click();
    h.run();
    type_into_labeled_input(&mut h, "Project name", "Research");
    h.get_by_label("Create").click();
    h.run();
    assert_eq!(h.state().projects().len(), 1);
    let project_id = h.state().projects()[0].id.clone();

    h.get_by_label("Research").click();
    h.run();
    assert!(h.query_by_label("New chat in Research").is_some());

    send_message(&mut h, "First question");
    send_message(&mut h, "A second note about nebula");
    let conversation_id = h.state().current_conversation().unwrap().id.clone();
    assert_eq!(
        h.state()
            .current_conversation()
            .unwrap()
            .project_id
            .as_deref(),
        Some(project_id.as_str())
    );
    assert_eq!(h.state().active_path().len(), 4);

    // Empty search results state.
    let search = h.get_by_role(Role::TextInput);
    search.focus();
    search.type_text("zzzznotfound");
    h.run();
    h.run();
    assert!(h.query_by_label("No results found").is_some());

    // Search finds the second message only (conversation title is "First question").
    h.state_mut().set_search_query("nebula");
    h.run();
    let hits = h.state().store().search("nebula").unwrap();
    assert!(
        hits.iter()
            .any(|hit| hit.conversation_id == conversation_id && hit.message_id.is_some())
    );
    // The single search result button uses the conversation title; click it to reopen.
    h.get_all_by_role_and_label(Role::Button, "First question")
        .next()
        .unwrap()
        .click();
    h.run();
    assert_eq!(
        h.state().current_conversation().unwrap().id,
        conversation_id
    );
}

#[test]
fn settings_theme_export_import_ui_flow() {
    let dir = TempDir::new().unwrap();
    let mut h = make_harness(dir.path());
    h.run();

    // Theme and settings through the modal.
    h.get_by_label("Settings").click();
    h.run();
    h.get_by_label("Dark").click();
    h.run();
    assert_eq!(h.state().settings().theme, ThemeMode::Dark);
    assert!(h.state().palette().dark);
    h.get_by_label("Done").click();
    h.run();

    send_message(&mut h, "Hello settings");
    let conversation_id = h.state().current_conversation().unwrap().id.clone();

    // Export Markdown to the default path through the modal.
    h.get_by_label("Export").click();
    h.run();
    h.get_by_label("Save file").click();
    h.run();
    let export_path = dir.path().join("exports").join("hello-settings.md");
    assert!(
        export_path.exists(),
        "export file should be written at {}",
        export_path.display()
    );
    let exported = std::fs::read_to_string(&export_path).unwrap();
    assert!(exported.contains("# Hello settings"));
    assert!(exported.contains("## You"));
    drop(h);

    // Reopen the same data dir: theme persists; import the exported Markdown.
    let mut h = make_harness(dir.path());
    h.run();
    assert_eq!(h.state().settings().theme, ThemeMode::Dark);
    assert!(h.state().palette().dark);

    h.get_by_label("Import").click();
    h.run();
    type_into_labeled_input(&mut h, "File path", export_path.to_str().unwrap());
    h.get_by_label("Import file").click();
    h.run();
    assert_eq!(h.state().conversations().len(), 2);
    let current = h.state().current_conversation().unwrap();
    assert_ne!(current.id, conversation_id);
    assert_eq!(current.title, "Hello settings");
    assert_eq!(h.state().active_path().len(), 2);
}

#[test]
fn pin_rename_move_and_delete_ui_flow() {
    let dir = TempDir::new().unwrap();
    let mut h = make_harness(dir.path());
    h.run();
    h.state_mut().create_project("Work").unwrap();
    h.run();

    send_message(&mut h, "Manage me");
    let conversation_id = h.state().current_conversation().unwrap().id.clone();

    // Pin / unpin through header buttons.
    h.get_by_label("Pin").click();
    h.run();
    assert!(h.state().current_conversation().unwrap().pinned);
    h.get_by_label("Unpin").click();
    h.run();
    assert!(!h.state().current_conversation().unwrap().pinned);

    // Rename through modal (replace title via select-all + type).
    h.get_by_label("Rename").click();
    h.run();
    let input = h.get_by_role_and_label(Role::TextInput, "Chat title");
    input.focus();
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    input.type_text("Renamed chat");
    h.run();
    h.get_by_label("Save").click();
    h.run();
    assert_eq!(
        h.state().current_conversation().unwrap().title,
        "Renamed chat"
    );

    // Move through the API, then verify the move modal opens and cancels cleanly.
    let work_id = h.state().projects()[0].id.clone();
    h.state_mut()
        .move_current_to_project(Some(&work_id))
        .unwrap();
    h.run();
    assert_eq!(
        h.state()
            .current_conversation()
            .unwrap()
            .project_id
            .as_deref(),
        Some(work_id.as_str())
    );
    h.get_by_label("Move").click();
    h.run();
    assert!(h.query_by_label("Move to project").is_some());
    h.get_by_label("Cancel").click();
    h.run();
    assert!(h.query_by_label("Move to project").is_none());

    // Delete requires confirmation.
    h.get_by_label("Delete").click();
    h.run();
    assert!(h.query_by_label("Delete chat?").is_some());
    h.get_by_label("Delete permanently").click();
    h.run();
    assert!(h.state().current_conversation().is_none());
    assert!(
        h.state()
            .store()
            .get_conversation(&conversation_id)
            .is_err()
    );
    assert!(h.state().conversations().is_empty());
}

#[test]
fn project_rename_delete_and_shortcuts_ui_flow() {
    let dir = TempDir::new().unwrap();
    let mut h = make_harness(dir.path());
    h.run();
    h.state_mut().create_project("Alpha").unwrap();
    h.run();

    // Select project, rename it through the modal, then delete it with confirmation.
    h.get_by_label("Alpha").click();
    h.run();
    assert!(h.query_by_label("Rename project").is_some());
    h.get_by_label("Rename project").click();
    h.run();
    let input = h.get_by_role_and_label(Role::TextInput, "Project name");
    input.focus();
    h.key_press_modifiers(Modifiers::COMMAND, Key::A);
    input.type_text("Beta");
    h.run();
    h.get_by_label("Save").click();
    h.run();
    assert_eq!(h.state().projects()[0].name, "Beta");

    h.get_by_label("Delete project").click();
    h.run();
    assert!(h.query_by_label("Delete project?").is_some());
    h.get_by_label("Delete permanently").click();
    h.run();
    assert!(h.state().projects().is_empty());

    // Keyboard shortcuts: Ctrl+K focuses search; Ctrl+N starts a fresh chat.
    h.key_press_modifiers(Modifiers::COMMAND, Key::K);
    h.run();
    assert!(h.get_by_role(Role::TextInput).is_focused());

    send_message(&mut h, "Shortcut test");
    assert!(h.state().current_conversation().is_some());
    h.key_press_modifiers(Modifiers::COMMAND, Key::N);
    h.run();
    assert!(h.state().current_conversation().is_none());
    assert!(h.query_by_label("What shall we explore?").is_some());
}

#[test]
fn search_hit_on_inactive_branch_switches_branch() {
    let dir = TempDir::new().unwrap();
    let mut h = make_harness(dir.path());
    h.run();

    send_message(&mut h, "Root question");
    send_message(&mut h, "Hidden old branch token");
    let old_second_id = h.state().active_path()[2].id.clone();

    // Edit the first user message, replacing the active branch.
    let first_user_id = h.state().active_path()[0].id.clone();
    h.state_mut().begin_edit(&first_user_id);
    h.state_mut().set_composer_text("Root question edited");
    h.run();
    h.get_by_label("Send").click();
    h.run();
    h.state_mut().tick_stream(u64::MAX);
    h.run();
    assert!(
        !h.state()
            .active_path()
            .iter()
            .any(|m| m.content == "Hidden old branch token")
    );

    h.state_mut().set_search_query("Hidden old");
    h.run();
    let hit_button = h
        .get_all_by_role_and_label(Role::Button, "Root question")
        .next()
        .unwrap();
    hit_button.click();
    h.run();
    assert!(
        h.state()
            .active_path()
            .iter()
            .any(|m| m.id == old_second_id && m.content == "Hidden old branch token"),
        "opening a search hit should switch to the branch containing it"
    );
}

#[test]
fn modal_blocks_new_chat_shortcut() {
    let dir = TempDir::new().unwrap();
    let mut h = make_harness(dir.path());
    h.run();
    send_message(&mut h, "Keep this open");
    assert!(h.state().current_conversation().is_some());

    h.get_by_label("Rename").click();
    h.run();
    h.key_press_modifiers(Modifiers::COMMAND, Key::N);
    h.run();
    assert!(
        h.state().current_conversation().is_some(),
        "Ctrl+N should not start a new chat while a dialog is open"
    );
    h.get_by_label("Cancel").click();
    h.run();
    assert!(h.state().current_conversation().is_some());
}
