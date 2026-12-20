use super::*;
use crate::http::{HttpResponse, MockBackend};
use std::collections::HashMap;
use tempfile::TempDir;
use vapourfly_core::models::{
    Game, HltbData, HltbSource, IgdbData, ProtonDbData, ProtonTier, SteamAppType,
};

fn store_details(app_id: u32, name: &str) -> SteamStoreDetails {
    SteamStoreDetails {
        app_id,
        name: name.into(),
        steam_store_type: "game".into(),
        is_free: false,
        short_description: None,
        header_image: None,
        developers: vec![],
        publishers: vec![],
        genres: vec![],
        categories: vec![],
        release_date: None,
        metacritic_score: None,
        platforms: vapourfly_core::models::SteamStorePlatforms {
            windows: true,
            mac: false,
            linux: false,
        },
        coming_soon: false,
        price_overview: None,
    }
}

fn put_store_record(cache: &DiskCache, details: SteamStoreDetails) {
    let record = CacheRecord {
        source: SOURCE_STEAM_STORE.to_string(),
        key: format!("app/{}", details.app_id),
        fetched_at: chrono::Utc::now(),
        ttl: STEAM_STORE_TTL,
        data: details,
        stale: false,
        etag: None,
    };
    cache.put(&record).unwrap();
}

