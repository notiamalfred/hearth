use hearth::providers::stub::{StubProvider, model_profiles};
use hearth::providers::{GenerationRequest, ModelProvider, is_valid_model};

fn req(prompt: &str, model: &str, attempt: u32) -> GenerationRequest {
    GenerationRequest {
        conversation_id: "conv-1".into(),
        model_id: model.into(),
        prompt: prompt.into(),
        attempt,
        history_len: 0,
    }
}

#[test]
fn deterministic_same_request_same_chunks() {
    let p = StubProvider::new();
    let a = p.stream(&req("Explain Rust ownership", "balanced", 0));
    let b = p.stream(&req("Explain Rust ownership", "balanced", 0));
    assert_eq!(a, b);
    assert!(a.len() >= 3);
    assert!(a.iter().all(|c| !c.is_empty()));
    assert_eq!(
        a.concat(),
        p.complete_text(&req("Explain Rust ownership", "balanced", 0))
    );
}

#[test]
fn attempt_changes_reply() {
    let p = StubProvider::new();
    let a = p.complete_text(&req("Tell me about tea", "balanced", 0));
    let b = p.complete_text(&req("Tell me about tea", "balanced", 1));
    assert_ne!(a, b);
    assert_ne!(p.stream(&req("Tell me about tea", "balanced", 0)).len(), 0);
}

#[test]
fn model_profiles_are_validated_and_differ() {
    let profiles = model_profiles();
    assert!(profiles.len() >= 2);
    for profile in profiles {
        assert!(is_valid_model(profile.id));
    }
    assert!(!is_valid_model("not-a-model"));
    let p = StubProvider::new();
    let quick = p.complete_text(&req("Explain closures", "quick", 0));
    let code = p.complete_text(&req("Explain closures", "code", 0));
    assert_ne!(quick, code);
}

#[test]
fn prompt_keywords_select_code_block() {
    let p = StubProvider::new();
    let code = p.complete_text(&req("Write rust code for a stack", "code", 0));
    assert!(
        code.contains("```rust"),
        "expected rust code fence, got: {code}"
    );
    let py = p.complete_text(&req("Write a python script to sort a list", "balanced", 1));
    assert!(
        py.contains("```"),
        "expected a fenced code sample, got: {py}"
    );
}

#[test]
fn empty_prompt_still_produces_deterministic_reply() {
    let p = StubProvider::new();
    let a = p.complete_text(&req("   ", "balanced", 0));
    let b = p.complete_text(&req("   ", "balanced", 0));
    assert!(!a.trim().is_empty());
    assert_eq!(a, b);
}
