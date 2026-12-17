//! Live, device-addressed ciphertext forwarding. Directory V8 registration
//! grants a short receive lease. Accepted packets never enter mailbox storage.
use crate::identity::device::PublicIdentity;
use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

const SUBMIT: &[u8] = b"MTCL1S";
const FORWARD: &[u8] = b"MTCL2F";
const TRANSIT: &[u8] = b"MTCL2T";
const RECEIVE: &[u8] = b"MTCL1Q";
const PACKET: &[u8] = b"MTCL1P";
const YES: &[u8] = b"MTCL1Y";
const NO: &[u8] = b"MTCL1N";
pub(crate) const MAX_SEALED: usize = 48 * 1024;
const MAX_PACKETS: usize = 64;
const MAX_PER_DEVICE: usize = 8;
const PACKET_TTL: Duration = Duration::from_secs(20);

fn append_identity(frame: &mut Vec<u8>, id: &PublicIdentity) {
    frame.extend(id.ed25519_pub);
    frame.extend(id.x25519_pub);
}

fn take_identity(input: &[u8]) -> Option<(PublicIdentity, &[u8])> {
    let (ed, rest) = input.split_at_checked(32)?;
    let (dh, rest) = rest.split_at_checked(32)?;
    Some((
        PublicIdentity {
            ed25519_pub: ed.try_into().ok()?,
            x25519_pub: dh.try_into().ok()?,
        },
        rest,
    ))
}

pub(crate) fn submit(target: &PublicIdentity, sealed: &[u8]) -> Vec<u8> {
    let mut bytes = SUBMIT.to_vec();
    append_identity(&mut bytes, target);
    bytes.extend(sealed);
    bytes
}
pub(crate) fn receive() -> Vec<u8> {
    RECEIVE.to_vec()
}
pub(crate) fn accepted(response: &[u8]) -> bool {
    response == YES
}
pub(crate) fn received(response: &[u8]) -> Option<Vec<(PublicIdentity, Vec<u8>)>> {
    let body = response.strip_prefix(PACKET)?;
    if body.is_empty() {
        return Some(vec![]);
    }
    let (sender, bytes) = take_identity(body)?;
    (1..=MAX_SEALED)
        .contains(&bytes.len())
        .then(|| vec![(sender, bytes.to_vec())])
}
pub(crate) fn request(bytes: &[u8]) -> bool {
    bytes.starts_with(SUBMIT) || is_forward(bytes) || bytes == RECEIVE
}
pub(crate) fn is_forward(bytes: &[u8]) -> bool {
    bytes.starts_with(FORWARD) || bytes.starts_with(TRANSIT)
}

struct Packet {
    target: PublicIdentity,
    sender: PublicIdentity,
    until: Instant,
    sealed: Vec<u8>,
}

struct Route {
    target: PublicIdentity,
    office: PublicIdentity,
    until: u64,
    via_transit: bool,
}

#[derive(Default)]
pub(crate) struct CallDirectory {
    receivers: HashMap<[u8; 32], (PublicIdentity, Instant)>,
    origins: HashMap<[u8; 32], Route>,
    packets: VecDeque<Packet>,
}

pub(crate) enum Outcome {
    Reply(Vec<u8>),
    Forward {
        office: PublicIdentity,
        request: Vec<u8>,
    },
}

impl CallDirectory {
    pub(crate) fn register(&mut self, peer: &PublicIdentity, enabled: bool, now: Instant) {
        let continuing = enabled && self.leased(peer, now);
        if self.receivers.len() >= super::bridge_directory::MAX_MEMBERS
            && !self.receivers.contains_key(&peer.ed25519_pub)
        {
            self.receivers.retain(|_, (_, until)| now < *until);
        }
        self.packets
            .retain(|p| now < p.until && (continuing || p.target != *peer));
        if enabled {
            if self.receivers.len() < super::bridge_directory::MAX_MEMBERS
                || self.receivers.contains_key(&peer.ed25519_pub)
            {
                self.receivers.insert(
                    peer.ed25519_pub,
                    (
                        peer.clone(),
                        now + crate::discovery::roster::PUBLIC_PRESENCE_TTL,
                    ),
                );
            }
        } else {
            self.receivers.remove(&peer.ed25519_pub);
        }
    }

