//! Personal Drive uses Core's encrypted catalog. A phone can pass a
//! document stream, never a storage path, command JSON or catalog handle.
use super::*;
use mesh_talk_core::node::{DriveAction, DriveEntry, DrivePage};

#[derive(uniffi::Record, Clone)]
pub struct DriveRevision {
    pub id: String,
    pub revision: i64,
}

#[derive(uniffi::Record)]
pub struct DriveFolder {
    pub id: String,
    pub name: String,
}

#[derive(uniffi::Record)]
pub struct DriveItem {
    pub id: String,
    pub revision: i64,
    pub name: String,
    pub parent: String,
    pub size: u64,
    pub folder: bool,
    pub shared: bool,
    pub modified: i64,
}

#[derive(uniffi::Record)]
pub struct PersonalDrive {
    pub items: Vec<DriveItem>,
    pub trail: Vec<DriveFolder>,
    pub more: bool,
    pub bytes: u64,
}

impl From<DrivePage> for PersonalDrive {
    fn from(page: DrivePage) -> Self {
        Self {
            items: page
                .entries
                .into_iter()
                .map(|entry| DriveItem {
                    id: entry.id,
                    revision: entry.revision,
                    name: entry.name,
                    parent: entry.parent,
                    size: entry.size,
                    folder: entry.folder,
                    shared: entry.shared,
                    modified: entry.modified,
                })
                .collect(),
            trail: page
                .trail
                .into_iter()
                .map(|(id, name)| DriveFolder { id, name })
                .collect(),
            more: page.more,
            bytes: page.bytes,
        }
    }
}

#[derive(uniffi::Enum)]
pub enum DriveEdit {
    Folder { parent: String, name: String },
    Rename { file: DriveRevision, name: String },
    Move { file: DriveRevision, parent: String },
    Trash { file: DriveRevision },
    Restore { file: DriveRevision },
    Purge { file: DriveRevision },
}

impl From<DriveEdit> for DriveAction {
    fn from(edit: DriveEdit) -> Self {
        match edit {
            DriveEdit::Folder { parent, name } => Self::Folder { parent, name },
            DriveEdit::Rename { file, name } => Self::Rename {
                id: file.id,
                revision: file.revision,
                name,
            },
            DriveEdit::Move { file, parent } => Self::Move {
                id: file.id,
                revision: file.revision,
                parent,
            },
            DriveEdit::Trash { file } => Self::Trash {
                id: file.id,
                revision: file.revision,
            },
            DriveEdit::Restore { file } => Self::Restore {
                id: file.id,
                revision: file.revision,
            },
            DriveEdit::Purge { file } => Self::Purge {
                id: file.id,
                revision: file.revision,
            },
        }
    }
}

#[uniffi::export]
impl MobileSession {
    pub fn drive_page(
        &self,
        parent: String,
        query: String,
        offset: u32,
        trash: bool,
    ) -> Result<PersonalDrive> {
        if offset >= 16_384 || query.len() > 255 || parent.len() > 36 {
            return Err(MobileError::InvalidInput);
        }
        self.access(|state, _| {
            state
                .node
                .drive(
                    DriveAction::List {
                        parent,
                        query,
                        offset,
                        trash,
                    },
                    |commit| commit(),
                )
                .map(Into::into)
                .map_err(unavailable)
        })
    }

    pub fn drive_change(&self, edit: DriveEdit) -> Result<()> {
        self.access(|state, _| {
            state
                .node
                .drive(edit.into(), |commit| commit())
                .map_err(unavailable)?;
            Ok(())
        })
    }

    pub fn begin_drive_import(
        &self,
        parent: String,
        name: String,
        expected: Option<u64>,
    ) -> Result<Arc<MobileTransfer>> {
        DriveEntry::validate_name(&name).map_err(|_| MobileError::InvalidInput)?;
        if expected.is_some_and(|n| n > MAX_BYTES) || parent.len() > 36 {
            return Err(MobileError::InvalidInput);
        }
        self.access(|state, _| {
            let dir = state.stage_dir()?;
            let path = dir.path().join(name);
            let file = File::create_new(&path).map_err(unavailable)?;
            Ok(state.stream(
                dir,
                Some(file),
                Some(Upload {
                    target: UploadTarget::Drive { parent, expected },
                    path,
                    media: false,
                    protection: None,
                    written: 0,
                    sticker: false,
                    saved: None,
                    folder: None,
                }),
            ))
        })
    }

    pub fn begin_drive_folder(
        &self,
        parent: String,
        name: String,
        count: u32,
    ) -> Result<Arc<MobileTransfer>> {
        // The root directory counts towards Core's atomic 256-entry budget.
        if parent.len() > 36 || count >= 256 {
            return Err(MobileError::InvalidInput);
        }
        DriveEntry::validate_name(&name).map_err(|_| MobileError::InvalidInput)?;
        self.begin_folder_for(
            UploadTarget::Drive {
                parent,
                expected: None,
            },
            name,
            count,
        )
    }

    pub fn store_drive_upload(&self, transfer: Arc<MobileTransfer>) -> Result<()> {
        self.access(|state, _| {
            let (upload, _dir) = state.take_upload(&transfer)?;
            let UploadTarget::Drive { parent, expected } = upload.target else {
                return Err(MobileError::InvalidInput);
            };
            if expected.is_some_and(|n| n != upload.written) {
                return Err(MobileError::InvalidInput);
            }
            state
                .node
                .drive(
                    DriveAction::Import {
                        parent,
                        path: upload.path,
                    },
                    |commit| transfer.authorize(commit),
                )
                .map_err(unavailable)?;
            Ok(())
        })
    }

    pub fn export_drive_item(&self, file: DriveRevision) -> Result<Arc<MobileTransfer>> {
        self.access(|state, _| {
            let dir = state.stage_dir()?;
            let path = state
                .node
                .drive_copy_to(file.id, file.revision, dir.path(), |commit| commit())
                .map_err(unavailable)?;
            let body = File::open(path).map_err(unavailable)?;
            if body.metadata().map_err(unavailable)?.len() > MAX_BYTES {
                return Err(MobileError::InvalidInput);
            }
            Ok(state.stream(dir, Some(body), None))
        })
    }

    pub fn save_attachment_to_drive(&self, chat: String, message_id: String) -> Result<()> {
        self.access(|state, _| {
            let source = state.selected_attachment(chat, message_id, AttachmentUse::Favorite)?;
            state
                .node
                .drive(DriveAction::Attachment { source }, |commit| commit())
                .map_err(unavailable)?;
            Ok(())
        })
    }
}
