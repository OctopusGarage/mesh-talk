//! Historical routing hints only. Every use requires separate verified proofs and
//! full Ed25519/X25519 transport pinning; an IP address proves no identity.
use crate::identity::device::PublicIdentity;
use crate::storage::encryption::{
    EncryptionKey, NONCE_SIZE, SALT_SIZE, decrypt_data, encrypt_data, generate_salt,
};
use bincode::Options;
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    net::IpAddr,
    path::{Path, PathBuf},
};
const MAGIC: &[u8; 6] = b"MTRTE1";
const MAX_BYTES: u64 = 1_048_576;
const HEADER: usize = MAGIC.len() + SALT_SIZE + NONCE_SIZE;
fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid routing cache")
}
fn bad<T>(_: T) -> io::Error {
    invalid()
}
fn codec() -> impl Options {
    bincode::DefaultOptions::new()
        .with_fixint_encoding()
        .with_limit(MAX_BYTES)
        .reject_trailing_bytes()
}
fn check(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() => Ok(true),
        Ok(_) => Err(invalid()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}
#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(not(test), derive(Clone))]
struct Route {
    public: PublicIdentity,
    ips: Vec<IpAddr>,
}
#[cfg(test)]
thread_local! {
    static ROUTE_CLONES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}
#[cfg(test)]
impl Clone for Route {
    fn clone(&self) -> Self {
        ROUTE_CLONES.with(|count| count.set(count.get() + 1));
        Self {
            public: self.public.clone(),
            ips: self.ips.clone(),
        }
    }
}
#[derive(Serialize, Deserialize)]
struct LegacyRoute {
    public: PublicIdentity,
    ip: IpAddr,
}
#[derive(Serialize, Deserialize)]
struct Snapshot {
    version: u32,
    routes: Vec<Route>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
struct ProbeFailure {
    port: u16,
    epoch: (u64, u64),
    repeated: bool,
}

/// A verified refresh of an existing proof keeps both keys, role and
/// certificate. Only control scheduling can ignore a display-only change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RouteChange {
    NewRoute,
    Port,
    Display,
}

/// A process-local suffix of committed device changes. An observer missing
/// any part of the suffix must fall back to a full observation. The entries
/// identify scheduling candidates only and never authorize a connection.
#[derive(Default)]
pub(super) struct RouteChanges {
    revision: u64,
    devices: std::collections::VecDeque<(PublicIdentity, RouteChange)>,
}

impl RouteChanges {
    const LIMIT: usize = 32;

    pub(super) fn revision(&self) -> u64 {
        self.revision
    }

    pub(super) fn record(&mut self, public: &PublicIdentity, change: RouteChange) {
        self.revision = self.revision.wrapping_add(1);
        if self.devices.len() == Self::LIMIT {
            self.devices.pop_front();
        }
        self.devices.push_back((public.clone(), change));
    }

    pub(super) fn invalidate(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.devices.clear();
    }

    pub(super) fn since(&self, revision: u64) -> Option<impl Iterator<Item = &PublicIdentity>> {
        Some(self.changes_since(revision)?.map(|(device, _)| device))
    }

    pub(super) fn changes_since(
        &self,
        revision: u64,
    ) -> Option<impl Iterator<Item = &(PublicIdentity, RouteChange)>> {
        let count = usize::try_from(self.revision.checked_sub(revision)?).ok()?;
        let start = self.devices.len().checked_sub(count)?;
        Some(self.devices.range(start..))
    }
}

pub(crate) struct RouteCache {
    // At most one entry per retained IP. Never write a snapshot for a strike.
    failures: std::collections::HashMap<([u8; 32], IpAddr), ProbeFailure>,
    prune_due: bool,
    path: PathBuf,
    salt: [u8; SALT_SIZE],
    key: EncryptionKey,
    routes: Vec<Route>,
    scheduling_digest: std::sync::OnceLock<[u8; 32]>,
    changes: RouteChanges,
    first_route: Option<std::sync::Arc<tokio::sync::Notify>>,
}
impl RouteCache {
    pub(crate) fn open(path: &Path, password: &str) -> io::Result<Self> {
        if !check(path)? {
            let salt = generate_salt();
            let cache = Self {
                path: path.into(),
                salt,
                key: EncryptionKey::from_password(password, &salt).map_err(bad)?,
                routes: Vec::new(),
                failures: Default::default(),
                prune_due: false,
                scheduling_digest: Default::default(),
                changes: Default::default(),
                first_route: None,
            };
            cache.save(&[])?;
            return Ok(cache);
        }
        let file = File::open(path)?;
        if !file.metadata()?.is_file() {
            return Err(invalid());
        }
        let mut bytes = Vec::new();
        file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
        if bytes.len() < HEADER + 16
            || bytes.len() as u64 > MAX_BYTES
            || &bytes[..MAGIC.len()] != MAGIC
        {
            return Err(invalid());
        }
        let salt = bytes[MAGIC.len()..MAGIC.len() + SALT_SIZE]
            .try_into()
            .map_err(bad)?;
        let nonce = bytes[MAGIC.len() + SALT_SIZE..HEADER]
            .try_into()
            .map_err(bad)?;
        let key = EncryptionKey::from_password(password, &salt).map_err(bad)?;
        let plaintext = decrypt_data(&bytes[HEADER..], &nonce, &key).map_err(bad)?;
        let version = plaintext
            .get(..4)
            .and_then(|bytes| bytes.try_into().ok())
            .map(u32::from_le_bytes)
            .ok_or_else(invalid)?;
        let snapshot: Snapshot = match version {
            1 => {
                let (version, old): (u32, Vec<LegacyRoute>) =
                    codec().deserialize(&plaintext).map_err(bad)?;
                Snapshot {
                    version,
                    routes: old
                        .into_iter()
                        .map(|route| Route {
                            public: route.public,
                            ips: vec![route.ip],
                        })
                        .collect(),
                }
            }
            2 => codec().deserialize(&plaintext).map_err(bad)?,
            _ => return Err(invalid()),
        };
        if snapshot.version != version
            || snapshot.routes.len() > 1024
            || snapshot
                .routes
                .windows(2)
                .any(|w| w[0].public.user_id() >= w[1].public.user_id())
            || snapshot.routes.iter().any(|route| {
                route.ips.is_empty()
                    || route.ips.len() > 8
                    || route
                        .ips
                        .iter()
                        .enumerate()
                        .any(|(i, ip)| route.ips[..i].contains(ip))
            })
        {
            return Err(invalid());
        }
        Ok(Self {
            path: path.into(),
            salt,
            key,
            routes: snapshot.routes,
            failures: Default::default(),
            prune_due: false,
            scheduling_digest: Default::default(),
            changes: Default::default(),
            first_route: None,
        })
    }
    pub(super) fn changes(&self) -> &RouteChanges {
        &self.changes
    }
    pub(crate) fn is_empty(&self) -> bool {
        self.routes.is_empty()
    }

    pub(crate) fn observe_first_route(
        &mut self,
        notification: std::sync::Arc<tokio::sync::Notify>,
    ) {
        self.first_route = Some(notification);
    }

    pub(crate) fn record(&mut self, public: &PublicIdentity, ip: IpAddr) -> io::Result<()> {
        let id = public.user_id();
        let position = self
            .routes
            .binary_search_by(|r| r.public.user_id().cmp(&id));
        match position {
            Ok(i) => {
                if self.routes[i].public != *public {
                    return Err(invalid());
                }
                if self.routes[i].ips.contains(&ip) {
                    self.clear_failure(public, ip);
                    return Ok(());
                }
            }
            Err(_) if self.routes.len() == 1024 => return Err(invalid()),
            Err(_) => {}
        }
        let mut evicted = None;
        let mut next = self.routes.clone();
        match position {
            Ok(i) => {
                next[i].ips.push(ip);
                if next[i].ips.len() > 8 {
                    evicted = Some(next[i].ips.remove(0));
                }
            }
            Err(i) => next.insert(
                i,
                Route {
                    public: public.clone(),
                    ips: vec![ip],
                },
            ),
        }
        self.save(&next)?;
        if let Some(ip) = evicted {
            self.clear_failure(public, ip);
        }
        self.routes = next;
        self.scheduling_digest.take();
        self.changes.record(public, RouteChange::NewRoute);
        if let Some(waker) = &self.first_route {
            waker.notify_one();
        }
        Ok(())
    }
    pub(super) fn has_failure(&self, public: &PublicIdentity, ip: IpAddr) -> bool {
        self.failures.contains_key(&(public.ed25519_pub, ip))
    }

    pub(super) fn clear_failure(&mut self, public: &PublicIdentity, ip: IpAddr) {
        self.failures.remove(&(public.ed25519_pub, ip));
    }

    pub(super) fn failed_probe(
        &mut self,
        public: &PublicIdentity,
        ip: IpAddr,
        port: u16,
        epoch: (u64, u64),
    ) {
        if !self.contains(public, ip) {
            return;
        }
        let key = (public.ed25519_pub, ip);
        let repeated = self
            .failures
            .get(&key)
            .is_some_and(|old| old.port == port && old.epoch == epoch);
        self.failures.insert(
            key,
            ProbeFailure {
                port,
                epoch,
                repeated,
            },
        );
        self.prune_due |= repeated;
    }

    pub(super) fn prune_due(&self) -> bool {
        self.prune_due
    }

    pub(super) fn prune_failed(
        &mut self,
        epoch: (u64, u64),
        policy: impl Fn(&PublicIdentity) -> Option<(u16, bool)>,
    ) -> io::Result<bool> {
        if !self.prune_due {
            return Ok(false);
        }
        self.prune_due = false;
        let mut removed = std::collections::HashSet::new();
        for route in &self.routes {
            let key = route.public.ed25519_pub;
            if !route
                .ips
                .iter()
                .any(|ip| self.failures.get(&(key, *ip)).is_some_and(|f| f.repeated))
            {
                continue;
            }
            let Some((port, protect_last)) = policy(&route.public) else {
                continue;
            };
            let expired = ProbeFailure {
                port,
                epoch,
                repeated: true,
            };
            let mut remaining = route.ips.len();
            for ip in &route.ips {
                if (protect_last && remaining == 1)
                    || self.failures.get(&(key, *ip)) != Some(&expired)
                {
                    continue;
                }
                remaining -= 1;
                removed.insert((key, *ip));
            }
        }
        if !removed.is_empty() {
            let mut next = self.routes.clone();
            for route in &mut next {
                route
                    .ips
                    .retain(|ip| !removed.contains(&(route.public.ed25519_pub, *ip)));
            }
            next.retain(|route| !route.ips.is_empty());
            self.save(&next)?;
            self.routes = next;
            self.scheduling_digest.take();
            // One prune can retire the last address of many devices.
            self.changes.invalidate();
            for key in &removed {
                self.failures.remove(key);
            }
        }
        Ok(!removed.is_empty())
    }

    /// Scheduling evidence for the endpoint set. Only a committed route change
    /// invalidates it. Connection and eligibility checks still use live inputs.
    pub(super) fn scheduling_digest(&self) -> [u8; 32] {
        use sha2::{Digest, Sha256};
        *self.scheduling_digest.get_or_init(|| {
            if self.is_empty() {
                return [0; 32];
            }
            let mut routes = self.routes();
            routes
                .sort_unstable_by_key(|(public, ip)| (public.ed25519_pub, public.x25519_pub, *ip));
            let mut digest = Sha256::new();
            bincode::serialize_into(&mut digest, &routes).expect("routing endpoints serialize");
            digest.finalize().into()
        })
    }
    pub(crate) fn routes(&self) -> Vec<(PublicIdentity, IpAddr)> {
        self.routes_for(None).collect()
    }
    pub(super) fn routes_for(
        &self,
        user_id: Option<&str>,
    ) -> impl Iterator<Item = (PublicIdentity, IpAddr)> + '_ {
        self.device_routes_for(user_id)
            .flat_map(|(public, ips)| ips.iter().map(move |ip| (public.clone(), *ip)))
    }

    /// Each device has one exact public binding and an ordered set of 1–8 IPs.
    pub(super) fn device_routes_for(
        &self,
        user_id: Option<&str>,
    ) -> impl Iterator<Item = (&PublicIdentity, &[IpAddr])> + '_ {
        let routes = match user_id {
            None => self.routes.as_slice(),
            Some(id) => self
                .routes
                .binary_search_by(|route| route.public.user_id().as_str().cmp(id))
                .map(|index| &self.routes[index..=index])
                .unwrap_or_default(),
        };
        routes
            .iter()
            .map(|route| (&route.public, route.ips.as_slice()))
    }
    pub(crate) fn contains(&self, public: &PublicIdentity, ip: IpAddr) -> bool {
        let id = public.user_id();
        self.routes
            .binary_search_by(|route| route.public.user_id().cmp(&id))
            .ok()
            .is_some_and(|index| {
                self.routes[index].public == *public && self.routes[index].ips.contains(&ip)
            })
    }
    fn save(&self, routes: &[Route]) -> io::Result<()> {
        let plaintext = codec().serialize(&(2u32, routes)).map_err(bad)?;
        let (ciphertext, nonce) = encrypt_data(&plaintext, &self.key).map_err(bad)?;
        if HEADER + ciphertext.len() > MAX_BYTES as usize {
            return Err(invalid());
        }
        let mut bytes = MAGIC.to_vec();
        bytes.extend(self.salt);
        bytes.extend(nonce);
        bytes.extend(ciphertext);
        replace(&self.path, &bytes)
    }
}

