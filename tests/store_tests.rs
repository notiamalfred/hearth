use hearth::models::{
    Assistant, Automation, HistoryGroup, MessageStatus, Role, Settings, ThemeMode, group_for,
    siblings, thread_path,
};
use hearth::providers::ProviderKind;
use hearth::store::{ConversationOptions, Store};
use tempfile::tempdir;

fn temp_store() -> (tempfile::TempDir, Store) {
    let dir = tempdir().unwrap();
    let store = Store::open(dir.path()).unwrap();
    (dir, store)
}

#[test]
fn conversation_and_messages_persist_across_reopen() {
    let dir = tempdir().unwrap();
    {
        let mut store = Store::open(dir.path()).unwrap();
        let project = store.create_project("Field Notes").unwrap();
        let conv = store
            .create_conversation(None, Some(&project.id), "balanced")
            .unwrap();
        assert_eq!(conv.title, "New chat");

        let user = store
            .create_message(
                &conv.id,
                None,
                Role::User,
                "Explain the Hearth data model",
                MessageStatus::Complete,
                None,
                0,
            )
            .unwrap();
        let assistant = store
            .create_message(
                &conv.id,
                Some(&user.id),
                Role::Assistant,
                "It stores a tree of messages in SQLite.",
                MessageStatus::Complete,
                Some("balanced"),
                0,
            )
            .unwrap();
        store
            .set_active_leaf(&conv.id, Some(&assistant.id))
            .unwrap();
        store.rename_conversation(&conv.id, "Data model").unwrap();
        store
            .save_settings(&Settings {
                theme: ThemeMode::Dark,
                font_scale: 1.15,
                send_on_enter: false,
                provider: ProviderKind::Stub,
                model_id: "code".into(),
                ..Settings::default()
            })
            .unwrap();
    }

    let store = Store::open(dir.path()).unwrap();
    let projects = store.list_projects().unwrap();
    assert_eq!(projects.len(), 1);
    assert_eq!(projects[0].name, "Field Notes");
    let convs = store.list_conversations(None).unwrap();
    assert_eq!(convs.len(), 1);
    assert_eq!(convs[0].title, "Data model");
    assert_eq!(
        convs[0].project_id.as_deref(),
        Some(projects[0].id.as_str())
    );
    let msgs = store.list_messages(&convs[0].id).unwrap();
    assert_eq!(msgs.len(), 2);
    assert_eq!(msgs[0].role, Role::User);
    assert_eq!(msgs[1].role, Role::Assistant);
    let settings = store.load_settings().unwrap();
    assert_eq!(settings.theme, ThemeMode::Dark);
    assert!((settings.font_scale - 1.15).abs() < f32::EPSILON);
    assert!(!settings.send_on_enter);
    assert_eq!(settings.model_id, "code");
}

#[test]
fn message_tree_branching_and_active_path() {
    let (_dir, mut store) = temp_store();
    let conv = store.create_conversation(None, None, "balanced").unwrap();
    let u1 = store
        .create_message(
            &conv.id,
            None,
            Role::User,
            "first",
            MessageStatus::Complete,
            None,
            0,
        )
        .unwrap();
    let a1 = store
        .create_message(
            &conv.id,
            Some(&u1.id),
            Role::Assistant,
            "answer one",
            MessageStatus::Complete,
            Some("balanced"),
            0,
        )
        .unwrap();
    let u2 = store
        .create_message(
            &conv.id,
            Some(&a1.id),
            Role::User,
            "second",
            MessageStatus::Complete,
            None,
            0,
        )
        .unwrap();
    let a2 = store
        .create_message(
            &conv.id,
            Some(&u2.id),
            Role::Assistant,
            "answer two",
            MessageStatus::Complete,
            Some("balanced"),
            0,
        )
        .unwrap();
    let a2b = store
        .create_message(
            &conv.id,
            Some(&u2.id),
            Role::Assistant,
            "answer two regenerated",
            MessageStatus::Complete,
            Some("balanced"),
            1,
        )
        .unwrap();

    let msgs = store.list_messages(&conv.id).unwrap();
    let path = thread_path(&msgs, Some(&a2b.id));
    let ids: Vec<&str> = path.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(
        ids,
        vec![
            u1.id.as_str(),
            a1.id.as_str(),
            u2.id.as_str(),
            a2b.id.as_str()
        ]
    );
    let sibs = siblings(&msgs, &a2b.id);
    let sib_ids: Vec<&str> = sibs.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(sib_ids, vec![a2.id.as_str(), a2b.id.as_str()]);

    // Edit user message creates a branch under the same parent.
    let u2b = store
        .create_message(
            &conv.id,
            Some(&a1.id),
            Role::User,
            "second edited",
            MessageStatus::Complete,
            None,
            0,
        )
        .unwrap();
    let a2c = store
        .create_message(
            &conv.id,
            Some(&u2b.id),
            Role::Assistant,
            "edited answer",
            MessageStatus::Complete,
            Some("balanced"),
            0,
        )
        .unwrap();
    store.set_active_leaf(&conv.id, Some(&a2c.id)).unwrap();

    let msgs = store.list_messages(&conv.id).unwrap();
    let path = thread_path(&msgs, Some(&a2c.id));
    let contents: Vec<&str> = path.iter().map(|m| m.content.as_str()).collect();
    assert_eq!(
        contents,
        vec!["first", "answer one", "second edited", "edited answer"]
    );
    assert_eq!(siblings(&msgs, &u2b.id).len(), 2);
}

