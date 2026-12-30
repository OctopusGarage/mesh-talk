//! Only retained file payloads move. The profile keeps its key, inventory
//! namespace, and encrypted selection so unplugging storage cannot reset them.
use super::*;
use crate::storage::encryption::{NONCE_SIZE, decrypt_data, encrypt_data};
use bincode::Options;
use serde::{Deserialize, Serialize};
use std::{fs, io};

const SETTINGS: &str = "location-v1.enc";
const MARKER: &str = ".mesh-talk-volume";
const MAX_SETTINGS: u64 = 128 * 1024;

#[derive(Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Location {
    external: Option<Volume>,
    budget: Option<u64>,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Volume {
    path: PathBuf,
    token: [u8; 32],
}

impl Volume {
    fn check(&self) -> io::Result<()> {
        let marker = self.path.join(MARKER);
        if !fs::symlink_metadata(&self.path)?.is_dir()
            || !fs::symlink_metadata(&marker)?.is_file()
            || read_bounded(&marker, self.token.len() as u64)? != self.token
        {
            return Err(invalid("favorite storage unavailable"));
        }
        Ok(())
    }
}

fn read_bounded(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(limit + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(invalid("oversized favorite storage metadata"));
    }
    Ok(bytes)
}

#[derive(PartialEq, Eq)]
pub(super) struct Stamp {
    bytes: u64,
    modified: std::time::SystemTime,
    #[cfg(unix)]
    identity: (u64, u64),
}

pub(super) fn stamp(path: &Path) -> io::Result<Stamp> {
    #[cfg(unix)]
    use std::os::unix::fs::MetadataExt;
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() {
        return Err(invalid("not a regular media file"));
    }
    Ok(Stamp {
        bytes: meta.len(),
        modified: meta.modified()?,
        #[cfg(unix)]
        identity: (meta.dev(), meta.ino()),
    })
}

struct Copied {
    source: PathBuf,
    before: Stamp,
    target: PathBuf,
    after: Stamp,
}

/// An unpublished private directory. A dropped or superseded move owns only
/// its copied files and marker, never the user's selected parent.
pub(in crate::node) struct Move {
    owner: Arc<EncryptionKey>,
    previous: Location,
    revision: Option<i64>,
    volume: Volume,
    published: bool,
    copied: Vec<Copied>,
}

impl Drop for Move {
    fn drop(&mut self) {
        if self.published || self.volume.check().is_err() {
            return;
        }
        for file in &self.copied {
            if stamp(&file.target).is_ok_and(|current| current == file.after) {
                let _ = fs::remove_file(&file.target);
            }
        }
        let _ = fs::remove_file(self.volume.path.join(MARKER));
        let _ = fs::remove_dir(&self.volume.path);
    }
}

