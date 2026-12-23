//! Resume only authenticated ciphertext. Recheck the full ordered digest before publication.
use super::*;
use tokio::io::AsyncSeekExt;

const FRAME: u64 = (256 << 10) + 28;
const SEGMENT: u64 = FRAME * 8;
static REPAIR: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

enum SegmentResult {
    Accepted(Option<Duration>),
    Damaged,
    Unreachable,
}

struct BufferedRange {
    offset: u64,
    holder: String,
    bytes: Vec<u8>,
    slower: Option<String>,
}

// Compare only full, concurrent reads. Ignore small scheduling differences
// and require a substantial ratio before sacrificing parallelism.
fn slower_holder<'a>(
    head: (&'a str, Duration),
    tail: (&'a str, Duration),
    tail_len: usize,
) -> Option<&'a str> {
    let (fast, slow) = if head.1 <= tail.1 {
        (head, tail)
    } else {
        (tail, head)
    };
    (tail_len == SEGMENT as usize
        && slow.1 - fast.1 >= Duration::from_millis(250)
        && slow.1 >= fast.1.saturating_mul(3))
    .then_some(slow.0)
}

impl Node {
    async fn fetch_segment(
        &self,
        office: &str,
        object: &Object,
        offset: u64,
        len: u64,
    ) -> Result<Vec<u8>, NodeError> {
        let req = Request::Range(opaque(object, office)?, offset, len);
        let mut channel = self.drive_request("office", office, req).await?;
        if channel.recv().await.map_err(|_| failed())? != len.to_le_bytes() {
            return Err(failed());
        }
        crate::node::content::receive_frames(
            &mut channel,
            usize::try_from(len).map_err(|_| failed())?,
            SEGMENT as usize,
            32768,
            || true,
        )
        .await
        .map_err(|_| failed())
    }

