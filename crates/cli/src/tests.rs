use super::*;

#[test]
fn account_and_credential_output_omits_private_values_even_when_verbose() {
    const CHILD: &str = "VAPOURFLY_TEST_PRIVATE_OUTPUT_CHILD";
    const KEY: &str = concat!("1234567890abcdef", "1234567890ab9e7b");
    if let Some(root) = std::env::var_os(CHILD) {
        let root = PathBuf::from(root);
        let fixtures =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/fixtures/steam_minimal");
        for verbose in [false, true] {
            let mut cli = Cli::try_parse_from([
                "vapourfly",
                "--steam-dir",
                fixtures.to_str().unwrap(),
                "--offline",
                "accounts",
                "list",
            ])
            .unwrap();
            cli.verbose = verbose;
            cmd_accounts_list(&cli).unwrap();
            cmd_doctor(&cli).unwrap();
            cmd_settings_show(&cli, OutputFormat::Table).unwrap();
            cmd_settings_show(&cli, OutputFormat::Json).unwrap();
        }
        // Unix HOME/XDG isolate the actual config writer; Windows Known
        // Folders cannot be redirected safely by these environment values.
        #[cfg(unix)]
        {
            assert!(config::config_file_path().unwrap().starts_with(root));
            cmd_settings_set("steam_api_key".into(), KEY.into()).unwrap();
            cmd_settings_set("account".into(), "vapourfly_fixture_user".into()).unwrap();
        }
        #[cfg(not(unix))]
        let _ = root;
        return;
    }

    let root = tempfile::tempdir().unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "tests::account_and_credential_output_omits_private_values_even_when_verbose",
            "--nocapture",
        ])
        .env(CHILD, root.path())
        .env("HOME", root.path())
        .env("XDG_CONFIG_HOME", root.path().join("config"))
        .env("XDG_CACHE_HOME", root.path().join("cache"))
        .env("XDG_DATA_HOME", root.path().join("data"))
        .env("VAPOURFLY_ACCOUNT", "vapourfly_fixture_user")
        .env("VAPOURFLY_STEAM_API_KEY", KEY)
        .env_remove("VAPOURFLY_STEAM_DIR")
        .output()
        .unwrap();
    assert!(output.status.success(), "private-output child failed");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(text.contains("Steam account detected *"));
    assert!(text.contains("Accounts:      detected"));
    assert!(text.contains("Selected:      account detected"));
    assert!(text.contains("\"account\": \"configured\""));
    assert!(text.contains("\"has_steam_api_key\": true"));
    for private in [
        "Vapourfly Fixture",
        "vapourfly_fixture_user",
        "76561198000000000",
        "***0000",
        KEY,
        "9e7b",
    ] {
        assert!(!text.contains(private), "private value reached CLI output");
    }
}

fn personal_test_paths(root: &Path) -> PersonalPaths {
    PersonalPaths {
        cache: root.join("cache"),
        story: root.join("story"),
        preferences: root.join("preferences"),
        playlists: root.join("playlists"),
    }
}

#[test]
fn personal_clear_cli_requires_explicit_scope_and_confirmation() {
    let root = tempfile::tempdir().unwrap();
    let paths = personal_test_paths(root.path());
    let fixtures =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/fixtures/steam_minimal");
    let id = "76561198000000000";
    let other = "76561198000000001";
    for scope in ["cached", "authored"] {
        for confirmed in [false, true] {
            let mut args = vec![
                "vapourfly",
                "--offline",
                "--fixtures",
                fixtures.to_str().unwrap(),
                "--account",
                id,
                "accounts",
                "clear",
                "--scope",
                scope,
            ];
            if confirmed {
                args.push("--confirm");
            }
            let cli = Cli::try_parse_from(args).unwrap();
            for account in [id, other] {
                vapourfly_core::preferences::set(
                    &paths.preferences,
                    account,
                    10,
                    Some(vapourfly_core::preferences::Choice::Interested),
                    1,
                )
                .unwrap();
            }
            let cache = vapourfly_api::cache::DiskCache::new(&paths.cache);
            let activity = cache.path_for(vapourfly_api::activity::SOURCE, id);
            std::fs::create_dir_all(activity.parent().unwrap()).unwrap();
            std::fs::write(&activity, b"unreadable-private-marker").unwrap();
            let Commands::Accounts {
                action:
                    AccountsAction::Clear {
                        scope: parsed,
                        confirm,
                    },
            } = &cli.command
            else {
                panic!("clear command");
            };
            clear_personal_with_paths(&cli, *parsed, *confirm, &paths).unwrap();
            assert_eq!(activity.exists(), !(confirmed && scope == "cached"));
            assert_eq!(
                paths.preferences.join(id).exists(),
                !(confirmed && scope == "authored")
            );
            assert!(paths.preferences.join(other).join("10.json").exists());
        }
    }
    assert!(Cli::try_parse_from(["vapourfly", "accounts", "clear", "--confirm"]).is_err());
}