#[test]
fn projects_crud_and_conversation_assignment() {
    let (_dir, mut store) = temp_store();
    let p1 = store.create_project("Alpha").unwrap();
    let p2 = store.create_project("Beta").unwrap();
    let renamed = store.rename_project(&p1.id, "Alpha Prime").unwrap();
    assert_eq!(renamed.name, "Alpha Prime");

    let c1 = store
        .create_conversation(None, Some(&p1.id), "balanced")
        .unwrap();
    let c2 = store
        .create_conversation(None, Some(&p2.id), "balanced")
        .unwrap();
    let c3 = store.create_conversation(None, None, "balanced").unwrap();

    let a = store.list_conversations(Some(&p1.id)).unwrap();
    assert_eq!(a.len(), 1);
    assert_eq!(a[0].id, c1.id);
    assert_eq!(store.list_conversations(None).unwrap().len(), 3);

    store.delete_project(&p1.id).unwrap();
    let projects = store.list_projects().unwrap();
    assert_eq!(projects.len(), 1);
    let c1_after = store.get_conversation(&c1.id).unwrap();
    assert_eq!(c1_after.project_id, None);
    assert_eq!(
        store
            .get_conversation(&c2.id)
            .unwrap()
            .project_id
            .as_deref(),
        Some(p2.id.as_str())
    );
    assert_eq!(store.get_conversation(&c3.id).unwrap().project_id, None);
}

#[test]
fn pin_and_delete_conversation() {
    let (_dir, mut store) = temp_store();
    let c1 = store
        .create_conversation(Some("Old chat"), None, "balanced")
        .unwrap();
    let c2 = store
        .create_conversation(Some("New chat"), None, "balanced")
        .unwrap();
    store
        .create_message(
            &c1.id,
            None,
            Role::User,
            "hello",
            MessageStatus::Complete,
            None,
            0,
        )
        .unwrap();

    store.set_pinned(&c1.id, true).unwrap();
    let list = store.list_conversations(None).unwrap();
    assert_eq!(list[0].id, c1.id);
    assert!(list[0].pinned);

    store.delete_conversation(&c1.id).unwrap();
    assert!(store.get_conversation(&c1.id).is_err());
    assert!(store.list_messages(&c1.id).unwrap().is_empty());

    store.set_pinned(&c2.id, true).unwrap();
    store.set_pinned(&c2.id, false).unwrap();
    assert!(!store.get_conversation(&c2.id).unwrap().pinned);
}

