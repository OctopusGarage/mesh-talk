use super::*;
use mesh_talk_core::node::SyncCategory;

fn set_remote(session: &MobileSession, key: &str, value: Option<&str>) {
    session
        .access(|state, _| {
            state
                .node
                .set_account_preference(
                    SyncCategory::Appearance,
                    key.into(),
                    value.map(String::from),
                )
                .unwrap();
            Ok(())
        })
        .unwrap()
}

fn stored(session: &MobileSession, key: &str) -> Option<String> {
    session
        .access(|state, _| {
            Ok(state
                .node
                .account_preferences(SyncCategory::Appearance)
                .into_iter()
                .find(|row| row.key == key)
                .and_then(|row| row.value))
        })
        .unwrap()
}

fn choose(
    session: &MobileSession,
    field: AppearanceField,
    value: Option<&str>,
) -> Result<PhoneAppearance> {
    session.set_appearance(
        session.identity()?.account_id,
        field,
        value.map(String::from),
    )
}

#[test]
fn local_choices_survive_offline_unlock_and_wait_for_appearance_consent() {
    use AppearanceField::*;
    let dir = tempfile::tempdir().unwrap();
    let active = create(&dir, "Traveler");
    assert_eq!(active.appearance().unwrap().language, None);
    assert!(!active.device_overview().unwrap().appearance_enabled);
    assert_eq!(
        choose(&active, Language, Some("zh-Hant"))
            .unwrap()
            .language
            .as_deref(),
        Some("zh-Hant")
    );
    assert_eq!(
        choose(&active, Theme, Some("oled"))
            .unwrap()
            .theme
            .as_deref(),
        Some("oled")
    );
    assert_eq!(stored(&active, "language"), None);
    assert_eq!(stored(&active, "theme"), None);
    active.lock().unwrap();
    let current =
        MobileSession::open(dir.path().display().to_string(), PASSWORD.into(), None).unwrap();
    let appearance = current.appearance().unwrap();
    assert_eq!(appearance.language.as_deref(), Some("zh-Hant"));
    assert_eq!(appearance.theme.as_deref(), Some("oled"));
    set_remote(&current, "theme", Some("light"));
    assert_eq!(current.appearance().unwrap().theme.as_deref(), Some("oled"));
    current
        .set_sync_category(SyncOption::Appearance, true)
        .unwrap();
    assert_eq!(current.appearance().unwrap().theme.as_deref(), Some("oled"));
    assert_eq!(stored(&current, "theme").as_deref(), Some("oled"));
    assert_eq!(stored(&current, "language").as_deref(), Some("zh-Hant"));
    current
        .set_sync_category(SyncOption::Appearance, false)
        .unwrap();
    set_remote(&current, "language", Some("es"));
    assert_eq!(
        current.appearance().unwrap().language.as_deref(),
        Some("zh-Hant")
    );
    current
        .set_sync_category(SyncOption::Appearance, true)
        .unwrap();
    assert_eq!(
        current.appearance().unwrap().language.as_deref(),
        Some("es")
    );
}

#[test]
fn mobile_defaults_do_not_publish_or_erase_unsupported_desktop_appearance() {
    use AppearanceField::*;
    let dir = tempfile::tempdir().unwrap();
    let active = create(&dir, "Alice");
    active
        .set_sync_category(SyncOption::Appearance, true)
        .unwrap();
    active.appearance().unwrap();
    assert_eq!(stored(&active, "language"), None);
    assert_eq!(stored(&active, "theme"), None);
    set_remote(&active, "theme", Some("dark"));
    assert_eq!(active.appearance().unwrap().theme.as_deref(), Some("dark"));
    set_remote(&active, "theme", Some("private.desktop.pack"));
    assert_eq!(active.appearance().unwrap().theme.as_deref(), Some("dark"));
    assert_eq!(
        stored(&active, "theme").as_deref(),
        Some("private.desktop.pack")
    );
    assert!(choose(&active, Language, Some("fr")).is_err());
    assert!(choose(&active, Theme, Some("private.desktop.pack")).is_err());
    assert!(
        active
            .set_appearance("ff".repeat(16), Theme, Some("light".into()))
            .is_err()
    );
    assert_eq!(choose(&active, Theme, None).unwrap().theme, None);
    assert_eq!(
        stored(&active, "theme").as_deref(),
        Some("private.desktop.pack")
    );
    set_remote(&active, "theme", Some("light"));
    assert_eq!(active.appearance().unwrap().theme.as_deref(), Some("light"));
    set_remote(&active, "theme", None);
    assert_eq!(active.appearance().unwrap().theme, None);
}

