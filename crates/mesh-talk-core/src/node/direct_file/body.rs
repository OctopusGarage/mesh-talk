use super::*;
use ring::digest::{Context, SHA256};
use std::io::{Read, Write};
use tempfile::NamedTempFile;
use tokio::sync::mpsc;

// Fixed wire size, independent of local disk buffering and future SDK limits.
const FRAME: usize = 32 * 1024;
const _: () = assert!(FRAME <= crate::transport::MAX_PLAINTEXT);
const BLOCK: usize = 512 * 1024;
fn finish(hash: Option<Context>) -> Vec<u8> {
    hash.map_or_else(|| b"complete".to_vec(), |h| h.finish().as_ref().to_vec())
}

fn check_source(before: &std::fs::Metadata, after: &std::fs::Metadata) -> io::Result<()> {
    if after.len() != before.len() || after.modified()? != before.modified()? {
        return Err(invalid());
    }
    Ok(())
}

impl Node {
    fn report_block(&self, view: &Transfer, remaining: u64, last: &mut Instant) {
        if last.elapsed() >= Duration::from_millis(200) {
            self.direct_files
                .update(view.id, "transferring", Some(view.size - remaining), false);
            *last = Instant::now();
        }
    }

    // Workers own only local handles. A dropped socket future closes the
    // bounded queue. Neither worker can publish or acknowledge a file.
    pub(super) async fn upload_body(
        &self,
        c: &mut Channel,
        mut file: std::fs::File,
        before: std::fs::Metadata,
        view: &Transfer,
        auth: &Authority,
    ) -> io::Result<Vec<u8>> {
        let mut remaining = view.size;
        let mut last = Instant::now();
        self.direct_files
            .update(view.id, "transferring", Some(0), false);
        // Only the buffered reader can hash the exact bytes it hands to TCP.
        // Never retry a failed native write: a prefix may already be on the wire.
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        if view.protection == Protection::Plaintext && !view.checksum {
            while remaining != 0 {
                let limit = if self.bulk_upload.active() {
                    FRAME
                } else {
                    BLOCK
                };
                let len = remaining.min(limit as u64);
                if limit == FRAME {
                    self.bulk_upload.pace(len as usize).await;
                }
                self.check_direct(c, &view.account)?;
                c.send_file_block(&file, view.size - remaining, len as usize, IDLE, || {
                    auth(&mut || Ok(()))
                })
                .await
                .map_err(io::Error::other)?;
                remaining -= len;
                self.report_block(view, remaining, &mut last);
            }
            let after = tokio::fs::File::from_std(file).metadata().await?;
            check_source(&before, &after)?;
            return Ok(finish(None));
        }

        let (tx, mut rx) = mpsc::channel::<Vec<u8>>(2);
        let checksum = view.checksum;
        let reader = self
            .runtime_work
            .admit()
            .ok_or_else(invalid)?
            .spawn_blocking(move || {
                let mut remaining = before.len();
                let mut hash = checksum.then(|| Context::new(&SHA256));
                while remaining > 0 {
                    let mut block = vec![0; remaining.min(BLOCK as u64) as usize];
                    file.read_exact(&mut block)?;
                    if let Some(h) = &mut hash {
                        h.update(&block)
                    }
                    remaining -= block.len() as u64;
                    tx.blocking_send(block)
                        .map_err(|_| io::ErrorKind::BrokenPipe)?;
                }
                check_source(&before, &file.metadata()?)?;
                Ok(finish(hash))
            });
        while let Some(mut block) = timeout(IDLE, rx.recv()).await? {
            auth(&mut || Ok(()))?;
            self.check_direct(c, &view.account)?;
            match view.protection {
                Protection::Encrypted => {
                    for frame in block.chunks(FRAME) {
                        if self.bulk_upload.active() {
                            self.bulk_upload.pace(frame.len()).await;
                            self.check_direct(c, &view.account)?;
                        }
                        // Authorize after the privacy gate wait, before consuming a nonce.
                        timeout(
                            IDLE,
                            c.send_if(frame, |commit| {
                                auth(&mut || commit().map_err(io::Error::other))?;
                                Ok(())
                            }),
                        )
                        .await?
                        .map_err(io::Error::other)?;
                    }
                }
                Protection::Plaintext => {
                    let limit = if self.bulk_upload.active() {
                        FRAME
                    } else {
                        BLOCK
                    };
                    for part in block.chunks_mut(limit) {
                        if limit == FRAME {
                            self.bulk_upload.pace(part.len()).await;
                            auth(&mut || Ok(()))?;
                            self.check_direct(c, &view.account)?;
                        }
                        timeout(IDLE, c.direct_file_block(part, true)).await??;
                    }
                }
            }
            remaining -= block.len() as u64;
            self.report_block(view, remaining, &mut last);
        }
        reader.await?.into_inner()
    }