    pub async fn drive_resume(
        &self,
        id: &str,
        revision: i64,
        mut guard: impl FnMut(&mut dyn FnMut() -> Result<(), NodeError>) -> Result<(), NodeError> + Send,
    ) -> Result<(), NodeError> {
        let _permit = REPAIR.try_lock().map_err(|_| NodeError::RequestConflict)?;
        let object = self.drive_object(id, revision)?;
        let len = object.size + object.size.div_ceil(256 << 10) * 28;
        let sources=self.drive_read(|c,owner|{
            let mut stmt=c.prepare("SELECT office FROM drive_replica_v1 WHERE owner=? AND id=? ORDER BY office LIMIT 16")?;
            Ok(stmt.query_map(params![owner,id],|r|r.get::<_,String>(0))?.collect::<Result<Vec<_>,_>>()?)
        })?;
        if sources.is_empty() {
            return Err(failed());
        }
        let root = self.drive_root();
        tokio::fs::create_dir_all(&root).await.map_err(io)?;
        let part = root.join(format!("{}.partial", object.id));
        let path = root.join(object.id.to_string());
        let mut output = None;
        guard(&mut || {
            self.drive_object(id, revision)?;
            if part.symlink_metadata().is_ok_and(|m| !m.is_file()) {
                return Err(failed());
            }
            output = Some(
                std::fs::OpenOptions::new()
                    .read(true)
                    .write(true)
                    .create(true)
                    .truncate(false)
                    .open(&part)
                    .map_err(io)?,
            );
            Ok(())
        })?;
        let mut file = tokio::fs::File::from_std(output.ok_or_else(failed)?);
        let available = file.metadata().await.map_err(io)?.len().min(len);
        let mut verify = Verifier::new(&object);
        let mut offset = 0;
        let mut frame = vec![0; FRAME as usize];
        while offset < available {
            guard(&mut || Ok(()))?;
            let n = FRAME.min(len - offset);
            if available - offset < n {
                break;
            }
            file.read_exact(&mut frame[..n as usize])
                .await
                .map_err(io)?;
            if verify.push(&frame[..n as usize]).is_err() {
                verify.frame.clear();
                break;
            }
            offset += n;
        }
        file.set_len(offset).await.map_err(io)?;
        file.seek(std::io::SeekFrom::Start(offset))
            .await
            .map_err(io)?;
        if crate::storage::space::available_bytes(&root).map_err(io)? < len - offset + (64 << 20) {
            return Err(failed());
        }
        // Each holder gets at most one request per offset. Only advancing
        // through an authenticated segment can replenish the candidate list.
        let mut sources = crate::node::content::Sources::new(sources);
        let mut buffered: Option<BufferedRange> = None;
        let fetch = async |office: &str, start: u64| {
            let started = tokio::time::Instant::now();
            let request = self.fetch_segment(office, &object, start, SEGMENT.min(len - start));
            tokio::time::timeout(Duration::from_secs(30), request)
                .await
                .ok()
                .and_then(Result::ok)
                .map(|bytes| (bytes, started.elapsed()))
        };
        while offset < len {
            guard(&mut || self.drive_object(id, revision).map(|_| ()))?;
            let next = offset + SEGMENT.min(len - offset);
            let ready = buffered
                .take_if(|range| range.offset == offset)
                .filter(|range| sources.prioritize(&range.holder));
            let mut slower = None;
            let office = sources.current().ok_or_else(failed)?;
            // Hold at most one later range, including during head retries.
            // Both futures are scoped to this repair. Commit the head even
            // when the other holder is slow, and cancel both on local error.
            let standby = sources
                .standby()
                .filter(|_| next < len && ready.is_none() && buffered.is_none());
            let head = async {
                let (segment, elapsed) = match ready {
                    Some(range) => {
                        slower = range.slower;
                        (range.bytes, None)
                    }
                    None => match fetch(office, offset).await {
                        Some((bytes, elapsed)) => (bytes, Some(elapsed)),
                        None => return Ok(SegmentResult::Unreachable),
                    },
                };
                guard(&mut || Ok(()))?;
                if !verify.accept_segment(&segment) {
                    return Ok(SegmentResult::Damaged);
                }
                file.write_all(&segment).await.map_err(io)?;
                file.flush().await.map_err(io)?;
                Ok::<_, NodeError>(SegmentResult::Accepted(elapsed))
            };
            let ahead = async {
                Ok(match standby {
                    Some(holder) => Some((holder.clone(), fetch(holder, next).await)),
                    None => None,
                })
            };
            let (result, preview) = tokio::try_join!(head, ahead)?;
            // Apply transport failure before rotating either position.
            match preview {
                Some((holder, Some((bytes, elapsed)))) => {
                    let candidate = match result {
                        SegmentResult::Accepted(Some(time)) => {
                            slower_holder((office, time), (&holder, elapsed), bytes.len())
                                .map(str::to_owned)
                        }
                        _ => None,
                    };
                    buffered = Some(BufferedRange {
                        offset: next,
                        holder,
                        bytes,
                        slower: candidate,
                    });
                }
                Some((_, None)) => sources.retire_standby(),
                None => {}
            }
            match result {
                SegmentResult::Accepted(_) => {
                    offset = next;
                    sources.advanced();
                    // Apply a pair's observation only when its buffered
                    // member has also passed ordered authentication.
                    if let Some(holder) = slower {
                        sources.defer(&holder, 2);
                    }
                }
                SegmentResult::Damaged => sources.reject_segment(),
                SegmentResult::Unreachable => sources.retire(),
            }
        }
        if let Err(err) = verify.finish(&object) {
            file.set_len(0).await.map_err(io)?;
            return Err(err);
        }
        file.sync_all().await.map_err(io)?;
        drop(file);
        guard(&mut || {
            self.drive_object(id, revision)?;
            std::fs::rename(&part, &path).map_err(io)?;
            super::super::super::media_store::sync_parent(&path).map_err(io)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_comparable_reads_with_clear_skew_reduce_parallelism() {
        let slower = |a, b, n| {
            slower_holder(
                ("a", Duration::from_millis(a)),
                ("b", Duration::from_millis(b)),
                n,
            )
        };
        let full = SEGMENT as usize;
        assert_eq!(slower(125, 375, full), Some("b"));
        assert_eq!(slower(375, 125, full), Some("a"));
        assert_eq!(slower(1, 250, full), None);
        assert_eq!(slower(200, 599, full), None);
        assert_eq!(slower(500, 10, full - 1), None);
    }
}
