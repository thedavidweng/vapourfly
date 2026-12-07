//! Demo mode population: isolated fixture-driven library for `--ui-demo`.

use super::*;

impl VapourflyApp {
    /// Populate deterministic demo data for `--ui-demo` mode.
    ///
    /// Provides enough in-memory data to render every page in a meaningful
    /// loaded state: 24 games with varied metadata, 5 Playlists, 4 Steam
    /// Collections, junk decisions, recommendation results, discover results,
    /// source statuses, accounts, and backups. No real Steam writes are
    /// possible in demo mode.
    pub(crate) fn populate_demo_data(&mut self) {
        use vapourfly_core::models::{
            HltbData, HltbSource, IgdbData, PcgwData, ProtonDbData, ProtonTier, RawgData,
            SteamStoreDetails, SteamStorePlatforms,
        };

        const DEMO_GAME_NAMES: [&str; 24] = [
            "Fields of Luma",
            "Neon Harbor",
            "Wispwood",
            "Starward Drift",
            "Grimstone Keep",
            "Echoes of the Vale",
            "Pixel Sprout",
            "Salt & Wind",
            "Clockwork Garden",
            "Moonlit Market",
            "Ember Circuit",
            "Cloudline",
            "Tiny Kingdoms",
            "Afterlight",
            "Mossbound",
            "Skyfarer",
            "Lantern Lake",
            "Quiet Orbit",
            "Paper Trails",
            "Wild Current",
            "Copper & Clover",
            "Night Orchard",
            "Signal Bloom",
            "Northstar",
        ];
        let demo_games: Vec<Game> = (0..24)
            .map(|i| {
                let app_id = 1000 + i;
                let name = DEMO_GAME_NAMES[i as usize].to_string();
                Game {
                    app_id,
                    name: name.clone(),
                    app_type: SteamAppType::Game,
                    installed: i < 18,
                    install_dir: Some(format!("demo_{i}").into()),
                    library_folder: None,
                    playtime_minutes: Some(match i {
                        0 => 320,
                        1 => 180,
                        2 => 60,
                        3 => 0,
                        4 => 500,
                        5 => 15,
                        6 => 240,
                        7 => 0,
                        8 => 90,
                        9 => 0,
                        10 => 1200,
                        11 => 5,
                        12 => 0,
                        13 => 45,
                        14 => 0,
                        15 => 300,
                        16 => 0,
                        17 => 10,
                        _ => 0,
                    }),
                    playtime_2wks_minutes: if i < 6 { Some(30) } else { None },
                    playtime_disconnected_minutes: None,
                    last_played_unix: if i < 3 {
                        Some(chrono::Utc::now().timestamp() - i64::from(i) * 86_400)
                    } else {
                        None
                    },
                    steam_collections: if i % 5 == 0 {
                        vec!["Favorites".into()]
                    } else {
                        vec![]
                    },
                    is_hidden: i == 9 || i == 14,
                    is_junk: i == 11 || i == 17,
                    hltb: if i % 3 == 0 {
                        Some(HltbData {
                            main_story_seconds: Some(match i {
                                0 => 36000,  // 10h
                                3 => 7200,   // 2h
                                6 => 18000,  // 5h
                                9 => 5400,   // 1.5h
                                12 => 900,   // 15m (short sessions)
                                15 => 25200, // 7h
                                18 => 10800, // 3h
                                21 => 14400, // 4h
                                _ => 7200,
                            }),
                            main_extra_seconds: None,
                            completionist_seconds: None,
                            source: HltbSource::IgdbGameTimeToBeat,
                        })
                    } else {
                        None
                    },
                    igdb: if i % 2 == 0 {
                        Some(IgdbData {
                            igdb_id: u64::from(app_id),
                            name: name.clone(),
                            slug: None,
                            rating_0_100: Some(match i {
                                0 => 85.0,
                                3 => 78.0,
                                6 => 92.0,
                                9 => 45.0,
                                12 => 88.0,
                                _ => 70.0,
                            }),
                            total_rating_0_100: None,
                            genres: match i {
                                0 => vec!["Shooter".into(), "Action".into()],
                                3 => vec!["Cozy".into(), "Casual".into()],
                                6 => vec!["Story Rich".into(), "Adventure".into()],
                                12 => vec!["Cozy".into(), "Farming".into()],
                                _ => vec!["Action".into()],
                            },
                            themes: if i == 6 {
                                vec!["Narrative".into()]
                            } else {
                                vec![]
                            },
                            keywords: vec![],
                            similar_game_ids: vec![],
                            steam_app_id_confirmed: true,
                            time_to_beat: None,
                        })
                    } else {
                        None
                    },
                    rawg: if i % 4 == 1 {
                        Some(RawgData {
                            rawg_id: u64::from(app_id),
                            rating_0_5: Some(match i {
                                5 => 3.5,
                                13 => 4.0,
                                _ => 3.0,
                            }),
                            ratings_count: None,
                            genres: vec![],
                            tags: match i {
                                5 => vec!["relaxing".into()],
                                13 => vec!["cozy".into()],
                                _ => vec![],
                            },
                            stores: vec![],
                        })
                    } else {
                        None
                    },
                    protondb: if i % 3 == 1 {
                        Some(ProtonDbData {
                            tier: match i {
                                1 => ProtonTier::Platinum,
                                4 => ProtonTier::Gold,
                                7 => ProtonTier::Silver,
                                10 => ProtonTier::Native,
                                13 => ProtonTier::Gold,
                                16 => ProtonTier::Platinum,
                                _ => ProtonTier::Unknown,
                            },
                            confidence: None,
                            score: None,
                        })
                    } else {
                        None
                    },
                    pcgw: if i % 3 == 2 {
                        Some(PcgwData {
                            page_name: None,
                            controller_support: match i {
                                2 => ControllerSupport::Full,
                                8 => ControllerSupport::Full,
                                14 => ControllerSupport::Partial,
                                20 => ControllerSupport::None,
                                _ => ControllerSupport::Unknown,
                            },
                            steam_deck_notes: None,
                            fixes_url: None,
                        })
                    } else {
                        None
                    },
                    steam_store: if i < 12 {
                        Some(SteamStoreDetails {
                            app_id,
                            name: name.clone(),
                            steam_store_type: "game".into(),
                            is_free: i == 7,
                            short_description: Some(format!("Demo description {i}")),
                            header_image: None,
                            developers: vec!["Demo Studio".into()],
                            publishers: vec![],
                            genres: vec![],
                            categories: vec![],
                            release_date: None,
                            metacritic_score: None,
                            platforms: SteamStorePlatforms {
                                windows: true,
                                mac: i % 5 == 0,
                                linux: i == 10,
                            },
                            coming_soon: false,
                            price_overview: if i == 7 {
                                None
                            } else {
                                Some(vapourfly_core::models::PriceOverview {
                                    currency: "USD".into(),
                                    initial_price_cents: 1999 + i * 500,
                                    final_price_cents: 1999 + i * 500,
                                    discount_percent: 0,
                                })
                            },
                        })
                    } else {
                        None
                    },
                }
            })
            .collect();

        let scan = ScanResult {
            games: demo_games,
            warnings: vec![],
            steam_dir: "/demo/steam".into(),
            account: "demo_user".into(),
        };
        self.scan_result = Some(scan);
        // Demo refresh is a new scan result: bump the generation and drop any
        // cached snapshot so the library re-prepares from the refreshed data.
        self.scan_generation = self.scan_generation.wrapping_add(1);
        self.prepared_snapshot = None;

        self.collections = vec![
            SteamCollection {
                id: "favorite".into(),
                name: "Favorites".into(),
                app_ids: vec![1000, 1005, 1010, 1015],
                removed_app_ids: vec![],
                is_hidden_collection: false,
            },
            SteamCollection {
                id: "hidden".into(),
                name: "Hidden".into(),
                app_ids: vec![1009, 1014],
                removed_app_ids: vec![],
                is_hidden_collection: true,
            },
            SteamCollection {
                id: "completed".into(),
                name: "Completed".into(),
                app_ids: vec![1000, 1004, 1010],
                removed_app_ids: vec![],
                is_hidden_collection: false,
            },
            SteamCollection {
                id: "want-to-play".into(),
                name: "Want to Play".into(),
                app_ids: vec![1003, 1007, 1012],
                removed_app_ids: vec![],
                is_hidden_collection: false,
            },
        ];

        self.junk_results = vec![
            JunkDecision {
                app_id: 1011,
                name: DEMO_GAME_NAMES[11].into(),
                is_junk: true,
                confidence: 1.0,
                matched: vec![JunkSignal::LowPlaytime { minutes: 5 }],
                missing: vec![],
                mode: JunkMode::Default,
            },
            JunkDecision {
                app_id: 1017,
                name: DEMO_GAME_NAMES[17].into(),
                is_junk: true,
                confidence: 0.33,
                matched: vec![JunkSignal::LowPlaytime { minutes: 10 }],
                missing: vec![JunkSignalKind::CompletionTime, JunkSignalKind::Rating],
                mode: JunkMode::Default,
            },
            JunkDecision {
                app_id: 1005,
                name: DEMO_GAME_NAMES[5].into(),
                is_junk: false,
                confidence: 0.66,
                matched: vec![],
                missing: vec![JunkSignalKind::CompletionTime],
                mode: JunkMode::Default,
            },
        ];
        self.junk_selected = [1011, 1017].into_iter().collect();

        self.recommend_results = vec![
            Recommendation {
                app_id: 1003,
                name: DEMO_GAME_NAMES[3].into(),
                score: 4.5,
                reasons: vec![
                    RecommendReason {
                        code: "low_playtime".into(),
                        description: "Never played".into(),
                        weight: 2.0,
                    },
                    RecommendReason {
                        code: "time_match".into(),
                        description: "About 2h to beat — fits tonight".into(),
                        weight: 1.5,
                    },
                    RecommendReason {
                        code: "high_rating".into(),
                        description: "Rated 78 by critics".into(),
                        weight: 1.0,
                    },
                ],
            },
            Recommendation {
                app_id: 1012,
                name: DEMO_GAME_NAMES[12].into(),
                score: 4.1,
                reasons: vec![
                    RecommendReason {
                        code: "time_match".into(),
                        description: "15-minute sessions".into(),
                        weight: 2.0,
                    },
                    RecommendReason {
                        code: "high_rating".into(),
                        description: "Rated 88 by critics".into(),
                        weight: 1.5,
                    },
                    RecommendReason {
                        code: "low_playtime".into(),
                        description: "Never played".into(),
                        weight: 0.6,
                    },
                ],
            },
            Recommendation {
                app_id: 1007,
                name: DEMO_GAME_NAMES[7].into(),
                score: 3.6,
                reasons: vec![
                    RecommendReason {
                        code: "low_playtime".into(),
                        description: "Never played".into(),
                        weight: 2.0,
                    },
                    RecommendReason {
                        code: "deck_compatible".into(),
                        description: "Runs well on Steam Deck".into(),
                        weight: 1.0,
                    },
                ],
            },
            Recommendation {
                app_id: 1016,
                name: DEMO_GAME_NAMES[16].into(),
                score: 3.2,
                reasons: vec![
                    RecommendReason {
                        code: "low_playtime".into(),
                        description: "Never played".into(),
                        weight: 2.0,
                    },
                    RecommendReason {
                        code: "deck_compatible".into(),
                        description: "ProtonDB Platinum".into(),
                        weight: 1.2,
                    },
                ],
            },
            Recommendation {
                app_id: 1005,
                name: DEMO_GAME_NAMES[5].into(),
                score: 2.9,
                reasons: vec![
                    RecommendReason {
                        code: "low_playtime".into(),
                        description: "Only 15 minutes played".into(),
                        weight: 1.8,
                    },
                    RecommendReason {
                        code: "high_rating".into(),
                        description: "Players rate it 3.5/5".into(),
                        weight: 1.1,
                    },
                ],
            },
            Recommendation {
                app_id: 1013,
                name: DEMO_GAME_NAMES[13].into(),
                score: 2.6,
                reasons: vec![
                    RecommendReason {
                        code: "deck_compatible".into(),
                        description: "ProtonDB Gold".into(),
                        weight: 1.4,
                    },
                    RecommendReason {
                        code: "low_playtime".into(),
                        description: "45 minutes played".into(),
                        weight: 1.2,
                    },
                ],
            },
            Recommendation {
                app_id: 1008,
                name: DEMO_GAME_NAMES[8].into(),
                score: 2.2,
                reasons: vec![
                    RecommendReason {
                        code: "time_match".into(),
                        description: "Short enough to finish this week".into(),
                        weight: 1.2,
                    },
                    RecommendReason {
                        code: "low_playtime".into(),
                        description: "1h 30m played".into(),
                        weight: 1.0,
                    },
                ],
            },
            Recommendation {
                app_id: 1002,
                name: DEMO_GAME_NAMES[2].into(),
                score: 1.9,
                reasons: vec![
                    RecommendReason {
                        code: "high_rating".into(),
                        description: "Full controller support".into(),
                        weight: 1.0,
                    },
                    RecommendReason {
                        code: "low_playtime".into(),
                        description: "1h played".into(),
                        weight: 0.9,
                    },
                ],
            },
        ];

        self.discover_seed = "1010".into();
        self.discover_results = vec![
            DiscoverPick {
                app_id: 1004,
                name: DEMO_GAME_NAMES[4].into(),
                score: 5.2,
                reasons: vec![discover::DiscoverReason {
                    code: "taste_overlap".into(),
                    description: "Same dark-fantasy action feel".into(),
                    weight: 5.2,
                }],
            },
            DiscoverPick {
                app_id: 1000,
                name: DEMO_GAME_NAMES[0].into(),
                score: 4.7,
                reasons: vec![discover::DiscoverReason {
                    code: "taste_overlap".into(),
                    description: "Shares Shooter and Action".into(),
                    weight: 4.7,
                }],
            },
            DiscoverPick {
                app_id: 1006,
                name: DEMO_GAME_NAMES[6].into(),
                score: 4.1,
                reasons: vec![discover::DiscoverReason {
                    code: "high_rating".into(),
                    description: "Critics' favourite in your backlog".into(),
                    weight: 4.1,
                }],
            },
            DiscoverPick {
                app_id: 1013,
                name: DEMO_GAME_NAMES[13].into(),
                score: 3.8,
                reasons: vec![discover::DiscoverReason {
                    code: "taste_overlap".into(),
                    description: "Similar pacing and length".into(),
                    weight: 3.8,
                }],
            },
            DiscoverPick {
                app_id: 1015,
                name: DEMO_GAME_NAMES[15].into(),
                score: 3.4,
                reasons: vec![discover::DiscoverReason {
                    code: "taste_overlap".into(),
                    description: "Players who love it also play this".into(),
                    weight: 3.4,
                }],
            },
            DiscoverPick {
                app_id: 1001,
                name: DEMO_GAME_NAMES[1].into(),
                score: 3.0,
                reasons: vec![discover::DiscoverReason {
                    code: "high_rating".into(),
                    description: "ProtonDB Platinum".into(),
                    weight: 3.0,
                }],
            },
            DiscoverPick {
                app_id: 1019,
                name: DEMO_GAME_NAMES[19].into(),
                score: 2.6,
                reasons: vec![discover::DiscoverReason {
                    code: "taste_overlap".into(),
                    description: "Fast, arcade-style sessions".into(),
                    weight: 2.6,
                }],
            },
            DiscoverPick {
                app_id: 1022,
                name: DEMO_GAME_NAMES[22].into(),
                score: 2.2,
                reasons: vec![discover::DiscoverReason {
                    code: "taste_overlap".into(),
                    description: "Synth-heavy soundtrack".into(),
                    weight: 2.2,
                }],
            },
        ];

        let now = chrono::Utc::now();
        let status = |name: &str, entries: usize, stale: usize, hours_ago: Option<i64>| {
            vapourfly_api::enrichment::SourceStatus {
                name: name.into(),
                cache_entries: entries,
                stale_entries: stale,
                last_success: hours_ago.map(|h| now - chrono::Duration::hours(h)),
                cache_dir_exists: entries > 0,
            }
        };
        self.source_statuses = vec![
            status("steam-store", 24, 0, Some(2)),
            status("igdb", 22, 1, Some(5)),
            status("protondb", 24, 3, Some(30)),
            status("pcgw", 18, 0, Some(26)),
            status("rawg", 0, 0, None),
        ];
        self.has_igdb = true;

        self.detected_accounts = vec![SteamAccount {
            steam_id64: "76561198000000000".into(),
            account_name: "demo_user".into(),
            persona_name: "Demo Player".into(),
            most_recent: true,
        }];

        self.backups = vec![BackupInfo {
            path: PathBuf::from(
                "/demo/backups/cloud-storage-namespace-1.vapourfly-backup-20260101T120000Z-abc12345.json",
            ),
            created_at: chrono::Utc::now(),
            sha256: "abc12345def67890".into(),
        }];

        // In --ui-demo mode, write real loadable demo Playlist files to the
        // temp playlist store so "Load existing" and generator slots work.
        // All demo playlists use the canonical schema so playlist_store::put
        // succeeds and the files are genuinely loadable.
        let demo_ids: Vec<String> = vec![
            "my-favorites".into(),
            "story-games".into(),
            "discover".into(),
            "dynamic-deck-session".into(),
            "mood-quick-round".into(),
        ];
        if self.ui_demo {
            let store_path = self.playlist_store_path();
            if let Err(e) = std::fs::create_dir_all(&store_path) {
                self.error = Some(format!(
                    "demo init: failed to create playlist store {}: {e}",
                    store_path.display()
                ));
                return;
            }
            let demo_playlist =
                |id: &str, name: &str, desc: &str, app_ids: Vec<u32>| PlaylistFile {
                    vapourfly_schema: VAPOURFLY_PLAYLIST_SCHEMA.into(),
                    created_by: "demo".into(),
                    playlist: Playlist {
                        id: id.into(),
                        name: name.into(),
                        description: desc.into(),
                        content: PlaylistContent::Manual { app_ids },
                    },
                };
            let demo_playlists = [
                demo_playlist(
                    "my-favorites",
                    "My Favorites",
                    "Demo favorites collection",
                    vec![1000, 1002, 1005],
                ),
                demo_playlist(
                    "story-games",
                    "Story Games",
                    "Narrative-focused picks",
                    vec![1001, 1003, 1008],
                ),
                demo_playlist(
                    "discover",
                    "Discover Picks",
                    "Auto-generated discover slot",
                    vec![1004, 1006, 1010, 1012],
                ),
                demo_playlist(
                    "dynamic-deck-session",
                    "Deck Session",
                    "Dynamic template: deck-session",
                    vec![1000, 1007, 1011, 1015],
                ),
                demo_playlist(
                    "mood-quick-round",
                    "Quick Round",
                    "Editorial mood: quick-round",
                    vec![1002, 1009, 1013],
                ),
            ];
            for pf in &demo_playlists {
                if let Err(e) = playlist_store::put(&store_path, pf) {
                    // Propagate the failure instead of silently swallowing it.
                    // A demo session with missing playlist files is worse than
                    // an explicit error that surfaces in the UI banner.
                    self.error = Some(format!(
                        "demo init: failed to write playlist {}: {e}",
                        pf.playlist.id
                    ));
                    return;
                }
            }
            self.playlist_rail_entries = demo_playlists
                .iter()
                .map(|pf| (pf.playlist.id.clone(), Ok(pf.clone())))
                .collect();
        }
        self.playlist_store_ids = demo_ids;
        self.playlist_store_ids_loaded = true;
        if let Some(first) = self.playlist_store_ids.first().cloned()
            && self.load_playlist_from_store(&first).is_ok()
        {
            self.playlist_load_selected = first;
        }
    }
}