fn replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
    check(path)?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        temporary
            .as_file()
            .set_permissions(fs::Permissions::from_mode(0o600))?;
    }
    temporary.write_all(bytes)?;
    temporary.as_file().sync_all()?;
    check(path)?;
    temporary.persist(path).map_err(|e| e.error)?;
    if let Ok(directory) = File::open(parent) {
        let _ = directory.sync_all();
    }
    Ok(())
}
pub(in crate::node) async fn stable_listener(
    directory: &Path,
) -> io::Result<tokio::net::TcpListener> {
    let path = directory.join("listen-port");
    let preferred = if check(&path)? {
        let mut bytes = Vec::new();
        File::open(&path)?.take(3).read_to_end(&mut bytes)?;
        let bytes: [u8; 2] = bytes.try_into().map_err(bad)?;
        let port = u16::from_be_bytes(bytes);
        if port == 0 {
            return Err(invalid());
        }
        port
    } else {
        0
    };
    let listener = match crate::transport::net::bind_dual_stack_listener(preferred).await {
        Ok(listener) => listener,
        Err(_) if preferred != 0 => {
            log::warn!("Preferred node listen port unavailable; selecting another port");
            crate::transport::net::bind_dual_stack_listener(0).await?
        }
        Err(e) => return Err(e),
    };
    replace(&path, &listener.local_addr()?.port().to_be_bytes())?;
    Ok(listener)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::device::DeviceIdentity;

    #[test]
    fn route_changes_preserve_independent_cursors_and_report_gaps() {
        let mut changes = RouteChanges::default();
        let public = DeviceIdentity::generate().public();
        for _ in 0..RouteChanges::LIMIT {
            changes.record(&public, RouteChange::NewRoute);
        }
        let recent = changes.revision();
        assert_eq!(changes.since(0).unwrap().count(), RouteChanges::LIMIT);
        changes.record(&public, RouteChange::NewRoute);
        assert!(changes.since(0).is_none());
        assert_eq!(changes.since(recent).unwrap().next(), Some(&public));
        changes.invalidate();
        let shared = changes.revision();
        changes.record(&public, RouteChange::NewRoute);
        assert!(changes.since(recent).is_none());
        assert_eq!(changes.since(shared).unwrap().count(), 1);
        assert_eq!(changes.since(changes.revision()).unwrap().count(), 0);
    }

    #[test]
    fn full_directory_noops_and_rejections_do_not_clone_routes() {
        let root = tempfile::tempdir().unwrap();
        let mut cache = RouteCache::open(&root.path().join("routes"), "pw").unwrap();
        let ip = "127.0.0.1".parse().unwrap();
        // Populate the bounded owner directly: no 1024 encrypted writes in setup.
        cache.routes = (0u32..1024)
            .map(|i| {
                let mut ed25519_pub = [0; 32];
                ed25519_pub[..4].copy_from_slice(&i.to_le_bytes());
                Route {
                    public: PublicIdentity {
                        ed25519_pub,
                        x25519_pub: [1; 32],
                    },
                    ips: vec![ip],
                }
            })
            .collect();
        cache.routes.sort_by_key(|route| route.public.user_id());
        let public = cache.routes[500].public.clone();
        ROUTE_CLONES.with(|count| count.set(0));
        cache.record(&public, ip).unwrap();
        let mut wrong_x = public.clone();
        wrong_x.x25519_pub[0] ^= 1;
        assert!(cache.record(&wrong_x, ip).is_err());
        assert!(
            cache
                .record(&DeviceIdentity::generate().public(), ip)
                .is_err()
        );
        assert_eq!(ROUTE_CLONES.with(|count| count.get()), 0);
        let original = cache.scheduling_digest();
        cache.record(&public, ip).unwrap();
        assert_eq!(cache.scheduling_digest.get(), Some(&original));
        let next_ip = "127.0.0.2".parse().unwrap();
        cache.record(&public, next_ip).unwrap();
        assert_eq!(ROUTE_CLONES.with(|count| count.get()), 1024);
        assert!(cache.scheduling_digest.get().is_none());
        let changed = cache.scheduling_digest();
        assert_ne!(changed, original);
        let reopened = RouteCache::open(&root.path().join("routes"), "pw").unwrap();
        assert_eq!(reopened.scheduling_digest(), changed);
        assert_eq!(reopened.routes.len(), 1024);
        assert!(reopened.contains(&public, next_ip));
        assert!(reopened.contains(&public, ip));
    }

    #[test]
    fn repeated_probe_failures_prune_only_unchanged_ips_and_allow_rediscovery() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("routes");
        let public = DeviceIdentity::generate().public();
        let mut cache = RouteCache::open(&path, "pw").unwrap();
        let epoch = (1, 2);
        let ip = IpAddr::from([127, 0, 0, 1]);
        let other = IpAddr::from([127, 0, 0, 2]);
        let policy = |_: &PublicIdentity| Some((42, false));
        cache.record(&public, ip).unwrap();
        cache.record(&public, other).unwrap();
        for (port, generation) in [(42, (0, 2)), (42, (1, 1)), (41, epoch), (42, epoch)] {
            cache.failed_probe(&public, ip, port, generation);
            assert!(!cache.prune_due());
        }
        cache.failed_probe(&public, ip, 42, epoch);
        cache.record(&public, ip).unwrap();
        assert!(!cache.prune_failed(epoch, policy).unwrap());
        let before = cache.scheduling_digest();
        for addr in [ip, other] {
            for _ in 0..2 {
                cache.failed_probe(&public, addr, 42, epoch);
            }
        }
        assert!(cache.prune_failed(epoch, |_| Some((42, true))).unwrap());
        assert_ne!(before, cache.scheduling_digest());
        assert_eq!(cache.routes(), vec![(public.clone(), other)]);
        cache.failed_probe(&public, other, 42, epoch);
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        assert!(cache.prune_failed(epoch, policy).is_err());
        assert!(cache.contains(&public, other));
        fs::remove_dir(&path).unwrap();
        cache.failed_probe(&public, other, 42, epoch);
        assert!(cache.prune_failed(epoch, policy).unwrap());
        let mut reopened = RouteCache::open(&path, "pw").unwrap();
        assert!(reopened.is_empty());
        reopened.record(&public, ip).unwrap();
        assert!(reopened.contains(&public, ip));
    }

    #[test]
    fn mutations_retain_last_eight_and_failed_save_retries_and_reopens() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("routes");
        let public = DeviceIdentity::generate().public();
        let mut cache = RouteCache::open(&path, "pw").unwrap();
        for i in 1..=9 {
            cache.record(&public, IpAddr::from([127, 0, 0, i])).unwrap();
        }
        let expected: Vec<_> = (2..=9)
            .map(|i| (public.clone(), IpAddr::from([127, 0, 0, i])))
            .collect();
        assert_eq!(cache.routes(), expected);
        let original = cache.scheduling_digest();
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        let next = IpAddr::from([127, 0, 0, 10]);
        assert!(cache.record(&public, next).is_err());
        assert_eq!(cache.scheduling_digest.get(), Some(&original));
        assert_eq!(cache.routes(), expected);
        fs::remove_dir(&path).unwrap();
        cache.record(&public, next).unwrap();
        assert_eq!(
            RouteCache::open(&path, "pw").unwrap().routes(),
            cache.routes()
        );
        assert!(!cache.contains(&public, IpAddr::from([127, 0, 0, 2])));
        assert!(cache.contains(&public, next));
    }

    #[test]
    fn retains_multiple_ips_for_one_identity_and_migrates_v1() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("routes");
        let public = DeviceIdentity::generate().public();
        let lan: IpAddr = "192.168.1.20".parse().unwrap();
        let vpn: IpAddr = "100.101.102.20".parse().unwrap();
        let salt = generate_salt();
        let key = EncryptionKey::from_password("pw", &salt).unwrap();
        let legacy = codec()
            .serialize(&(1u32, vec![(public.clone(), lan)]))
            .unwrap();
        let (ciphertext, nonce) = encrypt_data(&legacy, &key).unwrap();
        let mut bytes = MAGIC.to_vec();
        bytes.extend(salt);
        bytes.extend(nonce);
        bytes.extend(ciphertext);
        std::fs::write(&path, bytes).unwrap();

        let mut cache = RouteCache::open(&path, "pw").unwrap();
        cache.record(&public, vpn).unwrap();
        assert_eq!(
            cache.routes(),
            vec![(public.clone(), lan), (public.clone(), vpn)]
        );
        assert_eq!(
            RouteCache::open(&path, "pw").unwrap().routes(),
            cache.routes()
        );
    }
    #[test]
    fn encrypted_routes_reopen_exact_keys_noops_and_failed_save_preserve_memory() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("routes");
        let public = DeviceIdentity::generate().public();
        let ip = "127.0.0.1".parse().unwrap();
        let mut cache = RouteCache::open(&path, "pw").unwrap();
        cache.record(&public, ip).unwrap();
        let revision = cache.changes().revision();
        let original = std::fs::read(&path).unwrap();
        cache.record(&public, ip).unwrap();
        assert_eq!(original, std::fs::read(&path).unwrap());
        assert_eq!(
            RouteCache::open(&path, "pw").unwrap().routes(),
            vec![(public.clone(), ip)]
        );
        assert!(RouteCache::open(&path, "wrong").is_err());
        let mut corrupt = original.clone();
        *corrupt.last_mut().unwrap() ^= 1;
        std::fs::write(&path, corrupt).unwrap();
        assert!(RouteCache::open(&path, "pw").is_err());
        std::fs::write(&path, original).unwrap();
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert!(cache.record(&public, "127.0.0.2".parse().unwrap()).is_err());
        assert_eq!(cache.changes().revision(), revision);
        assert_eq!(cache.routes(), vec![(public, ip)]);
    }
}
