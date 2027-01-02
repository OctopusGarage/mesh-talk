//! Desktop customization pack format 1. No extraction, filesystem paths,
//! publisher lookup or network requests. Keep one compressed source and
//! open an independent cursor for each selected image.
use super::*;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::Deserialize;
use std::{collections::BTreeSet, io::Cursor};
use unicode_segmentation::UnicodeSegmentation;
use zip::ZipArchive;

const MAX_ARCHIVE: usize = 12 * 1024 * 1024;
const MAX_TOTAL: u64 = 24 * 1024 * 1024;
const MAX_METADATA: u64 = 64 * 1024;
type Archive = ZipArchive<Cursor<Arc<[u8]>>>;

pub(super) struct Pack {
    pub id: String,
    pub name: String,
    pub version: String,
    pub entries: Vec<Entry>,
    archive: Archive,
    bytes: Arc<[u8]>,
}

#[derive(Deserialize)]
struct Manifest {
    format: u8,
    kind: String,
    id: String,
    name: String,
    version: String,
    stickers: Vec<Entry>,
}

#[derive(Deserialize)]
pub(super) struct Entry {
    id: String,
    file: String,
    fallback: String,
    label: String,
    #[serde(skip)]
    checked: AtomicBool,
}

fn check(value: bool) -> Result<()> {
    value.then_some(()).ok_or(MobileError::InvalidInput)
}

fn invalid<T>(_: T) -> MobileError {
    MobileError::InvalidInput
}

pub(super) fn pack_id(id: &str) -> bool {
    (3..=80).contains(&id.len()) && !matches!(id, "dark" | "light" | "oled") && token(id, b"._-")
}

fn token(id: &str, extra: &[u8]) -> bool {
    !id.is_empty()
        && id.bytes().enumerate().all(|(i, b)| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || (i > 0 && extra.contains(&b))
        })
}

fn safe_text(text: &str) -> bool {
    !text.trim().is_empty() && text.encode_utf16().count() <= 80 &&
        !text.chars().any(|c| c.is_control() || matches!(c,
            '\u{061c}'|'\u{200e}'|'\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'|'\u{feff}'))
}

fn image_path(path: &str) -> bool {
    path.starts_with("images/")
        && path.split('/').all(|part| {
            !matches!(part, "" | "." | "..")
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
        })
}

impl Entry {
    fn marker(&self, pack: &str) -> Result<(String, &'static str)> {
        let (ext, mime) = match self.file.rsplit_once('.').map(|(_, ext)| ext) {
            Some("png") => ("png", "image/png"),
            Some("webp") => ("webp", "image/webp"),
            Some("jpg" | "jpeg") => ("jpg", "image/jpeg"),
            Some("gif") => ("gif", "image/gif"),
            _ => return Err(MobileError::InvalidInput),
        };
        let base = format!("pack:{pack}:{}\n{}", self.id, self.fallback);
        let mut name = format!("mt-sticker-v1-{}.{ext}", URL_SAFE_NO_PAD.encode(&base));
        let clean = self.label.split_whitespace().collect::<Vec<_>>().join(" ");
        for (at, cluster) in clean.grapheme_indices(true) {
            let label = clean[..at + cluster.len()].trim_end();
            let encoded = URL_SAFE_NO_PAD.encode(format!("{base}\n{label}"));
            let next = format!("mt-sticker-v2-{encoded}.{ext}");
            if next.len() > 255 {
                break;
            }
            name = next;
        }
        check(sticker::from_name(&name).is_some())?;
        Ok((name, mime))
    }
}

// Bound the allocation for the central directory before constructing a
// reader. Only ordinary single-disk ZIPs are needed for these small packs.
fn directory(bytes: &[u8]) -> Result<usize> {
    check((22..=MAX_ARCHIVE).contains(&bytes.len()))?;
    let tail = &bytes[bytes.len().saturating_sub(22 + u16::MAX as usize)..];
    let pos = tail
        .windows(4)
        .rposition(|p| p == b"PK\x05\x06")
        .ok_or(MobileError::InvalidInput)?;
    let block = &tail[pos..];
    check(block.len() >= 22 && block[4..8] == [0; 4])?;
    let word = |at| u16::from_le_bytes([block[at], block[at + 1]]) as usize;
    let entries = word(10);
    check(word(8) == entries && (2..=256).contains(&entries) && 22 + word(20) == block.len())?;
    let end = bytes.len() - block.len();
    check(end >= 20 && &bytes[end - 20..end - 16] != b"PK\x06\x07")?;
    Ok(entries)
}