#[test]
fn personal_inventory_cli_is_read_only_offline_and_exports_no_identifiers() {
    const CHILD: &str = "VAPOURFLY_TEST_INVENTORY_CHILD";
    if std::env::var_os(CHILD).is_some() {
        let root = tempfile::tempdir().unwrap();
        let paths = personal_test_paths(root.path());
        let fixtures =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/fixtures/steam_minimal");
        vapourfly_core::preferences::set(
            &paths.preferences,
            "76561198000000000",
            999999,
            Some(vapourfly_core::preferences::Choice::NotInterested),
            1,
        )
        .unwrap();
        let before =
            std::fs::read(paths.preferences.join("76561198000000000/999999.json")).unwrap();
        for format in ["json", "table"] {
            let cli = Cli::try_parse_from([
                "vapourfly",
                "--fixtures",
                fixtures.to_str().unwrap(),
                "--account",
                "76561198000000000",
                "--offline",
                "accounts",
                "inventory",
                "--format",
                format,
            ])
            .unwrap();
            let Commands::Accounts {
                action: AccountsAction::Inventory { format },
            } = &cli.command
            else {
                panic!("inventory command")
            };
            inventory_with_paths(&cli, *format, &paths).unwrap();
        }
        assert_eq!(
            std::fs::read(paths.preferences.join("76561198000000000/999999.json")).unwrap(),
            before
        );
        assert!(!paths.cache.exists());
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "tests::personal_inventory_cli_is_read_only_offline_and_exports_no_identifiers",
            "--nocapture",
        ])
        .env(CHILD, "1")
        .env("HOME", root.path())
        .env("XDG_CONFIG_HOME", root.path().join("config"))
        .env_remove("VAPOURFLY_ACCOUNT")
        .env_remove("VAPOURFLY_STEAM_DIR")
        .env_remove("VAPOURFLY_STEAM_API_KEY")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("disabled offline"));
    assert!(text.contains("Local preferences: 1 on-disk records"));
    assert!(text.contains("\"local_selection_grants_remote_permission\": false"));
    assert!(!text.contains("76561198000000000"));
    assert!(!text.contains("999999"));
    assert!(!text.contains("not_interested"));
}