fn make_test_game(app_id: u32, name: &str) -> Game {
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
        steam_collections: vec![],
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
fn igdb_enrichment_uses_resolve_by_steam_appid() {
    // Verify the enrichment path goes through external_games -> games
    // -> game_time_to_beats (i.e. Steam AppID enters external_games,
    // IGDB ID enters games).
    let mut mock = MockBackend::new();
    // Token endpoint
    mock.register(
        "https://id.twitch.tv/",
        HttpResponse {
            status: 200,
            headers: HashMap::new(),
            body: br#"{"access_token":"test_token","token_type":"bearer","expires_in":36000}"#
                .to_vec(),
        },
    );
    // 1. external_games: Steam AppID 292030 -> IGDB game 1942
    mock.register(
        "https://api.igdb.com/v4/external_games",
        HttpResponse {
            status: 200,
            headers: HashMap::new(),
            body: br#"[{"game":1942,"uid":"292030","external_game_source":1}]"#.to_vec(),
        },
    );
    // 2. games: IGDB ID 1942 -> full game details
    mock.register(
            "https://api.igdb.com/v4/games",
            HttpResponse {
                status: 200,
                headers: HashMap::new(),
                body: br#"[{"id":1942,"name":"The Witcher 3: Wild Hunt","slug":"the-witcher-3-wild-hunt","rating":93.0,"total_rating":92.0,"genres":[{"name":"Role-playing (RPG)"}],"themes":[{"name":"Fantasy"}],"keywords":[{"name":"open world"}],"similar_games":[1234,5678]}]"#.to_vec(),
            },
        );
    // 3. game_time_to_beats: IGDB ID 1942 -> time-to-beat data
    mock.register(
            "https://api.igdb.com/v4/game_time_to_beats",
            HttpResponse {
                status: 200,
                headers: HashMap::new(),
                body: br#"[{"game_id":1942,"hastily":12000,"normally":36000,"completely":108000,"comp_count":500}]"#.to_vec(),
            },
        );

    let http = HttpClient::with_backend(Box::new(mock));
    let tmp = TempDir::new().unwrap();
    let cache = DiskCache::new(tmp.path());
    let options = EnrichmentOptions {
        sources: vec![SOURCE_IGDB.to_string()],
        offline: false,
        force: true,
    };

    let mut games = vec![make_test_game(292030, "The Witcher 3")];
    let credentials = SourceCredentials {
        igdb_client_id: Some("test_id".into()),
        igdb_client_secret: Some("test_secret".into()),
        ..Default::default()
    };

    let summary = enrich_games_with(&mut games, &cache, &options, &credentials, &http);

    // Verify the enrichment succeeded via the full chain.
    assert_eq!(summary.network_fetches, 1);
    assert!(summary.errors.is_empty(), "{:?}", summary.errors);

    // Verify game got IGDB data.
    let game = &games[0];
    let igdb = game.igdb.as_ref().expect("IGDB data should be set");
    assert_eq!(igdb.igdb_id, 1942);
    assert_eq!(igdb.name, "The Witcher 3: Wild Hunt");
    assert!(igdb.steam_app_id_confirmed);
    assert!(igdb.time_to_beat.is_some());
    let ttb = igdb.time_to_beat.as_ref().unwrap();
    assert_eq!(ttb.normally_seconds, Some(36000));

    // Verify cache was populated with the correct key.
    let cached = cache
        .get::<IgdbData>(SOURCE_IGDB, "appid/292030")
        .unwrap()
        .expect("cache entry should exist");
    assert_eq!(cached.data.igdb_id, 1942);
}

#[test]
fn steam_store_enrichment_populates_game_and_cache() {
    let body = r#"{
            "292030": {
                "success": true,
                "data": {
                    "type": "game",
                    "name": "The Witcher 3: Wild Hunt",
                    "is_free": false,
                    "developers": ["CD PROJEKT RED"],
                    "publishers": ["CD PROJEKT RED"],
                    "genres": [{"id": 3, "description": "RPG"}],
                    "categories": [{"id": 2, "description": "Single-player"}],
                    "release_date": {"coming_soon": false, "date": "May 18, 2015"},
                    "platforms": {"windows": true, "mac": true, "linux": true},
                    "price_overview": {
                        "currency": "USD",
                        "initial": 3999,
                        "final": 799,
                        "discount_percent": 80
                    }
                }
            }
        }"#;

    let mut mock = MockBackend::new();
    mock.register(
        "https://store.steampowered.com/",
        HttpResponse {
            status: 200,
            headers: HashMap::new(),
            body: body.as_bytes().to_vec(),
        },
    );
    let http = HttpClient::with_backend(Box::new(mock));
    let tmp = TempDir::new().unwrap();
    let cache = DiskCache::new(tmp.path());
    let options = EnrichmentOptions {
        sources: vec![SOURCE_STEAM_STORE.to_string()],
        offline: false,
        force: true,
    };

    let mut games = vec![make_test_game(292030, "The Witcher 3")];
    let summary = enrich_games_with(
        &mut games,
        &cache,
        &options,
        &SourceCredentials::default(),
        &http,
    );

    assert_eq!(summary.network_fetches, 1);
    assert!(summary.errors.is_empty(), "{:?}", summary.errors);

    let store = games[0]
        .steam_store
        .as_ref()
        .expect("steam_store should be set");
    assert_eq!(store.name, "The Witcher 3: Wild Hunt");
    assert!(!store.is_free);
    let price = store.price_overview.as_ref().unwrap();
    assert_eq!(price.currency, "USD");
    assert_eq!(price.final_price_cents, 799);

    // Verify cache was populated.
    let cached = cache
        .get::<SteamStoreDetails>(SOURCE_STEAM_STORE, "app/292030")
        .unwrap()
        .expect("cache entry should exist");
    assert_eq!(cached.data.app_id, 292030);
}

