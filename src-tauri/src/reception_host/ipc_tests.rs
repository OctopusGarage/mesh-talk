//! Exercise registered IPC against a real bounded participant and host lease.
use super::*;
use crate::{
    chat_commands::RuntimeAuthority,
    services::{auth_service::AuthService, user::User},
};
use mesh_talk_core::{
    identity::manager::IdentityManager,
    node::{NodeRuntime, RuntimeConfig, RuntimeStartup},
    storage::file_manager::FileManager,
};
use serde_json::{Value, json};

struct Fixture {
    _root: tempfile::TempDir,
    app: AppState,
    node: NodeState,
    view: tauri::WebviewWindow<tauri::test::MockRuntime>,
    scope: Scope,
}
impl Fixture {
    fn new() -> Self {
        Self::with_owner("owner")
    }
    fn with_owner(owner: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let app = AppState::new(AuthService::new(Arc::new(IdentityManager::new(
            FileManager::new(root.path().to_owned()),
        ))));
        app.session().set(
            "session".into(),
            User {
                user_id: owner.into(),
                account_login_name: None,
                name: "Owner".into(),
                display_name: "Owner".into(),
                address: "fixture".into(),
                created_at: 0,
                last_seen: 0,
                is_online: true,
            },
            "pw".into(),
        );
        let node = NodeState::empty();
        let host = ReceptionHostState::default();
        let authority = RuntimeAuthority::request(
            app.session().clone(),
            app.session().capture().unwrap(),
            node.clone(),
        )
        .unwrap();
        let scope = tauri::async_runtime::block_on(async {
            let permit = authority.begin().await.unwrap();
            let runtime = NodeRuntime::start_owned(
                RuntimeStartup::bounded(RuntimeConfig {
                    base_dir: root.path(),
                    account_id: owner,
                    display_name: "Owner",
                    password: "pw",
                    discovery_port: 0,
                    post_office_enabled: false,
                    candidate_source: None,
                }),
                |identity| {
                    authority.observe_identity(identity).unwrap();
                    Ok(())
                },
                |launch| launch("Owner"),
            )
            .await
            .unwrap();
            assert!(runtime.handle().bounded_delivery());
            let scope = Scope {
                owner: owner.into(),
                account_id: runtime.account_id().into(),
                device_id: runtime.user_id().into(),
                runtime_id: authority.runtime_id().unwrap(),
            };
            assert!(permit.install(runtime).await);
            scope
        });
        host.install(scope.clone());
        let mock = tauri::test::mock_builder()
            .manage(app.clone())
            .manage(app.app_lock().clone())
            .manage(node.clone())
            .manage(host)
            .invoke_handler(tauri::generate_handler![
                owner_reception_page,
                owner_reception_ack,
                super::snapshot::load_reception_snapshot,
                super::snapshot::save_reception_snapshot,
                crate::message_visibility::load_hidden_messages,
                crate::message_visibility::set_message_hidden,
                crate::owner_commands::owner_follow_ups,
                crate::owner_commands::owner_set_follow_up,
                crate::owner_commands::owner_follow_up_previews,
                crate::chat_commands::peer_profile_avatar,
                crate::app_lock::lock_app
            ])
            .build(tauri::test::mock_context(tauri::test::noop_assets()))
            .unwrap();
        let view = tauri::WebviewWindowBuilder::new(&mock, "main", Default::default())
            .build()
            .unwrap();
        Self {
            _root: root,
            app,
            node,
            view,
            scope,
        }
    }
    fn invoke(&self, command: &str, body: Value) -> Result<Value, Value> {
        tauri::test::get_ipc_response(
            &self.view,
            tauri::webview::InvokeRequest {
                cmd: command.into(),
                callback: tauri::ipc::CallbackFn(0),
                error: tauri::ipc::CallbackFn(1),
                url: if cfg!(windows) {
                    "http://tauri.localhost"
                } else {
                    "tauri://localhost"
                }
                .parse()
                .unwrap(),
                body: tauri::ipc::InvokeBody::Json(body),
                headers: Default::default(),
                invoke_key: tauri::test::INVOKE_KEY.into(),
            },
        )
        .map(|body| body.deserialize().unwrap())
    }
    fn pull(&self, after: Value, reset: bool) -> Result<Value, Value> {
        self.invoke(
            "owner_reception_page",
            json!({"scope":self.scope,"after":after,"through":null,"reset":reset}),
        )
    }
    fn ack(&self, page: &Value) -> Result<Value, Value> {
        self.invoke("owner_reception_ack", json!({"scope":self.scope,"token":page["token"],"after":page["after"],"next":page["next"]}))
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        tauri::async_runtime::block_on(async {
            let runtime = self.node.0.write().await.take();
            if let Some(runtime) = runtime {
                runtime.stop().await;
            }
        });
    }
}