#[test]
fn personal_evidence_selection_errors_do_not_export_private_diagnostics() {
    let root = tempfile::tempdir().unwrap();
    let steam = root.path().join("private-persona-marker");
    std::fs::create_dir_all(steam.join("config")).unwrap();
    let paths = personal_test_paths(root.path());
    let cli = Cli::try_parse_from([
        "vapourfly",
        "--fixtures",
        steam.to_str().unwrap(),
        "--account",
        "private-persona-marker",
        "accounts",
        "profile",
    ])
    .unwrap();
    let scan = ScanResult {
        games: vec![],
        warnings: vec![],
        steam_dir: String::new(),
        account: String::new(),
    };
    for (input, expected) in [
        (None, PersonalSelectionError::Discovery),
        (
            Some("private-persona-marker {"),
            PersonalSelectionError::Discovery,
        ),
        (
            Some(r#""users" { "76561198000000000" { "AccountName" "other" } }"#),
            PersonalSelectionError::Selection,
        ),
    ] {
        if let Some(text) = input {
            std::fs::write(steam.join("config/loginusers.vdf"), text).unwrap();
        }
        let Err(error) = personal_evidence_for_scan(&cli, &scan, &paths) else {
            panic!("invalid selection must fail, not produce empty evidence");
        };
        assert_eq!(
            error.downcast_ref::<PersonalSelectionError>(),
            Some(&expected)
        );
        assert_eq!(error.to_string(), expected.to_string());
        assert!(!format!("{error:?}").contains("private-persona-marker"));
        assert!(!error.to_string().contains("private-persona-marker"));
        assert!(error.source().is_none());
        for error in [
            profile_with_paths(&cli, OutputFormat::Json, &paths).unwrap_err(),
            recommend_with_paths(
                &cli,
                RecommendArgs {
                    minutes: 120,
                    finish_short_game: false,
                    count: 5,
                    deck: false,
                    installed_only: false,
                    seed: None,
                    exclude_collections: vec![],
                    to_collection: false,
                    dry_run: false,
                    confirm: false,
                    format: OutputFormat::Json,
                },
                &paths,
            )
            .unwrap_err(),
            discover_with_paths(&cli, None, 5, None, &paths).unwrap_err(),
        ] {
            assert_eq!(
                error.downcast_ref::<PersonalSelectionError>(),
                Some(&expected)
            );
            assert_eq!(error.to_string(), expected.to_string());
            assert!(!format!("{error:?}").contains("private-persona-marker"));
            assert!(error.source().is_none());
        }
    }
    assert!(!paths.cache.exists());
    assert!(!paths.story.exists());
    assert!(!paths.preferences.exists());
}

#[test]
fn personalized_discover_cli_is_offline_scoped_and_keeps_manual_playlist_contract() {
    const CHILD: &str = "VAPOURFLY_TEST_DISCOVER_CHILD";
    if std::env::var_os(CHILD).is_some() {
        let data = tempfile::tempdir().unwrap();
        let paths = personal_test_paths(data.path());
        let fixtures = PathBuf::from(std::env::var_os("VAPOURFLY_TEST_DISCOVER_FIXTURES").unwrap());
        let local = fixtures.join("userdata/76561198000000000/config/localconfig.vdf");
        let before = std::fs::read(&local).unwrap();
        let id = "76561198000000000";
        vapourfly_core::preferences::set(
            &paths.preferences,
            "76561198000000001",
            427520,
            Some(vapourfly_core::preferences::Choice::NotInterested),
            100,
        )
        .unwrap();
        vapourfly_core::preferences::set(
            &paths.preferences,
            id,
            427520,
            Some(vapourfly_core::preferences::Choice::Interested),
            100,
        )
        .unwrap();
        vapourfly_core::progress::set_story_completed(&paths.story, id, 427520, true).unwrap();
        let cli = Cli::try_parse_from([
            "vapourfly",
            "--fixtures",
            fixtures.to_str().unwrap(),
            "--account",
            id,
            "--offline",
            "playlist",
            "discover",
        ])
        .unwrap();
        for seed in [None, Some(730)] {
            let out = paths.playlists.join("export-check.json");
            discover_with_paths(&cli, seed, 5, Some(out.clone()), &paths).unwrap();
            let pf = playlist::import_playlist(&out).unwrap();
            let PlaylistContent::Manual { app_ids } = &pf.playlist.content else {
                panic!("manual");
            };
            assert!(app_ids.contains(&427520));
            let decoded =
                share_code::decode_share_code(&share_code::encode_share_code(&pf).unwrap())
                    .unwrap();
            let PlaylistContent::Manual {
                app_ids: decoded_ids,
            } = decoded.playlist.content
            else {
                panic!("manual");
            };
            assert_eq!(*app_ids, decoded_ids);
        }
        assert_eq!(std::fs::read(&local).unwrap(), before);
        assert!(!paths.cache.exists());
        return;
    }
    fn copy_tree(from: &std::path::Path, to: &std::path::Path) {
        std::fs::create_dir_all(to).unwrap();
        for entry in std::fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            let target = to.join(entry.file_name());
            if entry.file_type().unwrap().is_dir() {
                copy_tree(&entry.path(), &target);
            } else {
                std::fs::copy(entry.path(), target).unwrap();
            }
        }
    }
    let root = tempfile::tempdir().unwrap();
    let fixtures = root.path().join("Steam");
    copy_tree(
        &PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/fixtures/steam_minimal"),
        &fixtures,
    );
    let local = fixtures.join("userdata/76561198000000000/config/localconfig.vdf");
    let text = std::fs::read_to_string(&local)
        .unwrap()
        .replace("\"1038\"", "\"0\"");
    std::fs::write(local, text).unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "tests::personalized_discover_cli_is_offline_scoped_and_keeps_manual_playlist_contract",
            "--nocapture",
        ])
        .env(CHILD, "1")
        .env("VAPOURFLY_TEST_DISCOVER_FIXTURES", fixtures)
        .env("HOME", root.path())
        .env("XDG_CONFIG_HOME", root.path().join("config"))
        .env("XDG_DATA_HOME", root.path().join("data"))
        .env("XDG_CACHE_HOME", root.path().join("cache"))
        .env_remove("VAPOURFLY_ACCOUNT")
        .env_remove("VAPOURFLY_STEAM_DIR")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("Factorio [427520]"));
    assert!(text.contains("+0.50 Interested"));
    assert!(text.contains("-1.25 Story completed"));
    assert!(text.contains("No validated cached IGDB seed link"));
    assert!(text.contains("Cache/local only"));
}

