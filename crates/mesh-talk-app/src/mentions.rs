//! Native attention follows the same display-name and code-card rules on both hosts.
use std::sync::Mutex;

/// Match the frontend whole-message code-card contract before mention classification.
fn is_code_message(text: &str) -> bool {
    let Some((opening, rest)) = text.split_once('\n') else {
        return false;
    };
    let fence_len = opening.bytes().take_while(|byte| *byte == b'`').count();
    if fence_len < 3 {
        return false;
    }
    let language = &opening[fence_len..];
    if language.len() > 32
        || !language
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"_+-".contains(&byte))
    {
        return false;
    }
    let fence = &opening[..fence_len];
    let ending = format!("\n{fence}");
    rest.strip_suffix(&ending)
        .is_some_and(|code| !code.split('\n').any(|line| line == fence))
}

/// Preserve the existing display-name mention convention; this is not identity metadata.
pub fn mentions_display_name(text: &str, name: &str) -> bool {
    if name.is_empty() || is_code_message(text) {
        return false;
    }
    // Bound the cache to one display name; never retain message content.
    static MATCHER: std::sync::OnceLock<Mutex<Option<(String, regex::Regex)>>> =
        std::sync::OnceLock::new();
    let Ok(mut cache) = MATCHER.get_or_init(|| Mutex::new(None)).lock() else {
        return false;
    };
    if cache.as_ref().is_none_or(|(cached, _)| cached != name) {
        let pattern = format!(
            r"(?i)(?:^|[^\p{{L}}\p{{N}}_@])@{}(?:$|[^\p{{L}}\p{{N}}_-])",
            regex::escape(name)
        );
        let Ok(matcher) = regex::Regex::new(&pattern) else {
            return false;
        };
        *cache = Some((name.to_owned(), matcher));
    }
    cache
        .as_ref()
        .is_some_and(|(_, matcher)| matcher.is_match(text))
}

#[cfg(test)]
mod tests {
    use super::mentions_display_name;

    #[test]
    fn group_attention_requires_a_complete_name_outside_code() {
        for (text, name) in [
            ("hey @AlIce!", "Alice"),
            ("@山 风？", "山 风"),
            ("@ſ", "s"),
            ("@a.b!", "a.b"),
        ] {
            assert!(mentions_display_name(text, name));
        }
        for text in [
            "mail@alice.com",
            "a@alice",
            "@@alice",
            "@alice²",
            "@alice_x",
            "@alice-s",
            "@alice山",
            "```rust\n@alice\n```",
        ] {
            assert!(!mentions_display_name(text, "alice"));
        }
        assert!(!mentions_display_name("@axb", "a.b"));
        assert!(!mentions_display_name("@", ""));
    }
}
