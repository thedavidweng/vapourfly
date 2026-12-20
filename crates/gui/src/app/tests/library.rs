use super::*;
use serial_test::serial;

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
