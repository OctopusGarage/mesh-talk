//! Endpoint-only layout for a mixed attachment snapshot. The range transport
//! treats the snapshot as opaque bytes. Only an authenticated private file card
//! may supply this layout to the restoring endpoint.
use super::{
    FileKey, MAX_TRANSFER_BYTES, generate_file_nonce, open_chunk_indexed, seal_chunk_indexed,
};
use rand_core::{OsRng, RngCore};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{self, Read, Seek, SeekFrom, Write};

const MAX_PARTS: usize = 64;
const MAX_PREFIX: usize = 1024;
const MAX_PADDING: usize = 1024;
const TAG_BYTES: u64 = 16;
const MAX_INNER_PADDING: usize = 31;
const MAX_DUMMY: usize = 64 * 1024;
const MAX_DUMMIES: usize = 3;
pub(crate) const MAX_SNAPSHOT_BYTES: u64 = MAX_TRANSFER_BYTES
    + MAX_PARTS as u64 * (MAX_PADDING as u64 + TAG_BYTES + MAX_INNER_PADDING as u64)
    + (MAX_DUMMIES * MAX_DUMMY) as u64;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Part {
    offset: u64,
    length: u64,
    sealed_prefix: u16,
    inner_padding: u8,
}

/// Offsets address the transfer snapshot. Entries follow original file order.
/// The key and layout must stay inside the endpoint-encrypted offer.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotLayout {
    pub(crate) size: u64,
    pub(crate) checksum: [u8; 32],
    key: [u8; 32],
    nonce: [u8; 8],
    #[serde(deserialize_with = "read_parts")]
    parts: Vec<Part>,
}

fn read_parts<'de, D: serde::Deserializer<'de>>(decoder: D) -> Result<Vec<Part>, D::Error> {
    struct Parts;
    impl<'de> serde::de::Visitor<'de> for Parts {
        type Value = Vec<Part>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("at most 64 snapshot parts")
        }
        fn visit_seq<A: serde::de::SeqAccess<'de>>(
            self,
            mut seq: A,
        ) -> Result<Vec<Part>, A::Error> {
            use serde::de::Error;
            if seq.size_hint().is_some_and(|n| n > MAX_PARTS) {
                return Err(A::Error::custom("too many snapshot parts"));
            }
            let mut parts = Vec::with_capacity(seq.size_hint().unwrap_or(0));
            while let Some(part) = seq.next_element()? {
                if parts.len() == MAX_PARTS {
                    return Err(A::Error::custom("too many snapshot parts"));
                }
                parts.push(part);
            }
            Ok(parts)
        }
    }
    decoder.deserialize_seq(Parts)
}

impl std::fmt::Debug for SnapshotLayout {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SnapshotLayout")
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

fn part_count(size: u64) -> usize {
    size.div_ceil(1024 * 1024)
        .clamp(2, MAX_PARTS as u64)
        .min(size) as usize
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid attachment snapshot layout",
    )
}

fn stored_length(part: &Part) -> io::Result<u64> {
    part.length
        .checked_add(
            u64::from(part.inner_padding) + if part.sealed_prefix > 0 { TAG_BYTES } else { 0 },
        )
        .ok_or_else(invalid)
}

// Keep both hashing and cancellation bounded even when one logical extent
// spans gigabytes. The caller supplies a disposable output until verification.
fn copy_hashed(
    from: &mut impl Read,
    to: &mut impl Write,
    mut length: u64,
    hash: &mut Sha256,
    active: &mut impl FnMut() -> io::Result<()>,
) -> io::Result<()> {
    let mut buf = [0; 32 * 1024];
    while length > 0 {
        active()?;
        let count = length.min(buf.len() as u64) as usize;
        from.read_exact(&mut buf[..count])?;
        hash.update(&buf[..count]);
        to.write_all(&buf[..count])?;
        length -= count as u64;
    }
    Ok(())
}

