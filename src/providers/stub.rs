//! Deterministic in-process response provider. No model, no network, no randomness.

use super::{GenerationRequest, ModelProvider};

pub const DEFAULT_MODEL_ID: &str = "balanced";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelProfile {
    pub id: &'static str,
    pub name: &'static str,
    pub description: &'static str,
}

pub const MODELS: &[ModelProfile] = &[
    ModelProfile {
        id: "balanced",
        name: "Hearth Balanced",
        description: "Structured answers with headings, lists, and examples",
    },
    ModelProfile {
        id: "quick",
        name: "Hearth Quick",
        description: "Short, direct answers",
    },
    ModelProfile {
        id: "code",
        name: "Hearth Code",
        description: "Code-focused answers with fenced snippets",
    },
];

pub fn model_profiles() -> &'static [ModelProfile] {
    MODELS
}

pub fn model_profile(id: &str) -> Option<&'static ModelProfile> {
    MODELS.iter().find(|profile| profile.id == id)
}

pub fn is_valid_model(id: &str) -> bool {
    model_profile(id).is_some()
}

pub fn model_name(id: &str) -> &'static str {
    model_profile(id).map_or("Hearth Balanced", |profile| profile.name)
}

/// Offline, deterministic responder. Replies depend only on the request fields.
#[derive(Debug, Clone, Copy, Default)]
pub struct StubProvider;

impl StubProvider {
    pub fn new() -> Self {
        Self
    }
}

impl ModelProvider for StubProvider {
    fn stream(&self, request: &GenerationRequest) -> Vec<String> {
        let seed = seed_for(request);
        let text = render_reply(request, seed);
        chunk_text(&text, seed ^ 0x9e37_79b9_7f4a_7c15)
    }
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn seed_for(request: &GenerationRequest) -> u64 {
    let mut buf = Vec::new();
    buf.extend_from_slice(request.conversation_id.as_bytes());
    buf.push(0);
    buf.extend_from_slice(request.model_id.as_bytes());
    buf.push(0);
    buf.extend_from_slice(request.prompt.as_bytes());
    buf.push(0);
    buf.extend_from_slice(&request.attempt.to_le_bytes());
    buf.extend_from_slice(&(request.history_len as u64).to_le_bytes());
    fnv1a(&buf)
}

fn topic_of(prompt: &str) -> String {
    let collapsed = prompt.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return "your question".to_string();
    }
    let mut topic: String = collapsed.chars().take(64).collect();
    if collapsed.chars().count() > 64 {
        topic.push('…');
    }
    topic
}

fn detect_language(prompt: &str) -> &'static str {
    let lower = prompt.to_lowercase();
    if lower.contains("python") {
        "python"
    } else if lower.contains("javascript") || lower.contains("typescript") || lower.contains("node")
    {
        "javascript"
    } else if lower.contains("sql") || lower.contains("database") || lower.contains("query") {
        "sql"
    } else {
        "rust"
    }
}

fn has_code_intent(prompt: &str) -> bool {
    let lower = prompt.to_lowercase();
    [
        "code",
        "script",
        "function",
        "stack",
        "algorithm",
        "python",
        "rust",
        "javascript",
        "typescript",
        "sql",
        "program",
        "write a",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

fn render_reply(request: &GenerationRequest, seed: u64) -> String {
    let topic = topic_of(&request.prompt);
    let language = detect_language(&request.prompt);
    let variant = request.attempt + 1;
    let code_intent = has_code_intent(&request.prompt);

    let template = match request.model_id.as_str() {
        "quick" => 4,
        "code" => {
            if request.attempt.is_multiple_of(2) {
                2
            } else {
                3
            }
        }
        _ => {
            if code_intent {
                if request.attempt.is_multiple_of(2) {
                    2
                } else {
                    3
                }
            } else {
                (seed % 4) as usize
            }
        }
    };

    match template {
        0 => format!(
            "**{topic}** — here is a compact explanation (take {variant}).\n\n\
- Start with the core idea and name it in your own words.\n\
- Try one small example, then change a single detail.\n\
- Compare the result with what you expected.\n\n\
> Useful habit: explain it back in one sentence before moving on.\n"
        ),
        1 => format!(
            "## Working through: {topic}\n\n\
| Step | What to do | Why it helps |\n\
| --- | --- | --- |\n\
| 1 | Define the goal | Keeps the scope small |\n\
| 2 | Try one example | Makes the idea concrete |\n\
| 3 | Review and adjust | Catches hidden assumptions |\n\n\
1. Write down what you already know about {topic}.\n\
2. Change one detail and compare the outcome.\n\
3. Summarize the rule in your own words. (variant {variant})\n"
        ),
        2 => format!(
            "### A small example for {topic}\n\n\
Here is a compact **{language}** sketch you can adapt (variant {variant}):\n\n\
```{language}\n{code_sample}\n```\n\n\
- Read the snippet from top to bottom.\n\
- Change one value and predict the result first.\n\
- Keep the smallest version that still works.\n",
            code_sample = code_sample(language)
        ),
        3 => format!(
            "## Notes on {topic}\n\n\
This offline reply is deterministic, so the same prompt and attempt always produce the same text. \
It exists so the interface can exercise streaming, stopping, editing, branching, and Markdown \
rendering without a model or network.\n\n\
### Things to try\n\n\
1. Press **Stop** while the reply is still arriving.\n\
2. Use **Regenerate** to request a new attempt.\n\
3. Edit an earlier message to create a branch.\n\n\
```{language}\n{code_sample}\n```\n\n\
_Variant {variant}._\n",
            code_sample = code_sample(language)
        ),
        _ => format!(
            "{topic}: start with the simplest version, test one change at a time, and keep a short \
note of what worked. (take {variant})\n"
        ),
    }
}

fn code_sample(language: &str) -> &'static str {
    match language {
        "python" => {
            "def summarize(items):\n    for index, item in enumerate(items, start=1):\n        print(f\"{index}: {item}\")\n\nsummarize([\"plan\", \"build\", \"check\"])"
        }
        "javascript" => {
            "const items = [\"plan\", \"build\", \"check\"];\nitems.forEach((item, index) => {\n  console.log(`${index + 1}: ${item}`);\n});"
        }
        "sql" => "SELECT id, title\nFROM conversations\nORDER BY updated_at DESC\nLIMIT 5;",
        _ => {
            "fn main() {\n    let items = [\"plan\", \"build\", \"check\"];\n    for (i, item) in items.iter().enumerate() {\n        println!(\"{}: {}\", i + 1, item);\n    }\n}"
        }
    }
}

fn chunk_text(text: &str, seed: u64) -> Vec<String> {
    let chars: Vec<char> = text.chars().collect();
    let mut chunks = Vec::new();
    let mut index = 0;
    let mut state = seed;
    while index < chars.len() {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        let len = 4 + ((state >> 33) as usize % 10);
        let end = (index + len).min(chars.len());
        chunks.push(chars[index..end].iter().collect());
        index = end;
    }
    chunks
}
