//! Portable, authenticated account recovery primitives.

pub mod archive;
pub mod key;
pub mod snapshot;

/// Failures surfaced by the portable backup API. Archive authentication errors
/// intentionally do not distinguish a wrong key from altered ciphertext.
#[derive(Debug)]
pub enum BackupError {
    Archive(archive::ArchiveError),
    Snapshot(snapshot::SnapshotError),
    Io(std::io::Error),
}

impl std::fmt::Display for BackupError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Archive(error) => error.fmt(f),
            Self::Snapshot(error) => error.fmt(f),
            Self::Io(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for BackupError {}

impl From<archive::ArchiveError> for BackupError {
    fn from(error: archive::ArchiveError) -> Self {
        Self::Archive(error)
    }
}

impl From<snapshot::SnapshotError> for BackupError {
    fn from(error: snapshot::SnapshotError) -> Self {
        Self::Snapshot(error)
    }
}

impl From<std::io::Error> for BackupError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct BackupPreview {
    #[serde(default)]
    pub migration: bool,
    #[serde(default)]
    pub portable_documents: u64,
    #[serde(default)]
    pub portable_preferences: u64,
    pub account_id: String,
    pub created_at_ms: u64,
    pub messages: u64,
    pub channels: u64,
    pub file_cards: u64,
    pub media_files: u64,
    pub missing_media: u64,
    #[serde(default)]
    pub favorites: u64,
    #[serde(default)]
    pub favorite_files: u64,
    #[serde(default)]
    pub missing_favorite_files: u64,
    /// Authenticated file identities for the host's encrypted publication receipt.
    /// Preserve the legacy preview encoding and never expose the inventory via IPC.
    #[serde(skip)]
    pub covered_favorite_files: Vec<[u8; 32]>,
}

impl std::fmt::Debug for BackupPreview {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BackupPreview")
            .field("created_at_ms", &self.created_at_ms)
            .field("messages", &self.messages)
            .field("channels", &self.channels)
            .field("file_cards", &self.file_cards)
            .field("media_files", &self.media_files)
            .field("missing_media", &self.missing_media)
            .field("favorites", &self.favorites)
            .field("favorite_files", &self.favorite_files)
            .field("missing_favorite_files", &self.missing_favorite_files)
            .finish_non_exhaustive()
    }
}