    pub(super) async fn download_body(
        &self,
        c: &mut Channel,
        destination: PathBuf,
        view: &Transfer,
        auth: &Authority,
    ) -> io::Result<()> {
        auth(&mut || Ok(()))?;
        let path = destination.clone();
        let temp = self
            .runtime_work
            .admit()
            .ok_or_else(invalid)?
            .spawn_blocking(move || {
                if !path.is_absolute() || path.try_exists()? {
                    return Err(io::ErrorKind::AlreadyExists.into());
                }
                NamedTempFile::new_in(path.parent().ok_or_else(invalid)?)
            })
            .await?
            .into_inner()?;
        auth(&mut || Ok(()))?;
        self.check_direct(c, &view.account)?;
        c.send(view.protection.acceptance())
            .await
            .map_err(io::Error::other)?;
        self.direct_files
            .update(view.id, "transferring", Some(0), false);
        let (tx, mut rx) = mpsc::channel::<Vec<u8>>(2);
        let checksum = view.checksum;
        let writer = self
            .runtime_work
            .admit()
            .ok_or_else(invalid)?
            .spawn_blocking(move || {
                let mut file = temp;
                let mut hash = checksum.then(|| Context::new(&SHA256));
                while let Some(block) = rx.blocking_recv() {
                    if let Some(h) = &mut hash {
                        h.update(&block)
                    }
                    file.write_all(&block)?;
                }
                file.flush()?;
                Ok::<_, io::Error>((file, finish(hash)))
            });
        let mut remaining = view.size;
        let mut last = Instant::now();
        while remaining != 0 {
            let mut block = vec![0; remaining.min(BLOCK as u64) as usize];
            match view.protection {
                Protection::Encrypted => {
                    for part in block.chunks_mut(FRAME) {
                        let frame = timeout(IDLE, c.recv()).await?.map_err(io::Error::other)?;
                        if frame.len() != part.len() {
                            return Err(invalid());
                        }
                        part.copy_from_slice(&frame);
                    }
                }
                Protection::Plaintext => {
                    timeout(IDLE, c.direct_file_block(&mut block, false)).await??
                }
            }
            auth(&mut || Ok(()))?;
            self.check_direct(c, &view.account)?;
            remaining -= block.len() as u64;
            timeout(IDLE, tx.send(block))
                .await?
                .map_err(|_| invalid())?;
            self.report_block(view, remaining, &mut last);
        }
        drop(tx);
        let (temp, digest) = timeout(IDLE, writer).await??.into_inner()?;
        if timeout(IDLE, c.recv()).await?.map_err(io::Error::other)? != digest {
            return Err(invalid());
        }
        let _policy = self.privacy.gate.read().await;
        self.check_direct(c, &view.account)?;
        let mut temp = Some(temp);
        auth(&mut || {
            let mut state = self.direct_files.0.lock().unwrap();
            let e = state
                .entries
                .iter_mut()
                .find(|e| e.view.id == view.id && e.cancel.is_some())
                .ok_or_else(invalid)?;
            temp.take()
                .ok_or_else(invalid)?
                .persist_noclobber(&destination)
                .map_err(|e| e.error)?;
            e.view.phase = "saved";
            e.view.done = view.size;
            Ok(())
        })
    }
}
