//! Text and wire limits shared by desktop and mobile. Each host must
//! authorize the exact source and destination before posting a request.
pub const MAX_RESPONSE_BYTES: usize = 256 * 1024;

pub fn eligible(text: &str) -> bool {
    text.len() <= 16_000
        && text.chars().count() <= 4_000
        && !text.trim().is_empty()
        && !text.contains('\0')
}

pub const TARGETS: &str = "af am ar az be bg bn bs ca ceb co cs cy da de el en eo es et eu fa fi fil fr fy ga gd gl gu ha haw he hi hmn hr ht hu hy id ig is it ja jv ka kk km kn ko ku ky la lb lo lt lv mg mi mk ml mn mr ms mt my ne nl no ny pa pl ps pt ro ru sd si sk sl sm sn so sq sr st su sv sw ta te tg th tk tr uk ur uz vi xh yi yo zh-CN zh-TW zu";

pub fn target(code: &str) -> Option<&str> {
    let code = match code {
        "zh" | "zh-Hans" => "zh-CN",
        "zh-Hant" => "zh-TW",
        "pt-BR" | "pt-PT" => "pt",
        other => other,
    };
    TARGETS.split_ascii_whitespace().find(|&item| item == code)
}

pub const GOOGLE_ENDPOINT: &str = "https://translate.google.com/translate_a/single";

#[derive(serde::Deserialize)]
struct Translation {
    sentences: Vec<Sentence>,
}
#[derive(serde::Deserialize)]
struct Sentence {
    trans: String,
}

pub fn google_result(bytes: &[u8], original: &str) -> Option<(i32, String)> {
    if bytes.len() > MAX_RESPONSE_BYTES {
        return None;
    }
    let reply: Translation = serde_json::from_slice(bytes).ok()?;
    let text: String = reply.sentences.into_iter().map(|s| s.trans).collect();
    if text.trim().is_empty() || text.contains('\0') || text.len() > 64000 {
        return None;
    }
    Some(if original.trim() == text.trim() {
        (1, String::new())
    } else {
        (0, text)
    })
}

pub fn google_fields<'a>(text: &'a str, resolved_target: &'a str) -> [(&'static str, &'a str); 7] {
    [
        ("q", text),
        ("sl", "auto"),
        ("tl", resolved_target),
        ("dt", "t"),
        ("dj", "1"),
        ("ie", "UTF-8"),
        ("client", "gtx"),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_and_target_are_bounded_independently_of_the_service() {
        assert!(eligible(&"🧭".repeat(4000)));
        for invalid in [String::new(), "\t".into(), "a\0b".into(), "a".repeat(4001)] {
            assert!(!eligible(&invalid));
        }
        assert_eq!(target("zh-Hant"), Some("zh-TW"));
        assert_eq!(target("pt-BR"), Some("pt"));
        assert_eq!(target("xx"), None);
    }

    #[test]
    fn a_single_google_request_contains_only_text_and_fixed_translation_options() {
        let fields = google_fields("a&b = c", "zh-TW");
        assert_eq!(
            fields,
            [
                ("q", "a&b = c"),
                ("sl", "auto"),
                ("tl", "zh-TW"),
                ("dt", "t"),
                ("dj", "1"),
                ("ie", "UTF-8"),
                ("client", "gtx")
            ]
        );
        assert_eq!(
            google_result(br#"{"sentences":[{"trans":"Hi "},{"trans":"there"}]}"#, "x"),
            Some((0, "Hi there".into()))
        );
        assert_eq!(
            google_result(br#"{"sentences":[{"trans":"me"}]}"#, "me"),
            Some((1, String::new()))
        );
        assert!(google_result(br#"{"sentences":[{"trans":"part"},{}]}"#, "me").is_none());
        assert!(google_result(br#"{"sentences":[{"trans":"\u0000"}]}"#, "me").is_none());
        let mut oversized = br#"{"sentences":[{"trans":"valid"}]}"#.to_vec();
        oversized.resize(MAX_RESPONSE_BYTES + 1, b' ');
        assert!(google_result(&oversized, "me").is_none());
    }
}
