//! Research model for a different reaction format. No production wire changes.
//! One bit per event; each replica summary stores the existence of a like,
//! outstanding cancellation IDs and exact receipts for resolved cancellations.
#[derive(Default, Clone, Copy, Debug, PartialEq, Eq)]
struct Summary {
    positive: bool,
    pending: u8,
    resolved: u8,
}
impl Summary {
    fn join(self, other: Self) -> Self {
        let resolved = self.resolved | other.resolved;
        Self {
            positive: self.positive || other.positive,
            pending: (self.pending | other.pending) & !resolved,
            resolved,
        }
    }
    fn vote(self) -> bool {
        self.positive && self.pending == 0
    }
}

#[test]
fn compare_closed_histories_and_independent_merges() {
    // Five nodes in topological order give ten possible edges.
    let mut comparisons = 0u64;
    for graph in 0u16..1024 {
        let mut parents = [0u8; 5];
        let mut offset = 0;
        for (i, p) in parents.iter_mut().enumerate() {
            *p = ((graph >> offset) as u8) & ((1 << i) - 1);
            offset += i;
        }
        // List all subgraphs closed under direct predecessors. Compute reference
        // heads from edges alone, independently of the receipt-based projection.
        let mut heads = [0u8; 32];
        let mut closed = Vec::new();
        for (set, head) in heads.iter_mut().enumerate() {
            let mut referenced = 0u8;
            for (i, p) in parents.iter().enumerate() {
                if set & (1 << i) != 0 {
                    referenced |= p;
                }
            }
            if referenced & !(set as u8) == 0 {
                *head = set as u8 & !referenced;
                closed.push(set);
            }
        }
        for positive in 0u8..32 {
            let mut events = [Summary::default(); 5];
            let mut past = [Summary::default(); 5];
            for (i, p) in parents.iter().enumerate() {
                let mut seen = Summary::default();
                for (j, ancestor) in past[..i].iter().enumerate() {
                    if p & (1 << j) != 0 {
                        seen = seen.join(*ancestor);
                    }
                }
                let bit = 1 << i;
                events[i] = if positive & bit != 0 {
                    Summary {
                        positive: true,
                        pending: 0,
                        resolved: seen.pending,
                    }
                } else {
                    Summary {
                        pending: bit,
                        ..Summary::default()
                    }
                };
                past[i] = seen.join(events[i]);
            }
            let mut projected = [Summary::default(); 32];
            for &set in &closed {
                for (i, event) in events.iter().enumerate().rev() {
                    if set & (1 << i) != 0 {
                        projected[set] = projected[set].join(*event);
                    }
                }
                assert_eq!(
                    projected[set].vote(),
                    heads[set] != 0 && heads[set] & !positive == 0
                );
            }
            for &a in &closed {
                for &b in &closed {
                    assert_eq!(projected[a].join(projected[b]), projected[a | b]);
                    comparisons += 1;
                }
            }
        }
    }
    eprintln!("closed replica pairs checked: {comparisons}");
}

#[test]
fn missing_evidence_changes_the_answer() {
    let old_like = Summary {
        positive: true,
        ..Summary::default()
    };
    let cancel = Summary {
        pending: 1,
        ..Summary::default()
    };
    let receipt = Summary {
        positive: true,
        resolved: 1,
        ..Summary::default()
    };
    assert!(old_like.vote());
    assert!(!old_like.join(cancel).vote());
    assert!(receipt.join(cancel).vote());
    // An unseen cancellation is still effective after re-liking.
    let fork = Summary {
        pending: 2,
        ..Summary::default()
    };
    assert!(!receipt.join(fork).vote());
    // Each independent device resolves a different cancellation.
    let second = Summary {
        positive: true,
        resolved: 2,
        ..Summary::default()
    };
    assert!(receipt.join(second).join(cancel).join(fork).vote());
}

// A single-target receipt doubles as an affirmative statement. The verifier
// receives public keys from a fixed test roster, never from the carrier.
#[test]
fn fresh_peer_verifies_scope_but_cannot_detect_omission() {
    use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
    fn statement(grant: u8, account: u8, kind: u8, target: &[u8]) -> Vec<u8> {
        let mut msg = b"forum-pruning-test-v1".to_vec();
        msg.extend([grant, account, kind]);
        msg.extend(target);
        msg
    }
    fn valid(roster: &[VerifyingKey], msg: &[u8], sig: &Signature) -> bool {
        roster.iter().any(|key| key.verify_strict(msg, sig).is_ok())
    }
    let phone = SigningKey::from_bytes(&[1; 32]);
    let laptop = SigningKey::from_bytes(&[2; 32]);
    let carrier = SigningKey::from_bytes(&[3; 32]);
    let roster = [phone.verifying_key(), laptop.verifying_key()];
    let cancel = phone.sign(&statement(7, 8, 0, &[9; 16])).to_bytes();
    let receipt = statement(7, 8, 1, &cancel);
    let sig = laptop.sign(&receipt);
    // The receiver verifies an independent assertion without reconstructing
    // the original cancel body. The exact signature is the replay key.
    assert!(valid(&roster, &statement(7, 8, 1, &cancel), &sig));
    assert!(!valid(&roster, &statement(6, 8, 1, &cancel), &sig));
    assert!(!valid(&roster, &statement(7, 9, 1, &cancel), &sig));
    assert!(!valid(&roster, &receipt, &carrier.sign(&receipt)));
    let later = phone.sign(&statement(7, 8, 0, &[10; 16])).to_bytes();
    assert!(!valid(&roster, &statement(7, 8, 1, &later), &sig));
    // A carrier hiding the later cancel still presents valid old bytes.
    assert!(valid(&roster, &receipt, &sig));
}
