use super::*;
use serial_test::serial;
use tempfile::TempDir;

#[test]
pub(crate) fn backup_retention_prefers_settings_edit_field() {
    let mut app = VapourflyApp::new(None, false);
    app.backup_retention_edit = "1".into();
    assert_eq!(app.backup_retention(), 1);
    app.backup_retention_edit = "not-a-number".into();
    // Falls back to config or default when edit is invalid.
    let expected = app
        .config
        .as_ref()
        .map(|c| c.backup_retention_count)
        .unwrap_or(vapourfly_core::write::DEFAULT_BACKUP_RETENTION);
    assert_eq!(app.backup_retention(), expected);
    app.backup_retention_edit = "7".into();
    assert_eq!(
        app.backup_retention(),
        7,
        "Settings UI retention must drive write commit retention"
    );
}

#[test]
pub(crate) fn app_settings_fields_initialized() {
    let app = VapourflyApp::new(None, false);
    // Fields mirror config.toml, so a fresh app has nothing to save.
    assert!(!app.settings_dirty());
    assert!(!app.allow_steam_running);
    assert!(app.settings_save_msg.is_none());
}

#[test]
fn settings_are_dirty_only_after_an_edit() {
    let mut app = VapourflyApp::new(None, true);
    assert!(!app.settings_dirty());
    assert!(
        app.changed_settings().is_empty(),
        "{:?}",
        app.changed_settings()
    );

    let original = app.cc_edit.clone();
    app.cc_edit = "JP".into();
    assert_eq!(
        app.changed_settings(),
        vec![(ConfigField::Cc, Some("JP".to_string()))]
    );

    app.cc_edit = format!("  {original} ");
    assert!(!app.settings_dirty(), "whitespace alone is not a change");

    app.steam_dir_edit.clear();
    assert_eq!(
        app.changed_settings(),
        vec![(ConfigField::SteamDir, None)],
        "clearing a field unsets it so detection applies again"
    );
}

#[test]
fn update_install_refuses_unsaved_playlist_or_settings_changes() {
    let mut app = VapourflyApp::new(None, false);
    app.playlist_edit_name = "Draft".into();
    app.start_update_install();
    assert!(!app.update_installing);
    assert!(
        app.error
            .as_deref()
            .is_some_and(|e| e.contains("unsaved playlist or settings"))
    );
}

#[test]
fn settings_fields_trim_and_treat_empty_as_unset() {
    let fields = settings_fields(" /steam ", "", "us", " ", "7", "  ");
    assert_eq!(
        fields,
        vec![
            (ConfigField::SteamDir, Some("/steam".to_string())),
            (ConfigField::Account, None),
            (ConfigField::Cc, Some("us".to_string())),
            (ConfigField::Lang, None),
            (ConfigField::BackupRetentionCount, Some("7".to_string())),
            (ConfigField::SteamApiKey, None),
        ]
    );
}

#[test]
pub(crate) fn start_dry_run_does_not_arm_backup_restore() {
    let fixtures =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/fixtures/steam_minimal");
    let mut app = VapourflyApp::new(Some(fixtures), false);
    let path = PathBuf::from("missing-backup.json");
    app.start_dry_run(PendingAction::BackupRestore(path));
    assert!(!app.dry_run_loading);
    assert!(app.dry_run_job_id.is_none());
    assert!(app.pending_action.is_none());
    assert!(!app.show_confirm_dialog);
    app.tick();
    assert!(app.pending_action.is_none());
    assert!(!app.show_confirm_dialog);
}

#[test]
pub(crate) fn begin_backup_restore_survives_tick_until_confirm() {
    let fixtures =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/fixtures/steam_minimal");
    let mut app = VapourflyApp::new(Some(fixtures), false);
    let path = PathBuf::from("missing-backup.json");
    app.begin_backup_restore(path.clone());
    assert!(app.show_confirm_dialog);
    assert!(!app.dry_run_loading);
    assert!(app.dry_run_plan.is_none());
    assert!(matches!(
        app.pending_action,
        Some(PendingAction::BackupRestore(ref p)) if p == &path
    ));
    app.tick();
    assert!(app.show_confirm_dialog);
    assert!(matches!(
        app.pending_action,
        Some(PendingAction::BackupRestore(ref p)) if p == &path
    ));
}

#[test]
pub(crate) fn begin_backup_restore_is_blocked_in_demo() {
    let mut app = VapourflyApp::new(None, true);
    app.begin_backup_restore(PathBuf::from("missing-backup.json"));
    assert!(!app.show_confirm_dialog);
    assert!(app.pending_action.is_none());
    assert!(
        app.error
            .as_deref()
            .is_some_and(|e| e.contains("demo mode"))
    );
}