impl MediaStore {
    pub(in crate::node) fn load_location(&self) -> io::Result<()> {
        let _guard = self
            .mutation
            .lock()
            .map_err(|_| invalid("media mutation lock poisoned"))?;
        let path = self.dir.join(SETTINGS);
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
            Ok(meta) if !meta.is_file() => {
                return Err(invalid("invalid favorite storage settings"));
            }
            Ok(_) => {}
        }
        let bytes = read_bounded(&path, MAX_SETTINGS)?;
        let (nonce, encrypted) = bytes
            .split_at_checked(NONCE_SIZE)
            .ok_or_else(|| invalid("truncated favorite storage settings"))?;
        let plain = decrypt_data(encrypted, nonce.try_into().expect("fixed nonce"), &self.key)
            .map_err(|_| invalid("unreadable favorite storage settings"))?;
        let (owner, location): (String, Location) = bincode::DefaultOptions::new()
            .with_limit(MAX_SETTINGS)
            .reject_trailing_bytes()
            .deserialize(&plain)
            .map_err(|_| invalid("invalid favorite storage settings"))?;
        if owner != self.owner_id
            || location
                .external
                .as_ref()
                .is_some_and(|v| !v.path.is_absolute())
        {
            return Err(invalid("invalid favorite storage owner or location"));
        }
        // An absent external volume is a recoverable state at startup.
        *self.location.write().expect("media location") = location;
        Ok(())
    }

    // Caller serializes settings, inventory and data publication under mutation.
    // Once persist succeeds the new pointer is visible even if directory sync
    // later fails. The caller must preserve both copies on such a failure.
    fn publish_location(&self, next: Location) -> io::Result<()> {
        let plain = bincode::DefaultOptions::new()
            .with_limit(MAX_SETTINGS)
            .serialize(&(&self.owner_id, &next))
            .map_err(|_| invalid("invalid favorite storage settings"))?;
        let (encrypted, nonce) = encrypt_data(&plain, &self.key)
            .map_err(|_| invalid("could not encrypt favorite storage settings"))?;
        if (encrypted.len() + nonce.len()) as u64 > MAX_SETTINGS {
            return Err(invalid("oversized favorite storage settings"));
        }
        let mut temp = tempfile::NamedTempFile::new_in(&self.dir)?;
        temp.write_all(&nonce)?;
        temp.write_all(&encrypted)?;
        temp.as_file().sync_all()?;
        temp.persist(self.dir.join(SETTINGS)).map_err(|e| e.error)?;
        *self.location.write().expect("media location") = next;
        Ok(())
    }

    pub(in crate::node) fn root(&self) -> PathBuf {
        let location = self.location.read().expect("media location");
        location
            .external
            .as_ref()
            .map_or_else(|| self.dir.clone(), |v| v.path.clone())
    }

    pub(super) fn checked_root(&self) -> io::Result<PathBuf> {
        let volume = self
            .location
            .read()
            .expect("media location")
            .external
            .clone();
        if let Some(volume) = volume {
            volume.check()?;
            Ok(volume.path)
        } else {
            Ok(self.dir.clone())
        }
    }

    /// A missing selected volume defers cleanup. A broken profile directory
    /// is a storage error that the maintenance caller must see and retry.
    pub(in crate::node) fn ready_for_prune(&self) -> io::Result<bool> {
        match self.require_media_root() {
            Ok(()) => Ok(true),
            Err(_)
                if self
                    .location
                    .read()
                    .expect("media location")
                    .external
                    .is_some() =>
            {
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }

    pub(in crate::node) fn online(&self) -> bool {
        self.require_media_root().is_ok()
    }

    pub(in crate::node) fn budget(&self) -> Option<u64> {
        self.location.read().expect("media location").budget
    }

    pub(in crate::node) fn set_budget(&self, budget: Option<u64>) -> io::Result<()> {
        let _guard = self
            .mutation
            .lock()
            .map_err(|_| invalid("media mutation lock poisoned"))?;
        let mut next = self.location.read().expect("media location").clone();
        next.budget = budget;
        self.publish_location(next)?;
        sync_parent(&self.dir.join(SETTINGS))
    }

    fn payload_size(&self, path: &Path, length: u64) -> io::Result<u64> {
        let size = self.declared_size(path)?;
        if size > crate::file::MAX_TRANSFER_BYTES
            || length != 24 + size + size.div_ceil(CHUNK as u64).max(1) * 16
        {
            return Err(invalid("invalid retained media length"));
        }
        Ok(size)
    }

    pub(in crate::node) fn retained_size(&self, file: ConversationId) -> io::Result<Option<u64>> {
        let Some((path, _)) = self.selected_file(file)? else {
            return Ok(None);
        };
        self.payload_size(&path, fs::symlink_metadata(&path)?.len())
            .map(Some)
    }

    pub(in crate::node) fn prepare_move(&self, parent: &Path) -> io::Result<Move> {
        let previous = self.location.read().expect("media location").clone();
        let revision = self.inventory_revision()?;
        self.require_media_root()?;
        let parent = parent.canonicalize()?;
        let directory = tempfile::Builder::new()
            .prefix("Mesh-Talk-Favorites-")
            .tempdir_in(parent)?;
        set_private_dir(directory.path())?;
        let mut token = [0; 32];
        rand_core::OsRng.fill_bytes(&mut token);
        let volume = Volume {
            path: directory.path().to_owned(),
            token,
        };
        let marker = volume.path.join(MARKER);
        let mut file = private_create_new(&marker)?;
        file.write_all(&token)?;
        file.sync_all()?;
        drop(file);
        // Never recursively remove a path on a volume that can be replaced
        // between preparation and commit, including after cancellation.
        let mut prepared = Move {
            owner: self.key.clone(),
            previous,
            revision,
            volume,
            published: false,
            copied: Vec::new(),
        };
        let _ = directory.keep();
        let volume = &prepared.volume;
        #[cfg(unix)]
        let mut links = std::collections::HashMap::<(u64, u64), PathBuf>::new();
        for entry in self.managed_files()? {
            let (id, source) = entry?;
            let before = stamp(&source)?;
            let size = self.payload_size(&source, before.bytes)?;
            let target = volume.path.join(self.indexed_name(&source)?);
            volume.check()?;
            // Preserve sharing on filesystems that support hard links.
            #[cfg(unix)]
            let linked = links
                .get(&before.identity)
                .is_some_and(|prior| fs::hard_link(prior, &target).is_ok());
            #[cfg(not(unix))]
            let linked = false;
            if !linked {
                if crate::storage::space::available_bytes(&volume.path)? < before.bytes {
                    return Err(io::Error::other("insufficient space for favorite storage"));
                }
                let mut input = fs::File::open(&source)?.take(before.bytes);
                let mut out = tempfile::NamedTempFile::new_in(&volume.path)?;
                if io::copy(&mut input, out.as_file_mut())? != before.bytes {
                    return Err(invalid("incomplete favorite storage copy"));
                }
                out.as_file().sync_all()?;
                out.persist_noclobber(&target).map_err(|e| e.error)?;
                #[cfg(unix)]
                links.insert(before.identity, target.clone());
            }
            prepared.copied.push(Copied {
                source,
                before,
                after: stamp(&target)?,
                target: target.clone(),
            });
            self.verify_file(&target, id, size, &mut || Ok(()))?;
        }
        sync_parent(&marker)?;
        sync_parent(&volume.path)?;
        Ok(prepared)
    }

    pub(in crate::node) fn commit_move(&self, mut prepared: Move) -> io::Result<()> {
        let guard = self
            .mutation
            .lock()
            .map_err(|_| invalid("media mutation lock poisoned"))?;
        if !Arc::ptr_eq(&self.key, &prepared.owner)
            || *self.location.read().expect("media location") != prepared.previous
            || self.inventory_revision()? != prepared.revision
        {
            return Err(invalid("favorite storage changed during migration"));
        }
        self.require_media_root()?;
        prepared.volume.check()?;
        if self.index.is_none() && self.legacy_managed_files()?.len() != prepared.copied.len() {
            return Err(invalid("favorite storage inventory changed"));
        }
        for file in &prepared.copied {
            if stamp(&file.source)? != file.before || stamp(&file.target)? != file.after {
                return Err(invalid("favorite storage file changed during migration"));
            }
        }
        self.publish_location(Location {
            external: Some(prepared.volume.clone()),
            budget: prepared.previous.budget,
        })?;
        prepared.published = true;
        sync_parent(&self.dir.join(SETTINGS))?;
        drop(guard);

        // A delayed unlink must never discard an unrelated replacement, a
        // non-managed entry, the local key/index, or a disconnected volume.
        for file in &prepared.copied {
            if prepared.volume.check().is_err()
                || !stamp(&file.target).is_ok_and(|current| current == file.after)
                || prepared
                    .previous
                    .external
                    .as_ref()
                    .is_some_and(|v| v.check().is_err())
            {
                return Ok(());
            }
            if stamp(&file.source).is_ok_and(|current| current == file.before) {
                let _ = fs::remove_file(&file.source);
            }
        }
        if let Some(old) = &prepared.previous.external
            && old.check().is_ok()
        {
            let _ = fs::remove_file(old.path.join(MARKER));
            let _ = fs::remove_dir(&old.path);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::indexed_store;
    use super::*;

    #[test]
    fn indexed_media_location_survives_restart_and_volume_replacement() {
        let local = tempfile::tempdir().unwrap();
        let remote = tempfile::tempdir().unwrap();
        let id = ConversationId::new([4; 32]);
        let store = indexed_store(local.path());
        store.load_location().unwrap();
        store.set_budget(Some(1024)).unwrap();
        let original = store.store_bytes(id, "file.bin", b"original").unwrap();
        let ciphertext = fs::read(&original).unwrap();
        let unrelated = store.root().join("keep.txt");
        fs::write(&unrelated, b"untouched").unwrap();
        let clone = store.clone();
        let prepared = store.prepare_move(remote.path()).unwrap();
        assert_eq!(store.path(id).unwrap(), original);
        store.commit_move(prepared).unwrap();
        assert!(!original.exists());
        assert_eq!(fs::read(unrelated).unwrap(), b"untouched");
        assert_eq!(fs::read(clone.path(id).unwrap()).unwrap(), ciphertext);
        let moved = clone.root();
        let pointer = fs::read(store.dir.join(SETTINGS)).unwrap();
        assert!(!String::from_utf8_lossy(&pointer).contains(moved.to_str().unwrap()));
        drop(clone);
        drop(store);
        let detached = remote.path().join("detached");
        fs::rename(&moved, &detached).unwrap();
        let reopened = indexed_store(local.path());
        reopened.load_location().unwrap();
        assert_eq!(reopened.budget(), Some(1024));
        assert_eq!(reopened.root(), moved);
        assert!(!reopened.online());
        assert!(reopened.store_bytes(id, "file.bin", b"new").is_err());
        assert!(!moved.exists());
        fs::create_dir(&moved).unwrap();
        fs::write(moved.join(MARKER), [0; 32]).unwrap();
        assert!(!reopened.online());
        let revision = reopened.inventory_revision().unwrap();
        reopened.schedule_gc().unwrap();
        assert!(reopened.gc_step(|_| Ok(false)).is_err());
        assert!(reopened.prune_unreferenced(&HashSet::new()).is_err());
        assert!(reopened.remove(id).is_err());
        assert!(reopened.read(id).is_none());
        assert_eq!(reopened.inventory_revision().unwrap(), revision);
        fs::remove_file(moved.join(MARKER)).unwrap();
        fs::remove_dir(&moved).unwrap();
        fs::rename(detached, &moved).unwrap();
        assert!(reopened.online());
        assert_eq!(reopened.retained_size(id).unwrap(), Some(8));
        assert_eq!(reopened.read(id).unwrap(), b"original");
        reopened.set_budget(None).unwrap();
        let moved_again = reopened.prepare_move(remote.path()).unwrap();
        reopened.commit_move(moved_again).unwrap();
        assert!(!moved.exists());
        drop(reopened);
        let reopened = indexed_store(local.path());
        reopened.load_location().unwrap();
        assert_eq!(reopened.budget(), None);
        assert_eq!(reopened.read(id).unwrap(), b"original");
        reopened.gc_step(|_| Ok(false)).unwrap();
        assert!(!reopened.contains(id));
    }

    #[test]
    fn indexed_media_location_rejects_stale_moves_and_prepared_writes() {
        let local = tempfile::tempdir().unwrap();
        let remote = tempfile::tempdir().unwrap();
        let store = indexed_store(local.path());
        let id = ConversationId::new([3; 32]);
        store.store_bytes(id, "file.bin", b"first").unwrap();
        let stale = store.prepare_move(remote.path()).unwrap();
        store.store_bytes(id, "file.bin", b"other").unwrap();
        assert!(store.commit_move(stale).is_err());
        let stale = store.prepare_move(remote.path()).unwrap();
        store.set_budget(Some(100)).unwrap();
        assert!(store.commit_move(stale).is_err());
        assert_eq!(fs::read_dir(remote.path()).unwrap().count(), 0);
        let obsolete_write = store
            .prepare_from_reader_if(id, "file.bin", &mut &b"new"[..], 3, || Ok(()))
            .unwrap();
        let prepared = store.prepare_move(remote.path()).unwrap();
        store.commit_move(prepared).unwrap();
        assert!(store.publish_prepared(obsolete_write).is_err());
        assert_eq!(store.read(id).unwrap(), b"other");
        assert_eq!(store.budget(), Some(100));
    }

    #[test]
    fn indexed_media_location_cancellation_preserves_replaced_target() {
        let local = tempfile::tempdir().unwrap();
        let remote = tempfile::tempdir().unwrap();
        let store = indexed_store(local.path());
        let id = ConversationId::new([9; 32]);
        let original = store.store_bytes(id, "file.bin", b"original").unwrap();
        let prepared = store.prepare_move(remote.path()).unwrap();
        let target = prepared.volume.path.clone();
        fs::rename(&target, remote.path().join("disconnected")).unwrap();
        fs::create_dir(&target).unwrap();
        let other = target.join("user-file");
        fs::write(&other, b"unrelated").unwrap();
        assert!(store.commit_move(prepared).is_err());
        assert_eq!(fs::read(other).unwrap(), b"unrelated");
        assert_eq!(store.path(id), Some(original));
        assert_eq!(store.read(id).unwrap(), b"original");
    }

    #[test]
    fn indexed_media_location_rejects_damaged_content_and_settings() {
        let local = tempfile::tempdir().unwrap();
        let remote = tempfile::tempdir().unwrap();
        let store = indexed_store(local.path());
        let id = ConversationId::new([8; 32]);
        let path = store.store_bytes(id, "file.bin", b"").unwrap();
        assert_eq!(store.retained_size(id).unwrap(), Some(0));
        let mut bytes = fs::read(&path).unwrap();
        *bytes.last_mut().unwrap() ^= 1;
        fs::write(&path, &bytes).unwrap();
        assert!(store.prepare_move(remote.path()).is_err());
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert_eq!(fs::read_dir(remote.path()).unwrap().count(), 0);
        fs::write(&path, &bytes[..bytes.len() - 1]).unwrap();
        assert!(store.retained_size(id).is_err());
        store.set_budget(Some(10)).unwrap();
        fs::write(store.dir.join(SETTINGS), b"damaged").unwrap();
        assert!(store.load_location().is_err());
        assert_eq!(store.budget(), Some(10));
    }
}
