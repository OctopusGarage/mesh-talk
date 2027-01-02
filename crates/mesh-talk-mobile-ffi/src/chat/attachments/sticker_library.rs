//! Personal artwork uses the desktop's account document, independently of
//! the source message and any installed pack. Nothing loads at startup.
mod origin;
use super::*;
use mesh_talk_core::{file::file_checksum, node::AccountDocumentMeta};
use serde::{Deserialize, Serialize};

const PREFIX: &str = ".sticker-v1-";
const MAX_HEADER: usize = 1024;
const MAX_RECORD: usize = sticker::MAX_STICKER_BYTES + MAX_HEADER;
const PAGE: usize = 20;
const MAX_KEYS: usize = 4096;

#[derive(Clone, Debug, PartialEq, Eq, uniffi::Record)]
pub struct SavedStickerRef {
    pub hash: String,
    pub revision: u64,
    pub writer: String,
    pub content_hash: String,
}

#[derive(uniffi::Record)]
pub struct StickerPage {
    pub items: Vec<SavedStickerRef>,
    pub more: bool,
    pub sync_enabled: bool,
}

#[derive(uniffi::Record)]
pub struct SavedSticker {
    pub card: StickerCard,
    pub tag: String,
    pub bytes: Vec<u8>,
}

#[derive(Serialize, Deserialize)]
struct Header {
    name: String,
    mime: String,
    size: usize,
    hash: String,
    rank: f64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    tag: String,
}

fn valid_hash(hash: &str) -> bool {
    hash.len() == 64
        && hash
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
}

fn valid_tag(tag: &str) -> bool {
    tag.len() <= 320 && tag.chars().count() <= 80
        && tag.split_whitespace().collect::<Vec<_>>().join(" ") == tag
        && !tag.chars().any(|c| c.is_control() || matches!(c,
            '\u{061c}'|'\u{200e}'|'\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'|'\u{feff}'))
}

fn key_for(hash: &str) -> AccountDocumentKey {
    AccountDocumentKey::CustomizationPack {
        pack_id: format!("{PREFIX}{hash}"),
    }
}

fn selection(meta: &AccountDocumentMeta) -> Option<SavedStickerRef> {
    let AccountDocumentKey::CustomizationPack { pack_id } = &meta.key else {
        return None;
    };
    let hash = pack_id.strip_prefix(PREFIX)?;
    if meta.tombstone
        || !valid_hash(hash)
        || !(1..=MAX_RECORD).contains(&(meta.content_len as usize))
    {
        return None;
    }
    Some(SavedStickerRef {
        hash: hash.into(),
        revision: meta.revision,
        writer: meta.writer_device.clone(),
        content_hash: hex::encode(meta.content_hash),
    })
}

impl SavedStickerRef {
    pub(super) fn current(&self, s: &State) -> Result<DocumentVersion> {
        if !valid_hash(&self.hash) {
            return Err(MobileError::InvalidInput);
        }
        s.node
            .account_document_meta(&key_for(&self.hash))
            .filter(|m| selection(m).as_ref() == Some(self))
            .map(|m| m.version())
            .ok_or(MobileError::Conflict)
    }

    fn read(&self, s: &State) -> Result<Vec<u8>> {
        let expected = self.current(s)?;
        let doc = s
            .node
            .account_document(&key_for(&self.hash))
            .map_err(unavailable)?
            .ok_or(MobileError::Unavailable)?;
        if doc.meta.version() != expected {
            return Err(MobileError::Conflict);
        }
        Ok(doc.payload().to_vec())
    }
}

impl Header {
    fn check(&self, bytes: &[u8]) -> Result<()> {
        if self.size != bytes.len()
            || !valid_tag(&self.tag)
            || !(self.rank > 0.0 && self.rank <= 9_007_199_254_740_991.0)
            || hex::encode(file_checksum(bytes)) != self.hash
        {
            return Err(MobileError::InvalidInput);
        }
        sticker::validate_image(&self.name, &self.mime, bytes)
            .map_err(|_| MobileError::InvalidInput)
    }

    fn encode(&self, bytes: &[u8]) -> Result<Vec<u8>> {
        let mut record = serde_json::to_vec(self).map_err(unavailable)?;
        if record.len() >= MAX_HEADER {
            return Err(MobileError::InvalidInput);
        }
        record.push(b'\n');
        record.extend_from_slice(bytes);
        Ok(record)
    }

    fn decode<'a>(record: &'a [u8], expected: Option<&str>) -> Result<(Self, &'a [u8])> {
        if record.len() > MAX_RECORD {
            return Err(MobileError::InvalidInput);
        }
        let end = record
            .iter()
            .take(MAX_HEADER)
            .position(|b| *b == b'\n')
            .ok_or(MobileError::InvalidInput)?;
        let header: Self =
            serde_json::from_slice(&record[..end]).map_err(|_| MobileError::InvalidInput)?;
        if expected.is_some_and(|hash| hash != header.hash) {
            return Err(MobileError::Conflict);
        }
        let bytes = &record[end + 1..];
        header.check(bytes)?;
        Ok((header, bytes))
    }
}

impl State {
    fn write_sticker(
        &self,
        hash: &str,
        data: Vec<u8>,
        expected: Option<DocumentVersion>,
    ) -> Result<SavedStickerRef> {
        let meta = self
            .node
            .put_account_document_if(key_for(hash), data, expected, |commit| commit())
            .map_err(unavailable)?;
        selection(&meta).ok_or(MobileError::Unavailable)
    }