#[test]
#[serial]
pub(crate) fn backup_restore_confirm_clears_leftover_dry_run_plan() {
    // Ticket 09: Restore must not commit a stale junk/playlist dry-run.
    WRITE_RESULT.clear();

    let temp_dir = TempDir::new().unwrap();
    let target_path = temp_dir.path().join("cloud-storage-namespace-1.json");
    std::fs::write(&target_path, "[]").unwrap();
    let cloud = vapourfly_core::steam::read_cloud_storage(&target_path).unwrap();
    let stale_plan = vapourfly_core::write::preview(
        &cloud,
        vec![WriteOp::UpsertCollection {
            id: "junk".into(),
            added: vec![730],
            removed: vec![],
        }],
        target_path.clone(),
    )
    .unwrap();

    let fixtures =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/fixtures/steam_minimal");
    let mut app = VapourflyApp::new(Some(fixtures), false);
    app.dry_run_plan = Some(stale_plan);
    app.pending_action = Some(PendingAction::BackupRestore(
        temp_dir.path().join("missing-backup.json"),
    ));
    app.allow_steam_running = true;

    app.execute_pending_action();

    // Plan must be dropped so restore takes the legacy path.
    assert!(app.dry_run_plan.is_none());

    let result = poll_write_result(&app);
    // Must be a restore failure, not a successful plan commit of junk.
    let err = result.expect_err("expected restore to fail for missing backup");
    assert!(
        err.contains("Restore failed") || err.contains("Safety check"),
        "unexpected error: {err}"
    );
    // Stale plan target must remain untouched.
    assert_eq!(std::fs::read_to_string(&target_path).unwrap(), "[]");
}

#[test]
pub(crate) fn settings_can_refresh_detected_accounts_from_fixture() {
    let fixtures =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/fixtures/steam_minimal");
    let mut app = VapourflyApp::new(Some(fixtures), false);

    app.refresh_detected_accounts();

    assert_eq!(app.detected_accounts.len(), 1);
    assert_eq!(
        app.detected_accounts[0].account_name,
        "vapourfly_fixture_user"
    );
    assert_eq!(app.detected_accounts[0].persona_name, "Vapourfly Fixture");
    assert!(app.detected_accounts[0].most_recent);
}

#[test]
fn startup_loads_accounts_for_the_sidebar_profile() {
    let fixtures =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/fixtures/steam_minimal");
    let mut app = VapourflyApp::new(Some(fixtures), false);

    app.load_accounts_quietly();

    let active = app.active_account().expect("fixture account");
    assert_eq!(active.persona_name, "Vapourfly Fixture");
    assert!(app.error.is_none());
}

#[test]
fn account_refresh_keeps_background_poll_alive() {
    let mut app = VapourflyApp::new(None, true);
    app.activity_loading = true;
    assert!(app.has_background_work());
}

#[test]
fn active_account_prefers_configured_then_most_recent() {
    let account = |id: &str, name: &str, persona: &str, recent: bool| SteamAccount {
        steam_id64: id.into(),
        account_name: name.into(),
        persona_name: persona.into(),
        most_recent: recent,
    };
    let mut app = VapourflyApp::new(None, true);
    app.detected_accounts = vec![
        account("76561198000000001", "alpha", "Alpha", false),
        account("76561198000000002", "bravo", "Bravo", true),
    ];

    app.config.as_mut().unwrap().account = None;
    assert_eq!(app.active_account().unwrap().account_name, "bravo");

    app.config.as_mut().unwrap().account = Some("76561198000000001".into());
    assert_eq!(app.active_account().unwrap().account_name, "alpha");

    app.config.as_mut().unwrap().account = Some("ALPHA".into());
    assert_eq!(app.active_account().unwrap().account_name, "alpha");

    app.account_edit = "bravo".into();
    assert_eq!(app.active_account().unwrap().account_name, "alpha");

    app.config.as_mut().unwrap().account = Some("nobody".into());
    assert!(app.active_account().is_none());

    app.detected_accounts.clear();
    assert!(app.active_account().is_none());
}

#[test]
pub(crate) fn setup_diagnostics_reports_fixture_mode() {
    let fixtures =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/fixtures/steam_minimal");
    let mut app = VapourflyApp::new(Some(fixtures), false);
    app.run_setup_diagnostics();
    let report = app.setup_diagnostics.expect("diagnostics report");
    assert!(report.contains("Vapourfly Setup Diagnostics"));
    assert!(report.contains("Fixtures: enabled"));
    assert!(report.contains("Cloud storage: available"));
}

#[test]
pub(crate) fn export_diagnostics_writes_json_file() {
    let temp_dir = TempDir::new().unwrap();
    let export_path = temp_dir.path().join("diagnostics.json");
    let mut app = VapourflyApp::new(None, false);
    app.diagnostics_export_path = export_path.to_string_lossy().to_string();

    app.export_diagnostics().unwrap();

    let exported: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&export_path).unwrap()).unwrap();
    assert_eq!(exported["version"], env!("CARGO_PKG_VERSION"));
    assert!(exported["timestamp"].is_string());
}
