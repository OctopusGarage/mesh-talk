//! Android owns content grants. This adapter owns a single temporary stream
//! under the unlocked profile lease. No provider path crosses the boundary.
use super::*;
use crate::MobileSession;
use mesh_talk_core::{
    eventlog::ConversationId,
    file::{manifest::FileKind, sticker},
    node::{FileHistoryInfo, HistoryEntry, ReceiveDecision},
    util::savename::sanitize_filename,
};
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::Path,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};

mod drive;
mod drive_grants;
mod drive_read;
pub use drive::{DriveEdit, DriveFolder, DriveItem, DriveRevision, PersonalDrive};
pub use drive_grants::{DriveAccess, DriveGrant};
pub use drive_read::{DrivePeer, DrivePeers, DriveRead, SharedDriveFile, SharedDrivePage};
mod folders;
mod overview;
mod sticker_library;
mod sticker_packs;
pub use sticker_library::{SavedSticker, SavedStickerRef, StickerPage};
use sticker_packs::StickerSource;
pub use sticker_packs::{MobileStickerPack, StickerPackInfo};

const STAGE: &str = "mobile-transfer";
const CHUNK: usize = 256 * 1024;
const MAX_PROTECTED_IMAGE: u64 = 16 * 1024 * 1024;
pub(super) const MAX_BYTES: u64 = 128 * 1024 * 1024;

#[derive(uniffi::Record)]
pub struct StickerCard {
    pub fallback: String,
    pub label: Option<String>,
}

#[derive(uniffi::Record)]
pub struct StickerFrame {
    pub width: u32,
    pub height: u32,
    pub delay_ms: u32,
    pub rgba: Vec<u8>,
}

// No profile access or file opening here. The selected chat or Favorite
// supplies verified bytes. Decode off the serialized session dispatcher.
#[uniffi::export]
pub fn sticker_animation(bytes: Vec<u8>) -> Result<Vec<StickerFrame>> {
    let frames = sticker::animation_preview(&bytes).map_err(unavailable)?;
    Ok(frames
        .into_iter()
        .map(|frame| StickerFrame {
            width: frame.width,
            height: frame.height,
            delay_ms: frame.delay_ms,
            rgba: frame.rgba,
        })
        .collect())
}

impl StickerCard {
    pub(super) fn read(file: &FileHistoryInfo) -> Option<Self> {
        Self::from_parts(&file.name, &file.mime, file.size, file.media)
    }

    fn from_parts(name: &str, mime: &str, size: u64, media: bool) -> Option<Self> {
        if !sticker::valid_manifest(name, mime, size, media) {
            return None;
        }
        let meta = sticker::from_name(name)?;
        Some(Self {
            fallback: meta.fallback,
            label: meta.label,
        })
    }

    fn save_name(&self, marker: &str) -> String {
        let extension = marker.rsplit_once('.').expect("validated sticker name").1;
        let title = self
            .label
            .as_deref()
            .unwrap_or("sticker")
            .replace(['/', '\\'], "_");
        sanitize_filename(&format!("{title}.{extension}"))
    }
}

#[derive(uniffi::Record)]
pub struct FileCard {
    pub name: String,
    pub size: u64,
    pub mime: String,
    pub media: bool,
    pub encrypted: bool,
    pub forwardable: bool,
    pub sticker: Option<StickerCard>,
    pub favoritable: bool,
}

#[derive(uniffi::Enum)]
pub enum FileConsent {
    Automatic,
    Ask,
    Paused,
    Accepted,
    Declined,
}

#[derive(uniffi::Record)]
pub struct AttachmentStatus {
    pub ready: bool,
    pub done: u32,
    pub total: u32,
    pub consent: FileConsent,
}

fn forwardable(entry: &HistoryEntry, file: &FileHistoryInfo) -> bool {
    entry.expires_at_ms.is_none()
        && file.size <= 48 * 1024 * 1024
        && !file.name.to_ascii_lowercase().ends_with(".mtchat")
        && !file.mime.starts_with("audio/")
}