    pub(crate) fn pending(&self, peer: &PublicIdentity, now: Instant) -> bool {
        self.packets
            .iter()
            .any(|p| p.target == *peer && now < p.until)
    }

    pub(crate) fn note_origin(
        &mut self,
        target: &PublicIdentity,
        office: &PublicIdentity,
        until: u64,
        now: u64,
        via_transit: bool,
    ) {
        if self.origins.len() >= super::bridge_directory::MAX_MEMBERS
            && !self.origins.contains_key(&target.ed25519_pub)
        {
            self.origins.retain(|_, route| now < route.until);
        }
        if self.origins.get(&target.ed25519_pub).is_some_and(|old| {
            old.until > until || (old.until == until && !old.via_transit && via_transit)
        }) {
            return;
        }
        if self.origins.len() < super::bridge_directory::MAX_MEMBERS
            || self.origins.contains_key(&target.ed25519_pub)
        {
            self.origins.insert(
                target.ed25519_pub,
                Route {
                    target: target.clone(),
                    office: office.clone(),
                    until,
                    via_transit,
                },
            );
        }
    }

    fn leased(&self, peer: &PublicIdentity, now: Instant) -> bool {
        self.receivers
            .get(&peer.ed25519_pub)
            .is_some_and(|(id, until)| id == peer && now < *until)
    }

