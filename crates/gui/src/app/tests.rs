use super::*;
use serial_test::serial;
use tempfile::TempDir;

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

/// The background library prepare populates the snapshot, after which
/// `prepared_games` uses the snapshot instead of re-hydrating from disk.
#[test]
#[serial]
pub(crate) fn library_prepare_snapshot_populates_and_is_reused() {
    let mut app = VapourflyApp::new(None, true);
    app.populate_demo_data();

    // Before prepare: snapshot is None, prepared_games returns None
    // (no on-frame fallback; callers show a loading state).
    assert!(app.prepared_snapshot.is_none());
    assert!(
        app.prepared_games(JunkMode::Default).is_none(),
        "prepared_games must return None before the snapshot is ready"
    );
    assert!(!app.library_ready());

    // Inject a snapshot synchronously (test helper) so we have a reference
    // game count to compare against the background-prepared snapshot.
    app.inject_prepared_snapshot();
    let games_injected = app
        .prepared_games(JunkMode::Default)
        .expect("injected snapshot should serve prepared_games");
    assert!(
        !games_injected.is_empty(),
        "expected `games_injected` to be non-empty"
    );
    // Drop the injected snapshot so the background prepare is the source.
    app.prepared_snapshot = None;

    // Start background prepare.
    app.ensure_library_prepared();
    assert!(app.prepare_job_id.is_some(), "prepare should be in flight");

    // Wait for the background thread to complete.
    let job_id = app.prepare_job_id.unwrap();
    let mut tries = 0;
    while app.prepare_job_id.is_some() && tries < 1000 {
        std::thread::sleep(std::time::Duration::from_millis(1));
        app.poll_library_prepare();
        tries += 1;
    }
    assert!(app.prepare_job_id.is_none(), "prepare should complete");
    let _ = job_id;

    // Snapshot is now populated.
    let snap = app
        .prepared_snapshot
        .as_ref()
        .expect("snapshot should be populated after prepare");
    assert!(
        !snap.games.is_empty(),
        "expected `snap.games` to be non-empty"
    );

    // prepared_games now uses the snapshot (fast path).
    let games_snap = app
        .prepared_games(JunkMode::Default)
        .expect("snapshot path should work");
    assert_eq!(games_snap.len(), games_injected.len());
    assert!(app.library_ready());
}

#[test]
#[serial]
fn library_prepare_results_are_owned_by_each_app() {
    let mut earlier = VapourflyApp::new(None, true);
    let mut current = VapourflyApp::new(None, true);
    let earlier_ticket = earlier
        .job_runner
        .next_ticket(WorkflowKind::Prepare, "same-input");
    let current_ticket = current
        .job_runner
        .next_ticket(WorkflowKind::Prepare, "same-input");
    assert_eq!(earlier_ticket, current_ticket);
    earlier.prepare_job_id = Some(earlier_ticket);
    current.prepare_job_id = Some(current_ticket);

    // A worker can outlive its app. Its late result must not replace the
    // current app's result, even when app-local tickets are identical.
    current
        .prepare_result
        .set(current_ticket, Err("current owner".into()));
    let earlier_worker_result = Arc::clone(&earlier.prepare_result);
    drop(earlier);
    earlier_worker_result.set(earlier_ticket, Err("earlier owner".into()));
    assert_eq!(
        current
            .prepare_result
            .take_if(current_ticket)
            .unwrap()
            .unwrap_err(),
        "current owner"
    );
}

/// Cache refresh generation bump invalidates the snapshot.
#[test]
#[serial]
pub(crate) fn cache_refresh_generation_invalidates_snapshot() {
    let mut app = VapourflyApp::new(None, true);
    app.populate_demo_data();

    // Manually set a snapshot.
    let fp = app.library_prepare_fingerprint();
    app.prepared_snapshot = Some(PreparedLibrarySnapshot {
        fingerprint: fp,
        games: Arc::from(vec![]),
        overrides: ManualOverrides::default(),
        progress: Ok(Default::default()),
        preferences: Ok(Default::default()),
        taste: Err("Test snapshot has no profile".into()),
    });

    // Bump the generation — fingerprint changes, snapshot is stale.
    app.cache_refresh_generation = app.cache_refresh_generation.wrapping_add(1);
    let new_fp = app.library_prepare_fingerprint();
    assert_ne!(
        fp, new_fp,
        "fingerprint must change when cache_refresh_generation bumps"
    );
    assert!(
        app.prepared_snapshot
            .as_ref()
            .is_some_and(|s| s.fingerprint != new_fp),
        "snapshot must be stale after generation bump"
    );
}