#[test]
fn personalized_recommend_cli_is_account_scoped_and_offline() {
    const CHILD: &str = "VAPOURFLY_TEST_RECOMMEND_CHILD";
    if std::env::var_os(CHILD).is_some() {
        let data = tempfile::tempdir().unwrap();
        let paths = personal_test_paths(data.path());
        let fixtures =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/fixtures/steam_minimal");
        let id = "76561198000000000";
        vapourfly_core::progress::set_story_completed(&paths.story, id, 427520, true).unwrap();
        vapourfly_core::preferences::set(
            &paths.preferences,
            "76561198000000001",
            427520,
            Some(vapourfly_core::preferences::Choice::NotInterested),
            100,
        )
        .unwrap();
        let cli = Cli::try_parse_from([
            "vapourfly",
            "--fixtures",
            fixtures.to_str().unwrap(),
            "--account",
            id,
            "--offline",
            "recommend",
            "--minutes",
            "120",
        ])
        .unwrap();
        for finish_short_game in [false, true] {
            for format in [OutputFormat::Json, OutputFormat::Table] {
                recommend_with_paths(
                    &cli,
                    RecommendArgs {
                        minutes: 120,
                        finish_short_game,
                        count: 5,
                        deck: false,
                        installed_only: false,
                        seed: Some(42),
                        exclude_collections: vec![],
                        to_collection: false,
                        dry_run: false,
                        confirm: false,
                        format,
                    },
                    &paths,
                )
                .unwrap();
            }
        }
        assert!(!paths.cache.exists());
        // Personal edits are not disposable provider caches: corruption must be visible.
        std::fs::write(paths.story.join(id).join("427520.json"), b"{broken").unwrap();
        let error = recommend_with_paths(
            &cli,
            RecommendArgs {
                minutes: 120,
                finish_short_game: false,
                count: 5,
                deck: false,
                installed_only: false,
                seed: Some(42),
                exclude_collections: vec![],
                to_collection: false,
                dry_run: false,
                confirm: false,
                format: OutputFormat::Json,
            },
            &paths,
        )
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("Invalid story completion record")
        );
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "tests::personalized_recommend_cli_is_account_scoped_and_offline",
            "--nocapture",
        ])
        .env(CHILD, "1")
        .env("HOME", root.path())
        .env("XDG_CONFIG_HOME", root.path().join("config"))
        .env("XDG_DATA_HOME", root.path().join("data"))
        .env("XDG_CACHE_HOME", root.path().join("cache"))
        .env_remove("VAPOURFLY_ACCOUNT")
        .env_remove("VAPOURFLY_STEAM_DIR")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(text.contains("\"intent\": \"session\""));
    assert!(text.contains("\"intent\": \"finish_short_game\""));
    assert!(text.contains("Session length is not measured"));
    assert!(text.contains("Unknown/long estimates are excluded"));
    assert!(text.contains("story_completed"));
    assert!(text.contains("-1.25 Story completed"));
    assert!(text.contains("not probability or player percentile"));
}

#[test]
fn account_profile_cli_fixture_json_and_table() {
    const CHILD: &str = "VAPOURFLY_TEST_PROFILE_CHILD";
    if std::env::var_os(CHILD).is_some() {
        let data = tempfile::tempdir().unwrap();
        let paths = personal_test_paths(data.path());
        let fixtures =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/fixtures/steam_minimal");
        for format in ["json", "table"] {
            // Deliberately omit --offline: this command is always cache-only.
            let cli = Cli::try_parse_from([
                "vapourfly",
                "--fixtures",
                fixtures.to_str().unwrap(),
                "--account",
                "76561198000000000",
                "accounts",
                "profile",
                "--format",
                format,
            ])
            .unwrap();
            let Commands::Accounts {
                action: AccountsAction::Profile { format },
            } = &cli.command
            else {
                panic!("profile command");
            };
            profile_with_paths(&cli, *format, &paths).unwrap();
        }
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "tests::account_profile_cli_fixture_json_and_table",
            "--nocapture",
        ])
        .env(CHILD, "1")
        .env("HOME", root.path())
        .env("XDG_CONFIG_HOME", root.path().join("config"))
        .env("XDG_DATA_HOME", root.path().join("data"))
        .env("XDG_CACHE_HOME", root.path().join("cache"))
        .env_remove("VAPOURFLY_ACCOUNT")
        .env_remove("VAPOURFLY_STEAM_DIR")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("\"long_term\""));
    assert!(stdout.contains("\"traits\""));
    assert!(stdout.contains("Playstyle: Completion-focused"));
    assert!(stdout.contains("insufficient evidence"));
    assert!(stdout.contains("Story unmarked"));
    assert!(stdout.contains("\"steam_id64\": \"76561198000000000\""));
    assert!(stdout.contains("Top Tags (76561198000000000)"));
    assert!(stdout.contains("No eligible titles"));
}