    fn add_sticker(&self, header: &Header, bytes: &[u8]) -> Result<SavedStickerRef> {
        let prior = self.node.account_document_meta(&key_for(&header.hash));
        if let Some(meta) = prior.as_ref().filter(|m| !m.tombstone) {
            // Re-adding artwork never resets its label, tag or ordering.
            let item = selection(meta).ok_or(MobileError::Unavailable)?;
            Header::decode(&item.read(self)?, Some(&item.hash))?;
            return Ok(item);
        }
        self.write_sticker(
            &header.hash,
            header.encode(bytes)?,
            prior.map(|m| m.version()),
        )
    }
}

#[uniffi::export]
impl MobileSession {
    pub fn save_chat_sticker(&self, source: String, message_id: String) -> Result<SavedStickerRef> {
        self.access(|s, _| {
            s.selected_attachment(source.clone(), message_id.clone(), AttachmentUse::Favorite)?;
            let file = s.selected_file(&source, &message_id)?;
            if StickerCard::read(&file).is_none() {
                return Err(MobileError::InvalidInput);
            }
            let bytes = s.verified_sticker(&source, &message_id, &file)?;
            let bytes = origin::personal_art(bytes, &file.name, &file.mime);
            let header = Header {
                name: file.name,
                mime: file.mime,
                size: bytes.len(),
                hash: hex::encode(file_checksum(&bytes)),
                rank: s.node.expiry_now() as f64,
                tag: String::new(),
            };
            s.add_sticker(&header, &bytes)
        })
    }

    pub fn saved_stickers(&self, offset: u32) -> Result<StickerPage> {
        let offset = offset as usize;
        if offset > MAX_KEYS {
            return Err(MobileError::InvalidInput);
        }
        self.access(|s, _| {
            // Sort by latest edit on the phone. Load artwork only for a
            // visible row, never all images or unrelated pack archives.
            let mut items = Vec::new();
            let mut after = None;
            for _ in 0..MAX_KEYS / 64 {
                let page = s
                    .node
                    .account_documents(AccountDocumentDomain::CustomizationPack, after.as_ref(), 64)
                    .map_err(unavailable)?;
                items.extend(page.items.iter().filter_map(selection));
                after = page.next;
                if after.is_none() {
                    break;
                }
            }
            items.sort_unstable_by(|a, b| {
                b.revision
                    .cmp(&a.revision)
                    .then_with(|| a.hash.cmp(&b.hash))
            });
            let more = items.len() > offset + PAGE;
            Ok(StickerPage {
                items: items.into_iter().skip(offset).take(PAGE).collect(),
                more,
                sync_enabled: s.node.device_sync_policy().appearance,
            })
        })
    }

    pub fn saved_sticker(&self, item: SavedStickerRef) -> Result<SavedSticker> {
        let data = self.access(|s, _| item.read(s))?;
        let (header, bytes) = Header::decode(&data, Some(&item.hash))?;
        let card = StickerCard::from_parts(&header.name, &header.mime, bytes.len() as u64, true)
            .ok_or(MobileError::InvalidInput)?;
        self.access(|s, _| item.current(s))?;
        Ok(SavedSticker {
            card,
            tag: header.tag,
            bytes: bytes.to_vec(),
        })
    }

    pub fn tag_sticker(&self, item: SavedStickerRef, tag: String) -> Result<SavedStickerRef> {
        if !valid_tag(&tag) {
            return Err(MobileError::InvalidInput);
        }
        let data = self.access(|s, _| item.read(s))?;
        let (mut header, bytes) = Header::decode(&data, Some(&item.hash))?;
        header.tag = tag;
        let next = header.encode(bytes)?;
        self.access(|s, _| s.write_sticker(&item.hash, next, Some(item.current(s)?)))
    }

    pub fn remove_sticker(&self, item: SavedStickerRef) -> Result<()> {
        self.access(|s, _| {
            let version = item.current(s)?;
            s.node
                .remove_account_document_if(key_for(&item.hash), Some(version), |commit| commit())
                .map_err(unavailable)?;
            Ok(())
        })
    }

    pub fn import_sticker(&self, record: Vec<u8>) -> Result<SavedStickerRef> {
        let (header, bytes) = Header::decode(&record, None)?;
        self.access(|s, _| s.add_sticker(&header, bytes))
    }

    pub fn export_sticker(&self, item: SavedStickerRef) -> Result<Vec<u8>> {
        let data = self.access(|s, _| item.read(s))?;
        Header::decode(&data, Some(&item.hash))?;
        self.access(|s, _| item.current(s))?;
        Ok(data)
    }

    pub fn begin_saved_sticker(
        &self,
        destination: String,
        item: SavedStickerRef,
    ) -> Result<Arc<MobileTransfer>> {
        let data = self.access(|s, _| item.read(s))?;
        let (header, bytes) = Header::decode(&data, Some(&item.hash))?;
        let transfer = self.begin_file(destination, header.name, true)?;
        for chunk in bytes.chunks(CHUNK) {
            transfer.write_chunk(chunk.to_vec())?;
        }
        {
            let mut slot = transfer.stream.try_lock().map_err(|_| MobileError::Busy)?;
            let stream = slot.as_mut().ok_or(MobileError::Locked)?;
            stream
                .upload
                .as_mut()
                .ok_or(MobileError::InvalidInput)?
                .saved = Some(item);
        }
        Ok(transfer)
    }
}
