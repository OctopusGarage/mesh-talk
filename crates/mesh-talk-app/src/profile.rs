//! Formats understood by both native clients. Keep image decoding in the host.
use base64::Engine;

pub fn portable_appearance(key: &str, value: &str) -> bool {
    match key {
        "theme" => matches!(value, "light" | "dark" | "oled"),
        "language" => matches!(
            value,
            "en" | "es" | "pt-BR" | "ja" | "ko" | "zh-Hans" | "zh-Hant" | "yue"
        ),
        _ => false,
    }
}

/// Check the data URL format and image header. Publication also enforces
/// the lower Core avatar transport limit.
pub fn valid_avatar_url(url: &str) -> bool {
    if url.len() > 1024 * 1024 {
        return false;
    }
    let Some((mime, encoded)) = url.split_once(";base64,") else {
        return false;
    };
    let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(encoded) else {
        return false;
    };
    match mime {
        "data:image/png" => bytes.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]),
        "data:image/jpeg" => bytes.starts_with(&[255, 216, 255]),
        "data:image/gif" => bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a"),
        "data:image/webp" => bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP"),
        _ => false,
    }
}
