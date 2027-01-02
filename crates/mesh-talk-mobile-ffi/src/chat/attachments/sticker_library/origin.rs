//! Recognize only the removable metadata framing emitted by desktop
//! stickerOrigin.ts. A link in a message never triggers a network request.
use super::valid_hash;

const TAG: &[u8] = b"MeshTalkPackV1\0";
const WINDOW: usize = 2304;

fn canonical(payload: &[u8]) -> bool {
    let Some(json) = payload.strip_prefix(TAG) else {
        return false;
    };
    let Ok(fields) = serde_json::from_slice::<[String; 3]>(json) else {
        return false;
    };
    let [catalog, hash, version] = &fields;
    let Ok(url) = url::Url::parse(catalog) else {
        return false;
    };
    let host = url.host_str().unwrap_or_default();
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    url.as_str() == catalog
        && catalog.len() <= 2048
        && url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && host.contains('.')
        && !host.ends_with('.')
        && host.parse::<std::net::Ipv4Addr>().is_err()
        && !catalog.contains(['?', '#'])
        && url.path().ends_with("/catalog.json")
        && valid_hash(hash)
        && version.len() <= 32
        && version.split('.').count() == 3
        && version.split('.').all(digits)
        && serde_json::to_vec(&fields).is_ok_and(|bytes| bytes == json)
}

fn length(slice: &[u8], little: bool) -> Option<usize> {
    let bytes = slice.try_into().ok()?;
    Some(if little {
        u32::from_le_bytes(bytes)
    } else {
        u32::from_be_bytes(bytes)
    } as usize)
}

fn art(bytes: &[u8], mime: &str) -> Option<Vec<u8>> {
    let end = bytes.len().checked_sub(match mime {
        "image/jpeg" | "image/webp" => 0,
        "image/png" => 12,
        "image/gif" => 1,
        _ => return None,
    })?;
    let start = if mime == "image/jpeg" {
        0
    } else {
        end.saturating_sub(WINDOW)
    };
    let tail = bytes.get(start..end.min(start + WINDOW))?;
    let at = start + tail.windows(TAG.len()).rposition(|w| w == TAG)?;
    let mut image = match mime {
        "image/png" => {
            let header = at.checked_sub(8)?;
            let crc = end.checked_sub(4)?;
            let payload = bytes.get(at..crc)?;
            if bytes.get(end + 4..end + 8)? != b"IEND"
                || bytes.get(at - 4..at)? != b"tEXt"
                || length(bytes.get(header..at - 4)?, false)? != payload.len()
                || bytes.get(crc..end)? != crc32fast::hash(bytes.get(at - 4..crc)?).to_be_bytes()
                || !canonical(payload)
            {
                return None;
            }
            [bytes.get(..header)?, bytes.get(end..)?].concat()
        }
        "image/jpeg" => {
            if at != 6 || bytes.get(2..4)? != [0xff, 0xfe] {
                return None;
            }
            let size = usize::from(u16::from_be_bytes(bytes.get(4..6)?.try_into().ok()?))
                .checked_sub(2)?;
            if size > WINDOW || !canonical(bytes.get(at..at + size)?) {
                return None;
            }
            [bytes.get(..2)?, bytes.get(at + size..)?].concat()
        }
        "image/gif" => {
            let header = at.checked_sub(3)?;
            if bytes.last()? != &0x3b || bytes.get(header..at - 1)? != [0x21, 0xfe] {
                return None;
            }
            let mut payload = Vec::new();
            let mut pos = at - 1;
            while pos < end {
                let size = usize::from(*bytes.get(pos)?);
                pos += 1;
                if size == 0 {
                    break;
                }
                payload.extend_from_slice(bytes.get(pos..pos + size)?);
                pos += size;
                if size < 255 && bytes.get(pos)? != &0 {
                    return None;
                }
            }
            if pos != end || bytes.get(pos - 1)? != &0 || !canonical(&payload) {
                return None;
            }
            [bytes.get(..header)?, bytes.get(end..)?].concat()
        }
        "image/webp" => {
            let header = at.checked_sub(8)?;
            if header < 12
                || bytes.get(header..at - 4)? != b"MTPK"
                || length(bytes.get(4..8)?, true)? != end - 8
            {
                return None;
            }
            let size = length(bytes.get(at - 4..at)?, true)?;
            if size > WINDOW
                || at + size + size % 2 != end
                || size % 2 == 1 && bytes.last()? != &0
                || !canonical(bytes.get(at..at + size)?)
            {
                return None;
            }
            bytes.get(..header)?.to_vec()
        }
        _ => return None,
    };
    if mime == "image/webp" {
        let len = u32::try_from(image.len().checked_sub(8)?).ok()?;
        image.get_mut(4..8)?.copy_from_slice(&len.to_le_bytes());
    }
    Some(image)
}

// Never change the incoming message or its checksum. Only the private
// copy in the personal collection may omit a recognized source.
pub(super) fn personal_art(bytes: Vec<u8>, name: &str, mime: &str) -> Vec<u8> {
    art(&bytes, mime)
        .filter(|image| mesh_talk_core::file::sticker::validate_image(name, mime, image).is_ok())
        .unwrap_or(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn broken_or_credential_bearing_origins_are_inert() {
        let vectors: std::collections::BTreeMap<String, [String; 2]> =
            serde_json::from_str(include_str!("../../../tests/sticker_origin.json")).unwrap();
        for (format, [_, encoded]) in vectors {
            let mut wire = hex::decode(encoded).unwrap();
            let mime = format!("image/{format}");
            assert!(art(&wire, &mime).is_some());
            for prefix in 0..wire.len().min(16) {
                assert!(art(&wire[..prefix], &mime).is_none());
            }
            let index = wire.windows(5).position(|b| b == b"https").unwrap();
            wire[index] = 0;
            assert!(art(&wire, &mime).is_none());
        }
        for bad in [
            "http://example.org/catalog.json",
            "https://u@example.org/catalog.json",
            "https://example.org:8080/catalog.json",
            "https://127.0.0.1/catalog.json",
            "https://example.org/catalog.json?token",
        ] {
            let fields = serde_json::to_vec(&(bad, "a".repeat(64), "1.2.3")).unwrap();
            assert!(!canonical(&[TAG, fields.as_slice()].concat()));
        }
    }
}
