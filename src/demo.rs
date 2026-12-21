//! Original sample data for demo/QA screenshots. Only seeds an empty store.

use crate::models::{MessageStatus, Role};
use crate::store::{Result, Store};

pub fn seed(store: &mut Store) -> Result<Option<String>> {
    let existing = store.list_conversations(None)?;
    if !existing.is_empty() {
        return Ok(existing.first().map(|c| c.id.clone()));
    }

    let project = store.create_project("Weekend builds")?;

    let conv =
        store.create_conversation(Some("Parsing flags in Rust"), Some(&project.id), "balanced")?;
    let user = store.create_message(
        &conv.id,
        None,
        Role::User,
        "Can you show a compact Rust example of parsing flags?",
        MessageStatus::Complete,
        None,
        0,
    )?;
    let reply = r#"## A compact flag parser

A flag parser turns `--name value` pairs into a lookup table.

```rust
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    for pair in args.chunks(2) {
        println!("{} = {}", pair[0].trim_start_matches("--"), pair.get(1).map_or("", String::as_str));
    }
}
```

- Unknown keys pass through untouched.
- Validate required values before using them.

> Tip: test with the smallest real command line you expect.

| Input | Result |
| --- | --- |
| `--port 8080` | `port = 8080` |
| `--mode fast` | `mode = fast` |
"#;
    let assistant = store.create_message(
        &conv.id,
        Some(&user.id),
        Role::Assistant,
        reply,
        MessageStatus::Complete,
        Some("balanced"),
        0,
    )?;
    store.set_active_leaf(&conv.id, Some(&assistant.id))?;
    store.set_pinned(&conv.id, true)?;

    let tea = store.create_conversation(Some("Loose-leaf tea notes"), None, "balanced")?;
    let tea_user = store.create_message(
        &tea.id,
        None,
        Role::User,
        "How do I brew loose-leaf green tea?",
        MessageStatus::Complete,
        None,
        0,
    )?;
    let tea_reply = store.create_message(
        &tea.id,
        Some(&tea_user.id),
        Role::Assistant,
        "Start with water just below a rolling boil, about 85–90°C for green tea. Give the leaves room to open and steep for two to three minutes",
        MessageStatus::Stopped,
        Some("balanced"),
        0,
    )?;
    store.set_active_leaf(&tea.id, Some(&tea_reply.id))?;

    let quick = store.create_conversation(Some("Quick recap"), None, "quick")?;
    let quick_user = store.create_message(
        &quick.id,
        None,
        Role::User,
        "Give me a one-line recap of good habits",
        MessageStatus::Complete,
        None,
        0,
    )?;
    let quick_reply = store.create_message(
        &quick.id,
        Some(&quick_user.id),
        Role::Assistant,
        "Keep the plan small, verify each step, and write down what changed.",
        MessageStatus::Complete,
        Some("quick"),
        0,
    )?;
    store.set_active_leaf(&quick.id, Some(&quick_reply.id))?;

    Ok(Some(conv.id))
}