#[test]
fn protondb_wiring_fetches_and_caches_under_owned_key() {
    // The ProtonDB arm was previously wired to a real network backend and
    // untestable; this pins the full state-machine path for it.
    let mut mock = MockBackend::new();
    mock.register(
        "https://www.protondb.com/",
        HttpResponse {
            status: 200,
            headers: HashMap::new(),
            body: br#"{"tier":"gold","confidence":"high","score":0.92,"total":1500}"#.to_vec(),
        },
    );
    let http = HttpClient::with_backend(Box::new(mock));
    let tmp = TempDir::new().unwrap();
    let cache = DiskCache::new(tmp.path());
    let options = EnrichmentOptions {
        sources: vec![SOURCE_PROTONDB.to_string()],
        offline: false,
        force: false,
    };

    let mut games = vec![make_test_game(292030, "The Witcher 3")];
    let summary = enrich_games_with(
        &mut games,
        &cache,
        &options,
        &SourceCredentials::default(),
        &http,
    );

    assert_eq!(summary.network_fetches, 1);
    assert!(summary.errors.is_empty(), "{:?}", summary.errors);
    assert_eq!(games[0].protondb.as_ref().unwrap().tier, ProtonTier::Gold);

    // Cache key derivation is owned by the enrichment module: the reader
    // must find what the writer wrote.
    let cached = cache
        .get::<ProtonDbData>(SOURCE_PROTONDB, "app/292030")
        .unwrap()
        .expect("cache entry under app/<id>");
    assert_eq!(cached.data.tier, ProtonTier::Gold);

    // Second pass: fresh cache hit, no network fetch.
    let mut games2 = vec![make_test_game(292030, "The Witcher 3")];
    let summary2 = enrich_games_with(
        &mut games2,
        &cache,
        &options,
        &SourceCredentials::default(),
        &http,
    );
    assert_eq!(summary2.network_fetches, 0);
    assert_eq!(summary2.cache_hits, 1);
    assert_eq!(games2[0].protondb.as_ref().unwrap().tier, ProtonTier::Gold);
}

#[test]
fn fetch_failure_falls_back_to_stale_cache() {
    // ADR-0002 degradation: a per-game fetch failure applies whatever
    // cache entry exists (stale included) and never fails the batch.
    let tmp = TempDir::new().unwrap();
    let cache = DiskCache::new(tmp.path());
    let stale = CacheRecord {
        source: SOURCE_PROTONDB.to_string(),
        key: "app/730".to_string(),
        fetched_at: chrono::Utc::now() - chrono::Duration::days(30),
        ttl: Duration::from_secs(3600),
        data: ProtonDbData {
            tier: ProtonTier::Platinum,
            confidence: Some("high".into()),
            score: None,
        },
        stale: false, // recomputed from fetched_at + ttl on read
        etag: None,
    };
    cache.put(&stale).unwrap();

    let mut mock = MockBackend::new();
    mock.register_error("https://www.protondb.com/", "connection refused");
    let http = HttpClient::with_backend(Box::new(mock));
    let options = EnrichmentOptions {
        sources: vec![SOURCE_PROTONDB.to_string()],
        offline: false,
        force: false,
    };

    let mut games = vec![make_test_game(730, "Counter-Strike 2")];
    let summary = enrich_games_with(
        &mut games,
        &cache,
        &options,
        &SourceCredentials::default(),
        &http,
    );

    assert_eq!(summary.errors.len(), 1);
    assert_eq!(summary.errors[0].source, SOURCE_PROTONDB);
    assert_eq!(
        games[0].protondb.as_ref().unwrap().tier,
        ProtonTier::Platinum,
        "stale cache entry must be applied as fallback"
    );
}

#[test]
fn offline_mode_never_touches_the_network_for_any_source() {
    // No mock registrations: any network call would surface as an error.
    let http = HttpClient::with_backend(Box::new(MockBackend::new()));
    let tmp = TempDir::new().unwrap();
    let cache = DiskCache::new(tmp.path());
    let options = EnrichmentOptions {
        sources: ALL_SOURCES.iter().map(|s| (*s).to_string()).collect(),
        offline: true,
        force: false,
    };
    let credentials = SourceCredentials {
        rawg_key: Some("k".into()),
        igdb_client_id: Some("id".into()),
        igdb_client_secret: Some("s".into()),
        ..Default::default()
    };

    let mut games = vec![make_test_game(730, "Counter-Strike 2")];
    let summary = enrich_games_with(&mut games, &cache, &options, &credentials, &http);

    assert!(summary.errors.is_empty(), "offline must not fetch");
    assert_eq!(summary.network_fetches, 0);
}