fn read(archive: &mut Archive, path: &str, limit: u64) -> Result<Vec<u8>> {
    let file = archive.by_name(path).map_err(invalid)?;
    let len = file.size();
    check(file.is_file() && len > 0 && len <= limit)?;
    let mut bytes = Vec::with_capacity(len as usize);
    file.take(len + 1)
        .read_to_end(&mut bytes)
        .map_err(invalid)?;
    check(bytes.len() as u64 == len)?;
    Ok(bytes)
}

impl Pack {
    pub fn parse(bytes: Vec<u8>) -> Result<Self> {
        let entries = directory(&bytes)?;
        let bytes: Arc<[u8]> = bytes.into();
        let mut archive = ZipArchive::new(Cursor::new(bytes.clone())).map_err(invalid)?;
        check(archive.offset() == 0 && archive.len() == entries && !archive.has_duplicate_names())?;
        archive.validate_header_consistency().map_err(invalid)?;
        let mut total = 0;
        let mut images = BTreeSet::new();
        let mut credits = false;
        for i in 0..entries {
            let file = archive.by_index_raw(i).map_err(invalid)?;
            let name = std::str::from_utf8(file.name_raw()).map_err(invalid)?;
            check(
                !file.encrypted() && !file.is_symlink() && file.name().map_err(invalid)? == name,
            )?;
            check(matches!(
                file.compression(),
                zip::CompressionMethod::Stored | zip::CompressionMethod::Deflated
            ))?;
            match name {
                "manifest.json" | "credits.json" => {
                    check(file.is_file() && file.size() <= MAX_METADATA)?;
                    credits |= name == "credits.json";
                }
                _ if name.ends_with('/') => {
                    let folder = &name[..name.len() - 1];
                    check(
                        file.is_dir()
                            && file.size() == 0
                            && (folder == "images" || image_path(folder))
                            && !folder.contains('.'),
                    )?;
                }
                _ => {
                    check(
                        file.is_file()
                            && file.size() <= sticker::MAX_STICKER_BYTES as u64
                            && image_path(name),
                    )?;
                    images.insert(name.to_owned());
                }
            }
            total += file.size();
            check(total <= MAX_TOTAL)?;
        }
        if credits {
            serde_json::from_slice::<serde_json::Value>(&read(
                &mut archive,
                "credits.json",
                MAX_METADATA,
            )?)
            .map_err(invalid)?;
        }
        let mut m: Manifest =
            serde_json::from_slice(&read(&mut archive, "manifest.json", MAX_METADATA)?)
                .map_err(invalid)?;
        check(
            m.format == 1
                && m.kind == "sticker"
                && pack_id(&m.id)
                && safe_text(&m.name)
                && (1..=100).contains(&m.stickers.len())
                && m.version.len() <= 80
                && m.version.split('.').count() == 3
                && m.version
                    .split('.')
                    .all(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit())),
        )?;
        let mut ids = BTreeSet::new();
        let mut referenced = BTreeSet::new();
        for item in &mut m.stickers {
            check(item.id.len() <= 40 && safe_text(&item.label) && safe_text(&item.fallback))?;
            item.id = item.id.trim().into();
            item.fallback = item.fallback.trim().into();
            check(token(&item.id, b"_-") && ids.insert(item.id.clone()))?;
            item.marker(&m.id)?;
            referenced.insert(item.file.clone());
        }
        check(referenced == images)?;
        Ok(Self {
            id: m.id,
            name: m.name.trim().into(),
            version: m.version,
            entries: m.stickers,
            archive,
            bytes,
        })
    }

    pub fn bytes(&self) -> Vec<u8> {
        self.bytes.to_vec()
    }

    pub fn verified(&self) -> bool {
        self.entries
            .iter()
            .all(|e| e.checked.load(Ordering::Acquire))
    }

    pub fn artwork(&self, index: u32) -> Result<(String, SavedSticker)> {
        let entry = self
            .entries
            .get(index as usize)
            .ok_or(MobileError::InvalidInput)?;
        let (name, mime) = entry.marker(&self.id)?;
        let bytes = read(
            &mut self.archive.clone(),
            &entry.file,
            sticker::MAX_STICKER_BYTES as u64,
        )?;
        // A cursor only ever reads the immutable ZIP held by this handle.
        // Reuse validation for scrolling without retaining decoded frames.
        if !entry.checked.load(Ordering::Acquire) {
            sticker::validate_image(&name, mime, &bytes).map_err(invalid)?;
            entry.checked.store(true, Ordering::Release);
        }
        let card = StickerCard::from_parts(&name, mime, bytes.len() as u64, true)
            .ok_or(MobileError::InvalidInput)?;
        Ok((
            name,
            SavedSticker {
                card,
                tag: String::new(),
                bytes,
            },
        ))
    }
}