impl SnapshotLayout {
    /// Write a fresh, seekable staging file and leave it positioned at its end.
    pub fn stage(
        source: &mut impl Read,
        size: u64,
        snapshot: &mut (impl Write + Seek),
        mut active: impl FnMut() -> io::Result<()>,
    ) -> io::Result<Self> {
        if size > MAX_TRANSFER_BYTES || snapshot.seek(SeekFrom::End(0))? != 0 {
            return Err(invalid());
        }
        active()?;
        let key = FileKey::generate();
        let nonce = generate_file_nonce();
        let count = part_count(size);
        let mut parts = Vec::with_capacity(count);
        for i in 0..count {
            let length = size / count as u64 + u64::from((i as u64) < size % count as u64);
            let prefix = if i == 0 || OsRng.next_u32().is_multiple_of(16) {
                1 + OsRng.next_u64() % length.min(MAX_PREFIX as u64)
            } else {
                0
            };
            parts.push(Part {
                offset: 0,
                length,
                sealed_prefix: prefix as u16,
                inner_padding: if prefix > 0 && prefix < length {
                    (1 + OsRng.next_u32() % MAX_INNER_PADDING as u32) as u8
                } else {
                    0
                },
            });
        }
        let mut order: Vec<_> = (0..count).collect();
        for end in (1..count).rev() {
            order.swap(end, (OsRng.next_u64() % (end as u64 + 1)) as usize);
        }
        let dummy_count = (1 + OsRng.next_u32() as usize % MAX_DUMMIES).min(count);
        let mut gaps = vec![0; count];
        let mut pos = 0u64;
        // Select dummy positions independently of both the physical and logical order.
        let mut candidates = order.clone();
        for index in 0..dummy_count {
            let swap = index + OsRng.next_u64() as usize % (count - index);
            candidates.swap(index, swap);
            let cap = (size / 128).clamp(1, MAX_DUMMY as u64) as usize;
            gaps[candidates[index]] = cap / 2 + 1 + OsRng.next_u32() as usize % cap.div_ceil(2);
        }
        for i in order {
            let max_padding = (parts[i].length / 128).clamp(1, MAX_PADDING as u64) as usize;
            gaps[i] += 1 + OsRng.next_u32() as usize % max_padding;
            parts[i].offset = pos + gaps[i] as u64;
            pos = parts[i].offset + stored_length(&parts[i])?;
        }
        let mut padding = [0; MAX_PADDING];
        let mut hash = Sha256::new();
        for (index, part) in parts.iter().enumerate() {
            active()?;
            snapshot.seek(SeekFrom::Start(part.offset - gaps[index] as u64))?;
            let mut gap = gaps[index];
            while gap > 0 {
                let n = gap.min(padding.len());
                OsRng.fill_bytes(&mut padding[..n]);
                snapshot.write_all(&padding[..n])?;
                gap -= n;
            }
            let prefix = usize::from(part.sealed_prefix);
            if prefix > 0 {
                let buf = &mut padding[..prefix];
                source.read_exact(buf)?;
                hash.update(&*buf);
                let sealed = seal_chunk_indexed(&key, &nonce, index as u32, buf)
                    .map_err(io::Error::other)?;
                snapshot.write_all(&sealed)?;
                let fill = &mut padding[..usize::from(part.inner_padding)];
                OsRng.fill_bytes(fill);
                snapshot.write_all(fill)?;
            }
            copy_hashed(
                source,
                snapshot,
                part.length - prefix as u64,
                &mut hash,
                &mut active,
            )?;
        }
        if source.read(&mut padding[..1])? != 0 {
            return Err(invalid());
        }
        snapshot.seek(SeekFrom::Start(pos))?;
        Ok(Self {
            size,
            checksum: hash.finalize().into(),
            key: *key.as_bytes(),
            nonce,
            parts,
        })
    }

    pub(crate) fn validate(&self, wire_size: u64) -> io::Result<()> {
        if self.size > MAX_TRANSFER_BYTES
            || self.parts.len() != part_count(self.size)
            || self
                .parts
                .first()
                .is_some_and(|part| part.sealed_prefix == 0)
        {
            return Err(invalid());
        }
        let mut ranges = Vec::with_capacity(self.parts.len());
        let mut total = 0u64;
        for part in &self.parts {
            let prefix = u64::from(part.sealed_prefix);
            if part.length == 0
                || prefix > part.length
                || prefix > MAX_PREFIX as u64
                || usize::from(part.inner_padding) > MAX_INNER_PADDING
                || (prefix == 0 && part.inner_padding != 0)
            {
                return Err(invalid());
            }
            total = total.checked_add(part.length).ok_or_else(invalid)?;
            let end = part
                .offset
                .checked_add(stored_length(part)?)
                .ok_or_else(invalid)?;
            ranges.push((part.offset, end));
        }
        ranges.sort_unstable();
        let mut previous = 0;
        let mut large_gaps = 0;
        for (start, end) in ranges {
            let gap = start.checked_sub(previous).ok_or_else(invalid)?;
            if gap > MAX_PADDING as u64 {
                large_gaps += 1;
            }
            if gap == 0 || gap > (MAX_PADDING + MAX_DUMMY) as u64 || large_gaps > MAX_DUMMIES {
                return Err(invalid());
            }
            previous = end;
        }
        if previous != wire_size || total != self.size {
            return Err(invalid());
        }
        Ok(())
    }

