//! The board owns the lifetime of every local projection and user request.
//! Only an explicit join, pull or queue refresh may contact a supplier here.
use super::*;
use mesh_talk_core::{
    eventlog::LogError,
    identity::account::AccountPublic,
    node::{
        DiscussionIntent, DiscussionSession, DiscussionState, NodeError, PostSelection,
        RelayChange, Retention,
        discussion::{Audience, Id, Post},
    },
};
use serde::Deserialize;
mod management;
pub use management::*;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReviewedPost {
    device: String,
    ticket: String,
    revision: u64,
}
impl ReviewedPost {
    fn parse(self) -> Result<PostSelection, CommandError> {
        Ok(PostSelection {
            device: self.device,
            ticket: post_id(&self.ticket)?,
            revision: self.revision,
        })
    }
}

#[derive(Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Choices {
    participate: bool,
    advertise: bool,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum DiscussionAction {
    Read {
        after: Option<String>,
    },
    Join {
        device: String,
    },
    Pull {
        device: String,
        after: u16,
    },
    Choices {
        choices: Choices,
        generation: String,
    },
    Refresh,
    ReviewPost {
        post: ReviewedPost,
    },
    Retain {
        intent: String,
        grant: String,
        target: String,
        generation: String,
        expected: Retention,
        desired: Retention,
        also_post: Option<ReviewedPost>,
    },
    Comment {
        intent: String,
        text: String,
        reply_to: Option<String>,
    },
    Delete {
        intent: String,
        target: String,
    },
}

#[derive(Serialize)]
pub struct Parent {
    actor: String,
    deleted: bool,
    excerpt: Option<String>,
}

#[derive(Serialize)]
pub struct Comment {
    id: String,
    actor: String,
    mine: bool,
    deleted: bool,
    retention: Retention,
    text: Option<String>,
    reply_to: Option<String>,
    parent: Option<Parent>,
}

#[derive(Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum DiscussionResult {
    Absent,
    Closed,
    Conflict,
    Active {
        grant: Option<String>,
        generation: String,
        choices: Choices,
        scope: ForumSharingScope,
        paused: bool,
        automatic: bool,
        comments: Vec<Comment>,
        next: Option<String>,
    },
    Saved {
        id: Option<String>,
    },
    Reviewed {
        bytes: u64,
    },
    Pulled {
        received: usize,
        matched: bool,
        next: Option<u16>,
    },
}

fn key(value: &str) -> Result<Id, CommandError> {
    let mut bytes = [0; 32];
    hex::decode_to_slice(value, &mut bytes)
        .map_err(|_| CommandError::InvalidInput("Invalid discussion identifier".into()))?;
    Ok(bytes)
}
fn generation(value: &str) -> Result<u64, CommandError> {
    value
        .parse()
        .map_err(|_| CommandError::InvalidInput("Invalid selection version".into()))
}
fn account(ed25519_pub: Id) -> String {
    AccountPublic { ed25519_pub }.account_id()
}

impl ViewLifetime {
    pub(super) fn ensure_current(&self) -> Result<(), CommandError> {
        if self.view.has_changed().unwrap_or(true)
            || self.lock.has_changed().unwrap_or(true)
            || self.session.has_changed().unwrap_or(true)
            || self.feature.has_changed().unwrap_or(true)
        {
            return Err(closed());
        }
        Ok(())
    }
    pub(super) fn bind<'a>(&self, api: DiscussionSession<'a>) -> DiscussionSession<'a> {
        let lifetime = self.clone();
        api.for_board(move || lifetime.ensure_current().is_ok())
    }
}

