//! Search helpers shared by the store and UI.

/// Build a compact, single-line snippet around the first query term.
pub fn make_snippet(content: &str, query: &str, max_chars: usize) -> String {
    let collapsed = content.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return String::new();
    }
    let chars: Vec<char> = collapsed.chars().collect();
    if chars.len() <= max_chars {
        return collapsed;
    }

    let lower = collapsed.to_lowercase();
    let token = query
        .trim()
        .to_lowercase()
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_string();
    let match_byte = if token.is_empty() {
        None
    } else {
        lower.find(&token)
    };
    let start_char = match match_byte {
        Some(byte_idx) if collapsed.is_char_boundary(byte_idx) => {
            let prefix_chars = collapsed[..byte_idx].chars().count();
            prefix_chars.saturating_sub(max_chars / 3)
        }
        _ => 0,
    };
    let end_char = (start_char + max_chars).min(chars.len());
    let mut out = String::new();
    if start_char > 0 {
        out.push('…');
    }
    out.extend(chars[start_char..end_char].iter());
    if end_char < chars.len() {
        out.push('…');
    }
    out
}

/// Escape a term for use inside a SQL `LIKE ... ESCAPE '\'` pattern.
pub fn escape_like(term: &str) -> String {
    let mut out = String::with_capacity(term.len());
    for ch in term.chars() {
        match ch {
            '\\' | '%' | '_' => {
                out.push('\\');
                out.push(ch);
            }
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snippet_is_short_and_centered_on_match() {
        let content = "alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi";
        let snippet = make_snippet(content, "lambda", 24);
        assert!(snippet.chars().count() <= 26);
        assert!(snippet.contains("lambda"));
    }

    #[test]
    fn snippet_handles_short_content_and_no_match() {
        assert_eq!(make_snippet("short text", "short", 100), "short text");
        let s = make_snippet("just words here", "missing", 100);
        assert_eq!(s, "just words here");
    }

    #[test]
    fn escape_like_escapes_wildcards() {
        assert_eq!(escape_like("50%_off\\"), "50\\%\\_off\\\\");
    }
}