#[test]
fn missing_credentials_skip_sources_silently() {
    let http = HttpClient::with_backend(Box::new(MockBackend::new()));
    let tmp = TempDir::new().unwrap();
    let cache = DiskCache::new(tmp.path());
    let options = EnrichmentOptions {
        sources: vec![SOURCE_RAWG.to_string(), SOURCE_IGDB.to_string()],
        offline: false,
        force: true,
    };

    let mut games = vec![make_test_game(730, "Counter-Strike 2")];
    let summary = enrich_games_with(
        &mut games,
        &cache,
        &options,
        &SourceCredentials::default(),
        &http,
    );

    assert!(summary.errors.is_empty(), "{:?}", summary.errors);
    assert_eq!(summary.network_fetches, 0);
    assert!(games[0].rawg.is_none());
    assert!(games[0].igdb.is_none());
}

#[test]
fn store_hydration_backfills_placeholder_names() {
    // Real-world macOS condition: no appinfo.vdf / librarycache names,
    // so every game scans as "App <id>". Steam Store data (keyed by
    // AppID) must backfill the real title during hydration.
    let tmp = TempDir::new().unwrap();
    let cache = DiskCache::new(tmp.path());
    put_store_record(&cache, store_details(292030, "The Witcher 3: Wild Hunt"));

    let mut placeholder = make_test_game(292030, "App 292030");
    let mut resolved = make_test_game(292030, "My Local Name");
    hydrate_from_cache(std::slice::from_mut(&mut placeholder), &cache);
    hydrate_from_cache(std::slice::from_mut(&mut resolved), &cache);

    assert_eq!(placeholder.name, "The Witcher 3: Wild Hunt");
    assert_eq!(resolved.name, "My Local Name", "resolved local names win");
}

#[test]
fn steam_backfill_runs_before_rawg_lookup() {
    let tmp = TempDir::new().unwrap();
    let cache = DiskCache::new(tmp.path());
    put_store_record(&cache, store_details(292030, "The Witcher 3: Wild Hunt"));

    let mut mock = MockBackend::new();
    mock.register(
            "https://api.rawg.io/",
            HttpResponse {
                status: 200,
                headers: HashMap::new(),
                body: br#"{"results":[{"id":3498,"rating":4.56,"ratings_count":5000,"genres":[],"tags":[],"stores":[]}]}"#.to_vec(),
            },
        );
    let http = HttpClient::with_backend(Box::new(mock));
    let options = EnrichmentOptions {
        sources: vec![SOURCE_STEAM_STORE.to_string(), SOURCE_RAWG.to_string()],
        offline: false,
        force: false,
    };
    let credentials = SourceCredentials {
        rawg_key: Some("k".into()),
        ..Default::default()
    };

    let mut games = vec![make_test_game(292030, "App 292030")];
    let summary = enrich_games_with(&mut games, &cache, &options, &credentials, &http);

    assert_eq!(games[0].name, "The Witcher 3: Wild Hunt");
    assert!(games[0].rawg.is_some(), "{:?}", summary.errors);
    assert_eq!(summary.network_fetches, 1);
}

#[test]
fn name_keyed_sources_skip_placeholder_names() {
    // No mock registration: any network call would error. A placeholder
    // name must be treated as "no data", not queried or cached.
    let http = HttpClient::with_backend(Box::new(MockBackend::new()));
    let tmp = TempDir::new().unwrap();
    let cache = DiskCache::new(tmp.path());
    let options = EnrichmentOptions {
        sources: vec![SOURCE_RAWG.to_string()],
        offline: false,
        force: true,
    };
    let credentials = SourceCredentials {
        rawg_key: Some("k".into()),
        ..Default::default()
    };

    let mut games = vec![make_test_game(384300, "App 384300")];
    let summary = enrich_games_with(&mut games, &cache, &options, &credentials, &http);

    assert!(
        summary.errors.is_empty(),
        "placeholder-named games must not hit the network: {:?}",
        summary.errors
    );
    assert_eq!(summary.network_fetches, 0);
    assert!(games[0].hltb.is_none());
    assert!(games[0].rawg.is_none());
}