    /// Restore an already range-verified snapshot into a disposable output.
    /// Only a successful result authorizes publication by the caller.
    pub fn restore(
        &self,
        snapshot: &mut (impl Read + Seek),
        output: &mut impl Write,
        mut active: impl FnMut() -> io::Result<()>,
    ) -> io::Result<()> {
        let wire_size = snapshot.seek(SeekFrom::End(0))?;
        self.validate(wire_size)?;
        let key = FileKey::from_bytes(self.key);
        let mut hash = Sha256::new();
        for (index, part) in self.parts.iter().enumerate() {
            active()?;
            snapshot.seek(SeekFrom::Start(part.offset))?;
            let prefix = usize::from(part.sealed_prefix);
            if prefix > 0 {
                let mut buf = vec![0; prefix + TAG_BYTES as usize];
                snapshot.read_exact(&mut buf)?;
                let plain = open_chunk_indexed(&key, &self.nonce, index as u32, &buf)
                    .map_err(|_| invalid())?;
                hash.update(&plain);
                output.write_all(&plain)?;
                snapshot.seek(SeekFrom::Current(i64::from(part.inner_padding)))?;
            }
            copy_hashed(
                snapshot,
                output,
                part.length - prefix as u64,
                &mut hash,
                &mut active,
            )?;
        }
        if <[u8; 32]>::from(hash.finalize()) != self.checksum {
            return Err(invalid());
        }
        Ok(())
    }
}

/// Private card framing. The leading length delimits the exact public MFM7
/// projection used in custody grants and in the recipient's fetch digest.
const MAGIC: &[u8; 4] = b"MFM8";

#[derive(Serialize, Deserialize)]
struct PrivateCard<'a> {
    name: std::borrow::Cow<'a, str>,
    mime: std::borrow::Cow<'a, str>,
    kind: super::FileKind,
    layout: std::borrow::Cow<'a, SnapshotLayout>,
}

pub(crate) fn encode_card(
    staged: &super::FileManifestV3,
    layout: &SnapshotLayout,
    author: &[u8; 32],
) -> Vec<u8> {
    use bincode::Options;
    let mut public = staged.clone();
    public.kind = super::FileKind::File;
    public.image_dimensions = None;
    public.v2.name.clear();
    public.v2.mime = "application/octet-stream".into();
    public.v2.file_key = [0; 32];
    public.v2.file_nonce = [0; 8];
    let public = super::FileManifestV6 {
        inner: super::FileManifestV4 { v3: public }.encode(),
        mode: super::TransferMode::PlainTcp,
    }
    .encode_verified_ranges(author);
    let mut bytes = MAGIC.to_vec();
    bytes.extend_from_slice(&(public.len() as u32).to_le_bytes());
    bytes.extend_from_slice(&public);
    bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .serialize_into(
            &mut bytes,
            &PrivateCard {
                name: (&staged.v2.name[..]).into(),
                mime: (&staged.v2.mime[..]).into(),
                kind: staged.kind,
                layout: std::borrow::Cow::Borrowed(layout),
            },
        )
        .expect("private layout frame serialization");
    bytes
}

fn split_card(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    if bytes.len() > crate::transport::MAX_PLAINTEXT {
        return None;
    }
    let (length, rest) = bytes.strip_prefix(MAGIC)?.split_first_chunk::<4>()?;
    let (public, private) = rest.split_at_checked(u32::from_le_bytes(*length) as usize)?;
    public.starts_with(b"MFM7").then_some((public, private))
}

