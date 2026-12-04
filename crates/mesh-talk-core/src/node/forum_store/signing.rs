use super::*;
use sha2::{Digest, Sha256};

use mesh_talk_protocol::forum::MAX_BODY_BYTES;
const MAX_PREVIEW_CHARS: usize = 96;
pub(super) fn validate_body(body: &str) -> Result<()> {
    if body.len() > MAX_BODY_BYTES || body.trim().is_empty() {
        return Err(reject("Post text must contain 1 to 8192 UTF-8 bytes"));
    }
    Ok(())
}
fn preview(body: &str) -> String {
    body.trim().chars().take(MAX_PREVIEW_CHARS).collect()
}
fn signed_bytes(s: &ForumSummary) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(256 + s.preview.len());
    bytes.extend_from_slice(b"mesh-talk-nearby-post-v1\0");
    bytes.extend_from_slice(&s.certificate.account_ed25519_pub);
    bytes.extend_from_slice(&s.certificate.device_ed25519_pub);
    bytes.extend_from_slice(&s.post_id);
    bytes.extend_from_slice(&s.revision.to_be_bytes());
    bytes.extend_from_slice(&s.created_at_ms.to_be_bytes());
    bytes.extend_from_slice(&s.updated_at_ms.to_be_bytes());
    bytes.push(u8::from(s.withdrawn));
    bytes.extend_from_slice(&s.digest);
    bytes.extend_from_slice(s.preview.as_bytes());
    bytes
}

pub(super) fn sign(
    identity: &DeviceIdentity,
    certificate: &DeviceCertificate,
    id: [u8; 16],
    revision: u64,
    created: u64,
    body: Option<&str>,
) -> Result<ForumSummary> {
    if let Some(body) = body {
        validate_body(body)?;
    }
    let mut summary = ForumSummary {
        certificate: certificate.clone(),
        post_id: id,
        revision,
        created_at_ms: created,
        updated_at_ms: now_ms(),
        withdrawn: body.is_none(),
        digest: Sha256::digest(body.unwrap_or_default().as_bytes()).into(),
        preview: body.map(preview).unwrap_or_default(),
        signature: Vec::new(),
    };
    summary.signature = identity.sign(&signed_bytes(&summary)).to_vec();
    Ok(summary)
}

pub(super) fn verify(
    s: &ForumSummary,
    device: &[u8; 32],
    account: &[u8; 32],
    body: Option<&str>,
) -> Result<()> {
    if s.revision == 0
        || s.revision > i64::MAX as u64
        || s.preview.chars().count() > MAX_PREVIEW_CHARS
        || s.certificate.account_ed25519_pub != *account
        || !s.certificate.verify_for_device(device)
    {
        return Err(LogError::BadSignature);
    }
    let signature = s
        .signature
        .as_slice()
        .try_into()
        .map_err(|_| LogError::BadSignature)?;
    if !DeviceIdentity::verify(device, &signed_bytes(s), signature) {
        return Err(LogError::BadSignature);
    }
    if s.withdrawn
        && (!s.preview.is_empty()
            || s.digest != <[u8; 32]>::from(Sha256::digest(b""))
            || body.is_some())
    {
        return Err(LogError::CorruptId);
    }
    if let Some(body) = body {
        validate_body(body)?;
        if s.digest != <[u8; 32]>::from(Sha256::digest(body.as_bytes()))
            || preview(body) != s.preview
        {
            return Err(LogError::CorruptId);
        }
    }
    Ok(())
}