#[test]
fn legacy_hltb_cache_is_readable_but_never_refreshed() {
    let tmp = TempDir::new().unwrap();
    let cache = DiskCache::new(tmp.path());
    cache
        .put(&CacheRecord {
            source: SOURCE_HLTB.to_string(),
            key: "name/Legacy Game".into(),
            fetched_at: chrono::Utc::now(),
            ttl: Duration::from_secs(30 * 24 * 3600),
            data: HltbData {
                main_story_seconds: Some(3600),
                main_extra_seconds: Some(7200),
                completionist_seconds: Some(10_800),
                source: HltbSource::HltbScrape,
            },
            stale: false,
            etag: None,
        })
        .unwrap();

    let mut game = make_test_game(1, "Legacy Game");
    let hydration = hydrate_from_cache(std::slice::from_mut(&mut game), &cache);
    assert_eq!(hydration.fields_hydrated, 1);
    assert_eq!(
        game.hltb.as_ref().map(|data| data.source.clone()),
        Some(HltbSource::HltbScrape)
    );

    // The legacy source id is deliberately inert even if a caller passes
    // it explicitly. No private HLTB endpoint can be reached here.
    let http = HttpClient::with_backend(Box::new(MockBackend::new()));
    let summary = enrich_games_with(
        &mut [make_test_game(2, "Another Game")],
        &cache,
        &EnrichmentOptions {
            sources: vec![SOURCE_HLTB.to_string()],
            offline: false,
            force: true,
        },
        &SourceCredentials::default(),
        &http,
    );
    assert_eq!(summary.network_fetches, 0);
    assert!(summary.errors.is_empty());
    assert!(!ALL_SOURCES.contains(&SOURCE_HLTB));
}

#[test]
fn hydrate_from_cache_applies_stale_entries() {
    let tmp = TempDir::new().unwrap();
    let cache = DiskCache::new(tmp.path());
    let record = CacheRecord {
        source: SOURCE_PROTONDB.to_string(),
        key: "app/730".to_string(),
        fetched_at: chrono::Utc::now() - chrono::Duration::days(30),
        ttl: Duration::from_secs(3600),
        data: ProtonDbData {
            tier: ProtonTier::Platinum,
            confidence: Some("high".into()),
            score: None,
        },
        stale: true,
        etag: None,
    };
    cache.put(&record).unwrap();

    let mut games = vec![make_test_game(730, "Counter-Strike 2")];
    let summary = hydrate_from_cache(&mut games, &cache);

    assert_eq!(summary.fields_hydrated, 1);
    assert_eq!(summary.stale_fields_used, 1);
    assert_eq!(
        games[0].protondb.as_ref().unwrap().tier,
        ProtonTier::Platinum
    );
}

#[test]
fn source_status_empty_cache() {
    let tmp = TempDir::new().unwrap();
    let statuses = source_status(tmp.path());
    assert_eq!(statuses.len(), ALL_SOURCES.len());
    for s in &statuses {
        assert_eq!(s.cache_entries, 0);
        assert_eq!(s.stale_entries, 0);
        assert!(s.last_success.is_none());
        assert!(!s.cache_dir_exists);
    }
}

#[test]
fn source_status_counts_entries() {
    let tmp = TempDir::new().unwrap();
    let cache = DiskCache::new(tmp.path());

    // Write a few records
    let r1 = CacheRecord {
        source: "protondb".to_string(),
        key: "app/292030".to_string(),
        fetched_at: chrono::Utc::now(),
        ttl: Duration::from_secs(3600),
        data: serde_json::json!({"tier": "platinum"}),
        stale: false,
        etag: None,
    };
    // Expired by age (48h old, 1h TTL). The persisted `stale` flag is
    // false — exactly what the production put path always writes — so
    // this asserts staleness is recomputed from fetched_at + ttl.
    let r2 = CacheRecord {
        source: "protondb".to_string(),
        key: "app/730".to_string(),
        fetched_at: chrono::Utc::now() - chrono::Duration::hours(48),
        ttl: Duration::from_secs(3600),
        data: serde_json::json!({"tier": "gold"}),
        stale: false,
        etag: None,
    };
    cache.put(&r1).unwrap();
    cache.put(&r2).unwrap();

    let statuses = source_status(tmp.path());
    let protondb = statuses.iter().find(|s| s.name == "protondb").unwrap();
    assert_eq!(protondb.cache_entries, 2);
    assert_eq!(
        protondb.stale_entries, 1,
        "the expired record must be counted stale regardless of its persisted flag"
    );
    assert!(protondb.last_success.is_some());
}