pub(super) fn file_card(entry: &HistoryEntry) -> Option<FileCard> {
    if entry.recalled || entry.protection.is_some() {
        return None;
    }
    let file = entry.file.as_ref()?;
    let sticker = StickerCard::read(file);
    Some(FileCard {
        name: match &sticker {
            Some(card) => card.save_name(&file.name),
            None => sanitize_filename(&file.name),
        },
        sticker,
        size: file.size,
        mime: file.mime.clone(),
        media: file.media,
        encrypted: file.transfer_mode.is_encrypted(),
        forwardable: forwardable(entry, file),
        favoritable: entry.expires_at_ms.is_none() && file.size <= MAX_BYTES,
    })
}

pub(super) fn saved_card(file: &mesh_talk_core::node::FavoriteFile) -> FileCard {
    let sticker = StickerCard::from_parts(&file.name, &file.mime, file.size, file.media);
    FileCard {
        name: match &sticker {
            Some(card) => card.save_name(&file.name),
            None => sanitize_filename(&file.name),
        },
        sticker,
        size: file.size,
        mime: file.mime.clone(),
        media: file.media,
        encrypted: true,
        forwardable: false,
        favoritable: false,
    }
}

enum AttachmentUse {
    Forward,
    Favorite,
}

// A process may die before TempDir can drop. Only this dedicated directory
// belongs to the adapter. The installation and Core profile leases are held.
pub(crate) fn clear_staging(dir: &Path) -> Result<()> {
    match fs::remove_dir_all(dir.join(STAGE)) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(MobileError::Profile),
        _ => Ok(()),
    }
}

enum UploadTarget {
    Conversation(String),
    Drive {
        parent: String,
        expected: Option<u64>,
    },
}

struct Upload {
    target: UploadTarget,
    path: std::path::PathBuf,
    media: bool,
    protection: Option<MessageProtection>,
    written: u64,
    sticker: bool,
    saved: Option<StickerSource>,
    folder: Option<folders::Folder>,
}

struct Stream {
    file: Option<File>,
    upload: Option<Upload>,
    _dir: tempfile::TempDir,
}

#[derive(uniffi::Object)]
pub struct MobileTransfer {
    closed: AtomicBool,
    stream: Mutex<Option<Stream>>,
}

impl MobileTransfer {
    pub(crate) fn retire(&self) {
        self.cancel();
        // A provider may keep its wrapper alive past lock. Reclaim an idle
        // stream now without waiting on any in-flight read or write.
        if let Ok(mut slot) = self.stream.try_lock() {
            slot.take();
        }
    }

    fn active(&self) -> Result<()> {
        if self.closed.load(Ordering::Acquire) {
            Err(MobileError::Locked)
        } else {
            Ok(())
        }
    }

    fn authorize(
        &self,
        commit: &mut dyn FnMut() -> std::result::Result<(), NodeError>,
    ) -> std::result::Result<(), NodeError> {
        self.active()
            .map_err(|_| NodeError::Authorization("attachment canceled".into()))?;
        commit()
    }
}

#[uniffi::export]
impl MobileTransfer {
    /// No waiting for a provider, disk write, participant or session lock.
    pub fn cancel(&self) {
        self.closed.store(true, Ordering::Release);
    }

    pub fn write_chunk(&self, bytes: Vec<u8>) -> Result<()> {
        self.active()?;
        let mut slot = self.stream.try_lock().map_err(|_| MobileError::Busy)?;
        let stream = slot.as_mut().ok_or(MobileError::Locked)?;
        let upload = stream.upload.as_mut().ok_or(MobileError::InvalidInput)?;
        let limit = if upload.sticker {
            sticker::MAX_STICKER_BYTES as u64
        } else if upload.protection.is_some() {
            MAX_PROTECTED_IMAGE
        } else {
            MAX_BYTES
        };
        let next = upload.written.saturating_add(bytes.len() as u64);
        if upload.saved.is_some()
            || bytes.is_empty()
            || bytes.len() > CHUNK
            || next > limit
            || matches!(upload.target, UploadTarget::Drive { expected: Some(len), .. } if next > len)
            || upload
                .folder
                .as_ref()
                .is_some_and(|folder| !folder.writable(next))
        {
            self.cancel();
            return Err(MobileError::InvalidInput);
        }
        if let Err(error) = stream
            .file
            .as_mut()
            .ok_or(MobileError::InvalidInput)?
            .write_all(&bytes)
        {
            // A short write must never leave a submittable prefix.
            self.cancel();
            return Err(unavailable(error));
        }
        upload.written += bytes.len() as u64;
        self.active()
    }

