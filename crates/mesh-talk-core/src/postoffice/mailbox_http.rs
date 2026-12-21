//! Pinned public mailbox HTTPS requests shared by devices and office bridges.
//! There is no worker or retry loop here. Dropping an operation cancels its I/O.
use crate::{
    browser_gateway::https_origin,
    eventlog::Event,
    identity::{
        account::DeviceCertificate,
        device::{DeviceIdentity, PublicIdentity},
    },
};
use bincode::Options;
use mesh_talk_protocol::mailbox::{
    RelayMailbox,
    browser::{
        browser_mail_page_allows, browser_mail_page_max_rows, office_request_text,
        reuse_public_receipt, verify_custody_signature, verify_envelope,
    },
};
use rand_core::{OsRng, RngCore};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{io, time::Duration};

pub const IO_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_CURSOR: i64 = (1 << 53) - 1;
pub const MAX_RESPONSE: usize = 144 * 1024;
#[derive(Deserialize)]
pub struct MailPage {
    pub items: Vec<MailItem>,
    pub more: bool,
}

#[derive(Deserialize)]
pub struct MailItem {
    pub id: String,
    pub cursor: i64,
    pub event: String,
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

pub fn reply_status(status: u16) -> io::Result<()> {
    match status {
        200..=299 => Ok(()),
        403 => Err(io::ErrorKind::PermissionDenied.into()),
        _ => Err(io::ErrorKind::ConnectionRefused.into()),
    }
}

pub fn fixed_hex<const N: usize>(value: &str) -> io::Result<[u8; N]> {
    let mut result = [0; N];
    if value.bytes().any(|byte| byte.is_ascii_uppercase()) {
        return Err(invalid("expected a lowercase office identifier"));
    }
    hex::decode_to_slice(value, &mut result).map_err(|_| invalid("invalid office identifier"))?;
    Ok(result)
}

type Authority<'a> = &'a (dyn Fn() -> io::Result<()> + Sync);

struct Signer<'a> {
    device: &'a DeviceIdentity,
    account: &'a str,
    certificate: Option<&'a DeviceCertificate>,
    authorize: Authority<'a>,
}

pub struct MailboxHttp {
    url: url::Url,
    key: [u8; 32],
    client: reqwest::Client,
}

impl MailboxHttp {
    pub fn new(origin: &str, key: [u8; 32], ca_der: Option<&[u8]>) -> io::Result<Self> {
        let url = https_origin(origin).map_err(|_| invalid("expected bare office HTTPS origin"))?;
        let mut client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .timeout(IO_TIMEOUT);
        if let Some(der) = ca_der {
            client = client
                .tls_certs_only([reqwest::Certificate::from_der(der).map_err(io::Error::other)?]);
        }
        Ok(Self {
            url,
            key,
            client: client.build().map_err(io::Error::other)?,
        })
    }

    pub fn origin(&self) -> &url::Url {
        &self.url
    }

    pub async fn post(&self, action: &'static str, body: &Value) -> io::Result<Value> {
        let target = self
            .url
            .join(&format!("/v1/{action}"))
            .map_err(io::Error::other)?;
        let mut response = self
            .client
            .post(target)
            .header("Content-Type", "application/json")
            .body(body.to_string())
            .send()
            .await
            .map_err(io::Error::other)?;
        reply_status(response.status().as_u16())?;
        let mut data = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(io::Error::other)? {
            if chunk.len() > MAX_RESPONSE - data.len() {
                return Err(invalid("office reply exceeds limit"));
            }
            data.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&data).map_err(|_| invalid("invalid office reply"))
    }

    async fn verify_identity(&self) -> io::Result<()> {
        let mut challenge = [0u8; 32];
        OsRng.fill_bytes(&mut challenge);
        let challenge = hex::encode(challenge);
        let identity = self.post("identity", &json!({"client":challenge})).await?;
        let signature = identity["signature"]
            .as_str()
            .ok_or(invalid("missing office identity proof"))?;
        let text = format!("mesh-talk-public-office-identity-v1\n{challenge}");
        if !DeviceIdentity::verify(&self.key, text.as_bytes(), &fixed_hex(signature)?) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        Ok(())
    }

