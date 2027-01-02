//! Opt-in, keyless Google Translate. Only text and language parameters leave the host.
use super::online::{bounded, target};
use std::{sync::OnceLock, time::Duration};

use mesh_talk_app::translation::{GOOGLE_ENDPOINT, google_fields, google_result as parse};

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
    let response = CLIENT
        .get()?
        .post(GOOGLE_ENDPOINT)
        .form(&google_fields(text, code))
        .send()
        .await
        .ok()?;
    let bytes = bounded(response).await?;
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