    /// Random reads for the foreground media decoder. Keep the sequential
    /// export cursor independent, including after a short final read.
    pub fn read_range(&self, offset: u64, length: u32) -> Result<Vec<u8>> {
        use std::io::{Seek, SeekFrom};

        self.active()?;
        let length = length as usize;
        if !(1..=CHUNK).contains(&length) || offset > MAX_BYTES {
            return Err(MobileError::InvalidInput);
        }
        let mut slot = self.stream.try_lock().map_err(|_| MobileError::Busy)?;
        let stream = slot.as_mut().ok_or(MobileError::Locked)?;
        if stream.upload.is_some() {
            return Err(MobileError::InvalidInput);
        }
        let file = stream.file.as_mut().ok_or(MobileError::InvalidInput)?;
        let mut bytes = vec![0; length];
        let read = (|| {
            let previous = file.stream_position()?;
            file.seek(SeekFrom::Start(offset))?;
            let copied = file.read(&mut bytes)?;
            file.seek(SeekFrom::Start(previous))?;
            std::io::Result::Ok(copied)
        })();
        bytes.truncate(read.map_err(|error| {
            self.cancel();
            unavailable(error)
        })?);
        self.active()?;
        Ok(bytes)
    }

    pub fn read_chunk(&self) -> Result<Vec<u8>> {
        self.active()?;
        let mut slot = self.stream.try_lock().map_err(|_| MobileError::Busy)?;
        let stream = slot.as_mut().ok_or(MobileError::Locked)?;
        if stream.upload.is_some() {
            return Err(MobileError::InvalidInput);
        }
        let mut bytes = vec![0; CHUNK];
        let count = stream
            .file
            .as_mut()
            .ok_or(MobileError::InvalidInput)?
            .read(&mut bytes)
            .map_err(|error| {
                self.cancel();
                unavailable(error)
            })?;
        self.active()?;
        bytes.truncate(count);
        Ok(bytes)
    }
}

impl State {
    fn attachment_routes(&mut self, source: &str) -> Result<()> {
        // A reopened session needs saved author proofs to resolve peer
        // consent. Message Yourself also works before the first LAN start,
        // when this profile has never created the discovery stores.
        if self.lan.is_none() && source != self.node.account_id() {
            self.offline_routes()?;
        }
        Ok(())
    }

    pub(super) fn attachment_source(
        &mut self,
        source: String,
        id: String,
    ) -> Result<mesh_talk_core::node::FavoriteSource> {
        self.selected_attachment(source, id, AttachmentUse::Forward)
    }

    fn selected_attachment(
        &mut self,
        source: String,
        id: String,
        purpose: AttachmentUse,
    ) -> Result<mesh_talk_core::node::FavoriteSource> {
        let group = source.len() != 32;
        if group
            && self
                .temporary_window(self.active_group(&source)?)?
                .is_some()
        {
            return Err(MobileError::Unavailable);
        }
        self.attachment_routes(&source)?;
        let entry = self.retained_message(&source, &id)?;
        let file = entry.file.as_ref().ok_or(MobileError::Unavailable)?;
        let eligible = match purpose {
            AttachmentUse::Forward => forwardable(&entry, file),
            AttachmentUse::Favorite => entry.expires_at_ms.is_none() && file.size <= MAX_BYTES,
        };
        if !eligible || !self.file_available(file)? {
            return Err(MobileError::Unavailable);
        }
        Ok(mesh_talk_core::node::FavoriteSource {
            kind: if group { "channel" } else { "account" }.into(),
            target: source,
            message_ids: vec![id],
        })
    }