#[test]
fn search_across_titles_and_messages() {
    let (_dir, mut store) = temp_store();
    let c1 = store
        .create_conversation(Some("Rust ownership notes"), None, "balanced")
        .unwrap();
    store
        .create_message(
            &c1.id,
            None,
            Role::User,
            "Can you explain the borrow checker in simple terms?",
            MessageStatus::Complete,
            None,
            0,
        )
        .unwrap();
    store
        .create_message(
            &c1.id,
            None,
            Role::Assistant,
            "The borrow checker keeps references safe. Hearth offline search works locally.",
            MessageStatus::Complete,
            Some("balanced"),
            0,
        )
        .unwrap();
    let c2 = store
        .create_conversation(Some("Cooking"), None, "balanced")
        .unwrap();
    store
        .create_message(
            &c2.id,
            None,
            Role::User,
            "How do I make soup?",
            MessageStatus::Complete,
            None,
            0,
        )
        .unwrap();

    let hits = store.search("borrow").unwrap();
    assert!(!hits.is_empty());
    let msg_hit = hits.iter().find(|h| h.message_id.is_some()).unwrap();
    assert_eq!(msg_hit.conversation_id, c1.id);
    assert!(msg_hit.snippet.to_lowercase().contains("borrow"));
    assert!(hits.iter().all(|h| h.conversation_id == c1.id));

    let case_hits = store.search("BORROW").unwrap();
    assert_eq!(case_hits.len(), hits.len());

    let title_hits = store.search("ownership").unwrap();
    assert!(
        title_hits
            .iter()
            .any(|h| h.conversation_id == c1.id && h.message_id.is_none())
    );

    assert!(store.search("no-such-term-xyz").unwrap().is_empty());
    assert!(store.search("   ").unwrap().is_empty());
    // Bundled SQLite enables FTS5; LIKE remains the fallback path if unavailable.
    assert!(store.fts_enabled(), "bundled SQLite should provide FTS5");
}

#[test]
fn validation_and_missing_ids_return_errors() {
    let (_dir, mut store) = temp_store();
    assert!(store.create_project("   ").is_err());
    assert!(store.get_conversation("missing").is_err());
    assert!(store.get_project("missing").is_err());
    assert!(store.delete_conversation("missing").is_err());
    let conv = store.create_conversation(None, None, "balanced").unwrap();
    assert!(store.rename_conversation(&conv.id, "  ").is_err());
    assert!(
        store
            .set_conversation_project(&conv.id, Some("missing-project"))
            .is_err()
    );
    assert!(
        store
            .update_message("missing", "x", MessageStatus::Complete)
            .is_err()
    );
}

#[test]
fn history_grouping_and_settings_defaults() {
    let day = 86_400_000_i64;
    let now = 1_800_000_000_000_i64;
    assert_eq!(group_for(now, now), HistoryGroup::Today);
    assert_eq!(group_for(now - day, now), HistoryGroup::Yesterday);
    assert_eq!(group_for(now - 3 * day, now), HistoryGroup::Previous7Days);
    assert_eq!(group_for(now - 30 * day, now), HistoryGroup::Older);

    let s = Settings::default();
    assert_eq!(s.theme, ThemeMode::System);
    assert!((s.font_scale - 1.0).abs() < f32::EPSILON);
    assert!(s.send_on_enter);
    assert_eq!(s.provider, ProviderKind::OpenAi);
}

#[test]
fn search_handles_punctuation_substrings_and_unicode_titles() {
    let (_dir, mut store) = temp_store();
    let conv = store
        .create_conversation(Some("École notes"), None, "balanced")
        .unwrap();
    store
        .create_message(
            &conv.id,
            None,
            Role::User,
            "don't stop the foo-bar rocket",
            MessageStatus::Complete,
            None,
            0,
        )
        .unwrap();

    assert!(!store.search("don't").unwrap().is_empty());
    assert!(!store.search("foo-bar").unwrap().is_empty());
    assert!(
        !store.search("ock").unwrap().is_empty(),
        "substring fallback"
    );
    let title_hits = store.search("école").unwrap();
    assert!(
        title_hits
            .iter()
            .any(|h| h.conversation_id == conv.id && h.message_id.is_none())
    );
}