#[test]
fn language_follows_only_the_selected_user_and_explicit_system_override_survives_reopen() {
    use AppearanceField::*;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().display().to_string();
    let active = MobileSession::register(
        path.clone(),
        "alice".into(),
        PASSWORD.into(),
        "Alice".into(),
    )
    .unwrap();
    active
        .set_sync_category(SyncOption::Appearance, true)
        .unwrap();
    for locale in ["en", "es", "pt-BR", "ja", "ko", "zh-Hans", "zh-Hant", "yue"] {
        assert_eq!(
            choose(&active, Language, Some(locale))
                .unwrap()
                .language
                .as_deref(),
            Some(locale)
        );
        assert_eq!(stored(&active, "language").as_deref(), Some(locale));
    }
    assert_eq!(choose(&active, Language, None).unwrap().language, None);
    assert_eq!(stored(&active, "language").as_deref(), Some("yue"));
    active.lock().unwrap();
    let bob =
        MobileSession::register(path.clone(), "bob".into(), PASSWORD.into(), "Bob".into()).unwrap();
    assert_eq!(bob.appearance().unwrap().language, None);
    choose(&bob, Language, Some("ko")).unwrap();
    bob.lock().unwrap();
    let reopened = MobileSession::sign_in(path, "alice".into(), PASSWORD.into(), None).unwrap();
    assert_eq!(reopened.appearance().unwrap().language, None);
    assert_eq!(stored(&reopened, "language").as_deref(), Some("yue"));
    set_remote(&reopened, "language", Some("es"));
    assert_eq!(
        reopened.appearance().unwrap().language.as_deref(),
        Some("es")
    );
}

#[test]
fn a_lost_local_ack_does_not_republish_the_same_choice() {
    let dir = tempfile::tempdir().unwrap();
    let active = create(&dir, "Traveler");
    choose(&active, AppearanceField::Theme, Some("dark")).unwrap();
    let version = |phone: &MobileSession| {
        phone
            .access(|state, _| {
                Ok(state
                    .node
                    .account_preference(SyncCategory::Appearance, "theme")
                    .unwrap()
                    .revision)
            })
            .unwrap()
    };
    // Simulate process death after Core persisted the value but the local
    // snapshot still has the edit marked pending.
    set_remote(&active, "theme", Some("dark"));
    let first = version(&active);
    active.lock().unwrap();
    let reopened =
        MobileSession::open(dir.path().display().to_string(), PASSWORD.into(), None).unwrap();
    reopened
        .set_sync_category(SyncOption::Appearance, true)
        .unwrap();
    assert_eq!(
        reopened.appearance().unwrap().theme.as_deref(),
        Some("dark")
    );
    assert_eq!(first, version(&reopened));
    set_remote(&reopened, "theme", Some("light"));
    assert_eq!(
        reopened.appearance().unwrap().theme.as_deref(),
        Some("light")
    );
}

#[test]
fn corrupt_local_appearance_cannot_overwrite_account_values_or_block_chat() {
    let dir = tempfile::tempdir().unwrap();
    let active = create(&dir, "Alice");
    let id = active.identity().unwrap().account_id;
    active
        .set_sync_category(SyncOption::Appearance, true)
        .unwrap();
    choose(&active, AppearanceField::Theme, Some("oled")).unwrap();
    active.lock().unwrap();
    let path = dir.path().join(format!("profile/appearance-{id}.log"));
    assert!(path.is_file());
    std::fs::write(&path, b"damaged").unwrap();
    let reopened =
        MobileSession::open(dir.path().display().to_string(), PASSWORD.into(), None).unwrap();
    assert_eq!(reopened.appearance(), Err(MobileError::Profile));
    assert!(choose(&reopened, AppearanceField::Theme, Some("dark")).is_err());
    assert_eq!(std::fs::read(path).unwrap(), b"damaged");
    assert_eq!(stored(&reopened, "theme").as_deref(), Some("oled"));
    reopened
        .send(id.clone(), "Notes".into(), None, "da".repeat(32))
        .unwrap();
    assert_eq!(reopened.history(id, 1).unwrap()[0].text, "Notes");
    reopened.lock().unwrap();
}