    fn transfer_status(&self, info: &FileHistoryInfo) -> Result<AttachmentStatus> {
        let file = info.file_conv;
        let status = self
            .node
            .attachment_card_status(file)
            .map_err(unavailable)?
            .ok_or(MobileError::Unavailable)?;
        let state = self
            .node
            .attachment_receive_state(file)
            .map_err(unavailable)?;
        let consent = match state.decision {
            Some(ReceiveDecision::Pending) if state.paused => FileConsent::Paused,
            Some(ReceiveDecision::Pending) => FileConsent::Ask,
            Some(ReceiveDecision::Declined) => FileConsent::Declined,
            Some(ReceiveDecision::Accepted) if state.manual => FileConsent::Accepted,
            _ => FileConsent::Automatic,
        };
        Ok(AttachmentStatus {
            ready: status.ready
                && matches!(consent, FileConsent::Automatic | FileConsent::Accepted),
            done: status.progress.done,
            total: status.progress.total,
            consent,
        })
    }

    fn file_available(&self, info: &FileHistoryInfo) -> Result<bool> {
        Ok(!matches!(
            self.node
                .attachment_consent_status(info.file_conv)
                .map_err(unavailable)?,
            Some(ReceiveDecision::Pending | ReceiveDecision::Declined)
        ) && self
            .node
            .file_ready_to_save(info.file_conv)
            .map_err(unavailable)?)
    }

    fn selected_file(&mut self, source: &str, id: &str) -> Result<FileHistoryInfo> {
        self.attachment_routes(source)?;
        self.retained_message(source, id)?
            .file
            .ok_or(MobileError::Unavailable)
    }

    fn verified_sticker(
        &mut self,
        source: &str,
        message_id: &str,
        file: &FileHistoryInfo,
    ) -> Result<Vec<u8>> {
        // Received chunks can be complete before the durable media
        // copy is available. Both Core readers verify the checksum
        // and sticker frames. Recheck the source and consent after IO.
        if !self.file_available(file)? {
            return Err(MobileError::Unavailable);
        }
        let bytes = match self
            .node
            .read_media_checked(file.file_conv)
            .map_err(unavailable)?
        {
            Some(bytes) => bytes,
            None => self.node.read_file(file.file_conv).map_err(unavailable)?,
        };
        let current = self.selected_file(source, message_id)?;
        if &current != file
            || current.size != bytes.len() as u64
            || !self.file_available(&current)?
        {
            return Err(MobileError::Unavailable);
        }
        Ok(bytes)
    }

    fn take_upload(&self, transfer: &Arc<MobileTransfer>) -> Result<(Upload, tempfile::TempDir)> {
        if !self.transfer.ptr_eq(&Arc::downgrade(transfer)) {
            return Err(MobileError::Locked);
        }
        transfer.active()?;
        let stream = transfer
            .stream
            .try_lock()
            .map_err(|_| MobileError::Busy)?
            .take()
            .ok_or(MobileError::Locked)?;
        let upload = stream.upload.ok_or(MobileError::InvalidInput)?;
        if upload
            .folder
            .as_ref()
            .is_some_and(|folder| !folder.complete())
        {
            return Err(MobileError::InvalidInput);
        }
        drop(stream.file);
        Ok((upload, stream._dir))
    }

    fn stage_dir(&self) -> Result<tempfile::TempDir> {
        if self.transfer.upgrade().is_some() {
            return Err(MobileError::Busy);
        }
        let dir = self.profile.directory.join(STAGE);
        fs::create_dir_all(&dir).map_err(unavailable)?;
        tempfile::tempdir_in(dir).map_err(unavailable)
    }

    fn stream(
        &mut self,
        dir: tempfile::TempDir,
        file: Option<File>,
        upload: Option<Upload>,
    ) -> Arc<MobileTransfer> {
        let active = Arc::new(MobileTransfer {
            closed: AtomicBool::new(false),
            stream: Mutex::new(Some(Stream {
                file,
                upload,
                _dir: dir,
            })),
        });
        self.transfer = Arc::downgrade(&active);
        active
    }
}