#[test]
fn local_preferences_collection_target_respects_config_account() {
    const CHILD_ROOT: &str = "VAPOURFLY_TEST_CONFIG_ACCOUNT_ROOT";
    if let Some(root) = std::env::var_os(CHILD_ROOT) {
        let root = PathBuf::from(root);
        let steam_dir = root.join("steam");
        std::fs::create_dir_all(steam_dir.join("config")).unwrap();
        std::fs::write(
            steam_dir.join("config/loginusers.vdf"),
            r#""users" {
                "76561198000000000" { "AccountName" "alpha" "MostRecent" "1" }
                "76561198000000001" { "AccountName" "bravo" "MostRecent" "0" }
            }"#,
        )
        .unwrap();
        #[cfg(unix)]
        {
            let config_path = config::config_file_path().unwrap();
            assert!(config_path.starts_with(&root));
            std::fs::create_dir_all(config_path.parent().unwrap()).unwrap();
            std::fs::write(config_path, "account = \"bravo\"\n").unwrap();
        }
        let cli = Cli::try_parse_from([
            "vapourfly",
            "--fixtures",
            steam_dir.to_str().unwrap(),
            "--offline",
            "scan",
        ])
        .unwrap();
        assert!(cli.account.is_none());
        assert_eq!(
            cli.resolved_config().unwrap().account.as_deref(),
            Some("bravo")
        );
        assert_eq!(
            cli.cloud_storage_path().unwrap(),
            steam::cloud_storage_path(&steam_dir, "76561198000000001")
        );
        return;
    }

    // Unix config files can be isolated via HOME/XDG; Windows Known Folders
    // cannot, so exercise the merged environment account there without writes.
    let temp = tempfile::tempdir().unwrap();
    let mut child = std::process::Command::new(std::env::current_exe().unwrap());
    child
        .args([
            "--exact",
            "tests::local_preferences_collection_target_respects_config_account",
        ])
        .env(CHILD_ROOT, temp.path())
        .env("HOME", temp.path())
        .env("XDG_CONFIG_HOME", temp.path().join("config"))
        .env("APPDATA", temp.path().join("config"))
        .env_remove("VAPOURFLY_ACCOUNT")
        .env_remove("VAPOURFLY_STEAM_DIR");
    #[cfg(windows)]
    child.env("VAPOURFLY_ACCOUNT", "bravo");
    let output = child.output().unwrap();
    assert!(
        output.status.success(),
        "child config regression failed: {}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn local_preferences_cli_actions_and_discoverable_reset_confirmation() {
    let fixtures =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/fixtures/steam_minimal");
    let fixture_arg = fixtures.to_str().unwrap();
    let cli = Cli::try_parse_from([
        "vapourfly",
        "--fixtures",
        fixture_arg,
        "--offline",
        "accounts",
        "preferences",
        "set",
        "730",
        "not-now",
    ])
    .unwrap();
    let Commands::Accounts {
        action: AccountsAction::Preferences { ref action },
    } = cli.command
    else {
        panic!("preferences command");
    };
    let temp = tempfile::tempdir().unwrap();
    let account = selected_preference_account(&cli).unwrap();
    run_preference_action(&cli, action, temp.path(), 100).unwrap();
    let prefs = vapourfly_core::preferences::load(temp.path(), &account.steam_id64).unwrap();
    assert!(vapourfly_core::preferences::excludes(&prefs, 730, 100));
    assert!(!vapourfly_core::preferences::excludes(
        &prefs,
        730,
        100 + vapourfly_core::preferences::NOT_NOW_SECONDS
    ));
    run_preference_action(
        &cli,
        &PreferenceAction::List {
            format: OutputFormat::Json,
        },
        temp.path(),
        100,
    )
    .unwrap();
    run_preference_action(
        &cli,
        &PreferenceAction::Reset { app_id: 730 },
        temp.path(),
        100,
    )
    .unwrap();
    assert!(
        vapourfly_core::preferences::load(temp.path(), &account.steam_id64)
            .unwrap()
            .is_empty()
    );
    run_preference_action(&cli, action, temp.path(), 100).unwrap();
    run_preference_action(
        &cli,
        &PreferenceAction::ResetAll { confirm: true },
        temp.path(),
        100,
    )
    .unwrap();
    assert!(
        vapourfly_core::preferences::load(temp.path(), &account.steam_id64)
            .unwrap()
            .is_empty()
    );
    assert!(Cli::try_parse_from(["vapourfly", "accounts", "preferences", "reset-all"]).is_err());
    assert!(
        Cli::try_parse_from([
            "vapourfly",
            "accounts",
            "preferences",
            "reset-all",
            "--confirm"
        ])
        .is_ok()
    );
    assert!(
        run_preference_action(
            &cli,
            &PreferenceAction::Set {
                app_id: u32::MAX,
                choice: PreferenceChoice::Interested
            },
            temp.path(),
            100
        )
        .is_err()
    );
}
use vapourfly_core::models::Playlist;

