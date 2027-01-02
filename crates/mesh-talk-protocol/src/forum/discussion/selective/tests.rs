use super::*;
use crate::account::Account;
use crate::forum::discussion::{Grant, Policy};

#[test]
fn grants_and_actions_cannot_cross_policy_or_actor_boundaries() {
    let device = DeviceIdentity::from_secret_bytes([2; 32], [3; 32]);
    let account = Account::from_secret_bytes([4; 32]);
    let certificate = account.certify(&device.public().ed25519_pub);
    let mut post = ForumSummary {
        certificate: certificate.clone(),
        post_id: [5; 16],
        revision: 1,
        created_at_ms: 1,
        updated_at_ms: 2,
        withdrawn: false,
        preview: "first".into(),
        digest: [6; 32],
        signature: vec![],
    };
    let old = Grant::issue(
        &device,
        &post,
        Policy {
            audience: Audience::Lan,
            comments: true,
        },
    )
    .unwrap();
    let grant = SelectiveGrant::issue(&device, &post, Audience::Lan).unwrap();
    assert_ne!(old.id(), grant.id());
    assert!(grant.valid() && grant.matches(&post));
    let mut forged = grant.clone();
    forged.audience = Audience::AllEligible;
    assert!(!forged.valid());
    forged.actions |= 8;
    forged.signature = device.sign(&forged.bytes()).to_vec();
    assert!(!forged.valid());
    let vote = Action::Vote {
        liked: true,
        parents: vec![],
    };
    assert!(
        grant
            .issue_record(&device, certificate.clone(), [7; 16], vote.clone())
            .is_none()
    );
    let signed_vote = Record::issue_bound(
        &device,
        certificate.clone(),
        grant.post,
        grant.id(),
        [8; 16],
        vote,
    )
    .unwrap();
    assert!(
        !Evidence::Live {
            header: signed_vote,
            text: "vote".into()
        }
        .valid(&grant)
    );
    let comment = Action::Comment {
        reply_to: None,
        digest: Sha256::digest(b"one").into(),
    };
    let header = grant
        .issue_record(&device, certificate.clone(), [9; 16], comment.clone())
        .unwrap();
    assert!(!header.valid(&old));
    let legacy = Record::issue(&device, certificate.clone(), &old, [9; 16], comment).unwrap();
    assert!(legacy.valid(&old));
    assert!(
        !Evidence::Live {
            header: legacy,
            text: "one".into()
        }
        .valid(&grant)
    );
    assert!(
        !Evidence::Live {
            header: header.clone(),
            text: "two".into()
        }
        .valid(&grant)
    );
    let second = DeviceIdentity::generate();
    let deletion = |who: &Account, target| {
        grant
            .issue_record(
                &second,
                who.certify(&second.public().ed25519_pub),
                [10; 16],
                Action::Delete { target },
            )
            .unwrap()
    };
    let removed = |deletion| Evidence::Removed {
        header: header.clone(),
        deletion: Box::new(deletion),
    };
    assert!(!removed(deletion(&Account::generate(), header.id())).valid(&grant));
    assert!(!removed(deletion(&account, [0; 32])).valid(&grant));
    let proof = removed(deletion(&account, header.id()));
    assert!(proof.valid(&grant));
    // V4 history and V5 peers still see the original variant tag and two
    // inline records. No pointer or length prefix may enter the wire format.
    let previous = crate::forum::encode(&(1u32, &header, proof.deletion().unwrap())).unwrap();
    assert_eq!(crate::forum::encode(&proof).unwrap(), previous);
    assert_eq!(
        crate::forum::decode::<Evidence>(&previous),
        Some(proof.clone())
    );
    post.digest = [8; 32];
    assert!(!grant.matches(&post));
    post.revision = 2;
    assert!(grant.matches(&post));
    assert!(SelectiveGrant::issue(&device, &post, Audience::Lan).is_none());
    post.withdrawn = true;
    assert!(grant.closes(&post) && !grant.matches(&post));
    post.created_at_ms += 1;
    assert!(!grant.closes(&post));
    let request = HistoryRequest {
        post: grant.post,
        grant: grant.id(),
        cursor: Cursor::default(),
    };
    let mut raw = request.encode().unwrap();
    assert_eq!(HistoryRequest::decode(&raw), Some(request));
    raw.push(0);
    assert!(HistoryRequest::decode(&raw).is_none());
    let mut page = HistoryPage {
        grant: grant.id(),
        base: Cursor::default(),
        entries: vec![(header.id(), proof); HISTORY_PAGE],
    };
    assert_eq!(
        HistoryPage::decode(&page.encode().unwrap()),
        Some(page.clone())
    );
    page.entries.push(page.entries[0].clone());
    assert!(page.encode().is_none());
    assert!(HistoryPage::decode(&super::super::super::encode(&page).unwrap()).is_none());
}