impl MobileSession {
    // Bind the protection and the size limit before the first provider
    // chunk. There is no way to change policy when submitting a stream.
    fn begin_upload(
        &self,
        destination: String,
        name: String,
        media: bool,
        protection: Option<MessageProtection>,
    ) -> Result<Arc<MobileTransfer>> {
        // Only the canonical ASCII wire marker may exceed the general
        // save-name limit. The parser forbids separators and padded base64.
        let sticker = sticker::is_sticker_name(&name);
        if sticker {
            if protection.is_some() || !media || sticker::from_name(&name).is_none() {
                return Err(MobileError::InvalidInput);
            }
        } else if name.len() > 255 || name != sanitize_filename(&name) {
            return Err(MobileError::InvalidInput);
        }
        self.access(|s, _| {
            let dir = s.stage_dir()?;
            s.forward_target(destination.clone())?;
            let path = dir.path().join(name);
            let file = File::create_new(&path).map_err(unavailable)?;
            Ok(s.stream(
                dir,
                Some(file),
                Some(Upload {
                    folder: None,
                    saved: None,
                    target: UploadTarget::Conversation(destination),
                    path,
                    sticker,
                    media,
                    protection,
                    written: 0,
                }),
            ))
        })
    }
}

#[uniffi::export]
impl MobileSession {
    pub fn attachment_preview(&self, source: String, message_id: String) -> Result<Vec<u8>> {
        self.access(|s, _| {
            let file = s.selected_file(&source, &message_id)?;
            if !file.media || !file.mime.starts_with("image/") || file.size > 8 * 1024 * 1024 {
                return Err(MobileError::Unavailable);
            }
            if StickerCard::read(&file).is_some() {
                return s.verified_sticker(&source, &message_id, &file);
            }
            s.node
                .read_media_preview(file.file_conv)
                .map_err(unavailable)
        })
    }

    pub fn attachment_status(
        &self,
        source: String,
        message_id: String,
    ) -> Result<AttachmentStatus> {
        self.access(|s, _| {
            let info = s.selected_file(&source, &message_id)?;
            s.transfer_status(&info)
        })
    }

    pub fn pause_file(&self, source: String, message_id: String) -> Result<()> {
        self.access(|s, _| {
            let info = s.selected_file(&source, &message_id)?;
            s.node.pause_attachment(info.file_conv).map_err(unavailable)
        })
    }

    pub fn decide_file(&self, source: String, message_id: String, accept: bool) -> Result<()> {
        self.access(|s, _| {
            let info = s.selected_file(&source, &message_id)?;
            if accept && info.size > MAX_BYTES {
                return Err(MobileError::InvalidInput);
            }
            s.node
                .decide_attachment(info.file_conv, accept)
                .map_err(unavailable)
        })
    }

    pub fn begin_file(
        &self,
        destination: String,
        name: String,
        media: bool,
    ) -> Result<Arc<MobileTransfer>> {
        self.begin_upload(destination, name, media, None)
    }

    pub fn begin_protected_image(
        &self,
        destination: String,
        name: String,
        protection: Protection,
    ) -> Result<Arc<MobileTransfer>> {
        self.begin_upload(destination, name, true, Some(protection.into()))
    }

