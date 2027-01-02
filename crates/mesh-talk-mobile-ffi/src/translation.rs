//! Pure wire adapters. Android owns the one-shot user grant and HTTPS
//! transport. These calls never open a socket, read a profile or persist text.
use crate::{MobileError, Result};
use mesh_talk_app::translation::{
    GOOGLE_ENDPOINT, TARGETS, eligible, google_fields, google_result, target,
};

#[derive(uniffi::Record)]
pub struct TranslationPost {
    pub endpoint: String,
    pub body: Vec<u8>,
}

#[uniffi::export]
pub fn translation_targets() -> Vec<String> {
    TARGETS
        .split_ascii_whitespace()
        .map(str::to_owned)
        .collect()
}

#[uniffi::export]
pub fn google_translation_post(text: String, language: String) -> Result<TranslationPost> {
    if !eligible(&text) {
        return Err(MobileError::InvalidInput);
    }
    let target = target(&language).ok_or(MobileError::InvalidInput)?;
    let body = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(google_fields(&text, target))
        .finish()
        .into_bytes();
    Ok(TranslationPost {
        endpoint: GOOGLE_ENDPOINT.to_string(),
        body,
    })
}

#[uniffi::export]
pub fn google_translation_text(bytes: Vec<u8>, original: String) -> Result<String> {
    if !eligible(&original) {
        return Err(MobileError::InvalidInput);
    }
    match google_result(&bytes, &original) {
        Some((0, text)) => Ok(text),
        Some((1, _)) => Ok(original),
        _ => Err(MobileError::Unavailable),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translated_google_form_has_one_escaped_text_and_no_conversation_identifiers() {
        assert!(translation_targets().contains(&"zh-TW".to_owned()));
        let post = google_translation_post("+a&tl=en\n 🕊".into(), "zh-Hant".into()).unwrap();
        assert_eq!(
            post.endpoint,
            "https://translate.google.com/translate_a/single"
        );
        let fields = url::form_urlencoded::parse(&post.body).collect::<Vec<_>>();
        assert_eq!(fields.len(), 7);
        assert_eq!(fields[0].1, "+a&tl=en\n 🕊");
        assert_eq!(fields[2].1, "zh-TW");
        assert!(google_translation_post("sample".into(), "zh&tl=fr".into()).is_err());
        assert!(google_translation_post("a".repeat(4001), "es".into()).is_err());
        assert_eq!(
            google_translation_text(br#"{"sentences":[{"trans":"ok"}]}"#.to_vec(), "ok".into())
                .unwrap(),
            "ok"
        );
        assert_eq!(
            google_translation_text(
                br#"{"sentences":[{"trans":"hola"}]}"#.to_vec(),
                "hello".into()
            )
            .unwrap(),
            "hola"
        );
        assert!(google_translation_text(b"not json".to_vec(), "hello".into()).is_err());
    }
}
