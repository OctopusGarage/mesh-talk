//! One disposable, untrusted payload per installation. The current release
//! supplies the digest and signature on every use, including after a restart.
use super::*;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
fn read(
    path: &Path,
    asset: &ReleaseAsset,
    cancel: &tokio::sync::watch::Receiver<bool>,
) -> Option<Vec<u8>> {
    let metadata = path.symlink_metadata().ok()?;
    if !metadata.is_file() || metadata.len() != asset.size || asset.size > 256 * 1024 * 1024 {
        return None;
    }
    let mut input = std::fs::File::open(path).ok()?.take(asset.size + 1);
    let mut bytes = Vec::new();
    let mut buf = [0; 65536];
    let mut hash = Sha256::new();
    while !*cancel.borrow() {
        let n = input.read(&mut buf).ok()?;
        if n == 0 {
            let digest = format!("sha256:{}", hex::encode(hash.finalize()));
            return (bytes.len() as u64 == asset.size && asset.digest.as_ref() == Some(&digest))
                .then_some(bytes);
        }
        hash.update(&buf[..n]);
        bytes.extend_from_slice(&buf[..n]);
    }
    None
}

pub(super) async fn restore(
    host: &PreparationHost<'_, impl tauri::Runtime>,
    asset: &ReleaseAsset,
    path: &Path,
    cancel: &tokio::sync::watch::Receiver<bool>,
) -> bool {
    let Some(cache) = host.cache_path.clone() else {
        return false;
    };
    let asset = asset.clone();
    let stop = cancel.clone();
    let Some(bytes) = tokio::task::spawn_blocking(move || read(&cache, &asset, &stop))
        .await
        .ok()
        .flatten()
    else {
        return false;
    };
    !*cancel.borrow() && tokio::fs::write(path, bytes).await.is_ok()
}

pub(super) fn persist(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if bytes.len() > 256 * 1024 * 1024 {
        return Ok(());
    }
    let parent = path.parent().expect("cache directory");
    std::fs::create_dir_all(parent)?;
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(bytes)?;
    file.persist(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cache_checks_exact_digest_size_and_cancellation_after_replacement() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("payload");
        let asset = ReleaseAsset {
            name: "payload".into(),
            browser_download_url: String::new(),
            digest: Some(format!(
                "sha256:{}",
                hex::encode(Sha256::digest(b"verified"))
            )),
            size: 8,
            state: "uploaded".into(),
        };
        let (tx, rx) = tokio::sync::watch::channel(false);
        assert!(read(&path, &asset, &rx).is_none());
        for data in [b"short".as_slice(), b"tampered"] {
            persist(&path, data).unwrap();
            assert!(read(&path, &asset, &rx).is_none());
        }
        persist(&path, b"verified").unwrap();
        assert_eq!(read(&path, &asset, &rx).unwrap(), b"verified");
        tx.send(true).unwrap();
        assert!(read(&path, &asset, &rx).is_none());
    }
}