#[test]
fn story_progress_cli_exposes_reversible_edits_and_evidence_filters() {
    for action in ["completed", "undo"] {
        let cli = Cli::try_parse_from([
            "vapourfly",
            "--offline",
            "accounts",
            "progress",
            "730",
            "--story",
            action,
            "--format",
            "json",
        ])
        .unwrap();
        assert!(matches!(
            cli.command,
            Commands::Accounts {
                action: AccountsAction::Progress {
                    app_id: Some(730),
                    story: Some(_),
                    ..
                }
            }
        ));
    }
    assert!(
        Cli::try_parse_from(["vapourfly", "accounts", "progress", "--story", "completed"]).is_err()
    );
    for filter in ["unfinished", "near-perfect"] {
        assert!(
            Cli::try_parse_from(["vapourfly", "accounts", "progress", "--filter", filter]).is_ok()
        );
    }
}

#[test]
fn achievement_coverage_parses_bounded_explicit_refresh() {
    let cli = Cli::try_parse_from([
        "vapourfly",
        "--offline",
        "accounts",
        "achievement-coverage",
        "--app-id",
        "620",
        "--limit",
        "3",
        "--refresh",
        "--format",
        "json",
    ])
    .unwrap();
    assert!(cli.offline);
    assert!(matches!(
        cli.command,
        Commands::Accounts {
            action: AccountsAction::AchievementCoverage {
                app_id: Some(620),
                limit: 3,
                refresh: true,
                format: OutputFormat::Json,
            }
        }
    ));
    let cli = Cli::try_parse_from(["vapourfly", "accounts", "achievement-coverage"]).unwrap();
    assert!(matches!(
        cli.command,
        Commands::Accounts {
            action: AccountsAction::AchievementCoverage {
                app_id: None,
                limit: 12,
                refresh: false,
                ..
            }
        }
    ));
    for limit in ["0", "13"] {
        assert!(
            Cli::try_parse_from([
                "vapourfly",
                "accounts",
                "achievement-coverage",
                "--limit",
                limit,
            ])
            .is_err()
        );
    }
}

#[test]
fn achievement_coverage_output_reports_partial_coverage_and_stop() {
    let coverage = vapourfly_api::achievements::BatchSummary {
        selected: 12,
        available: 2,
        stale: 1,
        unavailable: 1,
        missing: 8,
        attempted: 4,
        pending: 8,
        stop_reason: Some(vapourfly_api::achievements::Status::RateLimited),
    };
    let json = achievement_coverage_output(&coverage, OutputFormat::Json).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&json).unwrap();
    assert_eq!(parsed["selected"], 12);
    assert_eq!(parsed["missing"], 8);
    assert_eq!(parsed["pending"], 8);
    assert_eq!(parsed["stop_reason"], "rate_limited");
    assert_eq!(parsed.as_object().unwrap().len(), 8);
    let table = achievement_coverage_output(&coverage, OutputFormat::Table).unwrap();
    assert!(table.contains("2 available; 1 stale; 1 unavailable; 8 missing"));
    assert!(table.contains("4 attempted; 8 pending; stop Some(RateLimited)"));
}

#[test]
fn achievement_coverage_offline_fixture_runs_status_and_refresh() {
    let fixtures =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/fixtures/steam_minimal");
    assert!(fixtures.is_dir());
    let cli = Cli {
        fixtures: Some(fixtures),
        steam_dir: None,
        account: Some("76561198000000000".into()),
        verbose: false,
        offline: true,
        allow_steam_running: false,
        command: Commands::Doctor,
    };
    for refresh in [false, true] {
        cmd_achievement_coverage(&cli, Some(730), 3, refresh, OutputFormat::Json).unwrap();
    }
    assert!(cmd_achievement_coverage(&cli, Some(999999), 3, false, OutputFormat::Json).is_err());
}

