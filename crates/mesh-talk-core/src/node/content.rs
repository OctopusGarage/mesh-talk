//! Content coordinates are scoped to a specific owner-issued version.
//! A successful bounds check grants no access. Callers authenticate chunks,
//! revalidate the version and retain publication authority.
use std::ops::Range;

pub(super) struct ContentRead<V> {
    pub version: V,
    pub bytes: Range<u64>,
}

impl<V> ContentRead<V> {
    pub fn new(version: V, size: u64, offset: u64, length: u64, limit: u64) -> Option<Self> {
        let end = offset.checked_add(length)?;
        (length > 0 && length <= limit && end <= size).then_some(Self {
            version,
            bytes: offset..end,
        })
    }
}

/// Intersect one authenticated chunk with a requested window. Empty objects
/// still authenticate their first frame before returning an empty slice.
pub(super) fn window<'a>(bytes: &Range<u64>, offset: u64, chunk: &'a [u8]) -> Option<&'a [u8]> {
    let start = usize::try_from(bytes.start.saturating_sub(offset)).ok()?;
    let end = bytes.end.checked_sub(offset)?.min(chunk.len() as u64) as usize;
    chunk.get(start..end)
}

/// Transport failures retire a source for this operation. A bad segment only
/// excludes it until another provider has advanced verified progress.
pub(super) struct Sources<T> {
    live: std::collections::VecDeque<T>,
    damaged: Vec<T>,
    deferred: Option<(T, u8)>,
}

impl<T> Sources<T> {
    pub fn new(sources: Vec<T>) -> Self {
        Self {
            live: sources.into(),
            damaged: Vec::new(),
            deferred: None,
        }
    }
    pub fn current(&self) -> Option<&T> {
        self.live.front()
    }
    pub fn standby(&self) -> Option<&T> {
        self.live.get(1)
    }
    pub fn retire_standby(&mut self) {
        self.live.remove(1);
    }
    // A retry at an earlier offset can change rotation or retire the
    // provider of a buffered response. Never resurrect a retired source.
    pub fn prioritize(&mut self, source: &T) -> bool
    where
        T: PartialEq,
    {
        let Some(index) = self.live.iter().position(|s| s == source) else {
            return false;
        };
        self.live.make_contiguous()[..=index].rotate_right(1);
        true
    }
    // Keep one slower provider in reserve. Only verified advances spend
    // this budget. Exhausting the active set releases the reserve early.
    pub fn defer(&mut self, source: &T, advances: u8)
    where
        T: PartialEq,
    {
        if advances == 0 || self.live.len() < 2 || self.deferred.is_some() {
            return;
        }
        if let Some(index) = self.live.iter().position(|s| s == source) {
            self.deferred = self.live.remove(index).map(|s| (s, advances));
        }
    }
    fn release_reserve(&mut self) {
        if let Some((source, _)) = self.deferred.take() {
            self.live.push_back(source);
        }
    }
    pub fn retire(&mut self) {
        self.live.pop_front();
        if self.live.is_empty() {
            self.release_reserve();
        }
    }
    pub fn reject_segment(&mut self) {
        if let Some(source) = self.live.pop_front() {
            self.damaged.push(source);
            if self.live.is_empty() {
                self.release_reserve();
            }
        }
    }
    pub fn advanced(&mut self) {
        if let Some(source) = self.live.pop_front() {
            self.live.push_back(source);
            self.advanced_in_place();
        }
    }

    /// A sequential playback read keeps its authenticated connection. Sparse
    /// replicas may serve later chunks after another source fills the gap.
    pub fn advanced_in_place(&mut self) {
        self.live.extend(self.damaged.drain(..));
        if let Some((_, remaining)) = &mut self.deferred {
            *remaining -= 1;
            if *remaining == 0 {
                self.release_reserve();
            }
        }
    }
}

pub(super) enum ReadError {
    Framing,
    Transport(crate::transport::TransportError),
}

/// Wire frame contract for an already size-admitted body. The outer owner
/// supplies its deadline, admission, storage and verification policy.
pub(super) struct FrameReader {
    remaining: u64,
    exact: Option<u64>,
}

impl FrameReader {
    pub fn variable(size: u64) -> Self {
        Self {
            remaining: size,
            exact: None,
        }
    }
    pub fn fixed(size: u64, stride: u64) -> Self {
        Self {
            remaining: size,
            exact: Some(stride),
        }
    }

    fn accept(&mut self, size: u64) -> bool {
        if size == 0
            || size > self.remaining
            || self
                .exact
                .is_some_and(|stride| size != self.remaining.min(stride))
        {
            return false;
        }
        self.remaining -= size;
        true
    }

    /// None is a clean boundary. Never consume the next protocol response.
    pub async fn next(
        &mut self,
        channel: &mut crate::transport::SecureChannel<tokio::net::TcpStream>,
    ) -> Result<Option<Vec<u8>>, ReadError> {
        if self.remaining == 0 {
            return Ok(None);
        }
        let frame = channel.recv().await.map_err(ReadError::Transport)?;
        if !self.accept(frame.len() as u64) {
            return Err(ReadError::Framing);
        }
        Ok(Some(frame))
    }
}

