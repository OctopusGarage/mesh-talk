//! One phone session may review or browse a compressed pack. An archive
//! never confers permission to publish its contents after lock or removal.
mod archive;
use super::*;
use archive::{Pack, pack_id};
use mesh_talk_core::node::{AccountDocumentMeta, Node};
use std::sync::Weak;

#[derive(Clone, uniffi::Record)]
pub struct StickerPackInfo {
    pub id: String,
    pub name: String,
    pub version: String,
    pub count: u32,
    pub replaces: bool,
}

pub(super) enum StickerSource {
    Personal(SavedStickerRef),
    Installed(String, DocumentVersion),
}

impl StickerSource {
    pub fn current(&self, s: &State) -> Result<()> {
        match self {
            Self::Personal(item) => item.current(s).map(drop),
            Self::Installed(id, version) => check_version(s, id, Some(version)),
        }
    }
}

enum Source {
    Review {
        previous: Option<DocumentVersion>,
        replaces: bool,
    },
    Installed(DocumentVersion),
}

#[derive(uniffi::Object)]
pub struct MobileStickerPack {
    owner: Weak<Node>,
    data: Pack,
    source: Source,
}

fn key(id: &str) -> AccountDocumentKey {
    AccountDocumentKey::CustomizationPack { pack_id: id.into() }
}

fn check_version(s: &State, id: &str, expected: Option<&DocumentVersion>) -> Result<()> {
    let current = s.node.account_document_meta(&key(id)).map(|v| v.version());
    if expected != current.as_ref() {
        return Err(MobileError::Conflict);
    }
    Ok(())
}

fn stored(s: &State, id: &str, version: &DocumentVersion) -> Result<Pack> {
    let doc = s
        .node
        .account_document(&key(id))
        .map_err(unavailable)?
        .ok_or(MobileError::Unavailable)?;
    if doc.meta.tombstone || doc.meta.version() != *version {
        return Err(MobileError::Conflict);
    }
    // Other shared pack kinds occupy the same namespace. An Android
    // sticker import cannot overwrite or remove a theme or avatar pack.
    let pack = Pack::parse(doc.payload().to_vec())?;
    if pack.id != id {
        return Err(MobileError::InvalidInput);
    }
    Ok(pack)
}

impl MobileStickerPack {
    fn same_session(&self, s: &State) -> Result<()> {
        if !self.owner.ptr_eq(&Arc::downgrade(&s.node)) {
            return Err(MobileError::Locked);
        }
        Ok(())
    }

    fn installed(&self, s: &State) -> Result<DocumentVersion> {
        self.same_session(s)?;
        let Source::Installed(version) = &self.source else {
            return Err(MobileError::InvalidInput);
        };
        check_version(s, &self.data.id, Some(version))?;
        Ok(version.clone())
    }
}

#[uniffi::export]
impl MobileStickerPack {
    pub fn details(&self) -> StickerPackInfo {
        StickerPackInfo {
            id: self.data.id.clone(),
            name: self.data.name.clone(),
            version: self.data.version.clone(),
            count: self.data.entries.len() as u32,
            replaces: matches!(self.source, Source::Review { replaces: true, .. }),
        }
    }

    // Run each image separately away from the profile dispatcher. The
    // caller can cancel between images. A partial review cannot commit.
    pub fn check_member(&self, index: u32) -> Result<()> {
        if self.owner.strong_count() == 0 {
            return Err(MobileError::Locked);
        }
        self.data.artwork(index)?;
        Ok(())
    }
}

impl State {
    pub(super) fn customization_list<T>(
        &self,
        select: impl Fn(&AccountDocumentMeta) -> Option<T>,
    ) -> Result<Vec<T>> {
        let mut items = Vec::new();
        let mut after = None;
        for _ in 0..sticker_library::MAX_KEYS / 64 {
            let page = self
                .node
                .account_documents(AccountDocumentDomain::CustomizationPack, after.as_ref(), 64)
                .map_err(unavailable)?;
            items.extend(page.items.iter().filter_map(&select));
            after = page.next;
            if after.is_none() {
                break;
            }
        }
        Ok(items)
    }
}

#[uniffi::export]
impl MobileSession {
    pub fn review_sticker_pack(&self, bytes: Vec<u8>) -> Result<Arc<MobileStickerPack>> {
        let data = Pack::parse(bytes)?;
        self.access(|s, _| {
            let previous = s.node.account_document_meta(&key(&data.id));
            let replaces = previous.as_ref().is_some_and(|m| !m.tombstone);
            if let Some(old) = previous.as_ref().filter(|m| !m.tombstone) {
                stored(s, &data.id, &old.version())?;
            }
            Ok(Arc::new(MobileStickerPack {
                owner: Arc::downgrade(&s.node),
                data,
                source: Source::Review {
                    previous: previous.map(|v| v.version()),
                    replaces,
                },
            }))
        })
    }

    pub fn install_sticker_pack(&self, pack: Arc<MobileStickerPack>) -> Result<()> {
        self.access(|s, _| {
            pack.same_session(s)?;
            let Source::Review { previous, .. } = &pack.source else {
                return Err(MobileError::InvalidInput);
            };
            if !pack.data.verified() {
                return Err(MobileError::InvalidInput);
            }
            check_version(s, &pack.data.id, previous.as_ref())?;
            s.node
                .put_account_document_if(
                    key(&pack.data.id),
                    pack.data.bytes(),
                    previous.clone(),
                    |commit| commit(),
                )
                .map_err(unavailable)?;
            Ok(())
        })
    }

    pub fn sticker_pack_ids(&self) -> Result<Vec<String>> {
        self.access(|s, _| {
            s.customization_list(|m| match &m.key {
                AccountDocumentKey::CustomizationPack { pack_id: id }
                    if !m.tombstone && pack_id(id) =>
                {
                    Some(id.clone())
                }
                _ => None,
            })
        })
    }

    pub fn open_sticker_pack(&self, id: String) -> Result<Arc<MobileStickerPack>> {
        if !pack_id(&id) {
            return Err(MobileError::InvalidInput);
        }
        self.access(|s, _| {
            let meta = s
                .node
                .account_document_meta(&key(&id))
                .ok_or(MobileError::Unavailable)?;
            let version = meta.version();
            let data = stored(s, &id, &version)?;
            Ok(Arc::new(MobileStickerPack {
                owner: Arc::downgrade(&s.node),
                data,
                source: Source::Installed(version),
            }))
        })
    }

    pub fn remove_sticker_pack(&self, pack: Arc<MobileStickerPack>) -> Result<()> {
        self.access(|s, _| {
            let version = pack.installed(s)?;
            s.node
                .remove_account_document_if(key(&pack.data.id), Some(version), |commit| commit())
                .map_err(unavailable)?;
            Ok(())
        })
    }

    pub fn pack_sticker(&self, pack: Arc<MobileStickerPack>, index: u32) -> Result<SavedSticker> {
        self.access(|s, _| pack.installed(s))?;
        let (_, art) = pack.data.artwork(index)?;
        self.access(|s, _| pack.installed(s))?;
        Ok(art)
    }

    pub fn begin_pack_sticker(
        &self,
        destination: String,
        pack: Arc<MobileStickerPack>,
        index: u32,
    ) -> Result<Arc<MobileTransfer>> {
        let version = self.access(|s, _| pack.installed(s))?;
        let (name, art) = pack.data.artwork(index)?;
        self.stage_sticker(
            destination,
            name,
            &art.bytes,
            StickerSource::Installed(pack.data.id.clone(), version),
        )
    }
}