    /// One use. Successful return means local admission, never remote receipt.
    pub fn submit_file(
        &self,
        transfer: Arc<MobileTransfer>,
    ) -> Result<Option<groups::GroupStatus>> {
        self.access(|s, runtime| {
            let (upload, _dir) = s.take_upload(&transfer)?;
            if upload.folder.is_none() && upload.written == 0 {
                return Err(MobileError::InvalidInput);
            }
            if let Some(item) = &upload.saved {
                item.current(s)?;
            }
            let UploadTarget::Conversation(destination) = upload.target else {
                return Err(MobileError::InvalidInput);
            };
            let target = s.forward_target(destination)?;
            let kind = if upload.media {
                FileKind::Media
            } else {
                FileKind::File
            };
            if target.kind == "channel" {
                let group = s.active_group(&target.target)?;
                let account = s.node.account_id();
                let id = s
                    .node
                    .new_account_group_operation_id(&account)
                    .map_err(unavailable)?;
                let outcome = runtime
                    .block_on(s.node.submit_account_group_file_if(
                        &account,
                        id,
                        group,
                        &upload.path,
                        kind,
                        None,
                        upload.protection,
                        |_| {},
                        |commit| transfer.authorize(commit),
                    ))
                    .map_err(unavailable)?;
                return Ok(Some(outcome.into()));
            }
            if let Some(protection) = upload.protection {
                runtime
                    .block_on(
                        s.node
                            .enqueue_protected_file_to_account_progress_expiring_if(
                                &target.target,
                                &upload.path,
                                kind,
                                |_| {},
                                None,
                                protection,
                                |commit| transfer.authorize(commit),
                            ),
                    )
                    .map_err(unavailable)?;
            } else {
                runtime
                    .block_on(s.node.enqueue_file_to_account_progress_if(
                        &target.target,
                        &upload.path,
                        kind,
                        |_| {},
                        |commit| transfer.authorize(commit),
                    ))
                    .map_err(unavailable)?;
            }
            s.refresh_sent_contact(target.target);
            Ok(None)
        })
    }

    pub fn favorite_attachment(&self, source: String, message_id: String) -> Result<()> {
        self.access(|s, _| {
            let source = s.selected_attachment(source, message_id, AttachmentUse::Favorite)?;
            s.node
                .save_message_favorite_guarded(source, Default::default(), |commit| commit())
                .map_err(unavailable)?;
            Ok(())
        })
    }

    pub fn favorite_attachment_status(
        &self,
        selected: FavoriteAttachmentRef,
    ) -> Result<AttachmentStatus> {
        self.access(|s, _| {
            let file = s.saved_file(&selected)?;
            let id = ConversationId::new(decode(&file.file_conv)?);
            let ready = s.node.favorite_file_available(id);
            Ok(AttachmentStatus {
                ready,
                done: 0,
                total: 0,
                consent: FileConsent::Automatic,
            })
        })
    }

    pub fn retain_favorite_attachment(&self, selected: FavoriteAttachmentRef) -> Result<()> {
        self.access(|s, _| {
            let file = s.saved_file(&selected)?;
            let id = ConversationId::new(decode(&file.file_conv)?);
            if !s.node.favorite_file_available(id) {
                if matches!(
                    s.node.attachment_consent_status(id).map_err(unavailable)?,
                    Some(ReceiveDecision::Pending | ReceiveDecision::Declined)
                ) {
                    return Err(MobileError::Unavailable);
                }
                s.node
                    .retain_favorite_file(id, None, |commit| commit())
                    .map_err(unavailable)?;
            }
            s.saved_file(&selected)?;
            Ok(())
        })
    }

    pub fn export_favorite_file(
        &self,
        selected: FavoriteAttachmentRef,
    ) -> Result<Arc<MobileTransfer>> {
        self.access(|s, _| {
            let file = s.saved_file(&selected)?;
            let id = ConversationId::new(decode(&file.file_conv)?);
            let dir = s.stage_dir()?;
            let path = dir.path().join("verified");
            s.node.save_favorite_file(id, &path).map_err(unavailable)?;
            if s.saved_file(&selected)? != file {
                return Err(MobileError::Unavailable);
            }
            Ok(s.stream(dir, Some(File::open(path).map_err(unavailable)?), None))
        })
    }

    pub fn export_file(&self, source: String, message_id: String) -> Result<Arc<MobileTransfer>> {
        self.access(|s, _| {
            let info = s.selected_file(&source, &message_id)?;
            if info.size > MAX_BYTES || !s.file_available(&info)? {
                return Err(MobileError::Unavailable);
            }
            let dir = s.stage_dir()?;
            let path = dir.path().join("verified");
            s.node
                .stage_attachment_copy(info.file_conv, &path)
                .map_err(unavailable)?;
            if s.selected_file(&source, &message_id)?.file_conv != info.file_conv {
                return Err(MobileError::Unavailable);
            }
            Ok(s.stream(dir, Some(File::open(path).map_err(unavailable)?), None))
        })
    }
}
