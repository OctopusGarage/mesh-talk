//! A signed body covers ordered image digests, lengths and Markdown source.
//! Image bytes travel only when the reader opens that revision.
pub const MAX_IMAGES: usize = 2;
pub const MAX_IMAGE_BYTES: usize = 192 * 1024;
pub const IMAGE_CHUNK_BYTES: usize = 16 * 1024;
pub const MARKDOWN_PREFIX: &str = "\u{1e}mesh-forum-markdown/1\n";

#[derive(Debug, PartialEq, Eq)]
pub struct ForumImage {
    pub digest: [u8; 32],
    pub bytes: u32,
}

pub fn markdown_content(body: &str) -> Option<(&str, Vec<ForumImage>)> {
    let mut rest = body.strip_prefix(MARKDOWN_PREFIX)?;
    let mut images = Vec::new();
    loop {
        let (line, next) = rest.split_once('\n')?;
        if line.is_empty() {
            return Some((next, images));
        }
        if images.len() == MAX_IMAGES {
            return None;
        }
        let (name, size) = line.split_once(' ')?;
        let mut digest = [0; 32];
        hex::decode_to_slice(name, &mut digest).ok()?;
        let bytes = size.parse::<u32>().ok()?;
        if name != hex::encode(digest)
            || size != bytes.to_string()
            || bytes == 0
            || bytes as usize > MAX_IMAGE_BYTES
            || images.iter().any(|i: &ForumImage| i.digest == digest)
        {
            return None;
        }
        images.push(ForumImage { digest, bytes });
        rest = next;
    }
}

pub fn image_manifest(body: &str) -> Option<Vec<ForumImage>> {
    if body.starts_with(MARKDOWN_PREFIX) {
        markdown_content(body).map(|(_, images)| images)
    } else {
        Some(Vec::new())
    }
}

/// Domain separation makes the format explicit even when a legacy author's
/// unstructured text is byte-for-byte identical to a Markdown envelope.
pub fn markdown_digest(body: &str) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    Sha256::new()
        .chain_update(b"mesh-talk-forum-markdown-v1\0")
        .chain_update(body.as_bytes())
        .finalize()
        .into()
}
pub fn is_signed_markdown(summary: &super::ForumSummary, body: &str) -> bool {
    body.starts_with(MARKDOWN_PREFIX) && summary.digest == markdown_digest(body)
}
pub fn signed_image_manifest(summary: &super::ForumSummary, body: &str) -> Option<Vec<ForumImage>> {
    if is_signed_markdown(summary, body) {
        image_manifest(body)
    } else {
        Some(vec![])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_canonical_manifest_preserves_legacy_and_rejects_ambiguous_images() {
        assert_eq!(image_manifest("old **literal**"), Some(vec![]));
        let digest = "ab".repeat(32);
        let line = format!("{digest} {MAX_IMAGE_BYTES}\n");
        let body = format!("{MARKDOWN_PREFIX}{line}\n# markdown");
        let (source, images) = markdown_content(&body).unwrap();
        assert_eq!(source, "# markdown");
        assert_eq!(images[0].digest, [0xab; 32]);
        for rows in [
            format!("{line}{line}"),
            format!("{digest} 0\n"),
            format!("{digest} 01\n"),
            format!("{digest} {}\n", MAX_IMAGE_BYTES + 1),
        ] {
            assert!(image_manifest(&format!("{MARKDOWN_PREFIX}{rows}\nno")).is_none());
        }
    }
}