    pub(crate) fn handle(
        &mut self,
        bytes: &[u8],
        peer: &PublicIdentity,
        local_sender: bool,
        authorized_office: bool,
        now: Instant,
        unix_now: u64,
    ) -> Outcome {
        self.packets.retain(|p| now < p.until);
        if bytes == RECEIVE {
            if !self.leased(peer, now) {
                return denied();
            }
            let mut frame = PACKET.to_vec();
            if let Some(packet) = self
                .packets
                .iter()
                .position(|p| p.target == *peer)
                .and_then(|i| self.packets.remove(i))
            {
                append_identity(&mut frame, &packet.sender);
                frame.extend(packet.sealed);
            }
            return Outcome::Reply(frame);
        }
        let (sender, body, deadline) = if let Some(body) = bytes.strip_prefix(SUBMIT) {
            if !local_sender || !self.leased(peer, now) {
                return denied();
            }
            (
                peer.clone(),
                body,
                unix_now.saturating_add(PACKET_TTL.as_secs()),
            )
        } else if let Some(frame) = bytes
            .strip_prefix(FORWARD)
            .or_else(|| bytes.strip_prefix(TRANSIT))
        {
            if !authorized_office {
                return denied();
            }
            let Some((expiry, body)) = frame.split_at_checked(8) else {
                return denied();
            };
            let deadline = u64::from_be_bytes(expiry.try_into().unwrap());
            if deadline <= unix_now || deadline - unix_now > PACKET_TTL.as_secs() {
                return denied();
            }
            let Some((sender, body)) = take_identity(body) else {
                return denied();
            };
            (sender, body, deadline)
        } else {
            return denied();
        };
        let Some((target, sealed)) = take_identity(body) else {
            return denied();
        };
        if !(1..=MAX_SEALED).contains(&sealed.len()) {
            return denied();
        }
        // Transit is a single, non-recursive operation between two different
        // authenticated neighbors. Only the final office can enqueue a frame.
        if let Some(rest) = bytes.strip_prefix(TRANSIT) {
            let direct = |id: &PublicIdentity| {
                self.origins
                    .get(&id.ed25519_pub)
                    .filter(|r| !r.via_transit && r.target == *id && r.until > unix_now)
            };
            let (Some(source), Some(destination)) = (direct(&sender), direct(&target)) else {
                return denied();
            };
            if source.office != *peer || destination.office == *peer || self.leased(&target, now) {
                return denied();
            }
            let mut request = FORWARD.to_vec();
            request.extend(rest);
            return Outcome::Forward {
                office: destination.office.clone(),
                request,
            };
        }
        if self.leased(&target, now) {
            if self.packets.len() >= MAX_PACKETS
                || self.packets.iter().filter(|p| p.target == target).count() >= MAX_PER_DEVICE
                || self.packets.iter().filter(|p| p.sender == sender).count() >= MAX_PER_DEVICE
            {
                return denied();
            }
            self.packets.push_back(Packet {
                sender,
                target,
                until: now + Duration::from_secs(deadline - unix_now),
                sealed: sealed.to_vec(),
            });
            return Outcome::Reply(YES.to_vec());
        }
        if bytes.starts_with(SUBMIT)
            && let Some(route) = self.origins.get(&target.ed25519_pub)
            && route.target == target
            && route.until > unix_now
        {
            let mut request = if route.via_transit { TRANSIT } else { FORWARD }.to_vec();
            request.extend(deadline.to_be_bytes());
            append_identity(&mut request, &sender);
            request.extend(body);
            return Outcome::Forward {
                office: route.office.clone(),
                request,
            };
        }
        denied()
    }
}
fn denied() -> Outcome {
    Outcome::Reply(NO.to_vec())
}
pub(crate) fn acknowledgement(accepted: bool) -> &'static [u8] {
    if accepted { YES } else { NO }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::device::DeviceIdentity;

    fn reply(outcome: Outcome) -> Vec<u8> {
        match outcome {
            Outcome::Reply(bytes) => bytes,
            Outcome::Forward { .. } => panic!("unexpected forwarding"),
        }
    }

    #[test]
    fn relay_call_bounds_fifo_expiry_and_opt_out() {
        let mut directory = CallDirectory::default();
        let sender = DeviceIdentity::generate().public();
        let target = DeviceIdentity::generate().public();
        let now = Instant::now();
        directory.register(&target, true, now);
        assert!(!accepted(&reply(directory.handle(
            &submit(&target, b"legacy"),
            &sender,
            true,
            false,
            now,
            0
        ))));
        directory.register(&sender, true, now);
        for n in 0..MAX_PER_DEVICE {
            let result =
                directory.handle(&submit(&target, &[n as u8]), &sender, true, false, now, 0);
            assert!(accepted(&reply(result)));
        }
        assert!(!accepted(&reply(directory.handle(
            &submit(&target, b"x"),
            &sender,
            true,
            false,
            now,
            0
        ))));
        assert!(
            received(&reply(directory.handle(
                &receive(),
                &sender,
                true,
                false,
                now,
                0
            )))
            .is_some_and(|packets| packets.is_empty())
        );
        let packets = received(&reply(directory.handle(
            &receive(),
            &target,
            true,
            false,
            now,
            0,
        )))
        .unwrap();
        assert_eq!(packets, vec![(sender.clone(), vec![0])]);
        assert!(!directory.pending(&target, now + PACKET_TTL));
        directory.register(&target, false, now);
        assert!(directory.packets.is_empty());
        assert!(!accepted(&reply(directory.handle(
            &submit(&target, b"x"),
            &sender,
            true,
            false,
            now,
            0
        ))));
    }

    #[test]
    fn relay_call_reclaims_global_capacity_and_rejects_oversized_frames() {
        let mut directory = CallDirectory::default();
        let now = Instant::now();
        let mut last = None;
        for n in 0..=MAX_PACKETS {
            let sender = DeviceIdentity::generate().public();
            let target = DeviceIdentity::generate().public();
            directory.register(&target, true, now);
            directory.register(&sender, true, now);
            let packet = submit(&target, b"offer");
            assert_eq!(
                accepted(&reply(
                    directory.handle(&packet, &sender, true, false, now, 0)
                )),
                n < MAX_PACKETS
            );
            last = Some((sender, target));
        }
        let (sender, target) = last.unwrap();
        let next = now + PACKET_TTL;
        directory.register(&target, true, next);
        directory.register(&sender, true, next);
        assert!(!accepted(&reply(directory.handle(
            &submit(&target, &vec![0; MAX_SEALED + 1]),
            &sender,
            true,
            false,
            next,
            0
        ))));
        assert!(accepted(&reply(directory.handle(
            &submit(&target, b"new"),
            &sender,
            true,
            false,
            next,
            0
        ))));
        assert_eq!(directory.packets.len(), 1);
    }

    #[test]
    fn relay_call_transit_requires_reverse_lease_distinct_edges_and_original_deadline() {
        let [sender, target, west, hub, east] =
            std::array::from_fn(|_| DeviceIdentity::generate().public());
        let now = Instant::now();
        let mut entry = CallDirectory::default();
        entry.register(&sender, true, now);
        entry.note_origin(&target, &hub, 150, 100, true);
        let Outcome::Forward { office, request } =
            entry.handle(&submit(&target, b"offer"), &sender, true, false, now, 100)
        else {
            panic!("missing transit route")
        };
        assert_eq!(office, hub);
        let mut middle = CallDirectory::default();
        let reject = |m: &mut CallDirectory, peer, authorized, unix| {
            assert!(!accepted(&reply(
                m.handle(&request, peer, false, authorized, now, unix)
            )));
            assert!(m.packets.is_empty());
        };
        middle.note_origin(&target, &east, 150, 100, false);
        reject(&mut middle, &west, true, 101);
        middle.note_origin(&sender, &west, 110, 100, false);
        reject(&mut middle, &west, false, 101);
        reject(&mut middle, &hub, true, 101);
        reject(&mut middle, &west, true, 110);
        middle.note_origin(&target, &west, 151, 100, false);
        reject(&mut middle, &west, true, 101);
        middle.note_origin(&target, &east, 152, 100, true);
        reject(&mut middle, &west, true, 101);
        middle.note_origin(&target, &east, 152, 100, false);
        let Outcome::Forward {
            office,
            request: terminal,
        } = middle.handle(&request, &west, false, true, now, 101)
        else {
            panic!("missing terminal route")
        };
        assert_eq!(office, east);
        assert_eq!(&terminal[FORWARD.len()..], &request[TRANSIT.len()..]);
        assert!(!accepted(&reply(
            middle.handle(&terminal, &west, false, true, now, 102)
        )));
        let mut destination = CallDirectory::default();
        destination.register(&target, true, now);
        for unix in [99, 120] {
            assert!(!accepted(&reply(
                destination.handle(&terminal, &hub, false, true, now, unix)
            )));
        }
        assert!(accepted(&reply(
            destination.handle(&terminal, &hub, false, true, now, 119)
        )));
        assert!(destination.pending(&target, now));
        assert!(!destination.pending(&target, now + Duration::from_secs(1)));
    }

    #[test]
    fn relay_call_forward_requires_authorized_office_and_terminates_after_one_hop() {
        let mut origin = CallDirectory::default();
        let mut next = CallDirectory::default();
        let sender = DeviceIdentity::generate().public();
        let office = DeviceIdentity::generate().public();
        let target = DeviceIdentity::generate().public();
        let now = Instant::now();
        origin.register(&sender, true, now);
        origin.note_origin(&target, &office, 5, 0, false);
        let frame = submit(&target, b"hello");
        assert!(!accepted(&reply(
            origin.handle(&frame, &sender, false, false, now, 0)
        )));
        let Outcome::Forward { request, .. } = origin.handle(&frame, &sender, true, false, now, 0)
        else {
            panic!("expected direct origin")
        };
        next.note_origin(&target, &office, 5, 0, false);
        assert!(!accepted(&reply(
            next.handle(&request, &office, false, true, now, 0)
        )));
        next.register(&target, true, now);
        assert!(!accepted(&reply(
            next.handle(&request, &office, false, false, now, 0)
        )));
        assert!(accepted(&reply(
            next.handle(&request, &office, false, true, now, 0)
        )));
        assert_eq!(
            received(&reply(next.handle(
                &receive(),
                &target,
                true,
                false,
                now,
                0
            )))
            .unwrap(),
            vec![(sender.clone(), b"hello".to_vec())]
        );
        assert!(!accepted(&reply(
            origin.handle(&frame, &sender, true, false, now, 5)
        )));
    }
}
