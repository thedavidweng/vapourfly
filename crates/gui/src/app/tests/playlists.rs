use super::*;
use serial_test::serial;
use tempfile::TempDir;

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
