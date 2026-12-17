//! Opt-in, keyless Google Translate. Only text and language parameters leave the host.
use super::{Direction, Policy, Provider};
use std::{sync::OnceLock, time::Duration};

const ENDPOINT: &str = "https://translate.google.com/translate_a/single";
const LIMIT: usize = 256 * 1024;
const TARGETS: &str = "af am ar az be bg bn bs ca ceb co cs cy da de el en eo es et eu fa fi fil fr fy ga gd gl gu ha haw he hi hmn hr ht hu hy id ig is it ja jv ka kk km kn ko ku ky la lb lo lt lv mg mi mk ml mn mr ms mt my ne nl no ny pa pl ps pt ro ru sd si sk sl sm sn so sq sr st su sv sw ta te tg th tk tr uk ur uz vi xh yi yo zh-CN zh-TW zu";

pub(super) fn target(code: &str) -> Option<&str> {
    let code = match code {
        "zh" | "zh-Hans" => "zh-CN",
        "zh-Hant" => "zh-TW",
        "pt-BR" | "pt-PT" => "pt",
        other => other,
    };
    TARGETS.split_ascii_whitespace().find(|&item| item == code)
}

pub(super) fn inventory() -> String {
    let languages: std::collections::BTreeMap<_, _> = TARGETS
        .split_ascii_whitespace()
        .map(|code| (code, true))
        .collect();
    serde_json::to_string(&languages).unwrap_or_default()
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Purpose {
    Manual,
    Incoming,
    Outgoing,
    Draft,
}

pub(super) fn authorized(policy: &Policy, code: &str, purpose: Purpose) -> bool {
    policy.provider == Provider::Google
        && policy.target == code
        && match purpose {
            Purpose::Manual => true,
            Purpose::Draft => policy.preview,
            Purpose::Incoming => policy.enabled && !matches!(policy.direction, Direction::Outgoing),
            Purpose::Outgoing => policy.enabled && !matches!(policy.direction, Direction::Incoming),
        }
}

#[derive(serde::Deserialize)]
struct Translation {
    sentences: Vec<Sentence>,
}
#[derive(serde::Deserialize)]
struct Sentence {
    trans: String,
}

fn parse(bytes: &[u8], original: &str) -> Option<(i32, String)> {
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

async fn request(text: &str, code: &str) -> Option<(i32, String)> {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    if CLIENT.get().is_none() {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(15))
            .build()
            .ok()?;
        let _ = CLIENT.set(client);
    }
    let mut response = CLIENT
        .get()?
        .post(ENDPOINT)
        .form(&[
            ("q", text),
            ("sl", "auto"),
            ("tl", code),
            ("dt", "t"),
            ("dj", "1"),
            ("ie", "UTF-8"),
            ("client", "gtx"),
        ])
        .send()
        .await
        .ok()?;
    if !response.status().is_success()
        || response.content_length().is_some_and(|n| n > LIMIT as u64)
    {
        return None;
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if chunk.len() > LIMIT - bytes.len() {
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    parse(&bytes, text)
}

pub(super) async fn translate(text: &str, code: &str) -> (i32, String) {
    let Some(code) = target(code) else {
        return (4, String::new());
    };
    request(text, code)
        .await
        .unwrap_or_else(|| (3, String::new()))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn recognizes_languages_and_rejects_malformed_or_partial_results() {
        assert_eq!(target("zh-Hant"), Some("zh-TW"));
        assert_eq!(target("invalid"), None);
        assert_eq!(
            parse(br#"{"sentences":[{"trans":"Hi "},{"trans":"there"}]}"#, "x"),
            Some((0, "Hi there".into()))
        );
        assert_eq!(
            parse(br#"{"sentences":[{"trans":"Hi"}]}"#, "Hi"),
            Some((1, String::new()))
        );
        for body in [
            "<html>",
            "{}",
            r#"{"sentences":[{"trans":"a"},{}]}"#,
            r#"{"sentences":[]}"#,
        ] {
            assert!(parse(body.as_bytes(), "hi").is_none());
        }
    }
    #[tokio::test]
    #[ignore = "explicit online check using synthetic text only"]
    async fn live_example() {
        let (status, text) = translate("Hello world", "zh-CN").await;
        assert_eq!(status, 0);
        assert!(text.contains("世界"));
    }
}