#[test]
fn cache_refresh_accepts_every_enrichment_source() {
    let valid_sources = cache_refresh_valid_sources();

    for source in vapourfly_api::enrichment::ALL_SOURCES {
        assert!(valid_sources.contains(source), "missing source: {source}");
    }
    assert!(valid_sources.contains(&"all"));
}

#[test]
fn settings_set_rejects_unknown_field() {
    let result = cmd_settings_set("unknown_field".into(), "value".into());
    assert!(result.is_err());
    let msg = result.unwrap_err().to_string();
    assert!(msg.contains("unknown field"), "got: {msg}");
}

#[test]
fn settings_unset_rejects_unknown_field() {
    let result = cmd_settings_unset("unknown_field".into());
    assert!(result.is_err());
    let msg = result.unwrap_err().to_string();
    assert!(msg.contains("unknown field"), "got: {msg}");
}

#[test]
fn settings_set_rejects_invalid_backup_retention() {
    let result = cmd_settings_set("backup_retention_count".into(), "not-a-number".into());
    assert!(result.is_err());
}

#[test]
fn playlist_create_rules_reads_bare_rules_array() {
    let tmp = tempfile::TempDir::new().unwrap();
    let rules_path = tmp.path().join("rules.json");
    std::fs::write(&rules_path, r#"[{"op":"Installed"},{"op":"NotHidden"}]"#).unwrap();

    let pf = build_rule_playlist_from_file("test-id", "Test", "", &rules_path).unwrap();
    assert_eq!(pf.playlist.id, "test-id");
    assert_eq!(pf.playlist.name, "Test");
    match &pf.playlist.content {
        PlaylistContent::Rules { rules } => {
            assert_eq!(rules.len(), 2);
            assert_eq!(rules[0], PlaylistRule::Installed);
            assert_eq!(rules[1], PlaylistRule::NotHidden);
        }
        PlaylistContent::Manual { .. } => panic!("expected rule-based playlist"),
    }

    // Verify the playlist can be persisted and re-read.
    let store_dir = tmp.path().join("store");
    let stored_path = playlist_store::put(&store_dir, &pf).unwrap();
    assert!(stored_path.exists());
    let reloaded = playlist::import_playlist(&stored_path).unwrap();
    assert_eq!(reloaded.playlist.id, "test-id");
}

#[test]
fn playlist_create_rules_reads_full_playlist_file() {
    let tmp = tempfile::TempDir::new().unwrap();
    let rules_path = tmp.path().join("playlist.json");
    std::fs::write(
        &rules_path,
        r#"{
            "vapourfly_schema": "vapourfly.playlist.v1",
            "created_by": "user",
            "playlist": {
                "id": "test",
                "name": "Test",
                "description": "",
                "content": {
                    "type": "Rules",
                    "value": {
                        "rules": [{"op": "Installed"}]
                    }
                }
            }
        }"#,
    )
    .unwrap();

    let pf = build_rule_playlist_from_file("new-id", "New Name", "desc", &rules_path).unwrap();
    // The id/name/description come from the arguments, not the file.
    assert_eq!(pf.playlist.id, "new-id");
    assert_eq!(pf.playlist.name, "New Name");
    assert_eq!(pf.playlist.description, "desc");
    match &pf.playlist.content {
        PlaylistContent::Rules { rules } => assert_eq!(rules.len(), 1),
        PlaylistContent::Manual { .. } => panic!("expected rule-based playlist"),
    }
}

#[test]
fn playlist_create_rules_rejects_empty_rules_array() {
    let tmp = tempfile::TempDir::new().unwrap();
    let rules_path = tmp.path().join("rules.json");
    std::fs::write(&rules_path, "[]").unwrap();

    let result = build_rule_playlist_from_file("id", "Name", "", &rules_path);
    assert!(result.is_err());
    let msg = result.unwrap_err().to_string();
    assert!(msg.contains("no rules"), "got: {msg}");
}

