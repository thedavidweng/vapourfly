use serial_test::serial;
use tempfile::TempDir;

pub(crate) use super::*;

mod library;
mod personal;
mod playlists;
mod settings;

pub(crate) fn test_game(app_id: u32, name: &str) -> Game {
    Game {
        app_id,
        name: name.into(),
        app_type: SteamAppType::Game,
        installed: false,
        install_dir: None,
        library_folder: None,
        playtime_minutes: None,
        playtime_2wks_minutes: None,
        playtime_disconnected_minutes: None,
        last_played_unix: None,
        steam_collections: Vec::new(),
        is_hidden: false,
        is_junk: false,
        hltb: None,
        igdb: None,
        rawg: None,
        protondb: None,
        pcgw: None,
        steam_store: None,
    }
}

pub(crate) fn sample_generator_playlist(id: &str, app_ids: Vec<u32>) -> PlaylistFile {
    PlaylistFile {
        vapourfly_schema: VAPOURFLY_PLAYLIST_SCHEMA.into(),
        created_by: "vapourfly".into(),
        playlist: Playlist {
            id: id.into(),
            name: "Generated".into(),
            description: "test".into(),
            content: PlaylistContent::Manual { app_ids },
        },
    }
}

fn achievement_test_app(cache_dir: &std::path::Path) -> VapourflyApp {
    let mut app = VapourflyApp::new(None, true);
    app.populate_demo_data();
    app.cache_dir = cache_dir.to_path_buf();
    app.detected_accounts = vec![SteamAccount {
        steam_id64: "76561198000000001".into(),
        account_name: "alpha".into(),
        persona_name: "Alpha".into(),
        most_recent: true,
    }];
    app.config.as_mut().unwrap().account = Some("alpha".into());
    app.config.as_mut().unwrap().steam_api_key = None;
    app.activity_account_id = Some("76561198000000001".into());
    app.scan_result.as_mut().unwrap().account = "alpha".into();
    app.inject_prepared_snapshot();
    app
}

