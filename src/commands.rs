//! Command palette entries and the original Hearth prompt-starter library.

/// Actions executable from the command palette, tray, or deep links.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaletteAction {
    NewChat,
    TemporaryChat,
    Settings,
    Memory,
    Assistants,
    Canvas,
    Automations,
    Library,
    Jobs,
    Mcp,
    Voice,
    ToggleTheme,
    ExportChat,
    ImportChat,
    FocusSearch,
    Prompt(String),
}

/// One searchable palette row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaletteEntry {
    pub title: String,
    pub hint: String,
    pub action: PaletteAction,
}

/// Original prompt starter shown on the empty state and in the palette.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PromptStarter {
    pub title: &'static str,
    pub prompt: &'static str,
}

pub const PROMPT_STARTERS: &[PromptStarter] = &[
    PromptStarter {
        title: "Weekly review",
        prompt: "Help me plan a focused weekly review: wins, blockers, and the three priorities that matter most next week.",
    },
    PromptStarter {
        title: "Explain a concept",
        prompt: "Explain a tricky concept to me with one plain-language analogy and a short worked example.",
    },
    PromptStarter {
        title: "Draft an email",
        prompt: "Draft a concise, friendly email that asks for a short meeting and proposes two time windows.",
    },
    PromptStarter {
        title: "Debug a snippet",
        prompt: "Review this code snippet for bugs, explain the root cause, and suggest the smallest fix:\n\n```\n\n```",
    },
    PromptStarter {
        title: "Plan a project",
        prompt: "Turn this goal into a small project plan with milestones, risks, and a first step I can do today: ",
    },
    PromptStarter {
        title: "Summarize notes",
        prompt: "Summarize these notes into key points, open questions, and action items with owners: ",
    },
];

/// Built-in palette commands (without prompt starters).
pub fn builtin_commands() -> Vec<PaletteEntry> {
    let entry = |title: &str, hint: &str, action: PaletteAction| PaletteEntry {
        title: title.to_string(),
        hint: hint.to_string(),
        action,
    };
    vec![
        entry(
            "New chat",
            "Start a fresh conversation · Ctrl+N",
            PaletteAction::NewChat,
        ),
        entry(
            "New temporary chat",
            "Not saved to history",
            PaletteAction::TemporaryChat,
        ),
        entry(
            "Settings",
            "Provider, model, tools, voice, appearance",
            PaletteAction::Settings,
        ),
        entry("Memory", "Manage saved memories", PaletteAction::Memory),
        entry("Assistants", "Custom presets", PaletteAction::Assistants),
        entry(
            "Canvas",
            "Open the document side panel",
            PaletteAction::Canvas,
        ),
        entry(
            "Automations",
            "Scheduled prompts",
            PaletteAction::Automations,
        ),
        entry(
            "Files & vector stores",
            "Open the Library",
            PaletteAction::Library,
        ),
        entry(
            "Background jobs",
            "Research and agent runs",
            PaletteAction::Jobs,
        ),
        entry("MCP connectors", "Remote tools", PaletteAction::Mcp),
        entry(
            "Voice mode",
            "Realtime voice conversation",
            PaletteAction::Voice,
        ),
        entry(
            "Toggle light/dark theme",
            "Switch appearance",
            PaletteAction::ToggleTheme,
        ),
        entry(
            "Export chat",
            "Save as Markdown or JSON",
            PaletteAction::ExportChat,
        ),
        entry(
            "Import chat",
            "Open a Hearth export",
            PaletteAction::ImportChat,
        ),
        entry(
            "Search chats",
            "Focus the sidebar search · Ctrl+K",
            PaletteAction::FocusSearch,
        ),
    ]
}

/// Return commands and prompt starters matching every whitespace-separated query term
/// (case-insensitive). An empty query returns all entries in catalog order.
pub fn palette_entries(query: &str) -> Vec<PaletteEntry> {
    let terms: Vec<String> = query
        .split_whitespace()
        .map(|term| term.to_lowercase())
        .collect();
    let mut entries = builtin_commands();
    for starter in PROMPT_STARTERS {
        entries.push(PaletteEntry {
            title: starter.title.to_string(),
            hint: format!("Prompt starter · {}", preview(starter.prompt, 64)),
            action: PaletteAction::Prompt(starter.prompt.to_string()),
        });
    }
    entries
        .into_iter()
        .filter(|entry| {
            if terms.is_empty() {
                return true;
            }
            let haystack = format!("{} {}", entry.title, entry.hint).to_lowercase();
            terms.iter().all(|term| haystack.contains(term))
        })
        .collect()
}

fn preview(text: &str, max_chars: usize) -> String {
    let single_line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if single_line.chars().count() <= max_chars {
        single_line
    } else {
        let mut preview: String = single_line.chars().take(max_chars).collect();
        preview.push('…');
        preview
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palette_filters_commands_and_prompts_case_insensitively() {
        let all = palette_entries("");
        assert_eq!(all.len(), builtin_commands().len() + PROMPT_STARTERS.len());
        let memory = palette_entries("MEMORY");
        assert!(
            memory
                .iter()
                .any(|entry| entry.action == PaletteAction::Memory)
        );
        let combined = palette_entries("vector stores");
        assert_eq!(combined.len(), 1);
        assert_eq!(combined[0].action, PaletteAction::Library);
        let prompts = palette_entries("prompt starter");
        assert_eq!(prompts.len(), PROMPT_STARTERS.len());
        assert!(matches!(prompts[0].action, PaletteAction::Prompt(_)));
        assert!(palette_entries("zzzz-no-match").is_empty());
    }

    #[test]
    fn prompt_starters_are_original_and_non_empty() {
        assert!(PROMPT_STARTERS.len() >= 4);
        for starter in PROMPT_STARTERS {
            assert!(!starter.title.trim().is_empty());
            assert!(!starter.prompt.trim().is_empty());
            assert!(starter.prompt.len() > starter.title.len());
        }
    }
}