#[test]
fn delete_message_repairs_active_leaf_and_fts() {
    let (_dir, mut store) = temp_store();
    let conv = store
        .create_conversation(Some("Tree"), None, "balanced")
        .unwrap();
    let u1 = store
        .create_message(
            &conv.id,
            None,
            Role::User,
            "rootquestion",
            MessageStatus::Complete,
            None,
            0,
        )
        .unwrap();
    let a1 = store
        .create_message(
            &conv.id,
            Some(&u1.id),
            Role::Assistant,
            "firstanswer",
            MessageStatus::Complete,
            Some("balanced"),
            0,
        )
        .unwrap();
    let u2 = store
        .create_message(
            &conv.id,
            Some(&a1.id),
            Role::User,
            "secondquestion",
            MessageStatus::Complete,
            None,
            0,
        )
        .unwrap();
    let a2 = store
        .create_message(
            &conv.id,
            Some(&u2.id),
            Role::Assistant,
            "uniquetermalpha",
            MessageStatus::Complete,
            Some("balanced"),
            0,
        )
        .unwrap();
    store.set_active_leaf(&conv.id, Some(&a2.id)).unwrap();

    store.delete_message(&a2.id).unwrap();
    let conv_after = store.get_conversation(&conv.id).unwrap();
    assert_eq!(conv_after.active_leaf_id.as_deref(), Some(u2.id.as_str()));
    assert!(store.search("uniquetermalpha").unwrap().is_empty());

    // Deleting a parent cascades children and removes their FTS rows as well.
    let a3 = store
        .create_message(
            &conv.id,
            Some(&u2.id),
            Role::Assistant,
            "uniquetermbeta",
            MessageStatus::Complete,
            Some("balanced"),
            0,
        )
        .unwrap();
    store.set_active_leaf(&conv.id, Some(&a3.id)).unwrap();
    store.delete_message(&u2.id).unwrap();
    assert!(store.get_message(&a3.id).is_err());
    assert!(store.search("uniquetermbeta").unwrap().is_empty());
    let repaired = store.get_conversation(&conv.id).unwrap();
    assert_eq!(repaired.active_leaf_id.as_deref(), Some(a1.id.as_str()));
}

#[test]
fn parent_and_active_leaf_must_belong_to_conversation() {
    let (_dir, mut store) = temp_store();
    let c1 = store
        .create_conversation(Some("One"), None, "balanced")
        .unwrap();
    let c2 = store
        .create_conversation(Some("Two"), None, "balanced")
        .unwrap();
    let m2 = store
        .create_message(
            &c2.id,
            None,
            Role::User,
            "foreign",
            MessageStatus::Complete,
            None,
            0,
        )
        .unwrap();
    assert!(
        store
            .create_message(
                &c1.id,
                Some(&m2.id),
                Role::Assistant,
                "bad parent",
                MessageStatus::Complete,
                Some("balanced"),
                0
            )
            .is_err()
    );
    assert!(store.set_active_leaf(&c1.id, Some(&m2.id)).is_err());
    assert!(
        store
            .get_conversation(&c1.id)
            .unwrap()
            .active_leaf_id
            .is_none()
    );
}

#[test]
fn corrupt_settings_json_falls_back_to_defaults() {
    let dir = tempdir().unwrap();
    {
        let _store = Store::open(dir.path()).unwrap();
    }
    let conn = rusqlite::Connection::open(dir.path().join("hearth.db")).unwrap();
    conn.execute(
        "INSERT INTO settings (key, value) VALUES ('settings', '{not json')",
        [],
    )
    .unwrap();
    drop(conn);
    let store = Store::open(dir.path()).unwrap();
    let settings = store.load_settings().unwrap();
    assert_eq!(settings.theme, ThemeMode::System);
    assert!(settings.send_on_enter);
    // The unreadable row is cleared so subsequent saves/loads are clean.
    assert_eq!(store.load_settings().unwrap().model_id, settings.model_id);
}