/// Read an exact, bounded object or segment. Framing is not integrity
/// evidence. Callers verify the resulting payload before use or storage.
pub(super) async fn receive_frames(
    channel: &mut crate::transport::SecureChannel<tokio::net::TcpStream>,
    size: usize,
    limit: usize,
    frame_size: usize,
    authorized: impl Fn() -> bool,
) -> Result<Vec<u8>, ReadError> {
    if size == 0 || size > limit || frame_size == 0 {
        return Err(ReadError::Framing);
    }
    let mut bytes = Vec::with_capacity(size);
    let mut reader = FrameReader::fixed(size as u64, frame_size as u64);
    while let Some(frame) = reader.next(channel).await? {
        if !authorized() {
            return Err(ReadError::Framing);
        }
        bytes.extend(frame);
    }
    Ok(bytes)
}

/// Private, same-directory staging. Only the owner can decide whether the
/// verified file may replace a prior object or must use no-clobber publication.
pub(super) struct StagedWrite {
    pub output: tokio::fs::File,
    path: tempfile::TempPath,
}

impl StagedWrite {
    pub fn new(parent: &std::path::Path) -> std::io::Result<Self> {
        let (file, path) = tempfile::NamedTempFile::new_in(parent)?.into_parts();
        Ok(Self {
            output: tokio::fs::File::from_std(file),
            path,
        })
    }

    pub async fn finish(mut self) -> std::io::Result<tempfile::TempPath> {
        use tokio::io::AsyncWriteExt;
        self.output.flush().await?;
        self.output.sync_all().await?;
        drop(self.output);
        Ok(self.path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn abandoned_staging_cannot_replace_an_existing_destination() {
        use tokio::io::AsyncWriteExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("existing");
        std::fs::write(&path, b"keep").unwrap();
        drop(StagedWrite::new(dir.path()).unwrap());
        let mut stage = StagedWrite::new(dir.path()).unwrap();
        stage.output.write_all(b"new").await.unwrap();
        assert!(
            stage
                .finish()
                .await
                .unwrap()
                .persist_noclobber(&path)
                .is_err()
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"keep");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn rejected_frames_do_not_consume_the_next_boundary() {
        let mut fixed = FrameReader::fixed(7, 4);
        assert!(!fixed.accept(3));
        assert!(fixed.accept(4));
        assert!(!fixed.accept(4));
        assert!(fixed.accept(3));
        assert!(!fixed.accept(1));
        let mut variable = FrameReader::variable(5);
        assert!(!variable.accept(0));
        assert!(variable.accept(2));
        assert!(!variable.accept(4));
        assert!(variable.accept(3));
        assert!(!FrameReader::variable(0).accept(1));
    }

    #[test]
    fn range_is_bounded_and_intersects_only_verified_bytes() {
        for (offset, len) in [(u64::MAX, 2), (8, 0), (8, 3), (0, 7)] {
            assert!(ContentRead::new(1, 10, offset, len, 6).is_none());
        }
        let read = ContentRead::new(1, 10, 4, 6, 6).unwrap();
        assert_eq!(window(&read.bytes, 0, b"abcdef"), Some(&b"ef"[..]));
        assert_eq!(window(&read.bytes, 6, b"ghijkl"), Some(&b"ghij"[..]));
        assert_eq!(window(&(0..0), 0, b""), Some(&b""[..]));
        assert!(window(&read.bytes, 11, b"x").is_none());
    }

    #[test]
    fn deferred_sources_rejoin_after_progress_or_immediate_exhaustion() {
        let mut sources = Sources::new(vec![1, 2]);
        sources.defer(&1, 2);
        assert_eq!(sources.current(), Some(&2));
        assert_eq!(sources.standby(), None);
        sources.advanced();
        assert_eq!(sources.standby(), None);
        sources.advanced();
        assert_eq!(sources.standby(), Some(&1));

        sources.defer(&1, 2);
        sources.reject_segment();
        assert_eq!(sources.current(), Some(&1));
        sources.advanced();
        sources.defer(&2, 2);
        sources.retire();
        assert_eq!(sources.current(), Some(&2));
        sources.defer(&2, 2);
        assert_eq!(sources.current(), Some(&2));
        sources.advanced();
        assert_eq!(sources.standby(), None);
    }

    #[test]
    fn buffered_source_tracks_rotation_without_reviving_failed_peers() {
        let mut sources = Sources::new(vec![1, 2, 3]);
        assert_eq!(sources.standby(), Some(&2));
        sources.reject_segment();
        sources.advanced();
        assert!(sources.prioritize(&2));
        assert_eq!(sources.current(), Some(&2));
        assert_eq!(sources.standby(), Some(&3));
        sources.retire_standby();
        sources.retire();
        assert!(!sources.prioritize(&2));
        assert!(!sources.prioritize(&3));
        assert_eq!(sources.current(), Some(&1));
        assert_eq!(sources.standby(), None);
    }

    #[test]
    fn playback_keeps_the_live_connection_and_reconsiders_sparse_replicas() {
        let mut sources = Sources::new(vec![1, 2, 3]);
        sources.retire();
        sources.reject_segment();
        assert_eq!(sources.current(), Some(&3));
        assert_eq!(sources.standby(), None);
        sources.advanced_in_place();
        assert_eq!(sources.current(), Some(&3));
        sources.reject_segment();
        assert_eq!(sources.current(), Some(&2));
        assert_eq!(sources.standby(), None);
    }

    #[test]
    fn exhausted_sources_do_not_spin_or_revive_unreachable_peers() {
        let mut sources = Sources::new(vec![1, 2, 3]);
        sources.retire();
        sources.reject_segment();
        assert_eq!(sources.current(), Some(&3));
        sources.advanced();
        sources.advanced();
        assert_eq!(sources.current(), Some(&2));
        sources.reject_segment();
        sources.reject_segment();
        sources.advanced();
        assert!(sources.current().is_none());
    }
}