#[test]
fn registered_pull_and_ack_keep_one_page_and_fence_replaced_owner_and_app_lock() {
    let fixture = Fixture::new();
    let first = fixture.pull(Value::Null, true).unwrap();
    assert_eq!(first["scope"], json!(fixture.scope));
    assert!(fixture.pull(first["next"].clone(), false).is_err());
    let mut forged = first.clone();
    forged["token"] = json!("unissued");
    assert!(fixture.ack(&forged).is_err());
    fixture.ack(&first).unwrap();
    // A delayed duplicate of the previous ACK cannot clear this later page.
    let second = fixture.pull(first["next"].clone(), false).unwrap();
    fixture.ack(&first).unwrap();
    assert!(fixture.pull(second["next"].clone(), false).is_err());
    fixture.ack(&second).unwrap();
    fixture.invoke("lock_app", json!({})).unwrap();
    assert!(fixture.pull(second["next"].clone(), false).is_err());
    assert!(fixture.ack(&second).is_err());
    fixture.app.session().clear();
    assert!(fixture.pull(second["next"].clone(), true).is_err());
}

#[test]
fn duplicate_ack_after_failed_reset_keeps_reset_domains_and_profile_cursor() {
    let fixture = Fixture::new();
    let first = fixture.pull(Value::Null, true).unwrap();
    fixture.ack(&first).unwrap();
    assert!(
        fixture
            .pull(json!({"epoch":"bad", "sequence":"0"}), true)
            .is_err()
    );
    assert_eq!(fixture.ack(&first).unwrap(), json!(true));
    let retry = fixture.pull(first["next"].clone(), false).unwrap();
    assert!(
        retry["receipts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["event"]["kinds"] == json!(["state"]))
    );
    fixture.ack(&retry).unwrap();
}

#[test]
fn domain_pages_ack_only_observed_kinds_and_empty_progress_do_not_invent_state() {
    let fixture = Fixture::new();
    let first = fixture.pull(Value::Null, true).unwrap();
    assert!(
        first["receipts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["event"]["kinds"] == json!(["state"]))
    );
    fixture.ack(&first).unwrap();
    let empty = fixture.pull(first["next"].clone(), false).unwrap();
    assert!(
        !empty["receipts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["kind"] == "state")
    );
    wake(fixture.view.app_handle(), &fixture.scope);
    assert_eq!(fixture.ack(&empty).unwrap(), json!(true));
    let empty = fixture.pull(empty["next"].clone(), false).unwrap();
    assert!(
        !empty["receipts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["kind"] == "state")
    );
    assert_eq!(fixture.ack(&empty).unwrap(), json!(false));
    let pulse = |kind| {
        crate::events::emit_node_state_changed(
            fixture.view.app_handle(),
            crate::events::NodeStateChangedEvent {
                owner: fixture.scope.owner.clone(),
                account_id: fixture.scope.account_id.clone(),
                device_id: fixture.scope.device_id.clone(),
                kind,
            },
        )
    };
    pulse("roster");
    let roster = fixture.pull(empty["next"].clone(), false).unwrap();
    assert!(
        roster["receipts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["event"]["kinds"] == json!(["roster"]))
    );
    pulse("roster");
    pulse("delivery");
    assert_eq!(fixture.ack(&roster).unwrap(), json!(true));
    let next = fixture.pull(roster["next"].clone(), false).unwrap();
    assert!(
        next["receipts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["event"]["kinds"] == json!(["roster", "delivery"]))
    );
    fixture.ack(&next).unwrap();
    progress(
        fixture.view.app_handle(),
        &fixture.scope,
        crate::events::FileProgressEvent {
            file_conv: "file".into(),
            direction: "receive",
            done: 1,
            total: 2,
        },
    );
    let next = fixture.pull(next["next"].clone(), false).unwrap();
    assert!(
        next["receipts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["kind"] == "progress")
    );
    assert!(
        !next["receipts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["kind"] == "state")
    );
    fixture.ack(&next).unwrap();
}

#[test]
fn selected_avatar_ipc_preserves_clear_and_rejects_retired_owner() {
    let fixture = Fixture::new();
    let body = json!({"owner":"owner","accountId":fixture.scope.account_id});
    let absent = fixture
        .invoke(
            "peer_profile_avatar",
            json!({"owner":"owner","accountId":"00".repeat(16)}),
        )
        .unwrap();
    assert_eq!(absent, Value::Null);
    for avatar in [Some(b"data:image/png;base64,selected".to_vec()), None] {
        tauri::async_runtime::block_on(async {
            fixture
                .node
                .0
                .read()
                .await
                .as_ref()
                .unwrap()
                .handle()
                .set_avatar(avatar.clone())
                .await
                .unwrap();
        });
        let selected = fixture.invoke("peer_profile_avatar", body.clone()).unwrap();
        assert_eq!(selected["account_id"], fixture.scope.account_id);
        assert_eq!(
            selected["avatar"],
            json!(avatar.map(|bytes| String::from_utf8(bytes).unwrap()))
        );
    }
    fixture.invoke("lock_app", json!({})).unwrap();
    assert!(fixture.invoke("peer_profile_avatar", body.clone()).is_err());
    fixture.app.session().clear();
    assert!(fixture.invoke("peer_profile_avatar", body).is_err());
}

#[test]
fn renderer_reload_replays_current_profiles_and_replaces_only_its_scoped_page() {
    let fixture = Fixture::new();
    tauri::async_runtime::block_on(async {
        fixture
            .node
            .0
            .read()
            .await
            .as_ref()
            .unwrap()
            .handle()
            .set_avatar(Some(b"data:image/png;base64,fixture".to_vec()))
            .await
            .unwrap();
    });
    let first = fixture.pull(Value::Null, true).unwrap();
    assert!(
        first["receipts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|receipt| receipt["kind"] == "profile")
    );
    let resumed = fixture.pull(first["next"].clone(), true).unwrap();
    assert_ne!(first["token"], resumed["token"]);
    assert!(fixture.ack(&first).is_err());
    fixture.ack(&resumed).unwrap();
    let unchanged = fixture.pull(resumed["next"].clone(), false).unwrap();
    assert!(
        !unchanged["receipts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|receipt| receipt["kind"] == "profile")
    );
    fixture.ack(&unchanged).unwrap();
    let reloaded = fixture.pull(unchanged["next"].clone(), true).unwrap();
    assert!(
        reloaded["receipts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|receipt| receipt["kind"] == "profile")
    );
    let stale_scope = Scope {
        runtime_id: "retired".into(),
        ..fixture.scope.clone()
    };
    assert!(
        fixture
            .invoke(
                "owner_reception_page",
                json!({"scope":stale_scope,"after":reloaded["next"],"through":null,"reset":true})
            )
            .is_err()
    );
    fixture.ack(&reloaded).unwrap();
}

#[test]
fn native_profile_commits_markers_and_receipt_ledger_across_runtime_reinstallation() {
    let accounts = crate::data_dir().join("accounts");
    std::fs::create_dir_all(&accounts).unwrap();
    let dir = tempfile::Builder::new()
        .prefix("view-state-test-")
        .tempdir_in(accounts)
        .unwrap();
    let owner = dir.path().file_name().unwrap().to_str().unwrap();
    let fixture = Fixture::with_owner(owner);
    let load = |legacy: Value| {
        fixture.invoke(
            "load_hidden_messages",
            json!({"owner":owner,"legacy":legacy}),
        )
    };
    let edit = |id: &str, hidden| {
        fixture.invoke(
            "set_message_hidden",
            json!({"owner":owner,"conversation":"channel:team","message":id,"hidden":hidden}),
        )
    };
    assert_eq!(load(Value::Null).unwrap(), Value::Null);
    assert!(edit("first", true).is_err());
    let old = json!([["channel:team", "legacy"]]);
    assert_eq!(load(old.clone()).unwrap(), old);
    edit("first", true).unwrap();
    edit("first", true).unwrap();
    edit("legacy", false).unwrap();
    assert_eq!(load(old).unwrap(), json!([["channel:team", "first"]]));
    assert!(edit("", true).is_err());
    assert!(
        fixture
            .invoke(
                "load_hidden_messages",
                json!({"owner":"other","legacy":null})
            )
            .is_err()
    );
    let read = || fixture.invoke("load_reception_snapshot", json!({"scope":fixture.scope}));
    let save = |s: &str| {
        fixture.invoke(
            "save_reception_snapshot",
            json!({"scope":fixture.scope,"encoded":s}),
        )
    };
    assert_eq!(read().unwrap(), Value::Null);
    let page = fixture.pull(Value::Null, true).unwrap();
    let snapshot=json!({"cursor":page["next"], "ledger":{}, "unread":{"channel:team":1},"reception":{},"pendingUnknownUnread":{},"historyFullBaselines":[],"overflowUnread":{}}).to_string();
    // A well-formed cursor alone cannot authorize an acknowledgement.
    let valid: Value = serde_json::from_str(&snapshot).unwrap();
    assert!(save(&json!({"cursor":page["next"]}).to_string()).is_err());
    assert!(
        fixture
            .view
            .state::<ReceptionHostState>()
            .0
            .lock()
            .unwrap()
            .as_ref()
            .unwrap()
            .saved_cursor
            .is_none()
    );
    save(&snapshot).unwrap();
    for (field, value) in [
        ("unread", json!({"peer":-1})),
        ("overflowUnread", json!({"":1})),
        (
            "pendingUnknownUnread",
            json!({"peer":9_007_199_254_740_992_u64}),
        ),
        ("historyFullBaselines", json!(["😀".repeat(101)])),
        ("reception", json!({"peer":{"phase":"done","received":1}})),
        (
            "ledger",
            json!({"peer":{"event":{"seen":true,"late":false,"messageAliases":null}}}),
        ),
    ] {
        let mut broken = valid.clone();
        broken[field] = value;
        assert!(
            save(&broken.to_string()).is_err(),
            "accepted malformed {field}"
        );
    }
    assert_eq!(read().unwrap(), json!(snapshot));
    fixture.ack(&page).unwrap();
    fixture
        .view
        .state::<ReceptionHostState>()
        .install(fixture.scope.clone());
    assert_eq!(read().unwrap(), json!(snapshot));
    assert!(save("{}").is_err());
    assert!(
        save(&json!({"cursor":{"epoch":"00".repeat(16),"sequence":"99"}}).to_string()).is_err()
    );
    assert_eq!(read().unwrap(), json!(snapshot));
    fixture.invoke("lock_app", json!({})).unwrap();
    assert!(edit("first", false).is_err());
    assert!(load(Value::Null).is_err());
    assert!(save(&snapshot).is_err());
    assert!(read().is_err());
}

#[test]
fn follow_ups_keep_only_references_across_reopen_and_recheck_authority() {
    let accounts = crate::data_dir().join("accounts");
    std::fs::create_dir_all(&accounts).unwrap();
    let dir = tempfile::Builder::new()
        .prefix("follow-ups-")
        .tempdir_in(accounts)
        .unwrap();
    let owner = dir.path().file_name().unwrap().to_str().unwrap();
    let fixture = Fixture::with_owner(owner);
    let (channel, id) = tauri::async_runtime::block_on(async {
        let handle = fixture.node.0.read().await.as_ref().unwrap().handle();
        // A legacy group's background migration can invalidate the message
        // lookup between reading history and flagging the reference over IPC.
        let channel = handle
            .create_account_channel_invited_if("follow-up group", vec![], |commit| commit())
            .await
            .unwrap();
        assert_eq!(
            handle.channel_owner_account_id(channel),
            Some(handle.account_id()),
            "the follow-up group must have desktop account authority before sending"
        );
        handle
            .send_channel_message(channel, b"private original")
            .await
            .unwrap();
        let id = handle.channel_history(channel, 1).unwrap()[0].id;
        (hex::encode(channel.as_bytes()), hex::encode(id.as_bytes()))
    });
    let reference = json!({"kind":"channel","target":channel,"message_id":id});
    let load = || fixture.invoke("owner_follow_ups", json!({"owner":owner}));
    let set = |flagged: bool| {
        fixture.invoke(
            "owner_set_follow_up",
            json!({"owner":owner,"reference":reference,"flagged":flagged}),
        )
    };
    let previews = || {
        fixture.invoke(
            "owner_follow_up_previews",
            json!({"owner":owner,"references":[reference]}),
        )
    };
    assert_eq!(load().unwrap(), json!([]));
    assert!(previews().is_err());
    assert_eq!(set(true).unwrap(), json!([reference]));
    assert_eq!(set(true).unwrap(), json!([reference]));
    assert_eq!(load().unwrap(), json!([reference]));
    let stored = std::fs::read(dir.path().join("message-follow-ups-v1.json")).unwrap();
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&stored).unwrap(),
        json!([reference])
    );
    assert_eq!(previews().unwrap()[0]["text"], "private original");
    assert!(
        fixture
            .invoke("owner_follow_ups", json!({"owner":"other"}))
            .is_err()
    );
    let missing = json!({"kind":"channel","target":channel,"message_id":"b".repeat(64)});
    assert!(
        fixture
            .invoke(
                "owner_set_follow_up",
                json!({"owner":owner,"reference":missing,"flagged":true}),
            )
            .is_err()
    );
    assert_eq!(set(false).unwrap(), json!([]));
    assert_eq!(load().unwrap(), json!([]));
    fixture.invoke("lock_app", json!({})).unwrap();
    assert!(set(true).is_err() && load().is_err() && previews().is_err());
}