/// Regression: a rescan that produces the same game count but changes
/// content (playtime, hidden state, collections) must invalidate the cached
/// snapshot. Previously the fingerprint used `scan_job_id` (None after
/// completion) + game count, so an unchanged count left the snapshot live.
/// `scan_generation` bumps on every accepted scan result, so the
/// fingerprint changes and `prepared_games` rejects the stale snapshot.
#[test]
#[serial]
pub(crate) fn rescan_with_same_game_count_invalidates_snapshot() {
    let mut app = VapourflyApp::new(None, true);
    app.populate_demo_data();
    let game_count = app.scan_result.as_ref().unwrap().games.len();

    // Build a snapshot holding a sentinel game that is NOT in the real
    // library, tagged with the current fingerprint.
    let fp = app.library_prepare_fingerprint();
    let mut sentinel = app
        .scan_result
        .as_ref()
        .unwrap()
        .games
        .first()
        .unwrap()
        .clone();
    sentinel.app_id = 999_999;
    sentinel.name = "STALE SENTINEL".into();
    app.prepared_snapshot = Some(PreparedLibrarySnapshot {
        fingerprint: fp,
        games: Arc::from(vec![sentinel.clone()]),
        overrides: ManualOverrides::default(),
        progress: Ok(Default::default()),
        preferences: Ok(Default::default()),
        taste: Err("Test snapshot has no profile".into()),
    });

    // Simulate a rescan accepted with the SAME game count but changed
    // content (scan_generation bumps on acceptance).
    app.scan_generation = app.scan_generation.wrapping_add(1);
    assert_eq!(
        app.scan_result.as_ref().unwrap().games.len(),
        game_count,
        "test precondition: game count unchanged"
    );

    let new_fp = app.library_prepare_fingerprint();
    assert_ne!(
        fp, new_fp,
        "fingerprint must change when scan_generation bumps even with same game count"
    );
    assert!(
        app.prepared_snapshot
            .as_ref()
            .is_some_and(|s| s.fingerprint != new_fp),
        "snapshot must be stale after scan_generation bump"
    );

    // prepared_games must NOT serve the stale snapshot: with no on-frame
    // fallback it returns None while the snapshot is stale (library not
    // ready).
    assert!(
        app.prepared_games(JunkMode::Default).is_none(),
        "prepared_games must return None while the snapshot is stale (no fallback)"
    );
    assert!(!app.library_ready());

    // After re-preparing (injected here as a synchronous stand-in for the
    // background prepare), the fresh snapshot is built from the real scan
    // result and must NOT contain the stale sentinel.
    app.inject_prepared_snapshot();
    assert!(app.library_ready());
    let games = app
        .prepared_games(JunkMode::Default)
        .expect("fresh snapshot should serve prepared_games");
    assert!(
        !games.iter().any(|g| g.app_id == sentinel.app_id),
        "prepared_games must not use the stale snapshot (sentinel leaked)"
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
pub(crate) fn library_filters_default_to_show_all() {
    let game = test_game(730, "Counter-Strike 2");
    let filters = LibraryFilters::default();
    assert!(game_matches_library_filters(&game, &filters));
}

#[test]
pub(crate) fn library_filters_installed_only_excludes_unowned_installs() {
    let mut game = test_game(730, "Counter-Strike 2");
    game.installed = false;
    let filters = LibraryFilters {
        installed_only: true,
        ..LibraryFilters::default()
    };
    assert!(!game_matches_library_filters(&game, &filters));
    game.installed = true;
    assert!(game_matches_library_filters(&game, &filters));
}

#[test]
pub(crate) fn library_filters_not_hidden_and_not_junk_exclude_flagged() {
    let mut game = test_game(999, "Demo");
    game.is_hidden = true;
    game.is_junk = true;

    let not_hidden = LibraryFilters {
        not_hidden: true,
        ..LibraryFilters::default()
    };
    assert!(!game_matches_library_filters(&game, &not_hidden));

    let not_junk = LibraryFilters {
        not_junk: true,
        ..LibraryFilters::default()
    };
    assert!(!game_matches_library_filters(&game, &not_junk));

    game.is_hidden = false;
    game.is_junk = false;
    assert!(game_matches_library_filters(&game, &not_hidden));
    assert!(game_matches_library_filters(&game, &not_junk));
}

#[test]
pub(crate) fn library_filters_search_matches_title_or_app_id() {
    let game = test_game(730, "Counter-Strike 2");
    let by_title = LibraryFilters {
        search: "counter".into(),
        ..LibraryFilters::default()
    };
    assert!(game_matches_library_filters(&game, &by_title));
    let by_id = LibraryFilters {
        search: "730".into(),
        ..LibraryFilters::default()
    };
    assert!(game_matches_library_filters(&game, &by_id));
    let miss = LibraryFilters {
        search: "factorio".into(),
        ..LibraryFilters::default()
    };
    assert!(!game_matches_library_filters(&game, &miss));
}

#[test]
pub(crate) fn project_library_games_sorts_installed_then_playtime() {
    let mut a = test_game(1, "Alpha");
    a.installed = false;
    a.playtime_minutes = Some(999);
    let mut b = test_game(2, "Bravo");
    b.installed = true;
    b.playtime_minutes = Some(10);
    let mut c = test_game(3, "Charlie");
    c.installed = true;
    c.playtime_minutes = Some(100);

    let projected = project_library_games(&[a, b, c], &LibraryFilters::default());
    assert_eq!(
        projected.iter().map(|g| g.app_id).collect::<Vec<_>>(),
        vec![3, 2, 1]
    );
}

#[test]
pub(crate) fn library_filters_advanced_genre_match() {
    let mut game = test_game(1, "A");
    game.igdb = Some(vapourfly_core::models::IgdbData {
        igdb_id: 1,
        name: "A".into(),
        slug: None,
        rating_0_100: None,
        total_rating_0_100: None,
        genres: vec!["Cozy".into(), "Puzzle".into()],
        themes: vec![],
        keywords: vec![],
        similar_game_ids: vec![],
        steam_app_id_confirmed: false,
        time_to_beat: None,
    });
    let filters = LibraryFilters {
        genre: "cozy".into(),
        ..Default::default()
    };
    assert!(game_matches_library_filters(&game, &filters));

    let filters_no_match = LibraryFilters {
        genre: "shooter".into(),
        ..Default::default()
    };
    assert!(!game_matches_library_filters(&game, &filters_no_match));
}

#[test]
pub(crate) fn library_filters_unplayed_only_excludes_played() {
    let mut unplayed = test_game(1, "A");
    unplayed.playtime_minutes = Some(0);
    let mut played = test_game(2, "B");
    played.playtime_minutes = Some(120);

    let filters = LibraryFilters {
        unplayed_only: true,
        ..Default::default()
    };
    assert!(game_matches_library_filters(&unplayed, &filters));
    assert!(!game_matches_library_filters(&played, &filters));
}

#[test]
pub(crate) fn library_filters_proton_tier_threshold() {
    let mut platinum = test_game(1, "A");
    platinum.protondb = Some(vapourfly_core::models::ProtonDbData {
        tier: ProtonTier::Platinum,
        confidence: None,
        score: None,
    });
    let mut borked = test_game(2, "B");
    borked.protondb = Some(vapourfly_core::models::ProtonDbData {
        tier: ProtonTier::Borked,
        confidence: None,
        score: None,
    });

    // Gold threshold: Platinum passes, Borked doesn't.
    let filters = LibraryFilters {
        proton_tier: Some(ProtonTier::Gold),
        ..Default::default()
    };
    assert!(game_matches_library_filters(&platinum, &filters));
    assert!(!game_matches_library_filters(&borked, &filters));
}

#[test]
pub(crate) fn library_filters_short_sessions_prefers_hltb_main_story() {
    // Game with HLTB main_story_seconds but NO igdb.time_to_beat.
    // Short sessions must use hltb.main_story_seconds (the canonical,
    // normalized field), not only igdb.time_to_beat.normally_seconds.
    let mut short_hltb = test_game(100, "Short HLTB");
    short_hltb.hltb = Some(vapourfly_core::models::HltbData {
        main_story_seconds: Some(4800), // 80 min — fits a 120 min session
        main_extra_seconds: None,
        completionist_seconds: None,
        source: vapourfly_core::models::HltbSource::IgdbGameTimeToBeat,
    });
    // No igdb.time_to_beat — the old code would exclude this game.
    short_hltb.igdb = Some(vapourfly_core::models::IgdbData {
        igdb_id: 100,
        name: "Short HLTB".into(),
        slug: None,
        rating_0_100: None,
        total_rating_0_100: None,
        genres: vec![],
        themes: vec![],
        keywords: vec![],
        similar_game_ids: vec![],
        steam_app_id_confirmed: true,
        time_to_beat: None,
    });

    let mut long_hltb = test_game(101, "Long HLTB");
    long_hltb.hltb = Some(vapourfly_core::models::HltbData {
        main_story_seconds: Some(14_400), // 240 min — too long
        main_extra_seconds: None,
        completionist_seconds: None,
        source: vapourfly_core::models::HltbSource::IgdbGameTimeToBeat,
    });

    let filters = LibraryFilters {
        hltb_max_minutes: Some(120),
        ..Default::default()
    };
    assert!(
        game_matches_library_filters(&short_hltb, &filters),
        "short HLTB game (80 min) must match a 120 min session filter"
    );
    assert!(
        !game_matches_library_filters(&long_hltb, &filters),
        "long HLTB game (240 min) must not match a 120 min session filter"
    );
}

#[test]
pub(crate) fn library_filters_short_sessions_igdb_time_to_beat_is_fallback() {
    // A game with only igdb.time_to_beat (no HLTB) still matches via fallback.
    let mut igdb_only = test_game(200, "IGDB only");
    igdb_only.igdb = Some(vapourfly_core::models::IgdbData {
        igdb_id: 200,
        name: "IGDB only".into(),
        slug: None,
        rating_0_100: None,
        total_rating_0_100: None,
        genres: vec![],
        themes: vec![],
        keywords: vec![],
        similar_game_ids: vec![],
        steam_app_id_confirmed: true,
        time_to_beat: Some(vapourfly_core::models::IgdbTimeToBeat {
            normally_seconds: Some(3600), // 60 min
            hastily_seconds: None,
            completely_seconds: None,
            submission_count: None,
        }),
    });

    let filters = LibraryFilters {
        hltb_max_minutes: Some(120),
        ..Default::default()
    };
    assert!(
        game_matches_library_filters(&igdb_only, &filters),
        "igdb.time_to_beat fallback must still work"
    );
}

#[test]
pub(crate) fn library_filter_fields_match_three_toggle_contract() {
    // Guard against reintroducing Unplayed / include-only Hidden or Junk toggles.
    let app = VapourflyApp::new(None, false);
    assert!(!app.filter_installed_only);
    assert!(!app.filter_not_hidden);
    assert!(!app.filter_not_junk);
    assert!(app.library_selected_app_id.is_none());
}

#[test]
#[serial]
pub(crate) fn library_scope_segment_filters_expected_subsets() {
    let mut app = VapourflyApp::new(None, true);
    app.populate_demo_data();
    app.inject_prepared_snapshot();

    app.apply_library_scope(LibraryScope::Installed);
    let installed = app.filtered_games();
    assert!(
        !installed.is_empty(),
        "expected `installed` to be non-empty"
    );
    assert!(installed.iter().all(|game| game.installed));

    app.apply_library_scope(LibraryScope::Unplayed);
    let unplayed = app.filtered_games();
    assert!(!unplayed.is_empty(), "expected `unplayed` to be non-empty");
    assert!(
        unplayed
            .iter()
            .all(|game| game.playtime_minutes.unwrap_or(0) == 0)
    );

    app.apply_library_scope(LibraryScope::Hidden);
    let hidden = app.filtered_games();
    assert_eq!(hidden.len(), 2);
    assert!(hidden.iter().all(|game| game.is_hidden));
}

#[test]
pub(crate) fn library_filters_tag_matches_rawg_tags() {
    let mut game = test_game(1, "A");
    game.rawg = Some(vapourfly_core::models::RawgData {
        rawg_id: 1,
        rating_0_5: None,
        ratings_count: None,
        genres: vec![],
        tags: vec!["multiplayer".into(), "competitive".into()],
        stores: vec![],
    });
    let filters = LibraryFilters {
        tag: "multi".into(),
        ..Default::default()
    };
    assert!(game_matches_library_filters(&game, &filters));

    let filters_no = LibraryFilters {
        tag: "singleplayer".into(),
        ..Default::default()
    };
    assert!(!game_matches_library_filters(&game, &filters_no));
}

#[test]
pub(crate) fn library_filters_playtime_range() {
    let mut low = test_game(1, "Low");
    low.playtime_minutes = Some(30);
    let mut high = test_game(2, "High");
    high.playtime_minutes = Some(500);

    let filters = LibraryFilters {
        playtime_min_minutes: Some(60),
        playtime_max_minutes: Some(400),
        ..Default::default()
    };
    assert!(!game_matches_library_filters(&low, &filters));
    assert!(!game_matches_library_filters(&high, &filters));

    let mut mid = test_game(3, "Mid");
    mid.playtime_minutes = Some(200);
    assert!(game_matches_library_filters(&mid, &filters));
}

#[test]
pub(crate) fn library_filters_hltb_min_range() {
    let mut short_g = test_game(1, "Short");
    short_g.hltb = Some(vapourfly_core::models::HltbData {
        main_story_seconds: Some(3600), // 60 min
        main_extra_seconds: None,
        completionist_seconds: None,
        source: vapourfly_core::models::HltbSource::IgdbGameTimeToBeat,
    });
    let mut long_g = test_game(2, "Long");
    long_g.hltb = Some(vapourfly_core::models::HltbData {
        main_story_seconds: Some(18000), // 300 min
        main_extra_seconds: None,
        completionist_seconds: None,
        source: vapourfly_core::models::HltbSource::IgdbGameTimeToBeat,
    });

    let filters = LibraryFilters {
        hltb_min_minutes: Some(120),
        ..Default::default()
    };
    assert!(!game_matches_library_filters(&short_g, &filters));
    assert!(game_matches_library_filters(&long_g, &filters));
}

#[test]
pub(crate) fn library_sort_by_name() {
    let a = test_game(1, "Zebra");
    let b = test_game(2, "Alpha");
    let c = test_game(3, "Mike");

    let filters = LibraryFilters {
        sort_by: LibrarySort::Name,
        ..Default::default()
    };
    let projected = project_library_games(&[a, b, c], &filters);
    assert_eq!(
        projected.iter().map(|g| g.app_id).collect::<Vec<_>>(),
        vec![2, 3, 1]
    );
}

#[test]
pub(crate) fn library_sort_by_playtime_desc() {
    let mut a = test_game(1, "A");
    a.playtime_minutes = Some(10);
    let mut b = test_game(2, "B");
    b.playtime_minutes = Some(500);
    let mut c = test_game(3, "C");
    c.playtime_minutes = Some(100);

    let filters = LibraryFilters {
        sort_by: LibrarySort::Playtime,
        sort_desc: false, // default: high-to-low
        ..Default::default()
    };
    let projected = project_library_games(&[a, b, c], &filters);
    assert_eq!(
        projected.iter().map(|g| g.app_id).collect::<Vec<_>>(),
        vec![2, 3, 1]
    );
}

#[test]
pub(crate) fn library_sort_by_appid() {
    let a = test_game(300, "A");
    let b = test_game(100, "B");
    let c = test_game(200, "C");

    let filters = LibraryFilters {
        sort_by: LibrarySort::AppId,
        ..Default::default()
    };
    let projected = project_library_games(&[a, b, c], &filters);
    assert_eq!(
        projected.iter().map(|g| g.app_id).collect::<Vec<_>>(),
        vec![100, 200, 300]
    );
}

#[test]
pub(crate) fn rule_label_formats_all_variants() {
    assert_eq!(rule_label(&PlaylistRule::Installed), "Installed");
    assert_eq!(rule_label(&PlaylistRule::NotJunk), "Not junk");
    assert_eq!(rule_label(&PlaylistRule::NotHidden), "Not hidden");
    assert_eq!(
        rule_label(&PlaylistRule::ControllerSupportFull),
        "Full controller"
    );
    assert_eq!(
        rule_label(&PlaylistRule::HltbMaxMinutes { minutes: 120 }),
        "HLTB ≤ 2h"
    );
    assert_eq!(
        rule_label(&PlaylistRule::HasGenre {
            genre: "RPG".into()
        }),
        "Genre: RPG"
    );
    assert_eq!(
        rule_label(&PlaylistRule::HasTag {
            tag: "multiplayer".into()
        }),
        "Tag: multiplayer"
    );
    assert_eq!(
        rule_label(&PlaylistRule::PlaytimeBetween { min: 0, max: 120 }),
        "Played 0–120m"
    );
    assert_eq!(
        rule_label(&PlaylistRule::RatingAtLeast { rating_0_5: 3.5 }),
        "Rating ≥ 3.5"
    );
    assert_eq!(
        rule_label(&PlaylistRule::And(vec![
            PlaylistRule::Installed,
            PlaylistRule::NotJunk
        ])),
        "All of (2)"
    );
    assert_eq!(
        rule_label(&PlaylistRule::Or(vec![PlaylistRule::Installed])),
        "Any of (1)"
    );
}

#[test]
pub(crate) fn playlist_rule_playtime_between_json_round_trip() {
    let rule = PlaylistRule::PlaytimeBetween { min: 30, max: 300 };
    let json = serde_json::to_string(&rule).unwrap();
    let parsed: PlaylistRule = serde_json::from_str(&json).unwrap();
    assert_eq!(rule, parsed);
}

#[test]
pub(crate) fn playlist_rule_rating_at_least_json_round_trip() {
    let rule = PlaylistRule::RatingAtLeast { rating_0_5: 4.0 };
    let json = serde_json::to_string(&rule).unwrap();
    let parsed: PlaylistRule = serde_json::from_str(&json).unwrap();
    assert_eq!(rule, parsed);
}

#[test]
pub(crate) fn parse_current_rules_preserves_invalid_json() {
    // When the JSON is invalid, parse_current_rules must return Err,
    // not silently fall back to an empty array.
    let mut app = VapourflyApp::new(None, false);
    app.playlist_edit_rules = "[{invalid json}".into();
    let result = app.parse_current_rules();
    assert!(result.is_err(), "invalid JSON must produce an error");
}

#[test]
pub(crate) fn append_rule_to_json_preserves_existing_on_invalid_json() {
    // When the JSON is invalid, append_rule_to_json must NOT wipe
    // the existing content — it must return Err and leave the field
    // unchanged.
    let mut app = VapourflyApp::new(None, false);
    let original = "[{invalid json}".to_string();
    app.playlist_edit_rules = original.clone();
    let result = app.append_rule_to_json(PlaylistRule::Installed);
    assert!(result.is_err());
    // The field must be unchanged — no data loss.
    assert_eq!(app.playlist_edit_rules, original);
}

#[test]
pub(crate) fn append_rule_to_json_appends_to_valid_json() {
    let mut app = VapourflyApp::new(None, false);
    // Use the proper adjacently-tagged JSON format.
    let initial = serde_json::to_string(&vec![PlaylistRule::Installed]).unwrap();
    app.playlist_edit_rules = initial;
    app.append_rule_to_json(PlaylistRule::NotJunk).unwrap();
    let rules: Vec<PlaylistRule> = serde_json::from_str(&app.playlist_edit_rules).unwrap();
    assert_eq!(rules.len(), 2);
    assert!(matches!(rules[0], PlaylistRule::Installed));
    assert!(matches!(rules[1], PlaylistRule::NotJunk));
}

#[test]
pub(crate) fn append_rule_to_json_appends_to_empty() {
    let mut app = VapourflyApp::new(None, false);
    app.playlist_edit_rules = String::new();
    app.append_rule_to_json(PlaylistRule::Installed).unwrap();
    let rules: Vec<PlaylistRule> = serde_json::from_str(&app.playlist_edit_rules).unwrap();
    assert_eq!(rules.len(), 1);
    assert!(matches!(rules[0], PlaylistRule::Installed));
}

#[test]
pub(crate) fn build_playlist_rejects_reversed_playtime_range() {
    // PlaytimeBetween with min > max should not be directly buildable
    // via the visual editor (the Add button is disabled). But if
    // someone writes it in JSON, build_playlist_from_edit_fields should
    // still accept it (the rule itself is valid JSON). The validation
    // is at the UI layer, not the data layer. This test confirms the
    // rule parses correctly in both directions.
    let rule = PlaylistRule::PlaytimeBetween { min: 300, max: 30 };
    let json = serde_json::to_string(&rule).unwrap();
    let parsed: PlaylistRule = serde_json::from_str(&json).unwrap();
    assert_eq!(rule, parsed);
    // The visual editor prevents this via min <= max check, but the
    // data model does not reject it — that's intentional (the rule
    // engine handles it as "no games match").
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
pub(crate) fn discover_seed_resolves_name_or_app_id() {
    let mut app = VapourflyApp::new(None, false);
    app.scan_result = Some(ScanResult {
        games: vec![test_game(1001, "Fields of Luma")],
        warnings: vec![],
        steam_dir: "/tmp".into(),
        account: "demo".into(),
    });
    app.discover_seed = "1001".into();
    assert_eq!(app.resolve_discover_seed().unwrap(), Some(1001));
    app.discover_seed = "fields of luma".into();
    assert_eq!(app.resolve_discover_seed().unwrap(), Some(1001));
    app.discover_seed = "no such game".into();
    assert!(app.resolve_discover_seed().is_err());
    app.discover_seed.clear();
    assert_eq!(app.resolve_discover_seed().unwrap(), None);
}

#[test]
pub(crate) fn pending_action_is_clone() {
    let a = PendingAction::JunkApply;
    let _b = a.clone();
    let c = PendingAction::BackupRestore(PathBuf::from("/tmp/test"));
    let _d = c.clone();
}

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
fn playlist_editor_dirty_tracks_loaded_and_new_edits() {
    let mut app = VapourflyApp::new(None, false);
    assert!(!app.playlist_editor_dirty());

    app.playlist_edit_name = "Draft".into();
    assert!(app.playlist_editor_dirty());

    let mut loaded = VapourflyApp::new(None, false);
    let pf = sample_generator_playlist("sample", vec![440, 730]);
    loaded.adopt_playlist_for_edit(&pf);
    assert!(!loaded.playlist_editor_dirty());
    loaded.playlist_edit_app_ids = "440,730".into();
    assert!(
        !loaded.playlist_editor_dirty(),
        "CSV whitespace alone is not an unsaved change"
    );
    loaded.apply_playlist_name_edit("Renamed".into());
    assert!(loaded.playlist_editor_dirty());
}

#[test]
fn playlist_editor_dirty_ignores_manual_app_id_order() {
    let mut app = VapourflyApp::new(None, false);
    let pf = sample_generator_playlist("ranked", vec![730, 440]);
    app.adopt_playlist_for_edit(&pf);
    assert!(
        !app.playlist_editor_dirty(),
        "manual AppID order is not semantic playlist content"
    );
}

#[test]
fn playlist_editor_dirty_keeps_unsaveable_manual_entries_for_rules() {
    let mut app = VapourflyApp::new(None, false);
    let pf = PlaylistFile {
        vapourfly_schema: VAPOURFLY_PLAYLIST_SCHEMA.into(),
        created_by: "test".into(),
        playlist: Playlist {
            id: "rules".into(),
            name: "Rules".into(),
            description: String::new(),
            content: PlaylistContent::Rules {
                rules: vec![PlaylistRule::Installed],
            },
        },
    };
    app.adopt_playlist_for_edit(&pf);
    assert!(!app.playlist_editor_dirty());

    app.playlist_edit_app_ids = "440".into();
    assert!(
        app.playlist_editor_dirty(),
        "manual entries in a rules editor would be discarded by relaunch"
    );
}

#[test]
fn playlist_match_fingerprint_tracks_current_editor() {
    let mut app = VapourflyApp::new(None, false);
    let pf = sample_generator_playlist("sample", vec![440, 730]);
    app.adopt_playlist_for_edit(&pf);
    let clean_fp = app.current_playlist_match_fp();
    assert_ne!(clean_fp, "");

    app.playlist_edit_app_ids = "440,730,105600".into();
    let edited_fp = app.current_playlist_match_fp();
    assert_ne!(clean_fp, edited_fp);

    app.playlist_edit_app_ids = "440,730".into();
    assert_eq!(clean_fp, app.current_playlist_match_fp());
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
pub(crate) fn recommend_request_uses_optional_seed_input() {
    let mut app = VapourflyApp::new(None, false);
    app.recommend_minutes = "90".into();
    app.recommend_count = "7".into();
    app.recommend_seed = "12345".into();
    app.recommend_deck = true;
    app.recommend_installed_only = true;

    let request = app.recommend_request_from_inputs().unwrap();

    assert_eq!(request.available_minutes, 90);
    assert_eq!(request.count, 7);
    assert_eq!(request.seed, Some(12345));
    assert!(request.deck_mode);
    assert!(request.include_installed_only);

    app.recommend_seed.clear();
    assert_eq!(app.recommend_request_from_inputs().unwrap().seed, None);
}

#[test]
pub(crate) fn recommend_request_carries_excluded_collections() {
    let mut app = VapourflyApp::new(None, false);
    app.recommend_minutes = "60".into();
    app.recommend_count = "5".into();
    app.recommend_exclude_collections = vec!["Favorites".into(), "Backlog".into()];

    let request = app.recommend_request_from_inputs().unwrap();
    assert_eq!(
        request.exclude_collections,
        vec!["Favorites".to_string(), "Backlog".to_string()]
    );
}

#[test]
pub(crate) fn recommend_request_rejects_invalid_input() {
    let mut app = VapourflyApp::new(None, false);
    app.recommend_minutes = "soon".into();

    let err = app.recommend_request_from_inputs().unwrap_err();

    assert!(err.contains("Available minutes"));
}

#[test]
pub(crate) fn discover_options_use_count_and_seed_inputs() {
    let mut app = VapourflyApp::new(None, false);
    app.discover_seed = "367520".into();
    app.discover_count = "12".into();

    let options = app.discover_options_from_inputs().unwrap();

    assert_eq!(options.seed_app_id, Some(367520));
    assert_eq!(options.count, 12);

    app.discover_seed.clear();
    assert_eq!(
        app.discover_options_from_inputs().unwrap().seed_app_id,
        None
    );
}

#[test]
pub(crate) fn load_playlist_from_store_adopts_edit_fields() {
    let dir = TempDir::new().unwrap();
    let mut app = VapourflyApp::new(None, false);
    app.playlist_store_dir = Some(dir.path().to_path_buf());

    let pf = sample_generator_playlist("my-list", vec![730, 440]);
    playlist_store::put(dir.path(), &pf).unwrap();

    app.load_playlist_from_store("my-list").unwrap();
    assert_eq!(app.playlist_edit_id, "my-list");
    assert_eq!(app.playlist_edit_name, "Generated");
    // Store export sorts AppIDs ascending.
    assert_eq!(app.playlist_edit_app_ids, "440, 730");
    assert_eq!(app.playlist_load_selected, "my-list");
    assert!(app.playlist_last_import.is_some());
}

#[test]
pub(crate) fn run_discover_generate_writes_slot_and_results() {
    let fixtures =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/fixtures/steam_minimal");
    let dir = TempDir::new().unwrap();
    let mut app = VapourflyApp::new(Some(fixtures), false);
    app.playlist_store_dir = Some(dir.path().to_path_buf());
    app.preferences_dir = dir.path().join("preferences");
    app.config.as_mut().unwrap().account = Some("76561198000000000".into());
    app.load_accounts_quietly();
    let account = app.active_account().unwrap().account_name.clone();

    // Minimal scan so prepared_games has data (empty is fine for empty picks).
    app.scan_result = Some(ScanResult {
        steam_dir: "/tmp".into(),
        account,
        games: Vec::new(),
        warnings: Vec::new(),
    });
    // Inject a prepared snapshot so prepared_games serves the library
    // without the (removed) on-frame fallback.
    app.inject_prepared_snapshot();
    app.discover_count = "5".into();

    let pf = app.run_discover_generate().unwrap();
    assert_eq!(pf.playlist.id, "discover");
    assert!(dir.path().join("discover.json").is_file());
    assert!(app.discover_last_playlist.is_some());
    // Empty library → empty results, but still a written slot.
    assert!(
        app.discover_results.is_empty(),
        "{:?}",
        app.discover_results
    );
    assert_eq!(app.playlist_edit_id, "discover");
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

#[test]
pub(crate) fn generator_slot_ids_are_stable_per_identity() {
    assert_eq!(GeneratorIdentity::Discover.slot_id(), "discover");
    assert_eq!(
        GeneratorIdentity::Dynamic(DynamicTemplate::DeckSession).slot_id(),
        "dynamic-deck-session"
    );
    assert_eq!(
        GeneratorIdentity::Dynamic(DynamicTemplate::FinishIt).slot_id(),
        "dynamic-finish-it"
    );
    assert_eq!(
        GeneratorIdentity::Mood(EditorialMood::QuickRound).slot_id(),
        "mood-quick-round"
    );
    assert_eq!(
        GeneratorIdentity::Mood(EditorialMood::FridayParty).slot_id(),
        "mood-friday-party"
    );
}

#[test]
pub(crate) fn put_generator_slot_writes_stable_id_and_overwrites_on_regenerate() {
    let dir = TempDir::new().unwrap();
    let store = dir.path();

    // Discover: one slot regardless of content/source id.
    let first = put_generator_slot(
        store,
        GeneratorIdentity::Discover,
        sample_generator_playlist("discover-taste", vec![10, 20]),
    )
    .unwrap();
    assert_eq!(first.playlist.id, "discover");
    let loaded = playlist_store::get(store, "discover").unwrap();
    match &loaded.playlist.content {
        PlaylistContent::Manual { app_ids } => assert_eq!(app_ids, &vec![10, 20]),
        _ => panic!("expected manual"),
    }

    let second = put_generator_slot(
        store,
        GeneratorIdentity::Discover,
        sample_generator_playlist("discover-367520", vec![30, 40, 50]),
    )
    .unwrap();
    assert_eq!(second.playlist.id, "discover");
    let ids = playlist_store::list_ids(store).unwrap();
    assert_eq!(
        ids,
        vec!["discover"],
        "regenerate must not create a second id"
    );
    let reloaded = playlist_store::get(store, "discover").unwrap();
    match reloaded.playlist.content {
        PlaylistContent::Manual { app_ids } => assert_eq!(app_ids, vec![30, 40, 50]),
        _ => panic!("expected manual"),
    }

    // Dynamic template slot is independent of Discover.
    let dyn_pf = put_generator_slot(
        store,
        GeneratorIdentity::Dynamic(DynamicTemplate::DeckSession),
        sample_generator_playlist("deck-session", vec![1]),
    )
    .unwrap();
    assert_eq!(dyn_pf.playlist.id, "dynamic-deck-session");
    put_generator_slot(
        store,
        GeneratorIdentity::Dynamic(DynamicTemplate::DeckSession),
        sample_generator_playlist("deck-session", vec![2, 3]),
    )
    .unwrap();
    let dyn_loaded = playlist_store::get(store, "dynamic-deck-session").unwrap();
    match dyn_loaded.playlist.content {
        PlaylistContent::Manual { app_ids } => assert_eq!(app_ids, vec![2, 3]),
        _ => panic!("expected manual"),
    }

    // Editorial mood slot.
    put_generator_slot(
        store,
        GeneratorIdentity::Mood(EditorialMood::QuickRound),
        sample_generator_playlist("mood-quick-round", vec![7]),
    )
    .unwrap();
    put_generator_slot(
        store,
        GeneratorIdentity::Mood(EditorialMood::QuickRound),
        sample_generator_playlist("mood-quick-round", vec![8, 9]),
    )
    .unwrap();
    let mood_loaded = playlist_store::get(store, "mood-quick-round").unwrap();
    match mood_loaded.playlist.content {
        PlaylistContent::Manual { app_ids } => assert_eq!(app_ids, vec![8, 9]),
        _ => panic!("expected manual"),
    }

    let mut all = playlist_store::list_ids(store).unwrap();
    all.sort();
    assert_eq!(
        all,
        vec!["discover", "dynamic-deck-session", "mood-quick-round"]
    );
}

#[test]
pub(crate) fn app_store_generator_playlist_uses_injected_store_dir() {
    let dir = TempDir::new().unwrap();
    let mut app = VapourflyApp::new(None, false);
    app.playlist_store_dir = Some(dir.path().to_path_buf());

    let pf = app
        .store_generator_playlist(
            GeneratorIdentity::Discover,
            sample_generator_playlist("ignored-id", vec![100]),
        )
        .unwrap();
    assert_eq!(pf.playlist.id, "discover");
    assert!(dir.path().join("discover.json").is_file());
    assert!(!dir.path().join("ignored-id.json").exists());
}

/// Regression: a Dynamic result started with `deck-session` must land in the
/// `dynamic-deck-session` slot even if the user switches the chooser to
/// `finish-it` while the job is running. The result carries the identity
/// captured at start time; the poll must use it, not the current chooser.
#[test]
#[serial]
pub(crate) fn dynamic_result_uses_start_time_identity_not_current_chooser() {
    DYNAMIC_RESULT.clear();
    let dir = TempDir::new().unwrap();
    let mut app = VapourflyApp::new(None, true);
    app.playlist_store_dir = Some(dir.path().to_path_buf());
    app.populate_demo_data();
    // Simulate a deck-session job that already produced a result.
    app.dynamic_template = DynamicTemplate::DeckSession.id().into();
    let job_id = app
        .job_runner
        .next_ticket(WorkflowKind::Dynamic, "dynamic:deck-session:90:25");
    app.dynamic_job_id = Some(job_id);
    app.dynamic_loading = true;
    let pf = sample_generator_playlist("dynamic-deck-session", vec![1000, 1007]);
    DYNAMIC_RESULT.set(
        job_id,
        Ok(GeneratorJobResult {
            identity: GeneratorIdentity::Dynamic(DynamicTemplate::DeckSession),
            playlist: pf,
        }),
    );
    // User switches chooser to finish-it AFTER the job started.
    app.dynamic_template = DynamicTemplate::FinishIt.id().into();

    app.poll_generator_results();

    // Result must be stored under the start-time identity's slot.
    assert!(
        dir.path().join("dynamic-deck-session.json").is_file(),
        "result must land in dynamic-deck-session, not dynamic-finish-it"
    );
    assert!(
        !dir.path().join("dynamic-finish-it.json").exists(),
        "drifted chooser must not redirect the result"
    );
    assert!(!app.dynamic_loading);
}

/// Regression: a Mood result must use the start-time mood identity even if
/// the user changes the mood chooser mid-job.
#[test]
#[serial]
pub(crate) fn mood_result_uses_start_time_identity_not_current_chooser() {
    MOOD_RESULT.clear();
    let dir = TempDir::new().unwrap();
    let mut app = VapourflyApp::new(None, true);
    app.playlist_store_dir = Some(dir.path().to_path_buf());
    app.populate_demo_data();
    app.editorial_mood = EditorialMood::QuickRound.id().into();
    let job_id = app
        .job_runner
        .next_ticket(WorkflowKind::Mood, "mood:quick-round");
    app.mood_job_id = Some(job_id);
    app.mood_loading = true;
    let pf = sample_generator_playlist("mood-quick-round", vec![1002, 1009]);
    MOOD_RESULT.set(
        job_id,
        Ok(GeneratorJobResult {
            identity: GeneratorIdentity::Mood(EditorialMood::QuickRound),
            playlist: pf,
        }),
    );
    // User switches mood mid-job.
    app.editorial_mood = EditorialMood::FridayParty.id().into();

    app.poll_generator_results();

    assert!(
        dir.path().join("mood-quick-round.json").is_file(),
        "result must land in mood-quick-round, not mood-friday-party"
    );
    assert!(
        !dir.path().join("mood-friday-party.json").exists(),
        "drifted chooser must not redirect the result"
    );
    assert!(!app.mood_loading);
}

/// Regression: when the user makes the Dynamic minutes input invalid
/// mid-job, the stale result must NOT be adopted into the edit surface.
#[test]
#[serial]
pub(crate) fn dynamic_invalid_input_mid_job_discards_result() {
    DYNAMIC_RESULT.clear();
    let dir = TempDir::new().unwrap();
    let mut app = VapourflyApp::new(None, true);
    app.playlist_store_dir = Some(dir.path().to_path_buf());
    app.populate_demo_data();
    app.dynamic_template = DynamicTemplate::DeckSession.id().into();
    app.dynamic_minutes = "90".into();
    app.dynamic_count = "25".into();
    let job_id = app
        .job_runner
        .next_ticket(WorkflowKind::Dynamic, "dynamic:deck-session:90:25:lib=0");
    app.dynamic_job_id = Some(job_id);
    app.dynamic_loading = true;
    // Clear any prior import so we can detect adoption.
    app.playlist_last_import = None;
    let pf = sample_generator_playlist("dynamic-deck-session", vec![1000, 1007]);
    DYNAMIC_RESULT.set(
        job_id,
        Ok(GeneratorJobResult {
            identity: GeneratorIdentity::Dynamic(DynamicTemplate::DeckSession),
            playlist: pf,
        }),
    );
    // User makes minutes invalid mid-job.
    app.dynamic_minutes = "abc".into();

    app.poll_generator_results();

    // Result must NOT be adopted — playlist_last_import stays None.
    assert!(
        app.playlist_last_import.is_none(),
        "stale result must not be adopted when input is invalid"
    );
    assert!(!app.dynamic_loading);
    assert!(app.dynamic_job_id.is_none());
}

/// Regression: when the user makes the Mood chooser invalid mid-job,
/// the stale result must NOT be adopted into the edit surface.
#[test]
#[serial]
pub(crate) fn mood_invalid_input_mid_job_discards_result() {
    MOOD_RESULT.clear();
    let dir = TempDir::new().unwrap();
    let mut app = VapourflyApp::new(None, true);
    app.playlist_store_dir = Some(dir.path().to_path_buf());
    app.populate_demo_data();
    app.editorial_mood = EditorialMood::QuickRound.id().into();
    let job_id = app
        .job_runner
        .next_ticket(WorkflowKind::Mood, "mood:quick-round:lib=0");
    app.mood_job_id = Some(job_id);
    app.mood_loading = true;
    app.playlist_last_import = None;
    let pf = sample_generator_playlist("mood-quick-round", vec![1002, 1009]);
    MOOD_RESULT.set(
        job_id,
        Ok(GeneratorJobResult {
            identity: GeneratorIdentity::Mood(EditorialMood::QuickRound),
            playlist: pf,
        }),
    );
    // User makes mood invalid mid-job.
    app.editorial_mood = "nonexistent-mood".into();

    app.poll_generator_results();

    assert!(
        app.playlist_last_import.is_none(),
        "stale result must not be adopted when mood is invalid"
    );
    assert!(!app.mood_loading);
    assert!(app.mood_job_id.is_none());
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
#[serial]
fn taste_profile_recomputes_preferences_and_rejects_account_switch() {
    let temp = tempfile::tempdir().unwrap();
    let mut app = achievement_test_app(temp.path());
    app.ui_demo = false;
    app.preferences_dir = temp.path().join("preferences");
    for game in &mut app.scan_result.as_mut().unwrap().games {
        game.playtime_minutes = Some(0);
        game.playtime_2wks_minutes = Some(0);
        game.is_hidden = false;
        game.is_junk = false;
    }
    app.inject_prepared_snapshot();
    assert_eq!(
        app.taste_profile().unwrap().taste.long_term,
        [] as [vapourfly_core::taste::TagStrength; 0]
    );
    let id = app
        .prepared_snapshot
        .as_ref()
        .unwrap()
        .games
        .iter()
        .find(|g| g.igdb.is_some() || g.rawg.is_some() || g.steam_store.is_some())
        .unwrap()
        .app_id;
    app.edit_preference(Some(id), Some(Choice::Interested))
        .unwrap();
    assert_ne!(
        app.taste_profile().unwrap().taste.long_term,
        [] as [vapourfly_core::taste::TagStrength; 0]
    );
    assert_eq!(
        app.taste_profile().unwrap().taste.recent,
        [] as [vapourfly_core::taste::TagStrength; 0]
    );
    app.edit_preference(Some(id), None).unwrap();
    assert_eq!(
        app.taste_profile().unwrap().taste.long_term,
        [] as [vapourfly_core::taste::TagStrength; 0]
    );
    app.config.as_mut().unwrap().account = Some("76561198000000002".into());
    assert!(app.taste_profile().is_err());
}

#[test]
#[serial]
fn taste_profile_activity_refresh_invalidates_prepared_snapshot() {
    ACTIVITY_RESULT.clear();
    let temp = tempfile::tempdir().unwrap();
    let mut app = achievement_test_app(temp.path());
    let id = app.active_account().unwrap().steam_id64.clone();
    let ticket = app
        .job_runner
        .next_ticket(WorkflowKind::AccountActivity, &id);
    app.activity_job_id = Some(ticket);
    app.activity_loading = true;
    let generation = app.cache_refresh_generation;
    ACTIVITY_RESULT.set(ticket, Ok(Ok(None)));
    app.tick();
    assert_ne!(app.cache_refresh_generation, generation);
    assert!(
        app.taste_profile().is_err(),
        "old profile cannot remain visible after refresh"
    );
    ACTIVITY_RESULT.clear();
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

#[test]
#[serial]
fn personal_clear_gui_cancel_switch_busy_confirm_and_partial_failure_reload() {
    use vapourfly_api::personal_data::ClearScope;
    let temp = tempfile::tempdir().unwrap();
    let mut app = achievement_test_app(&temp.path().join("cache"));
    app.story_dir = temp.path().join("story");
    app.preferences_dir = temp.path().join("preferences");
    app.ui_demo = false;
    app.offline_mode = true;
    let id = "76561198000000001";
    let game = app.scan_result.as_ref().unwrap().games[0].app_id;
    vapourfly_core::progress::set_story_completed(&app.story_dir, id, game, true).unwrap();
    preferences::set(&app.preferences_dir, id, game, Some(Choice::Interested), 1).unwrap();
    app.inject_prepared_snapshot();
    let plan = app.preview_personal_clear(ClearScope::Authored).unwrap();
    drop(plan);
    assert!(app.story_dir.join(id).exists());
    assert!(
        app.preview_personal_clear(ClearScope::Authored).is_ok(),
        "cancel releases locks"
    );
    app.activity_loading = true;
    assert!(app.preview_personal_clear(ClearScope::Cached).is_err());
    app.activity_loading = false;
    let plan = app.preview_personal_clear(ClearScope::Authored).unwrap();
    app.config.as_mut().unwrap().account = Some("missing".into());
    assert!(app.confirm_personal_clear(plan).is_err());
    assert!(app.story_dir.join(id).exists());
    app.config.as_mut().unwrap().account = Some("alpha".into());
    let plan = app.preview_personal_clear(ClearScope::Authored).unwrap();
    let generation = app.preferences_generation;
    app.discover_loading = true;
    app.recommend_loading = true;
    app.confirm_personal_clear(plan).unwrap();
    assert!(!app.story_dir.join(id).exists());
    assert!(!app.preferences_dir.join(id).exists());
    assert_ne!(app.preferences_generation, generation);
    assert!(app.prepared_snapshot.is_none());
    assert!(app.taste_profile().is_err());
    assert!(!app.recommend_loading);
    assert!(!app.discover_loading);
    assert!(app.recommend_job_id.is_none());
    assert!(app.discover_job_id.is_none());
    app.inject_prepared_snapshot();
    assert!(!app.game_progress(game).unwrap().story_completed);
    assert_eq!(app.prepared_preferences().unwrap().len(), 0);
    vapourfly_core::progress::set_story_completed(&app.story_dir, id, game, true).unwrap();
    preferences::set(&app.preferences_dir, id, game, Some(Choice::Interested), 1).unwrap();
    app.inject_prepared_snapshot();
    let plan = app.preview_personal_clear(ClearScope::Authored).unwrap();
    std::fs::remove_dir_all(app.preferences_dir.join(id)).unwrap();
    assert!(
        app.confirm_personal_clear(plan)
            .unwrap_err()
            .contains("some records may have been removed")
    );
    assert!(app.prepared_snapshot.is_none());
    app.inject_prepared_snapshot();
    assert!(!app.game_progress(game).unwrap().story_completed);
}

#[test]
#[serial]
fn discover_restart_drops_previous_results_even_when_preparation_fails() {
    let temp = tempfile::tempdir().unwrap();
    let mut app = achievement_test_app(&temp.path().join("cache"));
    app.preferences_dir = temp.path().join("preferences");
    app.ui_demo = false;
    app.offline_mode = true;
    app.inject_prepared_snapshot();
    app.discover_results = vec![DiscoverPick {
        app_id: 730,
        name: "previous generation".into(),
        score: 1.,
        reasons: vec![],
    }];
    app.discover_last_playlist = Some(sample_generator_playlist("discover", vec![730]));
    app.prepared_snapshot.as_mut().unwrap().preferences = Err("Invalid local preferences".into());

    app.start_discover_generate();

    assert!(!app.discover_loading);
    assert_eq!(app.discover_results, Vec::<DiscoverPick>::new());
    assert!(app.discover_last_playlist.is_none());
    assert_eq!(app.error.as_deref(), Some("Invalid local preferences"));

    app.discover_results = vec![DiscoverPick {
        app_id: 730,
        name: "previous generation".into(),
        score: 1.,
        reasons: vec![],
    }];
    app.discover_last_playlist = Some(sample_generator_playlist("discover", vec![730]));
    app.discover_count = "invalid".into();
    app.start_discover_generate();
    assert!(!app.discover_loading);
    assert_eq!(app.discover_results, Vec::<DiscoverPick>::new());
    assert!(app.discover_last_playlist.is_none());
    assert!(app.error.as_deref().unwrap().contains("Discover count"));
}

#[test]
#[serial]
fn local_preferences_preserve_saved_discover_and_unsaved_editor() {
    let temp = tempfile::tempdir().unwrap();
    let mut app = achievement_test_app(&temp.path().join("cache"));
    app.preferences_dir = temp.path().join("preferences");
    app.playlist_store_dir = Some(temp.path().join("playlists"));
    app.ui_demo = false;
    app.offline_mode = true;
    app.inject_prepared_snapshot();
    let id = app.scan_result.as_ref().unwrap().games[0].app_id;
    let saved = sample_generator_playlist("discover", vec![id]);
    let path = playlist_store::put(app.playlist_store_dir.as_ref().unwrap(), &saved).unwrap();
    let before = std::fs::read(&path).unwrap();
    app.playlist_edit_id = "unsaved".into();
    app.playlist_edit_name = "My unfinished edit".into();
    app.playlist_edit_description = "Do not replace".into();
    app.playlist_edit_app_ids = "730, 440".into();
    app.playlist_edit_rules = "[]".into();
    let options = app.discover_options_from_inputs().unwrap();
    let old_fp = app.discover_fp(&options);
    let ticket = app.job_runner.next_ticket(WorkflowKind::Discover, &old_fp);
    app.discover_loading = true;
    app.discover_job_id = Some(ticket);
    app.discover_results = vec![DiscoverPick {
        app_id: id,
        name: "old picks".into(),
        score: 1.,
        reasons: vec![],
    }];
    app.discover_last_playlist = Some(saved.clone());

    app.edit_preference(Some(id), Some(Choice::Interested))
        .unwrap();

    assert_eq!(app.discover_results, []);
    assert!(app.discover_job_id.is_none());
    assert!(!app.discover_loading);
    assert!(app.discover_last_playlist.is_none());
    assert_ne!(old_fp, app.discover_fp(&options));
    // A late pre-edit result must not save a slot or adopt the editor either.
    DISCOVER_RESULT.set(ticket, Ok((vec![], saved)));
    app.discover_loading = true;
    app.discover_job_id = Some(ticket);
    app.tick();
    assert!(app.discover_job_id.is_none());
    assert!(!app.discover_loading);
    assert_eq!(std::fs::read(path).unwrap(), before);
    assert_eq!(app.playlist_edit_id, "unsaved");
    assert_eq!(app.playlist_edit_name, "My unfinished edit");
    assert_eq!(app.playlist_edit_description, "Do not replace");
    assert_eq!(app.playlist_edit_app_ids, "730, 440");
    assert_eq!(app.playlist_edit_rules, "[]");
}

#[test]
#[serial]
fn local_preferences_gui_edits_reset_and_reject_stale_account_results() {
    let temp = tempfile::tempdir().unwrap();
    let mut app = achievement_test_app(&temp.path().join("cache"));
    app.preferences_dir = temp.path().join("personal/preferences");
    app.ui_demo = false;
    app.offline_mode = true;
    app.inject_prepared_snapshot();
    let id = app.scan_result.as_ref().unwrap().games[0].app_id;
    let request = app.recommend_request_from_inputs().unwrap();
    let old_fp = app.recommend_fp(&request);
    let ticket = app
        .job_runner
        .next_ticket(WorkflowKind::RecommendPreview, &old_fp);
    app.edit_preference(Some(id), Some(Choice::NotInterested))
        .unwrap();
    assert_ne!(old_fp, app.recommend_fp(&request));
    assert!(preferences::excludes(
        app.prepared_preferences().unwrap(),
        id,
        chrono::Utc::now().timestamp()
    ));
    app.recommend_loading = true;
    app.recommend_job_id = Some(ticket);
    RECOMMEND_RESULT.set(
        ticket,
        Ok(vec![Recommendation {
            app_id: id,
            name: "stale".into(),
            score: 100.,
            reasons: vec![],
        }]),
    );
    app.tick();
    assert!(app.recommend_results.is_empty());
    assert!(app.recommend_job_id.is_none());
    app.inject_prepared_snapshot();
    assert!(app.preference_summary(id).contains("Not interested"));
    app.edit_preference(Some(id), None).unwrap();
    assert!(app.prepared_preferences().unwrap().is_empty());
    app.edit_preference(Some(id), Some(Choice::Interested))
        .unwrap();
    app.detected_accounts.push(SteamAccount {
        steam_id64: "76561198000000002".into(),
        account_name: "bravo".into(),
        persona_name: "Bravo".into(),
        most_recent: false,
    });
    app.config.as_mut().unwrap().account = Some("bravo".into());
    assert!(app.prepared_preferences().is_err());
    assert!(app.edit_preference(Some(id), None).is_err());
    app.tick();
    app.scan_result.as_mut().unwrap().account = "bravo".into();
    app.inject_prepared_snapshot();
    assert!(app.prepared_preferences().unwrap().is_empty());
    app.edit_preference(Some(id), Some(Choice::NotNow)).unwrap();
    app.edit_preference(None, None).unwrap();
    assert!(app.prepared_preferences().unwrap().is_empty());
    assert!(preferences::interested(
        &preferences::load(&app.preferences_dir, "76561198000000001").unwrap(),
        id,
        0
    ));
    app.ui_demo = true;
    assert!(app.edit_preference(Some(id), None).is_err());
    assert!(!temp.path().join("cache").exists());
}

#[test]
#[serial]
fn personalized_discover_matches_core_and_rejects_late_story_results() {
    let temp = tempfile::tempdir().unwrap();
    let mut app = achievement_test_app(&temp.path().join("cache"));
    app.preferences_dir = temp.path().join("preferences");
    app.story_dir = temp.path().join("story");
    app.playlist_store_dir = Some(temp.path().join("playlists"));
    app.ui_demo = false;
    app.offline_mode = true;
    app.discover_seed.clear();
    app.inject_prepared_snapshot();
    let options = app.discover_options_from_inputs().unwrap();
    let snapshot = app.prepared_snapshot.as_ref().unwrap();
    let expected = discover::rank_discover_personalized(
        &snapshot.games,
        &options,
        snapshot.preferences.as_ref().unwrap(),
        &snapshot.taste.as_ref().unwrap().taste,
        snapshot.progress.as_ref().unwrap(),
        chrono::Utc::now().timestamp(),
    );
    assert_ne!(
        expected.iter().map(|p| p.app_id).collect::<Vec<_>>(),
        Vec::<u32>::new()
    );
    app.start_discover_generate();
    for _ in 0..1000 {
        if !app.discover_loading {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
        app.tick();
    }
    assert!(!app.discover_loading);
    assert_eq!(app.discover_results, expected);
    let stored = app.discover_last_playlist.clone().unwrap();
    assert_eq!(stored.playlist.id, "discover");
    let PlaylistContent::Manual { app_ids } = &stored.playlist.content else {
        panic!("manual");
    };
    assert_eq!(
        *app_ids,
        expected.iter().map(|p| p.app_id).collect::<Vec<_>>()
    );
    let path = playlist_store::put(app.playlist_store_dir.as_ref().unwrap(), &stored).unwrap();
    let before = std::fs::read(&path).unwrap();
    let fp = app.discover_fp(&options);
    let ticket = app.job_runner.next_ticket(WorkflowKind::Discover, &fp);
    app.set_story_completed(expected[0].app_id, true).unwrap();
    assert_ne!(fp, app.discover_fp(&options));
    assert_eq!(app.discover_results, Vec::<DiscoverPick>::new());
    app.discover_loading = true;
    app.discover_job_id = Some(ticket);
    DISCOVER_RESULT.set(ticket, Ok((expected, stored)));
    app.tick();
    assert!(app.discover_job_id.is_none());
    assert_eq!(std::fs::read(path).unwrap(), before);
    assert!(!temp.path().join("cache").exists());
}

#[test]
#[serial]
fn session_intent_gui_matches_core_without_remaining_time_inference() {
    use vapourfly_core::models::{HltbData, HltbSource, RecommendIntent};
    let temp = tempfile::tempdir().unwrap();
    let mut app = achievement_test_app(&temp.path().join("cache"));
    app.story_dir = temp.path().join("story");
    app.preferences_dir = temp.path().join("preferences");
    app.ui_demo = false;
    app.offline_mode = true;
    app.recommend_minutes = "60".into();
    app.recommend_count = "20".into();
    let games = &mut app.scan_result.as_mut().unwrap().games;
    let long_id = games[0].app_id;
    for (game, seconds) in games.iter_mut().zip([40 * 3600, 1800, 0]) {
        game.playtime_minutes = Some(180);
        game.hltb = Some(HltbData {
            main_story_seconds: Some(seconds),
            main_extra_seconds: None,
            completionist_seconds: None,
            source: HltbSource::ManualOverride,
        });
    }
    app.inject_prepared_snapshot();
    let session = app.recommend_request_from_inputs().unwrap();
    assert_eq!(session.intent, RecommendIntent::Session);
    for finish in [false, true] {
        app.recommend_finish_short_game = finish;
        let now = chrono::Utc::now().timestamp();
        let request = app.recommend_request_from_inputs().unwrap();
        let snapshot = app.prepared_snapshot.as_ref().unwrap();
        let expected = recommend_personalized(
            &snapshot.games,
            &request,
            snapshot.preferences.as_ref().unwrap(),
            &snapshot.taste.as_ref().unwrap().taste,
            snapshot.progress.as_ref().unwrap(),
            now,
        );
        assert_eq!(expected.iter().any(|r| r.app_id == long_id), !finish);
        app.start_recommend_preview_at(now);
        for _ in 0..1000 {
            if !app.recommend_loading {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
            app.tick();
        }
        assert!(!app.recommend_loading);
        assert_eq!(
            serde_json::to_value(&app.recommend_results).unwrap(),
            serde_json::to_value(&expected).unwrap()
        );
        assert_eq!(
            app.recommend_request_at_start.as_ref().unwrap().intent,
            request.intent
        );
    }
    assert_ne!(
        app.recommend_fp(&session),
        app.recommend_fp(&app.recommend_request_from_inputs().unwrap())
    );
    assert!(!temp.path().join("cache").exists());
}

#[test]
#[serial]
fn personalized_recommendations_share_core_evidence_and_reject_late_story_jobs() {
    let temp = tempfile::tempdir().unwrap();
    let mut app = achievement_test_app(&temp.path().join("cache"));
    app.story_dir = temp.path().join("story");
    app.preferences_dir = temp.path().join("preferences");
    app.ui_demo = false;
    app.offline_mode = true;
    app.inject_prepared_snapshot();
    let request = app.recommend_request_from_inputs().unwrap();
    let snapshot = app.prepared_snapshot.as_ref().unwrap();
    let expected = recommend_personalized(
        &snapshot.games,
        &request,
        snapshot.preferences.as_ref().unwrap(),
        &snapshot.taste.as_ref().unwrap().taste,
        snapshot.progress.as_ref().unwrap(),
        chrono::Utc::now().timestamp(),
    );
    assert_ne!(
        expected.iter().map(|r| r.app_id).collect::<Vec<_>>(),
        Vec::<u32>::new()
    );
    app.start_recommend_preview();
    for _ in 0..1000 {
        if !app.recommend_loading {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
        app.tick();
    }
    assert!(!app.recommend_loading);
    assert_eq!(
        app.recommend_results
            .iter()
            .map(|r| r.app_id)
            .collect::<Vec<_>>(),
        expected.iter().map(|r| r.app_id).collect::<Vec<_>>()
    );
    assert_eq!(
        app.recommend_results[0]
            .reasons
            .iter()
            .map(|r| r.code.as_str())
            .collect::<Vec<_>>(),
        expected[0]
            .reasons
            .iter()
            .map(|r| r.code.as_str())
            .collect::<Vec<_>>()
    );
    let old_fp = app.recommend_fp(&request);
    let ticket = app
        .job_runner
        .next_ticket(WorkflowKind::RecommendPreview, &old_fp);
    // Avoid starting a fresh worker; isolate rejection of a completed old job.
    app.recommend_results.clear();
    let id = expected[0].app_id;
    app.set_story_completed(id, true).unwrap();
    assert_ne!(old_fp, app.recommend_fp(&request));
    app.recommend_loading = true;
    app.recommend_job_id = Some(ticket);
    RECOMMEND_RESULT.set(ticket, Ok(expected));
    app.tick();
    assert_eq!(
        app.recommend_results
            .iter()
            .map(|r| r.app_id)
            .collect::<Vec<_>>(),
        Vec::<u32>::new()
    );
    assert!(app.recommend_job_id.is_none());
    assert!(!temp.path().join("cache").exists());
}

#[test]
#[serial]
fn story_progress_gui_edit_undo_filters_and_account_switch_are_offline_safe() {
    let temp = tempfile::tempdir().unwrap();
    let mut app = achievement_test_app(&temp.path().join("cache"));
    app.story_dir = temp.path().join("personal/story");
    app.ui_demo = false;
    app.offline_mode = true;
    let game = &mut app.scan_result.as_mut().unwrap().games[0];
    game.playtime_minutes = Some(10);
    let id = game.app_id;
    app.inject_prepared_snapshot();
    app.progress_filter = vapourfly_core::progress::Filter::Unfinished;
    assert!(app.filtered_games().iter().any(|g| g.app_id == id));
    app.set_story_completed(id, true).unwrap();
    assert!(app.game_progress(id).unwrap().story_completed);
    assert_eq!(app.taste_profile().unwrap().traits[0].supporting.len(), 1);
    assert!(!app.game_progress(id).unwrap().perfected());
    assert!(!app.filtered_games().iter().any(|g| g.app_id == id));
    app.inject_prepared_snapshot();
    assert!(
        app.game_progress(id).unwrap().story_completed,
        "persists across prepare"
    );
    app.set_story_completed(id, false).unwrap();
    assert_eq!(app.taste_profile().unwrap().traits[0].supporting.len(), 0);
    assert!(app.filtered_games().iter().any(|g| g.app_id == id));
    app.progress_filter = vapourfly_core::progress::Filter::NearPerfect;
    assert!(
        app.filtered_games().is_empty(),
        "missing achievements are not near-perfect"
    );
    app.set_story_completed(id, true).unwrap();
    app.detected_accounts.push(SteamAccount {
        steam_id64: "76561198000000002".into(),
        account_name: "bravo".into(),
        persona_name: "Bravo".into(),
        most_recent: false,
    });
    app.config.as_mut().unwrap().account = Some("bravo".into());
    assert!(
        app.game_progress(id).is_none(),
        "reject old account before next tick"
    );
    assert!(
        app.set_story_completed(id, false).is_err(),
        "old scan cannot edit new account"
    );
    app.scan_result.as_mut().unwrap().account = "bravo".into();
    app.inject_prepared_snapshot();
    assert!(!app.game_progress(id).unwrap().story_completed);
    assert_eq!(app.taste_profile().unwrap().traits[0].supporting.len(), 0);
    app.config.as_mut().unwrap().account = Some("alpha".into());
    app.scan_result.as_mut().unwrap().account = "alpha".into();
    app.inject_prepared_snapshot();
    assert!(app.game_progress(id).unwrap().story_completed);
    app.ui_demo = true;
    assert!(app.set_story_completed(id, false).is_err());
    assert!(
        !temp.path().join("cache").exists(),
        "offline edits do not create provider cache or requests"
    );
}

#[test]
#[serial]
fn story_progress_gui_details_distinguish_failure_from_loading() {
    let temp = tempfile::tempdir().unwrap();
    let mut app = achievement_test_app(&temp.path().join("cache"));
    app.story_dir = temp.path().join("personal/story");
    app.ui_demo = false;
    let id = app.scan_result.as_ref().unwrap().games[0].app_id;
    app.inject_prepared_snapshot();
    app.set_story_completed(id, true).unwrap();
    let record = app
        .story_dir
        .join("76561198000000001")
        .join(format!("{id}.json"));
    std::fs::write(record, "not json").unwrap();
    app.inject_prepared_snapshot();
    assert!(
        app.game_progress_summary(id)
            .starts_with("Progress unavailable:")
    );
    assert!(!app.game_progress_summary(id).contains("loading"));
    assert!(app.game_progress(id).is_none());
    assert!(app.set_story_completed(id, false).is_err());
    app.prepared_snapshot = None;
    assert_eq!(app.game_progress_summary(id), "Progress evidence loading");
}

#[test]
#[serial]
fn achievement_batch_first_paint_and_selection_do_not_wait_for_coverage() {
    ACHIEVEMENT_RESULT.clear();
    let temp = tempfile::tempdir().unwrap();
    let mut app = achievement_test_app(temp.path());
    let scan = app.scan_result.as_mut().unwrap();
    let base = scan.games[0].clone();
    scan.games = (1..=1500)
        .map(|id| Game {
            app_id: id,
            last_played_unix: Some(i64::from(id)),
            ..base.clone()
        })
        .collect();
    app.inject_prepared_snapshot();
    let ticket = app
        .job_runner
        .next_ticket(WorkflowKind::Achievements, "76561198000000001");
    app.achievement_job_id = Some(ticket);
    app.achievement_pending = 12;
    app.tick();
    assert!(app.library_ready());
    assert_eq!(app.prepared_games(JunkMode::Default).unwrap().len(), 1500);
    assert!(app.has_background_work());
    assert!(app.achievement_coverage_summary().contains("12 pending"));
    app.start_achievement_coverage(true);
    app.inspect_achievements(10);
    assert_eq!(
        app.achievement_job_id,
        Some(ticket),
        "inspection does not supersede the batch"
    );
    assert!(app.achievement_control.check().is_ok());
    ACHIEVEMENT_RESULT.set(
        ticket,
        Ok((
            vapourfly_api::achievements::BatchSummary {
                selected: 12,
                available: 2,
                stale: 1,
                unavailable: 1,
                missing: 8,
                attempted: 4,
                pending: 8,
                stop_reason: Some(vapourfly_api::achievements::Status::RateLimited),
            },
            vec![],
        )),
    );
    app.tick();
    assert!(!app.achievement_refreshing());
    let summary = app.achievement_coverage_summary();
    assert!(summary.contains("2 available; 1 stale; 1 unavailable; 8 missing"));
    assert!(summary.contains("8 pending"));
    assert!(!summary.contains("76561198000000001"));
}

#[test]
#[serial]
fn achievement_batch_offline_and_no_key_inspect_cache_without_writing() {
    ACHIEVEMENT_RESULT.clear();
    let temp = tempfile::tempdir().unwrap();
    for offline in [false, true] {
        let root = temp.path().join(if offline { "offline" } else { "no-key" });
        let mut app = achievement_test_app(&root);
        app.ui_demo = false;
        app.offline_mode = offline;
        app.library_selected_app_id = Some(app.scan_result.as_ref().unwrap().games[0].app_id);
        let (sender, receiver) = std::sync::mpsc::channel();
        app.repaint = RepaintHook::new(move || {
            sender.send(()).unwrap();
        });
        app.start_achievement_coverage(true);
        assert!(app.achievement_refreshing());
        receiver
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
        app.tick();
        assert!(!app.achievement_refreshing());
        let coverage = app.achievement_coverage.as_ref().unwrap();
        assert!(coverage.selected > 0 && coverage.selected <= 12);
        assert_eq!(coverage.missing, coverage.selected);
        assert_eq!(coverage.attempted, 0);
        assert_eq!(app.achievement_pending, 0);
        assert!(
            !root.exists(),
            "cache-only worker never creates a lock or cache record"
        );
    }
}

#[test]
#[serial]
fn achievement_batch_cancel_and_offline_keep_owner_until_worker_exits() {
    ACHIEVEMENT_RESULT.clear();
    let temp = tempfile::tempdir().unwrap();
    let mut app = achievement_test_app(temp.path());
    let ticket = app
        .job_runner
        .next_ticket(WorkflowKind::Achievements, "76561198000000001");
    app.achievement_job_id = Some(ticket);
    app.achievement_pending = 12;
    let control = vapourfly_api::activity::RefreshControl::default();
    app.achievement_control = control.clone();
    app.cancel_achievement_refresh();
    assert!(control.check().is_err());
    assert_eq!(app.achievement_job_id, Some(ticket));
    ACHIEVEMENT_RESULT.set(ticket, Err("Account refresh cancelled".into()));
    app.tick();
    assert!(!app.achievement_refreshing());
    assert_eq!(app.achievement_pending, 0);

    app.achievement_control = Default::default();
    let control = app.achievement_control.clone();
    let ticket = app
        .job_runner
        .next_ticket(WorkflowKind::Achievements, "76561198000000001");
    app.achievement_job_id = Some(ticket);
    app.achievement_pending = 12;
    app.offline_mode = true;
    app.tick();
    assert!(control.check().is_err());
    assert_eq!(app.achievement_job_id, Some(ticket));
    ACHIEVEMENT_RESULT.set(ticket, Err("Account refresh cancelled".into()));
    app.tick();
    assert!(!app.achievement_refreshing());
}

#[test]
#[serial]
fn achievement_account_switch_discards_old_result() {
    let mut app = VapourflyApp::new(None, true);
    app.populate_demo_data();
    app.detected_accounts = vec![
        SteamAccount {
            steam_id64: "76561198000000001".into(),
            account_name: "alpha".into(),
            persona_name: "Alpha".into(),
            most_recent: true,
        },
        SteamAccount {
            steam_id64: "76561198000000002".into(),
            account_name: "bravo".into(),
            persona_name: "Bravo".into(),
            most_recent: false,
        },
    ];
    app.config.as_mut().unwrap().account = Some("alpha".into());
    app.tick();
    let control = vapourfly_api::activity::RefreshControl::default();
    app.achievement_control = control.clone();
    let ticket = app
        .job_runner
        .next_ticket(WorkflowKind::Achievements, "76561198000000001");
    app.achievement_job_id = Some(ticket);
    ACHIEVEMENT_RESULT.set(
        ticket,
        Ok((
            vapourfly_api::achievements::BatchSummary::default(),
            vec![vapourfly_api::achievements::Progress {
                steam_id64: "76561198000000001".into(),
                app_id: 10,
                status: vapourfly_api::achievements::Status::Available,
                total: Some(1),
                unlocked: Some(1),
                unlocks: Default::default(),
                checked_at: chrono::Utc::now(),
                fetched_at: Some(chrono::Utc::now()),
            }],
        )),
    );
    app.config.as_mut().unwrap().account = Some("bravo".into());
    app.tick();
    assert!(app.achievement_progress.is_empty());
    assert!(app.achievement_job_id.is_none());
    assert!(control.check().is_err());
    assert!(app.achievement_summary(10).contains("unknown"));
    ACHIEVEMENT_RESULT.clear();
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
pub(crate) fn manual_playlist_app_ids_render_as_csv_for_editing() {
    let pf = PlaylistFile {
        vapourfly_schema: VAPOURFLY_PLAYLIST_SCHEMA.into(),
        created_by: "test".into(),
        playlist: Playlist {
            id: "deck-shortlist".into(),
            name: "Deck Shortlist".into(),
            description: String::new(),
            content: PlaylistContent::Manual {
                app_ids: vec![730, 427520],
            },
        },
    };

    assert_eq!(manual_playlist_app_ids_csv(&pf), "730, 427520");
}

#[test]
pub(crate) fn playlist_rules_json_round_trips_rule_based_playlist() {
    let pf = PlaylistFile {
        vapourfly_schema: VAPOURFLY_PLAYLIST_SCHEMA.into(),
        created_by: "test".into(),
        playlist: Playlist {
            id: "installed-unplayed".into(),
            name: "Installed Unplayed".into(),
            description: String::new(),
            content: PlaylistContent::Rules {
                rules: vec![PlaylistRule::Installed, PlaylistRule::NotHidden],
            },
        },
    };
    let json = playlist_rules_json(&pf);
    assert!(json.contains("\"Installed\""));
    assert!(json.contains("\"NotHidden\""));

    // Manual playlists produce an empty rules string.
    let manual = PlaylistFile {
        vapourfly_schema: VAPOURFLY_PLAYLIST_SCHEMA.into(),
        created_by: "test".into(),
        playlist: Playlist {
            id: "manual".into(),
            name: "Manual".into(),
            description: String::new(),
            content: PlaylistContent::Manual { app_ids: vec![1] },
        },
    };
    assert_eq!(playlist_rules_json(&manual), "");
}

#[test]
pub(crate) fn build_playlist_from_edit_fields_creates_rule_based_playlist() {
    let mut app = VapourflyApp::new(None, false);
    app.playlist_edit_id = "installed-unplayed".into();
    app.playlist_edit_name = "Installed Unplayed".into();
    app.playlist_edit_rules = r#"[{"op":"Installed"},{"op":"NotHidden"}]"#.into();
    // App IDs are ignored when rules are present.
    app.playlist_edit_app_ids = "999, 9999".into();

    let pf = app.build_playlist_from_edit_fields().unwrap();
    assert_eq!(pf.playlist.id, "installed-unplayed");
    match &pf.playlist.content {
        PlaylistContent::Rules { rules } => assert_eq!(rules.len(), 2),
        PlaylistContent::Manual { .. } => panic!("expected rule-based playlist"),
    }
}

#[test]
pub(crate) fn build_playlist_from_edit_fields_rejects_invalid_rules_json() {
    let mut app = VapourflyApp::new(None, false);
    app.playlist_edit_id = "bad".into();
    app.playlist_edit_name = "Bad".into();
    app.playlist_edit_rules = "not json".into();
    let err = app.build_playlist_from_edit_fields();
    assert!(err.is_err());
    assert!(err.unwrap_err().to_string().contains("Invalid Rules JSON"));
}

#[test]
pub(crate) fn build_playlist_from_edit_fields_rejects_empty_rules_array() {
    let mut app = VapourflyApp::new(None, false);
    app.playlist_edit_id = "empty".into();
    app.playlist_edit_name = "Empty".into();
    app.playlist_edit_rules = "[]".into();
    let err = app.build_playlist_from_edit_fields();
    assert!(err.is_err());
    assert!(err.unwrap_err().to_string().contains("at least one rule"));
}

#[test]
pub(crate) fn apply_playlist_name_edit_slugifies_id_while_auto() {
    let mut app = VapourflyApp::new(None, false);
    assert!(app.playlist_id_auto);
    app.apply_playlist_name_edit("My Cool List".into());
    assert_eq!(app.playlist_edit_name, "My Cool List");
    assert_eq!(
        app.playlist_edit_id,
        vapourfly_core::playlist::slugify("My Cool List")
    );
    app.apply_playlist_id_edit("custom-id".into());
    assert!(!app.playlist_id_auto);
    app.apply_playlist_name_edit("Other Name".into());
    assert_eq!(app.playlist_edit_id, "custom-id");
}

#[test]
pub(crate) fn reset_playlist_editor_clears_fields_and_bumps_generation() {
    let mut app = VapourflyApp::new(None, false);
    app.playlist_edit_name = "Kept".into();
    app.playlist_edit_id = "kept".into();
    app.playlist_edit_description = "d".into();
    app.playlist_edit_app_ids = "730".into();
    app.playlist_id_auto = false;
    let before = app.playlist_edit_generation;
    app.reset_playlist_editor();
    assert!(
        app.playlist_edit_name.is_empty(),
        "{:?}",
        app.playlist_edit_name
    );
    assert!(
        app.playlist_edit_id.is_empty(),
        "{:?}",
        app.playlist_edit_id
    );
    assert!(
        app.playlist_edit_description.is_empty(),
        "{:?}",
        app.playlist_edit_description
    );
    assert!(
        app.playlist_edit_app_ids.is_empty(),
        "{:?}",
        app.playlist_edit_app_ids
    );
    assert!(app.playlist_id_auto);
    assert_eq!(app.playlist_edit_generation, before.wrapping_add(1));
    app.apply_playlist_name_edit("Fresh List".into());
    assert_eq!(
        app.playlist_edit_id,
        vapourfly_core::playlist::slugify("Fresh List")
    );
    let built = app.build_playlist_from_edit_fields().unwrap();
    assert_eq!(built.playlist.name, "Fresh List");
    assert_eq!(built.playlist.id, app.playlist_edit_id);
}

#[test]
pub(crate) fn build_playlist_from_edit_fields_requires_id_and_name() {
    let mut app = VapourflyApp::new(None, false);
    // No id, no name.
    let err = app.build_playlist_from_edit_fields();
    assert!(err.is_err());
    assert!(err.unwrap_err().to_string().contains("ID is required"));

    app.playlist_edit_id = "has-id".into();
    let err = app.build_playlist_from_edit_fields();
    assert!(err.is_err());
    assert!(err.unwrap_err().to_string().contains("name is required"));
}

#[test]
pub(crate) fn build_playlist_rejects_path_traversal_id() {
    let mut app = VapourflyApp::new(None, false);
    app.playlist_edit_id = "../outside".into();
    app.playlist_edit_name = "Test".into();
    let err = app.build_playlist_from_edit_fields();
    assert!(err.is_err());
    // The validator rejects non-alphanumeric chars (including '.' and '/').
    let msg = err.unwrap_err().to_string();
    assert!(
        msg.contains("alphanumeric") || msg.contains("path separators"),
        "got: {msg}"
    );
}

#[test]
pub(crate) fn build_playlist_rejects_invalid_appid() {
    let mut app = VapourflyApp::new(None, false);
    app.playlist_edit_id = "test-list".into();
    app.playlist_edit_name = "Test".into();
    app.playlist_edit_app_ids = "730, invalid, 440".into();
    let err = app.build_playlist_from_edit_fields();
    assert!(err.is_err());
    let msg = err.unwrap_err().to_string();
    assert!(msg.contains("Invalid AppID"), "got: {msg}");
    assert!(msg.contains("invalid"), "got: {msg}");
}

#[test]
pub(crate) fn build_playlist_rejects_zero_appid() {
    let mut app = VapourflyApp::new(None, false);
    app.playlist_edit_id = "test-list".into();
    app.playlist_edit_name = "Test".into();
    app.playlist_edit_app_ids = "730, 0, 440".into();
    let err = app.build_playlist_from_edit_fields();
    assert!(err.is_err());
    let msg = err.unwrap_err().to_string();
    assert!(msg.contains("0 is not a valid Steam AppID"), "got: {msg}");
}

#[test]
pub(crate) fn build_playlist_rejects_empty_token_mid_field() {
    let mut app = VapourflyApp::new(None, false);
    app.playlist_edit_id = "test-list".into();
    app.playlist_edit_name = "Test".into();
    app.playlist_edit_app_ids = "730,,440".into();
    let err = app.build_playlist_from_edit_fields();
    assert!(err.is_err());
    let msg = err.unwrap_err().to_string();
    assert!(msg.contains("Empty AppID"), "got: {msg}");
}

#[test]
pub(crate) fn build_playlist_rejects_trailing_comma() {
    let mut app = VapourflyApp::new(None, false);
    app.playlist_edit_id = "test-list".into();
    app.playlist_edit_name = "Test".into();
    app.playlist_edit_app_ids = "730, 440,".into();
    let err = app.build_playlist_from_edit_fields();
    assert!(err.is_err());
    let msg = err.unwrap_err().to_string();
    assert!(msg.contains("Empty AppID"), "got: {msg}");
}

#[test]
pub(crate) fn build_playlist_allows_empty_app_ids_for_empty_playlist() {
    let mut app = VapourflyApp::new(None, false);
    app.playlist_edit_id = "test-list".into();
    app.playlist_edit_name = "Test".into();
    app.playlist_edit_app_ids = String::new();
    let result = app.build_playlist_from_edit_fields();
    assert!(
        result.is_ok(),
        "empty field should create empty manual playlist"
    );
    let pf = result.unwrap();
    match pf.playlist.content {
        PlaylistContent::Manual { app_ids } => {
            assert!(app_ids.is_empty(), "should have zero app_ids");
        }
        PlaylistContent::Rules { .. } => panic!("expected manual"),
    }
}

#[test]
pub(crate) fn build_playlist_deduplicates_app_ids() {
    let mut app = VapourflyApp::new(None, false);
    app.playlist_edit_id = "test-list".into();
    app.playlist_edit_name = "Test".into();
    app.playlist_edit_app_ids = "730, 440, 730, 440".into();
    let result = app.build_playlist_from_edit_fields();
    assert!(result.is_ok());
    let pf = result.unwrap();
    match pf.playlist.content {
        PlaylistContent::Manual { app_ids } => {
            assert_eq!(app_ids, vec![440, 730], "should be sorted + deduped");
        }
        PlaylistContent::Rules { .. } => panic!("expected manual"),
    }
}

#[test]
pub(crate) fn export_loaded_playlist_writes_selected_path() {
    let temp_dir = TempDir::new().unwrap();
    let export_path = temp_dir.path().join("deck-shortlist.json");
    let pf = PlaylistFile {
        vapourfly_schema: VAPOURFLY_PLAYLIST_SCHEMA.into(),
        created_by: "test".into(),
        playlist: Playlist {
            id: "deck-shortlist".into(),
            name: "Deck Shortlist".into(),
            description: "Games to play on Deck".into(),
            content: PlaylistContent::Manual {
                app_ids: vec![427520, 730],
            },
        },
    };

    let mut app = VapourflyApp::new(None, false);
    app.playlist_last_import = Some(pf.clone());
    app.playlist_export_path = export_path.to_string_lossy().to_string();

    app.export_loaded_playlist().unwrap();

    let exported = playlist::import_playlist(&export_path).unwrap();
    assert_eq!(exported.playlist.id, pf.playlist.id);
    assert_eq!(manual_playlist_app_ids_csv(&exported), "730, 427520");
}

#[test]
pub(crate) fn playlist_sync_dry_run_uses_slugged_playlist_id_and_deduped_app_ids() {
    let temp_dir = TempDir::new().unwrap();
    let target_path = temp_dir.path().join("cloud-storage-namespace-1.json");
    std::fs::write(&target_path, "[]").unwrap();
    let playlist = PlaylistFile {
        vapourfly_schema: VAPOURFLY_PLAYLIST_SCHEMA.into(),
        created_by: "test".into(),
        playlist: Playlist {
            id: "Deck Shortlist!".into(),
            name: "Deck Shortlist".into(),
            description: String::new(),
            content: PlaylistContent::Manual {
                app_ids: vec![730, 427520, 730],
            },
        },
    };

    let plan = generate_dry_run_plan(
        target_path,
        &PendingAction::PlaylistSync(playlist),
        &[],
        &std::collections::HashSet::new(),
        "junk",
        &[],
        &[],
    )
    .unwrap();

    assert_eq!(plan.diff.collections_changed[0].id, "deck-shortlist");
    assert_eq!(plan.diff.app_ids_added, vec![730, 427520]);
    match &plan.operations[0] {
        WriteOp::UpsertCollection { id, added, removed } => {
            assert_eq!(id, "deck-shortlist");
            assert_eq!(added, &vec![730, 427520]);
            assert!(removed.is_empty(), "{removed:?}");
        }
        WriteOp::AddToHidden { .. } => panic!("expected collection upsert"),
    }
}

#[test]
pub(crate) fn playlist_sync_resolves_rule_playlist_in_background_dry_run() {
    // Rule-based Playlist Sync is resolved off-frame inside the dry-run
    // job (generate_dry_run_plan), not in resolve_dry_run_action. The
    // rule playlist passes through unchanged and is matched against the
    // prepared library inside the background job.
    let fixtures =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../data/fixtures/steam_minimal");
    let scan_result = scan_library(&ScanOptions {
        steam_dir: fixtures.clone(),
        account: None,
        fixtures: Some(fixtures),
    })
    .unwrap();
    let games = scan_result.games.clone();
    let playlist = PlaylistFile {
        vapourfly_schema: VAPOURFLY_PLAYLIST_SCHEMA.into(),
        created_by: "test".into(),
        playlist: Playlist {
            id: "installed-games".into(),
            name: "Installed Games".into(),
            description: String::new(),
            content: PlaylistContent::Rules {
                rules: vec![PlaylistRule::Installed],
            },
        },
    };

    let mut app = VapourflyApp::new(None, false);
    app.scan_result = Some(scan_result);
    app.inject_prepared_snapshot();
    // resolve_dry_run_action no longer resolves rules on-frame: the rule
    // playlist passes through unchanged.
    let action = app
        .resolve_dry_run_action(PendingAction::PlaylistSync(playlist.clone()))
        .unwrap();
    match &action {
        PendingAction::PlaylistSync(pf) => {
            assert!(
                matches!(pf.playlist.content, PlaylistContent::Rules { .. }),
                "resolve_dry_run_action must pass rule playlist through unchanged"
            );
        }
        other => panic!("unexpected action: {other:?}"),
    }

    // The background dry-run job resolves the rule playlist against the
    // prepared library games.
    let temp_dir = TempDir::new().unwrap();
    let target_path = temp_dir.path().join("cloud-storage-namespace-1.json");
    std::fs::write(&target_path, "[]").unwrap();
    let plan = generate_dry_run_plan(
        target_path,
        &PendingAction::PlaylistSync(playlist),
        &[],
        &std::collections::HashSet::new(),
        "junk",
        &[],
        &games,
    )
    .unwrap();
    // The installed rule matches AppIDs 730 and 427520 (deduped, ordered).
    assert_eq!(plan.diff.app_ids_added, vec![730, 427520]);
}

#[test]
#[serial]
pub(crate) fn cached_dry_run_plan_still_checks_write_safety() {
    vapourfly_core::steam::set_steam_running_override(Some(true));
    WRITE_RESULT.clear();

    let temp_dir = TempDir::new().unwrap();
    let target_path = temp_dir.path().join("cloud-storage-namespace-1.json");
    std::fs::write(&target_path, "[]").unwrap();

    let cloud = vapourfly_core::steam::read_cloud_storage(&target_path).unwrap();
    let plan = vapourfly_core::write::preview(
        &cloud,
        vec![WriteOp::UpsertCollection {
            id: "junk".into(),
            added: vec![730],
            removed: vec![],
        }],
        target_path.clone(),
    )
    .unwrap();

    let mut app = VapourflyApp::new(None, false);
    app.pending_action = Some(PendingAction::JunkApply);
    app.dry_run_plan = Some(plan);
    app.allow_steam_running = false;
    app.execute_pending_action();

    let result = poll_write_result(&app);
    assert!(result.unwrap_err().contains("Steam is currently running"));
    assert_eq!(std::fs::read_to_string(&target_path).unwrap(), "[]");

    vapourfly_core::steam::set_steam_running_override(None);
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

#[test]
#[serial]
fn filtered_games_projection_is_memoized_per_frame() {
    let temp = tempfile::tempdir().unwrap();
    let mut app = achievement_test_app(&temp.path().join("cache"));
    app.ui_demo = false;
    app.offline_mode = true;
    app.inject_prepared_snapshot();

    let first = app.filtered_games();
    let second = app.filtered_games();
    assert!(
        std::rc::Rc::ptr_eq(&first, &second),
        "repeat frames must reuse the memoized projection"
    );

    // Filter changes invalidate the memo.
    app.search_query = "definitely-not-a-game".into();
    let third = app.filtered_games();
    assert!(!std::rc::Rc::ptr_eq(&first, &third));
    assert!(third.is_empty());
    app.search_query.clear();

    // In-place evidence edits (preferences generation) invalidate the memo.
    app.progress_filter = vapourfly_core::progress::Filter::Unfinished;
    let before = app.filtered_games();
    let id = before[0].app_id;
    app.set_story_completed(id, true).unwrap();
    let after = app.filtered_games();
    assert!(!std::rc::Rc::ptr_eq(&before, &after));
    assert!(!after.iter().any(|g| g.app_id == id));
}
