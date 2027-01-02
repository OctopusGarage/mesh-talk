//! Synthetic identities and signed objects. A fixture has one stable post and grant.
use bincode::Options;
use ed25519_dalek::{Signature, Signer, SigningKey};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};

pub type Id = [u8; 32];
pub const FRAME: usize = 32 * 1024;

#[derive(Debug, PartialEq)]
pub enum Error {
    Invalid,
    Denied,
    Stale,
    Full,
    Database,
}
pub type Result<T> = std::result::Result<T, Error>;

impl From<rusqlite::Error> for Error {
    fn from(_: rusqlite::Error) -> Self {
        Self::Database
    }
}

pub fn encode(value: &impl Serialize) -> Vec<u8> {
    bincode::serialize(value).unwrap()
}

pub fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    if bytes.len() > FRAME {
        return Err(Error::Invalid);
    }
    bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(FRAME as u64)
        .reject_trailing_bytes()
        .deserialize(bytes)
        .map_err(|_| Error::Invalid)
}

pub fn digest(bytes: &[u8]) -> Id {
    Sha256::digest(bytes).into()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Device(pub u8, pub u8); // account, device

impl Device {
    // Fixed test keys stand in for a pre-authenticated account/device directory.
    fn key(self) -> SigningKey {
        SigningKey::from_bytes(&digest(&[self.0, self.1]))
    }

    fn sign(self, value: impl Serialize) -> Vec<u8> {
        self.key().sign(&encode(&value)).to_bytes().to_vec()
    }

    fn check(self, value: impl Serialize, sig: &[u8]) -> Result<()> {
        let sig = Signature::from_bytes(sig.try_into().map_err(|_| Error::Invalid)?);
        self.key()
            .verifying_key()
            .verify_strict(&encode(&value), &sig)
            .map_err(|_| Error::Invalid)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Topic(pub Device, pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Scope {
    Post,
    Comments(Id),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    Post(u32),
    Comment {
        grant: Id,
        nonce: u32,
        parent: Option<Id>,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Header {
    pub topic: Topic,
    pub author: Device,
    pub kind: Kind,
    hash: Id,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Data {
    Post {
        body: Vec<u8>,
        permission: Option<Vec<u8>>,
        grant: Vec<u8>,
    },
    Comment(Vec<u8>),
    Control(Vec<u8>),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Object {
    pub header: Header,
    signature: Vec<u8>,
    pub data: Data,
}

impl Object {
    fn signed(topic: Topic, author: Device, kind: Kind, body: &[u8]) -> Self {
        let header = Header {
            topic,
            author,
            kind,
            hash: digest(body),
        };
        let signature = author.sign(("content-v1", &header));
        Self {
            header,
            signature,
            data: Data::Comment(body.to_vec()),
        }
    }

    pub fn post(topic: Topic, revision: u32, body: &[u8], allow: bool) -> Self {
        let mut object = Self::signed(topic, topic.0, Kind::Post(revision), body);
        object.data = Data::Post {
            body: body.to_vec(),
            permission: allow.then(|| topic.0.sign(("redistribute-v1", object.id()))),
            grant: topic.0.sign(("discussion-v1", topic)),
        };
        object
    }

    pub fn comment(
        topic: Topic,
        grant: Id,
        author: Device,
        nonce: u32,
        parent: Option<Id>,
        body: &[u8],
    ) -> Self {
        Self::signed(
            topic,
            author,
            Kind::Comment {
                grant,
                nonce,
                parent,
            },
            body,
        )
    }

    pub fn control(&self, signer: Device) -> Self {
        Self {
            data: Data::Control(signer.sign(("terminal-v1", self.id()))),
            ..self.clone()
        }
    }

    pub fn id(&self) -> Id {
        digest(&self.signature)
    }

    pub fn terminal(&self) -> bool {
        matches!(self.data, Data::Control(_))
    }

    pub fn post_revision(&self) -> Option<u32> {
        match self.header.kind {
            Kind::Post(revision) => Some(revision),
            _ => None,
        }
    }

    pub fn permitted(&self) -> bool {
        !matches!(
            self.data,
            Data::Post {
                permission: None,
                ..
            }
        )
    }

    pub fn verify(&self, topic: Topic, grant_id: Option<Id>, supplier: Device) -> Result<()> {
        let h = &self.header;
        if h.topic != topic {
            return Err(Error::Invalid);
        }
        h.author.check(("content-v1", h), &self.signature)?;
        match h.kind {
            Kind::Post(rev) if rev == 0 || h.author != topic.0 => return Err(Error::Invalid),
            Kind::Comment { grant, parent, .. }
                if Some(grant) != grant_id || parent == Some(self.id()) =>
            {
                return Err(Error::Invalid);
            }
            _ => {}
        }
        match (&h.kind, &self.data) {
            (_, Data::Control(sig)) => h.author.check(("terminal-v1", self.id()), sig),
            (
                Kind::Post(_),
                Data::Post {
                    body,
                    permission,
                    grant,
                },
            ) if body.len() <= 8192 && digest(body) == h.hash => {
                h.author.check(("discussion-v1", topic), grant)?;
                match permission {
                    Some(sig) => h.author.check(("redistribute-v1", self.id()), sig),
                    None if supplier == h.author => Ok(()),
                    None => Err(Error::Denied),
                }
            }
            (Kind::Comment { .. }, Data::Comment(body))
                if body.len() <= 4096 && digest(body) == h.hash =>
            {
                Ok(())
            }
            _ => Err(Error::Invalid),
        }
    }
}