    pub async fn bridge_proof(
        &self,
        device: &DeviceIdentity,
        account: &str,
        mailbox: &str,
        action: &str,
        payload: &str,
    ) -> io::Result<Value> {
        self.proof(
            Signer {
                device,
                account,
                certificate: None,
                authorize: &|| Ok(()),
            },
            mailbox,
            action,
            payload,
        )
        .await
    }

    async fn proof(
        &self,
        signer: Signer<'_>,
        mailbox: &str,
        action: &str,
        payload: &str,
    ) -> io::Result<Value> {
        let Signer {
            device,
            account,
            certificate,
            authorize,
        } = signer;
        authorize()?;
        let device_key = hex::encode(device.public().ed25519_pub);
        self.verify_identity().await?;
        authorize()?;
        let mut body = json!({"account":account,"device":device_key,"mailbox":mailbox});
        if let Some(cert) = certificate {
            body["certificate"] = json!(hex::encode(cert.signature));
        }
        let challenge = self.post("challenge", &body).await?;
        authorize()?;
        let nonce = challenge["nonce"]
            .as_str()
            .ok_or(invalid("missing office nonce"))?;
        fixed_hex::<32>(nonce)?;
        body["nonce"] = json!(nonce);
        let signed = office_request_text(action, account, &device_key, mailbox, nonce, payload);
        body["signature"] = json!(hex::encode(device.sign(signed.as_bytes())));
        Ok(body)
    }

    pub fn verify_receipt(
        &self,
        account: &str,
        mailbox: &str,
        id: &[u8; 32],
        receipt: &Value,
    ) -> io::Result<i64> {
        let receipt_id = receipt["id"]
            .as_str()
            .ok_or(invalid("missing custody id"))?;
        let cursor = receipt["cursor"]
            .as_i64()
            .ok_or(invalid("invalid custody cursor"))?;
        let expires = receipt["expires"]
            .as_i64()
            .ok_or(invalid("invalid custody expiry"))?;
        let signature = receipt["signature"]
            .as_str()
            .ok_or(invalid("missing custody signature"))?;
        if &fixed_hex::<32>(receipt_id)? != id
            || !verify_custody_signature(
                &self.key,
                &fixed_hex::<64>(signature)?,
                account,
                mailbox,
                receipt_id,
                cursor,
                expires,
            )
        {
            return Err(invalid("invalid upstream custody receipt"));
        }
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(io::Error::other)?
            .as_millis();
        if !reuse_public_receipt(i64::try_from(now).map_err(io::Error::other)?, expires) {
            return Err(invalid("invalid custody expiry"));
        }
        Ok(expires)
    }
}

impl MailPage {
    pub fn decode(value: Value) -> io::Result<Self> {
        let page: Self =
            serde_json::from_value(value).map_err(|_| invalid("invalid upstream page"))?;
        if page.items.len() > browser_mail_page_max_rows() as usize
            || (page.items.is_empty() && page.more)
        {
            return Err(invalid("invalid upstream page bounds"));
        }
        Ok(page)
    }

    pub fn visit(
        self,
        mailbox: &[u8; 32],
        mut cursor: i64,
        mut commit: impl FnMut(&Event, i64, i64) -> io::Result<bool>,
    ) -> io::Result<i64> {
        if !(0..=MAX_CURSOR).contains(&cursor) {
            return Err(invalid("invalid mailbox cursor"));
        }
        let mut bytes = 0;
        for (index, item) in self.items.into_iter().enumerate() {
            if item.cursor <= cursor || item.cursor > MAX_CURSOR || item.event.len() > 131_038 {
                return Err(invalid("invalid upstream mailbox item"));
            }
            let wire = hex::decode(item.event).map_err(|_| invalid("invalid upstream envelope"))?;
            let size = wire.len() as u32;
            if !browser_mail_page_allows(index as u32, bytes, size)
                || wire.get(..32) != Some(fixed_hex::<32>(&item.id)?.as_slice())
                || !verify_envelope(&wire, mailbox)
            {
                return Err(invalid("invalid upstream mailbox envelope"));
            }
            let event: Event = bincode::DefaultOptions::new()
                .with_fixint_encoding()
                .reject_trailing_bytes()
                .deserialize(&wire)
                .map_err(|_| invalid("invalid upstream event"))?;

            if !commit(&event, cursor, item.cursor)? {
                break;
            }
            cursor = item.cursor;
            bytes += size;
        }
        Ok(cursor)
    }
}