fn read(
    api: &DiscussionSession<'_>,
    post: Post,
    own: &str,
    after: Option<String>,
) -> Result<DiscussionResult, CommandError> {
    let changes = api.subscribe_views();
    let version = api.relay_generation();
    let after = after.as_deref().map(key).transpose()?;
    let (grant, choices, scope, paused, automatic, page) =
        if let Some(view) = api.selective_snapshot(post)? {
            match view.state {
                DiscussionState::Closed => return Ok(DiscussionResult::Closed),
                DiscussionState::Conflict => return Ok(DiscussionResult::Conflict),
                DiscussionState::Active => {}
            }
            (
                Some(hex::encode(view.grant.id())),
                Choices {
                    participate: view.participate,
                    advertise: view.advertise,
                },
                view.grant.audience,
                view.paused,
                api.relay_enabled_for(view.grant.id())?,
                api.selective_comment_page(&view.grant, after)?,
            )
        } else if let Some(old) = api.snapshot(post)? {
            // Historical development data stays readable. No old consent, vote
            // state or publication path is projected to the desktop.
            match old.state {
                DiscussionState::Closed => return Ok(DiscussionResult::Closed),
                DiscussionState::Conflict => return Ok(DiscussionResult::Conflict),
                DiscussionState::Active => {}
            }
            (
                None,
                Choices::default(),
                old.grant.policy.audience,
                true,
                false,
                api.comment_page(post, after)?,
            )
        } else {
            return Ok(DiscussionResult::Absent);
        };
    let comments = page
        .comments
        .into_iter()
        .map(|r| {
            let actor = account(r.actor);
            Comment {
                id: hex::encode(r.id),
                mine: actor == own,
                actor,
                deleted: r.deleted,
                retention: r.retention,
                text: r.text,
                reply_to: r.reply_to.map(hex::encode),
                parent: r.parent.map(|p| Parent {
                    actor: account(p.actor),
                    deleted: p.deleted,
                    excerpt: p.excerpt,
                }),
            }
        })
        .collect();
    if changes.has_changed().unwrap_or(true) || version != api.relay_generation() {
        return Err(closed());
    }
    Ok(DiscussionResult::Active {
        grant,
        generation: version.to_string(),
        choices,
        scope: match scope {
            Audience::Lan => ForumSharingScope::Lan,
            Audience::AllEligible => ForumSharingScope::AllEligible,
        },
        paused,
        automatic,
        comments,
        next: page.next.map(hex::encode),
    })
}

fn admission_error(error: NodeError) -> CommandError {
    if let NodeError::Log(LogError::AdmissionRejected(reason)) = &error {
        if reason.contains("storage limit")
            || reason.contains("queue full")
            || reason.contains("limit reached")
        {
            return CommandError::StorageFull(reason.clone());
        }
        return CommandError::InvalidInput(reason.clone());
    }
    error.into()
}

fn local(
    api: &DiscussionSession<'_>,
    post: Post,
    own: &str,
    action: DiscussionAction,
) -> Result<DiscussionResult, CommandError> {
    let grant = || {
        api.selective_snapshot(post)?
            .map(|view| view.grant)
            .ok_or_else(closed)
    };
    let write = |intent: String, op: DiscussionIntent| -> Result<_, CommandError> {
        let id = api
            .write_selective(&grant()?, post_id(&intent)?, &op)
            .map_err(admission_error)?;
        Ok(DiscussionResult::Saved {
            id: Some(hex::encode(id)),
        })
    };
    match action {
        DiscussionAction::Read { after } => return read(api, post, own, after),
        DiscussionAction::ReviewPost { post: reviewed } => {
            return Ok(DiscussionResult::Reviewed {
                bytes: api
                    .review_post_bytes(post, &reviewed.parse()?)
                    .map_err(admission_error)?,
            });
        }
        DiscussionAction::Join { .. } | DiscussionAction::Pull { .. } => return Err(closed()),
        DiscussionAction::Choices {
            choices,
            generation: version,
        } => {
            api.set_reviewed_choices(
                &grant()?,
                choices.participate,
                choices.advertise,
                generation(&version)?,
            )
            .map_err(admission_error)?;
        }
        DiscussionAction::Refresh => api.refresh_selective(&grant()?)?,
        DiscussionAction::Retain {
            intent,
            grant,
            target,
            generation: version,
            expected,
            desired,
            also_post,
        } => {
            api.apply_relay_change(
                post,
                key(&grant)?,
                &RelayChange {
                    intent: post_id(&intent)?,
                    target: key(&target)?,
                    generation: generation(&version)?,
                    expected,
                    desired,
                    also_post: also_post.map(ReviewedPost::parse).transpose()?,
                },
            )
            .map_err(admission_error)?;
        }
        DiscussionAction::Comment {
            intent,
            text,
            reply_to,
        } => {
            return write(
                intent,
                DiscussionIntent::Comment {
                    text,
                    reply_to: reply_to.as_deref().map(key).transpose()?,
                },
            );
        }
        DiscussionAction::Delete { intent, target } => {
            return write(
                intent,
                DiscussionIntent::Delete {
                    target: key(&target)?,
                },
            );
        }
    }
    Ok(DiscussionResult::Saved { id: None })
}

