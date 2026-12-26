//! Immutable, independently keyed objects. The encrypted catalog authenticates
//! length and digest. Never publish an export until every frame has verified.
use super::*;
use mesh_blob::{BlobLayout, BlobVerifier};
use mesh_storage::{EncryptionKey, NONCE_SIZE, decrypt_data, encrypt_data};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{Read, Write};
use tempfile::NamedTempFile;

const BLOCK: usize = 256 * 1024;
const MAX: u64 = 64 << 30;
pub(super) struct Prepared {
    pub key: EncryptionKey,
    pub digest: [u8; 32],
    pub size: u64,
}
pub(super) fn prepare(
    root: &Path,
    id: &str,
    source: &Path,
    check: &mut impl FnMut() -> Result<(), NodeError>,
) -> Result<Prepared, NodeError> {
    if !source.symlink_metadata().map_err(io)?.is_file() {
        return Err(invalid("Select a regular file"));
    }
    let mut input = File::open(source).map_err(io)?;
    let meta = input.metadata().map_err(io)?;
    let size = meta.len();
    if !meta.is_file() || size > MAX {
        return Err(invalid("Expected a file up to 64 GiB"));
    }
    std::fs::create_dir_all(root).map_err(io)?;
    super::super::media_store::sync_parent(root).map_err(io)?;
    if crate::storage::space::available_bytes(root).map_err(io)?
        < size + size.div_ceil(BLOCK as u64) * 64 + (64 << 20)
    {
        return Err(invalid("Insufficient disk space"));
    }
    let path = root.join(id);
    let mut file = File::create_new(&path).map_err(io)?;
    let key = EncryptionKey::from_derived_key(super::super::node::random_msg_id());
    let mut digest = Sha256::new();
    let mut buf = vec![0u8; BLOCK];
    let mut remaining = size;
    while remaining > 0 {
        check()?;
        let n = remaining.min(BLOCK as u64) as usize;
        input.read_exact(&mut buf[..n]).map_err(io)?;
        digest.update(&buf[..n]);
        let (sealed, nonce) =
            encrypt_data(&buf[..n], &key).map_err(|_| invalid("Cannot encrypt object"))?;
        file.write_all(&nonce).map_err(io)?;
        file.write_all(&sealed).map_err(io)?;
        remaining -= n as u64;
    }
    if input.read(&mut buf[..1]).map_err(io)? != 0
        || input.metadata().map_err(io)?.modified().ok() != meta.modified().ok()
    {
        return Err(invalid("Source changed during import"));
    }
    file.sync_all().map_err(io)?;
    super::super::media_store::sync_parent(&path).map_err(io)?;
    Ok(Prepared {
        key,
        digest: digest.finalize().into(),
        size,
    })
}
pub(super) fn export(
    root: &Path,
    record: &Object,
    target: &Path,
    check: &mut impl FnMut() -> Result<(), NodeError>,
) -> Result<NamedTempFile, NodeError> {
    let mut file = NamedTempFile::new_in(
        target
            .parent()
            .ok_or_else(|| invalid("Missing destination"))?,
    )
    .map_err(io)?;
    stream_verified(root, record, &mut file, check)?;
    file.as_file().sync_all().map_err(io)?;
    Ok(file)
}

pub(super) fn verify(
    root: &Path,
    record: &Object,
    check: &mut impl FnMut() -> Result<(), NodeError>,
) -> Result<(), NodeError> {
    stream_verified(root, record, &mut std::io::sink(), check)
}

fn stream_verified(
    root: &Path,
    record: &Object,
    file: &mut impl Write,
    check: &mut impl FnMut() -> Result<(), NodeError>,
) -> Result<(), NodeError> {
    let mut source = File::open(root.join(record.id.to_string())).map_err(io)?;
    let key = EncryptionKey::from_derived_key(record.key);
    let damaged = |_| invalid("Drive verification failed");
    let layout = BlobLayout::new(record.size, BLOCK as u32, MAX).map_err(damaged)?;
    let mut verifier = BlobVerifier::for_layout(layout, record.digest);
    let mut buf = vec![0; BLOCK + 16];
    for index in 0..layout.chunk_count() {
        let n = layout.chunk_len(index).map_err(damaged)? as usize;
        if n == 0 {
            // The Drive format stores no nonce or frame for an empty object.
            verifier.push(index, &[]).map_err(damaged)?;
            continue;
        }
        check()?;
        let mut nonce = [0; NONCE_SIZE];
        source.read_exact(&mut nonce).map_err(io)?;
        source.read_exact(&mut buf[..n + 16]).map_err(io)?;
        let plain = decrypt_data(&buf[..n + 16], &nonce, &key)
            .map_err(|_| invalid("Damaged drive object"))?;
        verifier.push(index, &plain).map_err(damaged)?;
        file.write_all(&plain).map_err(io)?;
    }
    if source.read(&mut buf[..1]).map_err(io)? != 0 {
        return Err(invalid("Drive verification failed"));
    }
    verifier.finish().map_err(damaged)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verified_export_preserves_empty_objects_and_rejects_bad_tails() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let source = root.join("input");
        let destination = root.join("output");
        for size in [0, BLOCK, BLOCK + 7] {
            let bytes = vec![42; size];
            std::fs::write(&source, &bytes).unwrap();
            let id = Uuid::new_v4();
            let data = prepare(root, &id.to_string(), &source, &mut || Ok(())).unwrap();
            let mut record = Object {
                id,
                size: data.size,
                key: *data.key.as_bytes(),
                digest: data.digest,
            };
            let path = root.join(id.to_string());
            if size == 0 {
                assert_eq!(path.metadata().unwrap().len(), 0);
            }
            let staged = export(root, &record, &destination, &mut || Ok(())).unwrap();
            assert_eq!(std::fs::read(staged.path()).unwrap(), bytes);
            record.digest[0] ^= 1;
            assert!(export(root, &record, &destination, &mut || Ok(())).is_err());
            record.digest = data.digest;
            let mut file = File::options().append(true).open(path).unwrap();
            file.write_all(&[0]).unwrap();
            assert!(verify(root, &record, &mut || Ok(())).is_err());
            assert!(!destination.exists());
        }
    }
}