/// One certified account device and one pairwise mailbox. The caller owns
/// authorization lifetime and checkpoints, independently of bridge ingress.
pub struct DeviceMailbox<'a> {
    http: &'a MailboxHttp,
    authorize: Authority<'a>,
    device: &'a DeviceIdentity,
    certificate: DeviceCertificate,
    mailbox: RelayMailbox,
    account: String,
    id: String,
}

impl MailboxHttp {
    pub fn device_mailbox<'a>(
        &'a self,
        device: &'a DeviceIdentity,
        certificate: DeviceCertificate,
        peer: &PublicIdentity,
    ) -> io::Result<DeviceMailbox<'a>> {
        if !certificate.verify_for_device(&device.public().ed25519_pub) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let mailbox =
            RelayMailbox::federated(device, peer).map_err(|_| invalid("invalid mailbox peer"))?;
        Ok(DeviceMailbox {
            http: self,
            authorize: &|| Ok(()),
            device,
            account: hex::encode(certificate.account_ed25519_pub),
            id: hex::encode(mailbox.id().as_bytes()),
            certificate,
            mailbox,
        })
    }
}

impl<'a> DeviceMailbox<'a> {
    pub fn authorized_by(mut self, authorize: Authority<'a>) -> Self {
        self.authorize = authorize;
        self
    }
    async fn request(
        &self,
        action: &'static str,
        payload: &str,
        field: &str,
        value: Value,
    ) -> io::Result<Value> {
        let mut body = self
            .http
            .proof(
                Signer {
                    device: self.device,
                    account: &self.account,
                    certificate: Some(&self.certificate),
                    authorize: self.authorize,
                },
                &self.id,
                action,
                payload,
            )
            .await?;
        body[field] = value;
        let reply = self.http.post(action, &body).await?;
        (self.authorize)()?;
        Ok(reply)
    }

    /// Re-wrapping the same signed event produces the same custody identifier.
    /// Return the verified retention deadline, never a recipient acknowledgement.
    pub async fn deposit(&self, event: &Event) -> io::Result<i64> {
        if event.author.ed25519_pub() != &self.device.public().ed25519_pub {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let outer = self
            .mailbox
            .wrap(event)
            .map_err(|_| invalid("invalid device event"))?;
        let wire = bincode::serialize(&outer).map_err(io::Error::other)?;
        let digest = hex::encode(Sha256::digest(&wire));
        let receipt = self
            .request("deposit", &digest, "event", json!(hex::encode(wire)))
            .await?;
        self.http
            .verify_receipt(&self.account, &self.id, outer.id.as_bytes(), &receipt)
    }

    /// Process at most one bounded page. The returned cursor is a candidate.
    /// A consumer must commit all accepted events before checkpointing it.
    pub async fn read(
        &self,
        after: i64,
        mut commit: impl FnMut(Event, i64, i64) -> io::Result<()>,
    ) -> io::Result<(i64, bool)> {
        if !(0..=MAX_CURSOR).contains(&after) {
            return Err(invalid("invalid mailbox cursor"));
        }
        let reply = self
            .request("read", &format!("page-v1:{after}"), "after", json!(after))
            .await?;
        let page = MailPage::decode(reply)?;
        let more = page.more;
        let cursor = page.visit(
            self.mailbox.id().as_bytes(),
            after,
            |outer, previous, next| {
                (self.authorize)()?;
                let inner = self
                    .mailbox
                    .open(outer)
                    .map_err(|_| invalid("invalid device envelope"))?;
                commit(inner, previous, next)?;
                Ok(true)
            },
        )?;
        Ok((cursor, more))
    }
}