#[test]
fn attachments_and_citations_persist_and_cascade_on_delete() {
    use hearth::attachments::Attachment;
    let (dir, mut store) = temp_store();
    let conv = store
        .create_conversation(Some("Media"), None, "balanced")
        .unwrap();
    let user = store
        .create_message(
            &conv.id,
            None,
            Role::User,
            "Look at this",
            MessageStatus::Complete,
            None,
            0,
        )
        .unwrap();
    let assistant = store
        .create_message(
            &conv.id,
            Some(&user.id),
            Role::Assistant,
            "I see it",
            MessageStatus::Complete,
            Some("balanced"),
            0,
        )
        .unwrap();
    let attachment = Attachment {
        id: "att-1".into(),
        conversation_id: conv.id.clone(),
        message_id: Some(user.id.clone()),
        kind: "image".into(),
        filename: "pixel.png".into(),
        path: dir
            .path()
            .join("attachments/pixel.png")
            .display()
            .to_string(),
        mime: "image/png".into(),
        size_bytes: 42,
        width: Some(2),
        height: Some(2),
        created_at: 1,
    };
    store
        .add_message_attachments(&conv.id, &user.id, std::slice::from_ref(&attachment))
        .unwrap();
    let listed = store.list_attachments(&conv.id).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].filename, "pixel.png");
    assert_eq!(store.list_message_attachments(&user.id).unwrap().len(), 1);
    assert!(store.list_attachments("missing").unwrap().is_empty());

    store
        .replace_message_citations(
            &assistant.id,
            &[
                ("One".into(), "https://example.com/1".into()),
                ("Two".into(), "https://example.com/2".into()),
            ],
        )
        .unwrap();
    assert_eq!(
        store.list_message_citations(&assistant.id).unwrap(),
        vec![
            ("One".to_string(), "https://example.com/1".to_string()),
            ("Two".to_string(), "https://example.com/2".to_string())
        ]
    );
    let grouped = store.list_citations_for_conversation(&conv.id).unwrap();
    assert_eq!(grouped.len(), 1);
    assert_eq!(grouped[0].0, assistant.id);
    assert_eq!(grouped[0].1.len(), 2);

    // Replacing clears old rows.
    store
        .replace_message_citations(
            &assistant.id,
            &[("Only".into(), "https://example.com/3".into())],
        )
        .unwrap();
    assert_eq!(
        store.list_message_citations(&assistant.id).unwrap().len(),
        1
    );
    assert!(store.replace_message_citations("missing", &[]).is_err());

    store.delete_conversation(&conv.id).unwrap();
    assert!(store.list_attachments(&conv.id).unwrap().is_empty());
    assert!(
        store
            .list_message_citations(&assistant.id)
            .unwrap()
            .is_empty()
    );
    assert!(
        store
            .list_citations_for_conversation(&conv.id)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn memories_assistants_documents_and_automations_crud() {
    let (_dir, mut store) = temp_store();

    assert!(store.create_memory("   ").is_err());
    let first = store.create_memory("Prefers concise answers").unwrap();
    assert!(first.enabled);
    let second = store.create_memory("Lives in Lisbon").unwrap();
    let updated = store
        .update_memory(&first.id, "Prefers short answers", false)
        .unwrap();
    assert!(!updated.enabled);
    assert_eq!(updated.content, "Prefers short answers");
    assert_eq!(store.list_memories().unwrap().len(), 2);
    store.delete_memory(&second.id).unwrap();
    assert_eq!(store.list_memories().unwrap().len(), 1);

    assert!(
        store
            .create_assistant(&Assistant {
                name: "   ".into(),
                ..Assistant::default()
            })
            .is_err()
    );
    let mut draft = Assistant {
        name: "  Research  ".into(),
        description: " Deep dives ".into(),
        instructions: "Cite sources".into(),
        model_id: "gpt-x".into(),
        reasoning_effort: "HIGH".into(),
        web_search: true,
        code_interpreter: true,
        code_tool: "shell".into(),
        vector_store_id: "vs_1".into(),
        ..Assistant::default()
    };
    let created = store.create_assistant(&draft).unwrap();
    assert_eq!(created.name, "Research");
    assert_eq!(created.description, "Deep dives");
    assert_eq!(created.reasoning_effort, "high");
    assert_eq!(created.code_tool, "shell");
    draft.id = created.id.clone();
    draft.name = "Research 2".into();
    draft.web_search = false;
    let edited = store.update_assistant(&draft).unwrap();
    assert_eq!(edited.name, "Research 2");
    assert!(!edited.web_search);
    assert_eq!(edited.created_at, created.created_at);
    store.delete_assistant(&created.id).unwrap();
    assert!(store.list_assistants().unwrap().is_empty());

    let doc = store.create_document("", "", "hello").unwrap();
    assert_eq!(doc.title, "Untitled document");
    assert_eq!(doc.language, "markdown");
    store
        .update_document(&doc.id, "Notes", "Rust", "fn main() {}")
        .unwrap();
    let loaded = store.get_document(&doc.id).unwrap();
    assert_eq!(loaded.title, "Notes");
    assert_eq!(loaded.language, "rust");
    assert_eq!(loaded.content, "fn main() {}");
    assert_eq!(store.list_documents().unwrap().len(), 1);
    store.delete_document(&doc.id).unwrap();
    assert!(store.get_document(&doc.id).is_err());

    assert!(
        store
            .create_automation(Automation {
                prompt: "   ".into(),
                ..Automation::default()
            })
            .is_err()
    );
    let auto = store
        .create_automation(Automation {
            name: String::new(),
            prompt: "Summarize AI news".into(),
            interval_minutes: 0,
            model_id: "gpt-a".into(),
            ..Automation::default()
        })
        .unwrap();
    assert_eq!(auto.interval_minutes, 1);
    assert!(!auto.name.is_empty());
    assert!(auto.enabled);
    assert!(auto.next_run_at.is_some());
    assert_eq!(store.list_automations().unwrap().len(), 1);
    let run = store.create_automation_run(&auto.id).unwrap();
    assert_eq!(run.status, "running");
    assert!(run.finished_at.is_none());
    store
        .finish_automation_run(&run.id, "completed", "Done", None)
        .unwrap();
    let runs = store.list_automation_runs(&auto.id).unwrap();
    assert_eq!(runs[0].status, "completed");
    assert_eq!(runs[0].result_text, "Done");
    assert!(runs[0].finished_at.is_some());
    let pending = store.create_automation_run(&auto.id).unwrap();
    assert_eq!(
        store
            .fail_unfinished_automation_runs("Interrupted when Hearth closed")
            .unwrap(),
        1
    );
    let interrupted = store
        .list_automation_runs(&auto.id)
        .unwrap()
        .into_iter()
        .find(|run| run.id == pending.id)
        .unwrap();
    assert_eq!(interrupted.status, "error");
    assert_eq!(
        interrupted.error.as_deref(),
        Some("Interrupted when Hearth closed")
    );
    assert!(interrupted.finished_at.is_some());
    let mut edit = auto.clone();
    edit.enabled = false;
    edit.name = "Updated".into();
    edit.interval_minutes = 30;
    let edited = store.update_automation(edit).unwrap();
    assert!(!edited.enabled);
    assert!(edited.next_run_at.is_none());
    assert_eq!(edited.name, "Updated");
    store
        .set_automation_next_run(&auto.id, Some(12_345))
        .unwrap();
    assert_eq!(
        store.list_automations().unwrap()[0].next_run_at,
        Some(12_345)
    );
    store.delete_automation(&auto.id).unwrap();
    assert!(store.list_automation_runs(&auto.id).unwrap().is_empty());
}

#[test]
fn temporary_chats_are_hidden_and_purged_on_cleanup() {
    let (_dir, mut store) = temp_store();
    let permanent = store
        .create_conversation(Some("Permanent"), None, "balanced")
        .unwrap();
    let mut options = ConversationOptions {
        temporary: true,
        ..ConversationOptions::default()
    };
    options.provider = "openai".into();
    options.model_id = "gpt-test".into();
    let temporary = store
        .create_conversation_with_options(Some("Secret temp"), None, options)
        .unwrap();
    assert!(temporary.temporary);
    store
        .create_message(
            &temporary.id,
            None,
            Role::User,
            "hidden temporary phrase",
            MessageStatus::Complete,
            None,
            0,
        )
        .unwrap();
    let listed = store.list_conversations(None).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, permanent.id);
    assert!(store.search("hidden temporary").unwrap().is_empty());
    assert!(store.search("Secret temp").unwrap().is_empty());
    assert_eq!(
        store.list_temporary_conversation_ids().unwrap(),
        vec![temporary.id.clone()]
    );
    assert_eq!(
        store.delete_temporary_conversations().unwrap(),
        vec![temporary.id.clone()]
    );
    assert!(store.get_conversation(&temporary.id).is_err());
    assert_eq!(store.list_conversations(None).unwrap().len(), 1);
}
