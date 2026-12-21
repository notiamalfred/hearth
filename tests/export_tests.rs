use hearth::export::{export_json, export_markdown, import_json, import_markdown};
use hearth::models::{MessageStatus, Role};
use hearth::store::Store;
use tempfile::tempdir;

fn seeded_store() -> (tempfile::TempDir, Store, String) {
    let dir = tempdir().unwrap();
    let mut store = Store::open(dir.path()).unwrap();
    let conv = store
        .create_conversation(Some("Trip planning"), None, "balanced")
        .unwrap();
    let u = store
        .create_message(
            &conv.id,
            None,
            Role::User,
            "Plan a weekend in Kyoto",
            MessageStatus::Complete,
            None,
            0,
        )
        .unwrap();
    let a1 = store
        .create_message(
            &conv.id,
            Some(&u.id),
            Role::Assistant,
            "Day 1: temples.\nDay 2: food.",
            MessageStatus::Complete,
            Some("balanced"),
            0,
        )
        .unwrap();
    let a2 = store
        .create_message(
            &conv.id,
            Some(&u.id),
            Role::Assistant,
            "Day 1: gardens.\nDay 2: markets.",
            MessageStatus::Stopped,
            Some("balanced"),
            1,
        )
        .unwrap();
    store.set_active_leaf(&conv.id, Some(&a2.id)).unwrap();
    let _ = a1;
    (dir, store, conv.id)
}

#[test]
fn json_roundtrip_preserves_active_thread() {
    let (_dir, mut store, conv_id) = seeded_store();
    let json = export_json(&store, &conv_id).unwrap();
    assert!(json.contains("hearth-export"));
    assert!(json.contains("Day 1: gardens"));

    let imported = import_json(&mut store, &json).unwrap();
    assert_ne!(imported.id, conv_id);
    assert_eq!(imported.title, "Trip planning");
    let msgs = store.list_messages(&imported.id).unwrap();
    assert_eq!(msgs.len(), 2);
    assert_eq!(msgs[0].role, Role::User);
    assert_eq!(msgs[0].content, "Plan a weekend in Kyoto");
    assert_eq!(msgs[1].role, Role::Assistant);
    assert_eq!(msgs[1].content, "Day 1: gardens.\nDay 2: markets.");
    assert_eq!(msgs[1].status, MessageStatus::Stopped);
    assert_eq!(
        imported.active_leaf_id.as_deref(),
        Some(msgs[1].id.as_str())
    );
}

#[test]
fn markdown_export_and_import_roundtrip() {
    let (_dir, mut store, conv_id) = seeded_store();
    let md = export_markdown(&store, &conv_id).unwrap();
    assert!(md.starts_with("# Trip planning"));
    assert!(md.contains("## You"));
    assert!(md.contains("Plan a weekend in Kyoto"));
    assert!(md.contains("## Hearth"));
    assert!(md.contains("Day 1: gardens"));

    let imported = import_markdown(&mut store, &md).unwrap();
    assert_eq!(imported.title, "Trip planning");
    let msgs = store.list_messages(&imported.id).unwrap();
    assert_eq!(msgs.len(), 2);
    assert_eq!(msgs[0].content.trim(), "Plan a weekend in Kyoto");
    assert_eq!(msgs[1].content.trim(), "Day 1: gardens.\nDay 2: markets.");
}

#[test]
fn invalid_imports_are_rejected_without_creating_conversations() {
    let (_dir, mut store, _conv_id) = seeded_store();
    let before = store.list_conversations(None).unwrap().len();

    assert!(import_json(&mut store, "{not json").is_err());
    assert!(
        import_json(
            &mut store,
            r#"{"format":"other","version":1,"title":"x","messages":[]}"#
        )
        .is_err()
    );
    assert!(
        import_json(
            &mut store,
            r#"{"format":"hearth-export","version":99,"title":"x","messages":[]}"#
        )
        .is_err()
    );
    assert!(import_markdown(&mut store, "just some prose with no sections").is_err());

    assert_eq!(store.list_conversations(None).unwrap().len(), before);
}

