use super::*;
use serial_test::serial;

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