#[test]
fn resolve_missing_store_details_offline_uses_cache_only() {
    let tmp = TempDir::new().unwrap();
    let cache = DiskCache::new(tmp.path());
    put_store_record(&cache, store_details(292030, "The Witcher 3"));

    // Offline mode: must not issue network requests.
    let result = resolve_missing_store_details(&[292030, 999999], &cache, true, "us", "english");

    assert!(result.contains_key(&292030));
    // Uncached AppID is absent (no network fetch in offline mode).
    assert!(!result.contains_key(&999999));
}

#[test]
fn resolve_missing_store_details_online_does_not_crash_on_fetch_failure() {
    // We can't easily mock the SteamStoreClient (it creates its own
    // HttpClient internally), so we verify the online path returns at
    // least the cached entries and doesn't panic on network failures.
    let tmp = TempDir::new().unwrap();
    let cache = DiskCache::new(tmp.path());
    put_store_record(&cache, store_details(292030, "The Witcher 3"));

    // Online mode with AppID 0 — the fetch will fail but must not panic.
    let result = resolve_missing_store_details(&[292030, 0], &cache, false, "us", "english");

    assert!(result.contains_key(&292030));
}

#[test]
fn resolve_missing_store_details_empty_input_returns_empty() {
    let tmp = TempDir::new().unwrap();
    let cache = DiskCache::new(tmp.path());

    let result = resolve_missing_store_details(&[], &cache, false, "us", "english");
    assert!(result.is_empty(), "{result:?}");
}

#[test]
#[ignore = "release benchmark, run explicitly"]
fn bench_enrichment_status_2000_entries() {
    let tmp = TempDir::new().unwrap();
    let cache = DiskCache::new(tmp.path());
    for i in 0..2000u32 {
        let source = ALL_SOURCES[(i as usize) % ALL_SOURCES.len()];
        cache
            .put(&CacheRecord {
                source: source.to_string(),
                key: format!("app/{i}"),
                fetched_at: chrono::Utc::now() - chrono::Duration::hours(i64::from(i) % 96),
                ttl: Duration::from_secs(3600),
                data: serde_json::json!({"i": i}),
                stale: false,
                etag: None,
            })
            .unwrap();
    }
    let start = std::time::Instant::now();
    let statuses = source_status(tmp.path());
    let elapsed = start.elapsed();
    let total: usize = statuses.iter().map(|s| s.cache_entries).sum();
    assert_eq!(total, 2000);
    println!("source_status 2000 entries: {elapsed:?}");
}

#[test]
fn repeated_name_keyed_games_reuse_freshly_cached_results() {
    let mut mock = MockBackend::new();
    mock.register(
        "https://api.rawg.io/",
        HttpResponse {
            status: 200,
            headers: HashMap::new(),
            body: br#"{"results":[{"id":3498,"rating":4.56,"ratings_count":5000,"genres":[],"tags":[],"stores":[]}]}"#.to_vec(),
        },
    );
    let http = HttpClient::with_backend(Box::new(mock));
    let tmp = TempDir::new().unwrap();
    let cache = DiskCache::new(tmp.path());
    let options = EnrichmentOptions {
        sources: vec![SOURCE_RAWG.to_string()],
        offline: false,
        force: false,
    };
    let credentials = SourceCredentials {
        rawg_key: Some("k".into()),
        ..Default::default()
    };
    let mut games = vec![
        make_test_game(10, "Shared Title"),
        make_test_game(20, "Shared Title"),
    ];
    let summary = enrich_games_with(&mut games, &cache, &options, &credentials, &http);
    assert_eq!(summary.network_fetches, 1);
    assert_eq!(summary.cache_hits, 1);
    assert!(games.iter().all(|game| game.rawg.is_some()));
}