#[test]
fn json_roundtrip_preserves_pinned_and_timestamps() {
    let (_dir, mut store, conv_id) = seeded_store();
    store.set_pinned(&conv_id, true).unwrap();
    let original = store.list_messages(&conv_id).unwrap();
    let json = export_json(&store, &conv_id).unwrap();
    let imported = import_json(&mut store, &json).unwrap();
    assert!(imported.pinned);
    let msgs = store.list_messages(&imported.id).unwrap();
    assert_eq!(msgs.len(), 2);
    assert_eq!(msgs[0].created_at, original[0].created_at);
    assert_eq!(msgs[1].created_at, original[2].created_at);
}

#[test]
fn markdown_roundtrip_preserves_heading_markers_and_code_fences() {
    let dir = tempdir().unwrap();
    let mut store = Store::open(dir.path()).unwrap();
    let conv = store
        .create_conversation(Some("Edge cases"), None, "balanced")
        .unwrap();
    let user_content = "line1\n## Hearth\nline3\n```md\n## You\n## Hearth\n```";
    let assistant_content = "reply with heading\n## You\nmore\n  ## Hearth";
    let u = store
        .create_message(
            &conv.id,
            None,
            Role::User,
            user_content,
            MessageStatus::Complete,
            None,
            0,
        )
        .unwrap();
    let a = store
        .create_message(
            &conv.id,
            Some(&u.id),
            Role::Assistant,
            assistant_content,
            MessageStatus::Complete,
            Some("balanced"),
            0,
        )
        .unwrap();
    store.set_active_leaf(&conv.id, Some(&a.id)).unwrap();

    let md = export_markdown(&store, &conv.id).unwrap();
    let imported = import_markdown(&mut store, &md).unwrap();
    let msgs = store.list_messages(&imported.id).unwrap();
    assert_eq!(msgs.len(), 2);
    assert_eq!(msgs[0].role, Role::User);
    assert_eq!(msgs[0].content, user_content);
    assert_eq!(msgs[1].role, Role::Assistant);
    assert_eq!(msgs[1].content, assistant_content);
}

#[test]
fn empty_json_export_is_rejected() {
    let (_dir, mut store, _conv_id) = seeded_store();
    let before = store.list_conversations(None).unwrap().len();
    let empty = r#"{"format":"hearth-export","version":1,"title":"Empty","messages":[]}"#;
    assert!(import_json(&mut store, empty).is_err());
    assert_eq!(store.list_conversations(None).unwrap().len(), before);
}

#[test]
fn exports_include_attachment_metadata_without_file_paths() {
    let dir = tempdir().unwrap();
    let mut store = Store::open(dir.path()).unwrap();
    let conv = store
        .create_conversation(Some("With attachment"), None, "balanced")
        .unwrap();
    let user = store
        .create_message(
            &conv.id,
            None,
            Role::User,
            "See attached",
            MessageStatus::Complete,
            None,
            0,
        )
        .unwrap();
    let attachment = hearth::attachments::save_clipboard_image(
        dir.path(),
        2,
        2,
        &[
            255, 0, 0, 255, 0, 255, 0, 255, 0, 0, 255, 255, 255, 255, 0, 255,
        ],
    )
    .unwrap();
    store
        .add_message_attachments(&conv.id, &user.id, std::slice::from_ref(&attachment))
        .unwrap();
    let exported = export_json(&store, &conv.id).unwrap();
    assert!(exported.contains(&attachment.filename));
    assert!(exported.contains("\"mime\": \"image/png\""));
    assert!(
        !exported.contains(&attachment.path),
        "export must not leak local paths"
    );
    let parsed: serde_json::Value = serde_json::from_str(&exported).unwrap();
    assert_eq!(parsed["messages"][0]["attachments"][0]["kind"], "image");
    assert_eq!(parsed["messages"][0]["attachments"][0]["width"], 2);

    let markdown = export_markdown(&store, &conv.id).unwrap();
    assert!(markdown.contains("_Attachments:"));
    assert!(markdown.contains(&attachment.filename));
    // Importing JSON still works and ignores metadata-only attachments.
    let imported = import_json(&mut store, &exported).unwrap();
    let imported_messages = store.list_messages(&imported.id).unwrap();
    assert_eq!(imported_messages.len(), 1);
    assert_eq!(imported_messages[0].content, "See attached");
}