#[test]
fn playlist_create_rules_rejects_manual_playlist_file() {
    let tmp = tempfile::TempDir::new().unwrap();
    let rules_path = tmp.path().join("playlist.json");
    std::fs::write(
        &rules_path,
        r#"{
            "vapourfly_schema": "vapourfly.playlist.v1",
            "created_by": "user",
            "playlist": {
                "id": "test",
                "name": "Test",
                "description": "",
                "content": {
                    "type": "Manual",
                    "value": {
                        "app_ids": [10, 20]
                    }
                }
            }
        }"#,
    )
    .unwrap();

    let result = build_rule_playlist_from_file("id", "Name", "", &rules_path);
    assert!(result.is_err());
    let msg = result.unwrap_err().to_string();
    assert!(msg.contains("manual playlist"), "got: {msg}");
}

#[test]
fn playlist_create_rules_rejects_unparseable_file() {
    let tmp = tempfile::TempDir::new().unwrap();
    let rules_path = tmp.path().join("rules.json");
    std::fs::write(&rules_path, "not json at all").unwrap();

    let result = build_rule_playlist_from_file("id", "Name", "", &rules_path);
    assert!(result.is_err());
}

#[test]
fn playlist_create_rules_rejects_missing_file() {
    let tmp = tempfile::TempDir::new().unwrap();
    let rules_path = tmp.path().join("nonexistent.json");

    let result = build_rule_playlist_from_file("id", "Name", "", &rules_path);
    assert!(result.is_err());
    let msg = result.unwrap_err().to_string();
    assert!(msg.contains("could not read"), "got: {msg}");
}

fn fixtures_cli() -> Option<Cli> {
    let fixtures = std::path::Path::new("data/fixtures/steam_minimal");
    if !fixtures.exists() {
        eprintln!("skipping: fixtures not found at {}", fixtures.display());
        return None;
    }
    Some(Cli {
        fixtures: Some(fixtures.to_path_buf()),
        steam_dir: None,
        account: None,
        verbose: false,
        offline: true,
        allow_steam_running: false,
        command: Commands::Doctor,
    })
}

fn test_manual_playlist() -> PlaylistFile {
    PlaylistFile {
        vapourfly_schema: VAPOURFLY_PLAYLIST_SCHEMA.into(),
        created_by: "test".into(),
        playlist: Playlist {
            id: "test-match".into(),
            name: "Test Match".into(),
            description: String::new(),
            content: PlaylistContent::Manual {
                app_ids: vec![730, 440],
            },
        },
    }
}

/// The confirmation gate: every write command requires exactly one of
/// --dry-run / --confirm before anything else happens.
#[test]
fn write_commands_require_exactly_one_write_flag() {
    let Some(cli) = fixtures_cli() else { return };
    assert!(cmd_junk_hide(&cli, false, false).is_err());
    assert!(cmd_junk_hide(&cli, true, true).is_err());
    assert!(cmd_junk_apply(&cli, "junk".into(), false, false).is_err());
    assert!(cmd_sync_collection(&cli, "nonexistent".into(), false, false).is_err());
}

/// Dry-run junk commands must run the whole handler path (scan →
/// hydrate → classify → verb) against fixtures without touching disk.
#[test]
fn junk_dry_run_succeeds_against_fixtures() {
    let Some(cli) = fixtures_cli() else { return };
    cmd_junk_hide(&cli, true, false).expect("junk hide dry-run must succeed");
    cmd_junk_apply(&cli, "junk-test".into(), true, false).expect("junk apply dry-run must succeed");
}

/// Regression: Playlist Match must succeed in fixture-only environments
/// where no real Steam installation exists. Previously,
/// `match_playlist_with_missing` called `VapourflyConfig::from_cli_and_env
/// (Default::default())` which re-ran Steam detection and failed.
#[test]
fn playlist_match_succeeds_with_fixtures_only() {
    let Some(cli) = fixtures_cli() else { return };
    let pf = test_manual_playlist();
    let scan_result = scan_library_hydrated(&cli, JunkMode::Default).unwrap();
    let result = match_playlist_with_missing(&cli, &pf, &scan_result.games);
    assert!(result.is_ok(), "match must succeed with fixtures only");
}

/// Regression: Playlist Match must succeed with a custom --steam-dir
/// that is not the platform default.
#[test]
fn playlist_match_succeeds_with_custom_steam_dir() {
    // Use fixtures as a custom steam_dir (same structure).
    let Some(mut cli) = fixtures_cli() else {
        return;
    };
    cli.steam_dir = cli.fixtures.take();

    let pf = test_manual_playlist();
    let scan_result = scan_library_hydrated(&cli, JunkMode::Default).unwrap();
    let result = match_playlist_with_missing(&cli, &pf, &scan_result.games);
    assert!(result.is_ok(), "match must succeed with custom --steam-dir");
}