#[tauri::command]
pub async fn nearby_discussion(
    app: tauri::State<'_, AppState>,
    state: tauri::State<'_, NodeState>,
    owner: String,
    view: String,
    author_key: String,
    id: String,
    action: DiscussionAction,
) -> Result<DiscussionResult, CommandError> {
    let admission = RuntimeAdmission::capture(&app, &state, &owner)?
        .for_feature(mesh_talk_core::node::OptionalFeature::Forum)
        .await?;
    let mut lifetime = ViewLifetime::capture(&app, &admission, &view)?;
    let post = Post {
        author: key(&author_key)?,
        id: post_id(&id)?,
    };
    if matches!(
        action,
        DiscussionAction::Join { .. } | DiscussionAction::Pull { .. }
    ) {
        return admission
            .detached(move |runtime, admission| {
                Box::pin(async move {
                    let node = runtime.handle();
                    let api = lifetime.bind(node.discussion_session().ok_or_else(closed)?);
                    let result = lifetime
                        .during(async {
                            match action {
                                DiscussionAction::Join { device } => {
                                    Box::pin(api.join_selective_from(&device, post))
                                        .await
                                        .map_err(admission_error)?;
                                    Ok(DiscussionResult::Saved { id: None })
                                }
                                DiscussionAction::Pull { device, after } => {
                                    let turn = Box::pin(api.pull_selective(&device, post, after))
                                        .await
                                        .map_err(admission_error)?;
                                    Ok(DiscussionResult::Pulled {
                                        received: turn.received,
                                        matched: turn.matched > 0,
                                        next: turn
                                            .next
                                            .map(|scan| scan.inbound)
                                            .or_else(|| turn.pending.then_some(0)),
                                    })
                                }
                                _ => Err(closed()),
                            }
                        })
                        .await?;
                    lifetime.ensure_current()?;
                    admission.checked(runtime, || Ok(result))
                })
            })
            .await;
    }
    admission
        .blocking(move |runtime, _| {
            lifetime.ensure_current()?;
            let node = runtime.handle();
            let api = lifetime.bind(node.discussion_session().ok_or_else(closed)?);
            let result = local(&api, post, &node.account_id(), action)?;
            lifetime.ensure_current()?;
            Ok(result)
        })
        .await
}

pub(super) fn audience(scope: ForumSharingScope) -> Result<Audience, CommandError> {
    match scope {
        ForumSharingScope::Lan => Ok(Audience::Lan),
        ForumSharingScope::AllEligible => Ok(Audience::AllEligible),
        ForumSharingScope::Off => Err(CommandError::InvalidInput(
            "Invalid discussion scope".into(),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{from_value, json, to_value};

    #[test]
    fn selective_desktop_payloads_require_exact_choices_and_lossless_versions() {
        let mut selection = json!({
            "kind":"retain","grant":"12".repeat(32),"target":"34".repeat(32),
            "intent":"56".repeat(16),"generation":u64::MAX.to_string(),
            "expected":"cached","desired":"relay",
            "also_post":{"device":"source","revision":4,"ticket":"78".repeat(16)}
        });
        let DiscussionAction::Retain {
            generation: version,
            expected,
            desired,
            also_post: Some(post),
            ..
        } = from_value(selection.clone()).unwrap()
        else {
            panic!("paired choice required");
        };
        assert_eq!(generation(&version).unwrap(), u64::MAX);
        assert_eq!((expected, desired), (Retention::Cached, Retention::Relay));
        assert_eq!(post.parse().unwrap().ticket, [0x78; 16]);
        selection["also_post"]["advertise"] = json!(true);
        assert!(from_value::<DiscussionAction>(selection.clone()).is_err());
        selection["also_post"] = json!(null);
        assert!(matches!(
            from_value(selection.clone()),
            Ok(DiscussionAction::Retain {
                also_post: None,
                ..
            })
        ));
        selection["generation"] = json!(u64::MAX);
        assert!(from_value::<DiscussionAction>(selection).is_err());
        assert!(
            from_value::<DiscussionAction>(json!({
                "kind":"choices","generation":"1",
                "choices":{"participate":false,"advertise":false,"carry":true}
            }))
            .is_err()
        );
        assert!(from_value::<DiscussionAction>(json!({"kind":"vote","liked":true})).is_err());
        assert_eq!(
            to_value(DiscussionResult::Pulled {
                received: 4,
                matched: true,
                next: Some(0)
            })
            .unwrap(),
            json!({"status":"pulled","received":4,"matched":true,"next":0})
        );
    }
}