pub(crate) fn decode_card(bytes: &[u8]) -> Option<super::AnyManifest> {
    use bincode::Options;
    let (public, private) = split_card(bytes)?;
    let mut manifest = super::decode_manifest(public)?;
    let card: PrivateCard = bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(private.len() as u64)
        .reject_trailing_bytes()
        .deserialize(private)
        .ok()?;
    if card.kind != super::FileKind::File {
        return None;
    }
    card.layout.validate(manifest.size()).ok()?;
    let super::AnyManifest::V6 { inner, layout, .. } = &mut manifest else {
        return None;
    };
    let super::AnyManifest::V4(m) = inner.as_mut() else {
        return None;
    };
    if !m.v3.v2.name.is_empty()
        || m.v3.v2.mime != "application/octet-stream"
        || m.v3.kind != super::FileKind::File
        || m.v3.v2.file_key != [0; 32]
        || m.v3.v2.file_nonce != [0; 8]
    {
        return None;
    }
    m.v3.v2.name = card.name.into_owned();
    m.v3.v2.mime = card.mime.into_owned();
    m.v3.kind = card.kind;
    *layout = Some(Box::new(card.layout.into_owned()));
    Some(manifest)
}

pub(crate) fn custody_manifest(bytes: &[u8]) -> Option<std::borrow::Cow<'_, [u8]>> {
    let (expiry, body) = crate::expiry::split(bytes)?;
    if !body.starts_with(MAGIC) {
        return Some(bytes.into());
    }
    // Only project a card whose public fields passed the endpoint privacy checks.
    decode_card(body)?;
    let (public, _) = split_card(body)?;
    Some(crate::expiry::wrap(public, expiry).into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn private_card_and_relay_grant_bind_the_same_ranges_without_exposing_restore_data() {
        use crate::file::{FileKind, FileManifestV2, FileManifestV3};
        let data = b"small original file";
        let mut wire = Cursor::new(Vec::new());
        let layout =
            SnapshotLayout::stage(&mut &data[..], data.len() as u64, &mut wire, || Ok(())).unwrap();
        let staged = FileManifestV3 {
            kind: FileKind::File,
            image_dimensions: None,
            v2: FileManifestV2 {
                name: "private-filename.xyz".into(),
                mime: "application/x-private".into(),
                size: wire.get_ref().len() as u64,
                checksum: Sha256::digest(wire.get_ref()).into(),
                file_key: [42; 32],
                file_nonce: [43; 8],
                file_conv: crate::eventlog::ConversationId::new([44; 32]),
                chunk_size: crate::file::CHUNK_SIZE as u32,
                chunk_count: 1,
                chunk_hashes: Vec::new(),
            },
        };
        let encoded = encode_card(&staged, &layout, &[7; 32]);
        let card = crate::expiry::wrap(&encoded, Some(123456));
        let private = crate::node::files::validated_manifest(&card).unwrap();
        let bytes = custody_manifest(&card).unwrap();
        let public = crate::node::files::validated_manifest(&bytes).unwrap();
        assert_eq!(private.original_size(), data.len() as u64);
        assert_eq!(
            private.original_checksum(),
            crate::file::file_checksum(data)
        );
        assert_eq!(private.size(), public.size());
        assert_eq!(private.checksum(), public.checksum());
        assert_eq!(private.range_author(), public.range_author());
        assert_eq!(crate::expiry::deadline(&bytes), Some(123456));
        assert!(public.name().is_empty());
        assert!(public.snapshot_layout().is_none());
        assert!(!bytes.windows(layout.key.len()).any(|w| w == layout.key));
        let mut recovered = Vec::new();
        private
            .snapshot_layout()
            .unwrap()
            .restore(&mut wire, &mut recovered, || Ok(()))
            .unwrap();
        assert_eq!(recovered, data);
        assert_eq!(custody_manifest(&bytes).unwrap(), bytes);
        let (public_bytes, private_bytes) = split_card(&encoded).unwrap();
        let mut bad_public = public_bytes.to_vec();
        let start = bad_public
            .windows(b"application/octet-stream".len())
            .position(|s| s == b"application/octet-stream")
            .unwrap();
        bad_public[start] = b'X';
        let mut malformed = encoded.clone();
        malformed[8..8 + bad_public.len()].copy_from_slice(&bad_public);
        assert!(decode_card(&malformed).is_none());
        assert!(custody_manifest(&crate::expiry::wrap(&malformed, Some(123456))).is_none());
        let mut trailing = encoded.clone();
        trailing.push(0);
        assert!(custody_manifest(&trailing).is_none());
        assert!(custody_manifest(&encoded[..encoded.len() - private_bytes.len()]).is_none());
        for end in [4, 7, 9, encoded.len() - 1] {
            assert!(crate::file::decode_manifest(&encoded[..end]).is_none());
        }
    }

    #[test]
    fn rejects_changed_source_and_interrupted_restore() {
        let mut snapshot = Cursor::new(Vec::new());
        assert!(SnapshotLayout::stage(&mut &b"abc"[..], 2, &mut snapshot, || Ok(())).is_err());
        let mut snapshot = Cursor::new(Vec::new());
        assert!(SnapshotLayout::stage(&mut &b"a"[..], 2, &mut snapshot, || Ok(())).is_err());
        let mut snapshot = Cursor::new(Vec::new());
        let layout = SnapshotLayout::stage(&mut &b"abc"[..], 3, &mut snapshot, || Ok(())).unwrap();
        let mut output = Vec::new();
        let error = layout
            .restore(&mut snapshot, &mut output, || {
                Err(io::ErrorKind::Interrupted.into())
            })
            .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Interrupted);
        assert!(output.is_empty());
        let mut overlap = layout.clone();
        overlap.parts[1].offset = overlap.parts[0].offset;
        assert!(
            overlap
                .restore(&mut snapshot, &mut output, || Ok(()))
                .is_err()
        );
        assert!(output.is_empty());
    }

    #[test]
    fn rejects_oversized_inputs_before_writing_and_caps_the_part_table() {
        let mut output = Cursor::new(Vec::new());
        assert!(
            SnapshotLayout::stage(&mut &[][..], MAX_TRANSFER_BYTES + 1, &mut output, || Ok(()))
                .is_err()
        );
        assert!(output.get_ref().is_empty());
        let mut existing = Cursor::new(vec![42]);
        assert!(SnapshotLayout::stage(&mut &[][..], 0, &mut existing, || Ok(())).is_err());
        assert_eq!(existing.into_inner(), [42]);

        let mut layout = SnapshotLayout::stage(&mut &b"x"[..], 1, &mut output, || Ok(())).unwrap();
        layout.parts.resize(MAX_PARTS, layout.parts[0].clone());
        let encoded = bincode::serialize(&layout).unwrap();
        assert_eq!(
            bincode::deserialize::<SnapshotLayout>(&encoded).unwrap(),
            layout
        );
        layout.parts.push(layout.parts[0].clone());
        assert!(
            bincode::deserialize::<SnapshotLayout>(&bincode::serialize(&layout).unwrap()).is_err()
        );
    }

    #[test]
    fn rejects_invalid_geometry_and_modified_unsealed_content() {
        let data = vec![0x4d; 8192];
        let mut wire = Cursor::new(Vec::new());
        let layout = SnapshotLayout::stage(
            &mut data.as_slice(),
            data.len() as u64,
            &mut wire,
            || Ok(()),
        )
        .unwrap();
        let wire_size = wire.get_ref().len() as u64;
        assert!(layout.validate(wire_size + 1).is_err());
        for change in [
            |part: &mut Part| part.offset = 0,
            |part: &mut Part| part.sealed_prefix = 0,
            |part: &mut Part| part.sealed_prefix = MAX_PREFIX as u16 + 1,
            |part: &mut Part| part.inner_padding = MAX_INNER_PADDING as u8 + 1,
            |part: &mut Part| part.length = 0,
        ] {
            let mut invalid = layout.clone();
            change(&mut invalid.parts[0]);
            assert!(invalid.validate(wire_size).is_err());
        }
        let first = &layout.parts[0];
        let last_byte = first.offset + stored_length(first).unwrap() - 1;
        wire.get_mut()[last_byte as usize] ^= 1;
        assert_eq!(
            layout
                .restore(&mut wire, &mut Vec::new(), || Ok(()))
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[test]
    fn mixed_snapshot_round_trip_and_rejection() {
        for size in [0, 1, 63, 64, 65, 49152, 1048577] {
            let data: Vec<_> = (0..size).map(|n| (n % 251) as u8).collect();
            let mut wire = Cursor::new(Vec::new());
            let layout =
                SnapshotLayout::stage(&mut data.as_slice(), size as u64, &mut wire, || Ok(()))
                    .unwrap();
            let mut output = Vec::new();
            layout.restore(&mut wire, &mut output, || Ok(())).unwrap();
            assert_eq!(output, data);
            if size > 0 {
                let mut invalid_layout = layout.clone();
                invalid_layout.parts[0].offset = u64::MAX;
                assert!(
                    invalid_layout
                        .restore(&mut wire, &mut Vec::new(), || Ok(()))
                        .is_err()
                );
                wire.get_mut()[layout.parts[0].offset as usize] ^= 1;
                assert!(
                    layout
                        .restore(&mut wire, &mut Vec::new(), || Ok(()))
                        .is_err()
                );
            }
        }
    }
}
