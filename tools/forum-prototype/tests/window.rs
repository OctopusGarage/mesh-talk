//! One grant and reacting account. A reset is a new, explicit user decision.
//! Epochs order reset authority, not causality. Only the reset envelope is signed
//! here; ordinary actions stand for already authenticated, scope-bound inputs.
use ed25519_dalek::{Signer, SigningKey, VerifyingKey};
use std::collections::BTreeSet;

type Seal = [u8; 64];
#[derive(Clone)]
struct Reset {
    scope: [u8; 2], // fixture grant and account
    epoch: u64,
    nonce: u8, // fixture identity only
    seal: Seal,
}
impl Reset {
    fn bytes(&self) -> Vec<u8> {
        let mut bytes = b"forum-window-test-v1/reset-off".to_vec();
        bytes.extend(self.scope);
        bytes.extend(self.epoch.to_be_bytes());
        bytes.push(self.nonce);
        bytes
    }
    fn issue(key: &SigningKey, epoch: u64, nonce: u8) -> Self {
        let mut r = Self {
            scope: [1, 2],
            epoch,
            nonce,
            seal: [0; 64],
        };
        r.seal = key.sign(&r.bytes()).to_bytes();
        r
    }
    fn admit(&self, signer: &VerifyingKey) -> Option<Window> {
        if self.scope != [1, 2]
            || self.epoch == 0
            || signer
                .verify_strict(&self.bytes(), &self.seal.into())
                .is_err()
        {
            return None;
        }
        Some(Window {
            epoch: self.epoch,
            seals: BTreeSet::from([self.seal]),
            actions: BTreeSet::new(),
        })
    }
}

#[derive(Clone, Copy, Ord, PartialOrd, PartialEq, Eq, Debug)]
enum Action {
    Like,
    Cancel(u8),
    Resolve(u8),
}
#[derive(Clone, PartialEq, Eq, Debug)]
struct Window {
    epoch: u64,
    seals: BTreeSet<Seal>,
    actions: BTreeSet<Action>,
}
impl Window {
    // The fixture keeps K+1 events to witness overflow. No voting from truncation.
    const K: usize = 4;
    fn merge(&self, b: &Self) -> Self {
        if self.epoch != b.epoch {
            return if self.epoch > b.epoch { self } else { b }.clone();
        }
        let seals: BTreeSet<_> = self.seals.union(&b.seals).copied().take(2).collect();
        let actions = if seals.len() > 1 {
            BTreeSet::new()
        } else {
            self.actions
                .union(&b.actions)
                .copied()
                .take(Self::K + 1)
                .collect()
        };
        Self {
            epoch: self.epoch,
            seals,
            actions,
        }
    }
    fn add(&self, action: Action) -> Self {
        let mut other = self.clone();
        other.actions.insert(action);
        self.merge(&other)
    }
    fn vote(&self) -> Option<bool> {
        if self.seals.len() != 1 || self.actions.len() > Self::K {
            return None;
        }
        let mut on = false;
        for a in &self.actions {
            match a {
                Action::Cancel(id) if !self.actions.contains(&Action::Resolve(*id)) => {
                    return Some(false);
                }
                Action::Cancel(_) => {}
                _ => on = true,
            }
        }
        Some(on)
    }
}
fn epoch(n: u64, id: u8) -> Window {
    let k = SigningKey::from_bytes(&[1; 32]);
    Reset::issue(&k, n, id).admit(&k.verifying_key()).unwrap()
}

#[test]
fn reset_scope_and_forwarding() {
    let k = SigningKey::from_bytes(&[1; 32]);
    let r = Reset::issue(&k, 2, 0);
    let vk = k.verifying_key();
    assert_eq!(r.admit(&vk).unwrap().vote(), Some(false));
    assert!(
        r.admit(&SigningKey::from_bytes(&[3; 32]).verifying_key())
            .is_none()
    );
    assert!(
        Reset {
            epoch: 3,
            ..r.clone()
        }
        .admit(&vk)
        .is_none()
    );
    assert!(Reset { scope: [2, 2], ..r }.admit(&vk).is_none());
}

#[test]
fn permanent_like_stale_backup_and_hidden_reset() {
    use Action::*;
    let old = epoch(1, 0).add(Like);
    let off = epoch(2, 1);
    // An old peer can still show the like after full rollback until it hears the reset.
    assert_eq!(old.vote(), Some(true));
    assert_eq!(off.merge(&old), off);
    assert_eq!(old.merge(&off), off);
    let on = off.add(Like);
    assert_eq!(on.merge(&old.add(Cancel(1))).vote(), Some(true));
    // Deliberate divergence from global remove-wins across resets.
    assert_eq!(on.merge(&off.add(Cancel(2))).vote(), Some(false));
    assert_eq!(
        on.add(Resolve(2)).merge(&off.add(Cancel(2))).vote(),
        Some(true)
    );
}

#[test]
fn forks_overflow_replay_and_merge_laws() {
    use Action::*;
    let a = epoch(1, 0);
    let b = epoch(1, 1);
    let c = epoch(1, 2);
    let next = epoch(2, 0);
    let full = a.add(Like).add(Cancel(1)).add(Resolve(1)).add(Cancel(2));
    let overflow = full.add(Resolve(2));
    assert_eq!(full.vote(), Some(false));
    assert_eq!(overflow.vote(), None);
    assert_eq!(overflow.merge(&next), next);
    assert_eq!(a.merge(&b).vote(), None);
    let states = [
        a.clone(),
        a.add(Like),
        a.add(Cancel(1)),
        a.add(Resolve(1)),
        full,
        overflow,
        b,
        c,
        next,
    ];
    for x in &states {
        assert_eq!(x.merge(x), *x);
        for y in &states {
            assert_eq!(x.merge(y), y.merge(x));
            for z in &states {
                assert_eq!(x.merge(y).merge(z), x.merge(&y.merge(z)));
            }
        }
    }
}

#[test]
fn expiry_counterexamples() {
    // Losing the cancellation while the original like can still enter revives it.
    let visible = |now: u64, like_end: u64, cancel_end: u64| now < like_end && now >= cancel_end;
    assert!(visible(31, 90, 30));
    // A common cutoff closes the whole cohort, including uncancelled positives.
    let admits = |clock: u64, floor: u64| clock.max(floor) < 90;
    assert!(!admits(90, 0));
    assert!(!admits(20, 90));
    assert!(admits(20, 0)); // both clock and durable floor rolled back
}