pub(crate) fn poll_write_result(app: &VapourflyApp) -> Result<String, String> {
    let expected = app
        .write_job_id
        .expect("write_job_id must be set before polling");
    for _ in 0..100 {
        if let Some(result) = WRITE_RESULT.take_if(expected) {
            return result;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("timed out waiting for write result");
}

#[test]
pub(crate) fn app_created_without_fixtures() {
    let app = VapourflyApp::new(None, false);
    assert!(app.scan_result.is_none());
    assert_eq!(app.current_view, View::Library);
    assert!(!app.loading);
    assert!(app.error.is_none());
}

#[test]
pub(crate) fn ui_demo_flag_is_stored() {
    let app = VapourflyApp::new(None, true);
    assert!(app.ui_demo);
    let app = VapourflyApp::new(None, false);
    assert!(!app.ui_demo);
}

#[test]
pub(crate) fn populate_demo_data_provides_all_pages() {
    let mut app = VapourflyApp::new(None, true);
    app.populate_demo_data();
    // Library: at least 24 games
    let scan = app.scan_result.expect("demo scan result");
    assert!(scan.games.len() >= 24);
    // Collections: at least 4
    assert!(app.collections.len() >= 4);
    // Junk decisions with mixed confidence
    assert!(
        !app.junk_results.is_empty(),
        "expected `app.junk_results` to be non-empty"
    );
    assert!(app.junk_results.iter().any(|d| d.confidence < 1.0));
    // Recommendations
    assert!(
        !app.recommend_results.is_empty(),
        "expected `app.recommend_results` to be non-empty"
    );
    // Discover results
    assert!(
        !app.discover_results.is_empty(),
        "expected `app.discover_results` to be non-empty"
    );
    // Playlist store ids (at least 5 including generated slots)
    assert!(app.playlist_store_ids.len() >= 5);
    assert!(app.playlist_store_ids.contains(&"discover".to_string()));
    // Accounts
    assert!(
        !app.detected_accounts.is_empty(),
        "expected `app.detected_accounts` to be non-empty"
    );
    // Backups
    assert!(
        !app.backups.is_empty(),
        "expected `app.backups` to be non-empty"
    );
}

/// Demo playlists must be real, loadable files with the canonical schema.
/// Regression for the "1.0" schema bug that silently failed to write.
#[test]
#[serial]
pub(crate) fn populate_demo_data_writes_loadable_playlists() {
    let mut app = VapourflyApp::new(None, true);
    app.populate_demo_data();

    let store = app.playlist_store_path();
    let expected = [
        ("my-favorites", "My Favorites", &[1000u32, 1002, 1005][..]),
        ("story-games", "Story Games", &[1001, 1003, 1008]),
        ("discover", "Discover Picks", &[1004, 1006, 1010, 1012]),
        (
            "dynamic-deck-session",
            "Deck Session",
            &[1000, 1007, 1011, 1015],
        ),
        ("mood-quick-round", "Quick Round", &[1002, 1009, 1013]),
    ];

    for (id, name, app_ids) in expected {
        let pf = playlist_store::get(&store, id)
            .unwrap_or_else(|e| panic!("demo playlist {id} should be loadable: {e}"));
        assert_eq!(
            pf.vapourfly_schema, VAPOURFLY_PLAYLIST_SCHEMA,
            "demo playlist {id} has wrong schema"
        );
        assert_eq!(pf.playlist.id, id);
        assert_eq!(pf.playlist.name, name);
        match &pf.playlist.content {
            PlaylistContent::Manual { app_ids: got } => {
                let mut want: Vec<u32> = app_ids.to_vec();
                want.sort_unstable();
                assert_eq!(got, &want, "demo playlist {id} app_ids mismatch");
            }
            other => panic!("demo playlist {id} expected Manual, got {other:?}"),
        }
    }
}

/// --ui-demo mode must isolate all I/O inside a unique temp root and never
/// touch the real config, playlist, cache, or overrides paths.
#[test]
#[serial]
pub(crate) fn ui_demo_isolates_io_from_real_user_paths() {
    let app = VapourflyApp::new(None, true);

    let demo_root = app
        .demo_root
        .clone()
        .expect("demo_root must be set in --ui-demo mode");
    // Unique per launch — must NOT be the old fixed path.
    let fixed = std::env::temp_dir().join("vapourfly-ui-demo");
    assert_ne!(
        demo_root, fixed,
        "demo root must be unique per launch, not the fixed shared path"
    );
    assert!(demo_root.starts_with(std::env::temp_dir()));

    // All demo paths live inside the demo root.
    let cache = &app.cache_dir;
    let store = app.playlist_store_path();
    let overrides = app
        .manual_overrides_path
        .clone()
        .expect("manual_overrides_path must be set in demo mode");
    assert!(
        cache.starts_with(&demo_root),
        "cache must be inside demo root"
    );
    assert!(
        store.starts_with(&demo_root),
        "playlist store must be inside demo root"
    );
    assert!(
        overrides.starts_with(&demo_root),
        "manual overrides must be inside demo root"
    );

    // Demo paths must differ from the real platform defaults.
    let real_cache = vapourfly_core::config::default_cache_dir();
    let real_playlists = vapourfly_core::config::default_playlists_dir();
    let real_overrides = vapourfly_core::config::default_manual_overrides_path();
    assert_ne!(cache, &real_cache);
    assert_ne!(store, real_playlists);
    assert_ne!(overrides, real_overrides);

    // Demo config must not carry real credentials.
    let cfg = app.config.as_ref().expect("demo config must be set");
    assert!(!cfg.has_igdb_credentials);
    assert!(!cfg.has_rawg_credentials);
    assert!(cfg.steam_dir.starts_with(&demo_root));
}

/// populate_demo_data writes only into the demo playlist store, never the
/// real default playlists directory.
#[test]
#[serial]
pub(crate) fn ui_demo_populate_does_not_write_real_playlist_dir() {
    let real_playlists = vapourfly_core::config::default_playlists_dir();
    // Snapshot any pre-existing ids in the real dir (we must not add to it).
    let before = vapourfly_core::playlist_store::list_ids(&real_playlists).unwrap_or_default();

    let mut app = VapourflyApp::new(None, true);
    app.populate_demo_data();

    let after = vapourfly_core::playlist_store::list_ids(&real_playlists).unwrap_or_default();
    assert_eq!(
        before, after,
        "demo populate must not create files in the real playlist dir"
    );
}

#[test]
pub(crate) fn theme_mode_round_trips_through_u8() {
    assert_eq!(
        ThemeMode::from_u8(ThemeMode::Light.as_u8()),
        ThemeMode::Light
    );
    assert_eq!(ThemeMode::from_u8(ThemeMode::Dark.as_u8()), ThemeMode::Dark);
    assert_eq!(ThemeMode::from_u8(99), ThemeMode::Light); // unknown → Light
}

#[test]
pub(crate) fn app_created_with_fixtures_path() {
    let path = PathBuf::from("/tmp/fix");
    let app = VapourflyApp::new(Some(path.clone()), false);
    assert_eq!(app.fixtures_path, Some(path));
}

#[test]
pub(crate) fn scan_with_fixtures_produces_results() {
    let fixtures =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/fixtures/steam_minimal");
    let opts = ScanOptions {
        steam_dir: fixtures.clone(),
        account: None,
        fixtures: Some(fixtures),
    };
    let result = scan_library(&opts).unwrap();

    assert!(
        !result.games.is_empty(),
        "expected `result.games` to be non-empty"
    );
    assert_eq!(result.account, "vapourfly_fixture_user");

    let cs2 = result.games.iter().find(|g| g.app_id == 730).unwrap();
    assert_eq!(cs2.name, "Counter-Strike 2");
    assert!(cs2.installed);
    assert_eq!(cs2.playtime_minutes, Some(418));
}

#[test]
pub(crate) fn view_all_contains_every_variant() {
    assert_eq!(View::ALL.len(), 7);
    assert!(View::ALL.contains(&View::Library));
    assert!(View::ALL.contains(&View::Collections));
    assert!(View::ALL.contains(&View::Recommendations));
    assert!(View::ALL.contains(&View::Playlists));
    assert!(View::ALL.contains(&View::Discover));
    assert!(View::ALL.contains(&View::DataSources));
    assert!(View::ALL.contains(&View::Settings));
}

#[test]
pub(crate) fn navigation_contract_matches_design_ia() {
    // Sidebar destinations only — Junk and Backups are relocated (ADR-0006).
    let labels: Vec<&str> = View::ALL.iter().map(|v| v.label()).collect();
    assert_eq!(
        labels,
        vec![
            "Library",
            "Discover",
            "Recommendations",
            "Playlists",
            "Collections",
            "Data Sources",
            "Settings",
        ]
    );
    assert_eq!(View::from_slug("data-sources"), Some(View::DataSources));
    assert_eq!(View::from_slug("junk"), None);
    assert!(!labels.contains(&"Junk"));
    assert!(!labels.contains(&"Backups"));
    assert!(!labels.contains(&"Recommend"));
}

#[test]
pub(crate) fn default_landing_view_is_library() {
    let app = VapourflyApp::new(None, false);
    assert_eq!(app.current_view, View::Library);
    assert!(!app.show_junk_panel);
}

#[test]
pub(crate) fn view_labels_are_distinct() {
    let labels: Vec<&str> = View::ALL.iter().map(|v| v.label()).collect();
    let unique: std::collections::HashSet<&str> = labels.iter().copied().collect();
    assert_eq!(labels.len(), unique.len());
}

#[test]
pub(crate) fn format_playtime_zero() {
    assert_eq!(format_playtime(0), "0m");
}

#[test]
pub(crate) fn format_playtime_minutes_only() {
    assert_eq!(format_playtime(45), "45m");
}

#[test]
pub(crate) fn format_playtime_hours_and_minutes() {
    assert_eq!(format_playtime(125), "2h 5m");
    assert_eq!(format_playtime(600), "10h");
}

#[test]
pub(crate) fn junk_mode_labels() {
    assert_eq!(JunkModeChoice::Default.label(), "Default");
    assert_eq!(JunkModeChoice::Strict.label(), "Strict");
    assert_eq!(JunkModeChoice::Aggressive.label(), "Aggressive");
}

#[test]
pub(crate) fn nav_labels_are_plain_text() {
    for view in View::ALL {
        let label = view.label();
        assert!(
            label.is_ascii(),
            "{label} should not depend on emoji glyphs"
        );
        assert!(!label.chars().any(|c| c > '\u{007f}'));
    }
}

#[test]
pub(crate) fn empty_value_label_is_plain_text() {
    assert_eq!(empty_value_label(), "None");
    assert!(empty_value_label().is_ascii());
}

#[test]
pub(crate) fn artwork_palette_is_deterministic_by_app_id() {
    // Same app_id → same palette entry.
    assert_eq!(
        ARTWORK_PALETTE[(730u32 as usize) % ARTWORK_PALETTE.len()],
        ARTWORK_PALETTE[(730u32 as usize) % ARTWORK_PALETTE.len()]
    );
    // Different app_ids → different palette entries (for small ids).
    let a = ARTWORK_PALETTE[(1000u32 as usize) % ARTWORK_PALETTE.len()];
    let b = ARTWORK_PALETTE[(1001u32 as usize) % ARTWORK_PALETTE.len()];
    assert_ne!(
        a, b,
        "adjacent app_ids should get different palette entries"
    );
}

#[test]
pub(crate) fn relative_time_ago_formats_correctly() {
    assert_eq!(relative_time_ago(0), "unknown");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    // 30 seconds ago
    assert_eq!(relative_time_ago(now - 30), "just now");
    // 5 minutes ago
    assert_eq!(relative_time_ago(now - 300), "5 min ago");
    // 2 hours ago
    assert_eq!(relative_time_ago(now - 7200), "2 hours ago");
    // 1 hour ago
    assert_eq!(relative_time_ago(now - 3600), "1 hour ago");
    // 3 days ago
    assert_eq!(relative_time_ago(now - 259200), "3 days ago");
    // 1 day ago
    assert_eq!(relative_time_ago(now - 86400), "1 day ago");
}

#[test]
pub(crate) fn game_shows_deck_badge_only_with_full_controller() {
    let mut game = test_game(730, "CS2");
    assert!(!game_shows_deck_badge(&game));
    game.pcgw = Some(PcgwData {
        page_name: None,
        controller_support: ControllerSupport::Full,
        steam_deck_notes: None,
        fixes_url: None,
    });
    assert!(game_shows_deck_badge(&game));
    game.pcgw.as_mut().unwrap().controller_support = ControllerSupport::Partial;
    assert!(!game_shows_deck_badge(&game));
}

#[test]
pub(crate) fn pending_action_is_clone() {
    let a = PendingAction::JunkApply;
    let _b = a.clone();
    let c = PendingAction::BackupRestore(PathBuf::from("/tmp/test"));
    let _d = c.clone();
}

#[test]
pub(crate) fn cache_refresh_is_blocked_in_offline_mode() {
    let mut app = VapourflyApp::new(None, false);
    app.offline_mode = true;
    app.scan_result = Some(ScanResult {
        steam_dir: "/tmp/steam".into(),
        account: "test".into(),
        games: Vec::new(),
        warnings: Vec::new(),
    });

    app.start_cache_refresh(Some("igdb".into()));

    assert!(!app.cache_refresh_loading);
    assert_eq!(
        app.cache_refresh_msg.as_deref(),
        Some("Offline mode is on. Cache refresh requires network access.")
    );
}

#[test]
pub(crate) fn source_display_names_match_product_table() {
    assert_eq!(source_display_name("igdb"), "IGDB");
    assert_eq!(source_display_name("rawg"), "RAWG");
    assert_eq!(source_display_name("protondb"), "ProtonDB");
    assert_eq!(source_display_name("pcgw"), "PCGW");
    assert_eq!(source_display_name("steam-store"), "Steam Store");
}

#[test]
pub(crate) fn source_credential_signals_cover_configured_missing_and_not_required() {
    assert_eq!(
        source_credential_signal("igdb", true, false),
        CredentialSignal::Configured
    );
    assert_eq!(
        source_credential_signal("igdb", false, true),
        CredentialSignal::Missing
    );
    assert_eq!(
        source_credential_signal("rawg", false, true),
        CredentialSignal::Configured
    );
    assert_eq!(
        source_credential_signal("rawg", true, false),
        CredentialSignal::Missing
    );
    assert_eq!(
        source_credential_signal("protondb", false, false),
        CredentialSignal::CacheOnly
    );
    assert_eq!(
        source_credential_signal("steam-store", false, false),
        CredentialSignal::CacheOnly
    );
}

#[test]
pub(crate) fn source_refresh_enabled_respects_offline_loading_and_credentials() {
    assert!(!source_refresh_enabled("protondb", true, true, true, false));
    assert!(!source_refresh_enabled("protondb", true, true, false, true));
    assert!(!source_refresh_enabled("igdb", false, true, false, false));
    assert!(source_refresh_enabled("igdb", true, false, false, false));
    assert!(!source_refresh_enabled("pcgw", false, false, false, false));
}

#[test]
pub(crate) fn load_collections_from_fixture_cloud_storage() {
    let fixtures =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/fixtures/steam_minimal");
    let app = VapourflyApp::new(Some(fixtures), false);
    let collections = app.load_collections_from_cloud().unwrap();
    let favorites = collections
        .iter()
        .find(|collection| collection.id == "favorite")
        .expect("favorite collection");
    assert_eq!(favorites.app_ids, vec![730, 427520]);
}

#[test]
pub(crate) fn export_collections_writes_json_file() {
    let fixtures =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/fixtures/steam_minimal");
    let temp_dir = TempDir::new().unwrap();
    let export_path = temp_dir.path().join("collections.json");
    let mut app = VapourflyApp::new(Some(fixtures), false);
    app.collections_export_path = export_path.to_string_lossy().to_string();

    app.export_collections().unwrap();

    let exported: Vec<SteamCollection> =
        serde_json::from_str(&std::fs::read_to_string(&export_path).unwrap()).unwrap();
    assert!(
        exported
            .iter()
            .any(|collection| collection.id == "favorite")
    );
}
