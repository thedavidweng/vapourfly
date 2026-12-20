use super::batch::batch_lock;
use super::wire::{player, schema};
use super::*;
use crate::activity::RefreshControl;
use crate::cache::DiskCache;
use crate::http::{CacheRecord, HttpClient};
use crate::http::{HttpBackend, HttpRequest, HttpResponse};
use std::collections::BTreeSet;
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

const ID: &str = "76561198000000001";
const OTHER: &str = "76561198000000002";

struct Backend {
    calls: Arc<AtomicUsize>,
    body: String,
    status: u16,
}
impl HttpBackend for Backend {
    fn execute(&self, request: &HttpRequest) -> Result<HttpResponse> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(HttpResponse {
            status: self.status,
            headers: Default::default(),
            body: if request.url.contains("GetSchema") {
                br#"{"game":{"availableGameStats":{"achievements":[{"name":"A"},{"name":"B"},{"name":"A"}]}}}"#.to_vec()
            } else {
                self.body.as_bytes().to_vec()
            },
        })
    }
}

struct FailingBackend;

impl HttpBackend for FailingBackend {
    fn execute(&self, _request: &HttpRequest) -> Result<HttpResponse> {
        Err(VapourflyError::Internal("transport test failure".into()))
    }
}

fn progress() -> Progress {
    Progress {
        steam_id64: ID.into(),
        app_id: 10,
        status: Status::Available,
        total: Some(2),
        unlocked: Some(1),
        unlocks: BTreeMap::from([("private-unlock-history".into(), Some(100))]),
        checked_at: Utc::now(),
        fetched_at: Some(Utc::now()),
    }
}

#[test]
fn story_progress_uses_cache_only_and_never_infers_from_unsupported_or_failed_counts() {
    let temp = tempfile::tempdir().unwrap();
    let cache = DiskCache::new(temp.path().join("cache"));
    let story_root = temp.path().join("personal/story");
    let fixtures =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data/fixtures/steam_minimal");
    let scan = vapourfly_core::steam::scan_library(&vapourfly_core::steam::ScanOptions {
        steam_dir: fixtures,
        account: Some("76561198000000000".into()),
        fixtures: None,
    })
    .unwrap();
    let game = scan.games.first().unwrap();
    let mut p = progress();
    p.app_id = game.app_id;
    for status in [
        Status::NoAchievements,
        Status::RestrictedOrUnavailable,
        Status::MissingSchema,
        Status::Incomplete,
        Status::RateLimited,
    ] {
        p.status = status;
        assert!(p.completion_evidence().is_none(), "{status:?}");
    }
    p.status = Status::Available;
    cache
        .put(&CacheRecord {
            source: SOURCE.into(),
            key: format!("{ID}-{}", game.app_id),
            data: p,
            fetched_at: Utc::now(),
            ttl: TTL,
            stale: false,
            etag: None,
        })
        .unwrap();
    vapourfly_core::progress::set_story_completed(&story_root, ID, game.app_id, true).unwrap();
    let summary = library_progress(&cache, &story_root, ID, &scan.games).unwrap();
    let row = &summary[&game.app_id];
    assert!(row.story_completed);
    assert_eq!(row.achievements.unwrap().unlocked, 1);
    assert!(!row.perfected());
    let json = serde_json::to_string(&summary).unwrap();
    assert!(!json.contains(ID) && !json.contains("private-unlock-history"));
    let other = library_progress(&cache, &story_root, OTHER, &scan.games).unwrap();
    assert!(!other[&game.app_id].story_completed);
    assert!(other[&game.app_id].achievements.is_none());
    assert!(
        !story_root.join(OTHER).exists(),
        "reads do not create another account's state"
    );
}

#[test]
fn summary_exposes_progress_not_identity_or_unlock_history() {
    let summary = progress().summary();
    assert!(summary.contains("1/2") && summary.contains("50.0%"));
    assert!(!summary.contains(ID));
    assert!(!summary.contains("private-unlock-history"));
}

#[test]
fn automatic_refresh_cools_down_failures_only() {
    let mut p = progress();
    assert!(!p.automatic_refresh_due());
    p.fetched_at = Some(Utc::now() - chrono::Duration::hours(25));
    assert!(p.automatic_refresh_due());
    p.status = Status::RateLimited;
    assert!(p.stale());
    assert!(!p.automatic_refresh_due());
    p.checked_at = Utc::now() - chrono::Duration::seconds(3601);
    assert!(p.automatic_refresh_due());
    p.status = Status::NoAchievements;
    p.checked_at = Utc::now();
    assert!(p.automatic_refresh_due());
}

#[test]
fn invalid_cache_is_absent_evidence_and_refresh_replaces_it() {
    let temp = tempfile::tempdir().unwrap();
    let cache = DiskCache::new(temp.path());
    let path = cache.path_for(SOURCE, &format!("{ID}-10"));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, b"invalid json").unwrap();
    assert!(load(&cache, ID, 10).unwrap().is_none());
    let mut foreign = progress();
    foreign.steam_id64 = OTHER.into();
    for data in [
        foreign,
        Progress {
            app_id: 20,
            ..progress()
        },
    ] {
        cache
            .put(&CacheRecord {
                source: SOURCE.into(),
                key: format!("{ID}-10"),
                data,
                fetched_at: Utc::now(),
                ttl: TTL,
                stale: false,
                etag: None,
            })
            .unwrap();
        assert!(load(&cache, ID, 10).unwrap().is_none());
    }
    let http = HttpClient::with_backend(Box::new(Backend {
        calls: Arc::new(AtomicUsize::new(0)),
        status: 200,
        body: format!(
            r#"{{"playerstats":{{"success":true,"steamID":"{ID}","achievements":[{{"apiname":"A","achieved":0}},{{"apiname":"B","achieved":0}}]}}}}"#
        ),
    }));
    assert_eq!(
        refresh(
            &cache,
            &http,
            Some("secret"),
            ID,
            10,
            false,
            &RefreshControl::default()
        )
        .unwrap()
        .unwrap()
        .unlocked,
        Some(0)
    );
    assert_eq!(
        load(&cache, ID, 10).unwrap().unwrap().status,
        Status::Available
    );
    assert!(load(&cache, "invalid", 10).is_err());
    assert!(load(&cache, ID, 0).is_err());
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    assert!(matches!(
        load(&cache, ID, 10),
        Err(VapourflyError::FileNotFound { .. })
    ));
}

#[test]
fn complete_sets_zero_partial_all_and_account_isolation() {
    let temp = tempfile::tempdir().unwrap();
    let cache = DiskCache::new(temp.path());
    let calls = Arc::new(AtomicUsize::new(0));
    for (a, b, expected) in [(0, 0, 0), (1, 0, 1), (1, 1, 2)] {
        let http = HttpClient::with_backend(Box::new(Backend {
            calls: calls.clone(),
            status: 200,
            body: format!(
                r#"{{"playerstats":{{"success":true,"steamID":"{ID}","achievements":[{{"apiname":"A","achieved":{a},"unlocktime":100}},{{"apiname":"B","achieved":{b}}}]}}}}"#
            ),
        }));
        let p = refresh(
            &cache,
            &http,
            Some("secret"),
            ID,
            10,
            false,
            &RefreshControl::default(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(p.total, Some(2));
        assert_eq!(p.unlocked, Some(expected));
        assert_eq!(p.percentage(), Some(50.0 * f64::from(expected)));
        assert_eq!(p.perfected(), expected == 2);
        assert!(load(&cache, OTHER, 10).unwrap().is_none());
    }
    assert_eq!(calls.load(Ordering::SeqCst), 4, "schema shared and reused");
    let http = HttpClient::with_backend(Box::new(Backend {
        calls: calls.clone(),
        status: 429,
        body: String::new(),
    }));
    let p = refresh(
        &cache,
        &http,
        Some("secret"),
        ID,
        10,
        false,
        &RefreshControl::default(),
    )
    .unwrap()
    .unwrap();
    assert_eq!(p.status, Status::RateLimited);
    assert_eq!(p.unlocked, Some(2), "retain prior evidence");
    assert!(!p.perfected());
    let count = calls.load(Ordering::SeqCst);
    for (key, offline) in [(None, false), (Some("secret"), true)] {
        refresh(
            &cache,
            &http,
            key,
            ID,
            10,
            offline,
            &RefreshControl::default(),
        )
        .unwrap();
    }
    assert_eq!(calls.load(Ordering::SeqCst), count);
    let bytes = std::fs::read_to_string(cache.path_for(SOURCE, &format!("{ID}-10"))).unwrap();
    assert!(!bytes.contains("secret") && !bytes.contains("key="));
}

#[test]
fn missing_restricted_incomplete_and_no_achievements_are_distinct() {
    assert_eq!(schema(b"{}"), Err(Status::MissingSchema));
    assert!(schema(br#"{"game":{}}"#).unwrap().is_empty());
    assert!(
        schema(br#"{"game":{"availableGameStats":{}}}"#)
            .unwrap()
            .is_empty()
    );
    let names = BTreeSet::from(["A".into()]);
    assert_eq!(
        player(br#"{"playerstats":{"success":false}}"#, ID, &names),
        Err(Status::RestrictedOrUnavailable)
    );
    assert_eq!(
        player(
            format!(
                r#"{{"playerstats":{{"success":true,"steamID":"{OTHER}","achievements":[]}}}}"#
            )
            .as_bytes(),
            ID,
            &names
        ),
        Err(Status::Incomplete)
    );
    assert_eq!(
        player(
            format!(r#"{{"playerstats":{{"success":true,"steamID":"{ID}","achievements":[]}}}}"#)
                .as_bytes(),
            ID,
            &names
        ),
        Err(Status::Incomplete)
    );
    assert_eq!(player(b"invalid", ID, &names), Err(Status::Malformed));
}

#[test]
fn provider_and_transport_failures_preserve_distinct_statuses() {
    for (http_status, expected) in [
        (401, Status::Unauthorized),
        (403, Status::RestrictedOrUnavailable),
        (429, Status::RateLimited),
        (500, Status::HttpError),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let cache = DiskCache::new(temp.path());
        let http = HttpClient::with_backend(Box::new(Backend {
            calls: Arc::new(AtomicUsize::new(0)),
            status: http_status,
            body: String::new(),
        }));
        let progress = refresh(
            &cache,
            &http,
            Some("secret"),
            ID,
            10,
            false,
            &RefreshControl::default(),
        )
        .unwrap()
        .unwrap();
        assert_eq!(progress.status, expected);
        assert_eq!(progress.percentage(), None);
        assert!(!progress.perfected());
    }

    let temp = tempfile::tempdir().unwrap();
    let cache = DiskCache::new(temp.path());
    let http = HttpClient::with_backend(Box::new(FailingBackend));
    let progress = refresh(
        &cache,
        &http,
        Some("secret"),
        ID,
        10,
        false,
        &RefreshControl::default(),
    )
    .unwrap()
    .unwrap();
    assert_eq!(progress.status, Status::TransportFailure);
}

#[test]
fn cancellation_stops_before_network_and_cache_errors_are_not_masked() {
    let temp = tempfile::tempdir().unwrap();
    let cache = DiskCache::new(temp.path());
    let calls = Arc::new(AtomicUsize::new(0));
    let http = HttpClient::with_backend(Box::new(Backend {
        calls: calls.clone(),
        status: 200,
        body: format!(
            r#"{{"playerstats":{{"success":true,"steamID":"{ID}","achievements":[{{"apiname":"A","achieved":0}},{{"apiname":"B","achieved":0}}]}}}}"#
        ),
    }));
    let control = RefreshControl::default();
    control.cancel();
    assert!(refresh(&cache, &http, Some("secret"), ID, 10, false, &control).is_err());
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    let root = temp.path().join("not-a-directory");
    std::fs::write(&root, b"file").unwrap();
    let broken_cache = DiskCache::new(root);
    let error = refresh(
        &broken_cache,
        &http,
        Some("secret"),
        ID,
        10,
        false,
        &RefreshControl::default(),
    )
    .unwrap_err();
    assert!(matches!(error, VapourflyError::Internal(_)));
}

#[test]
fn batch_is_ordered_bounded_and_skips_fresh_cache() {
    let temp = tempfile::tempdir().unwrap();
    let cache = DiskCache::new(temp.path());
    let calls = Arc::new(AtomicUsize::new(0));
    let http = HttpClient::with_backend(Box::new(Backend {
        calls: calls.clone(),
        status: 200,
        body: format!(
            r#"{{"playerstats":{{"success":true,"steamID":"{ID}","achievements":[{{"apiname":"A","achieved":1}},{{"apiname":"B","achieved":0}}]}}}}"#
        ),
    }));
    refresh(
        &cache,
        &http,
        Some("secret"),
        ID,
        10,
        false,
        &RefreshControl::default(),
    )
    .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 2);

    let (summary, progress) = refresh_batch(
        &cache,
        &http,
        Some("secret"),
        ID,
        BatchOptions {
            app_ids: &[10, 11, 11, 12],
            limit: 2,
            force: false,
            offline: false,
        },
        &RefreshControl::default(),
    )
    .unwrap();
    assert_eq!(summary.selected, 2);
    assert_eq!(summary.available, 2);
    assert_eq!(summary.attempted, 1);
    assert_eq!(summary.missing, 0);
    assert_eq!(
        progress.iter().map(|p| p.app_id).collect::<Vec<_>>(),
        [10, 11]
    );
    assert_eq!(
        calls.load(Ordering::SeqCst),
        4,
        "one cached and one refreshed"
    );
}

fn owned_game(app_id: u32, last_played: Option<i64>) -> vapourfly_core::models::Game {
    serde_json::from_value(serde_json::json!({
        "app_id": app_id, "name": format!("Game {app_id}"), "app_type": "Game",
        "installed": false, "last_played_unix": last_played,
        "steam_collections": [], "is_hidden": false, "is_junk": false,
    }))
    .unwrap()
}

#[test]
fn batch_large_library_selection_and_status_are_cache_only() {
    let owned: Vec<_> = (1..=1500)
        .map(|id| owned_game(id, Some(i64::from(id))))
        .collect();
    let recent = vec![
        crate::activity::ActivityGame {
            app_id: 2,
            name: None,
            lifetime_minutes: None,
            recent_minutes: Some(10),
            last_played_at: Some(2000),
        },
        crate::activity::ActivityGame {
            app_id: 9000,
            name: None,
            lifetime_minutes: None,
            recent_minutes: Some(20),
            last_played_at: Some(3000),
        },
    ];
    let ids = active_app_ids(&owned, &recent, Some(10), 12).unwrap();
    assert_eq!(&ids[..3], &[10, 2, 1500]);
    assert_eq!(ids.len(), 12);
    assert!(!ids.contains(&9000));
    assert!(active_app_ids(&owned, &recent, Some(9000), 12).is_err());
    assert!(active_app_ids(&owned, &recent, None, 13).is_err());
    assert!(active_app_ids(&owned, &recent, None, 0).is_err());
    assert_eq!(
        active_app_ids(&[owned_game(1, None)], &[], None, 12).unwrap(),
        [] as [u32; 0]
    );
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("never-created");
    let cache = DiskCache::new(&root);
    let coverage = batch_status(&cache, ID, &ids).unwrap();
    assert_eq!(coverage.selected, 12);
    assert_eq!(coverage.missing, 12);
    assert!(
        !root.exists(),
        "cache inspection does not write or start a batch"
    );
}

#[test]
fn batch_offline_no_key_and_other_account_never_request_or_create_cache() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("never-created");
    let cache = DiskCache::new(&root);
    let calls = Arc::new(AtomicUsize::new(0));
    let http = HttpClient::with_backend(Box::new(Backend {
        calls: calls.clone(),
        body: String::new(),
        status: 200,
    }));
    for (api_key, offline) in [(None, false), (Some("secret"), true)] {
        let (summary, result) = refresh_batch(
            &cache,
            &http,
            api_key,
            ID,
            BatchOptions {
                app_ids: &[10, 10, 11],
                limit: 12,
                force: true,
                offline,
            },
            &RefreshControl::default(),
        )
        .unwrap();
        assert_eq!(summary.selected, 2);
        assert_eq!(summary.missing, 2);
        assert_eq!(summary.attempted, 0);
        assert!(result.is_empty());
    }
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert!(!root.exists());
    assert_eq!(batch_status(&cache, OTHER, &[10]).unwrap().missing, 1);
    assert!(
        refresh_batch(
            &cache,
            &http,
            Some("secret"),
            ID,
            BatchOptions {
                app_ids: &[0],
                limit: 1,
                force: true,
                offline: false
            },
            &RefreshControl::default()
        )
        .is_err()
    );
    assert!(!root.exists(), "validate before locking or making requests");
}

#[test]
fn batch_provider_failures_stop_without_retry_and_preserve_counts() {
    for (status, expected) in [
        (401, Status::Unauthorized),
        (429, Status::RateLimited),
        (503, Status::HttpError),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let cache = DiskCache::new(temp.path());
        let before = progress();
        cache
            .put(&CacheRecord {
                source: SOURCE.into(),
                key: format!("{ID}-10"),
                data: before.clone(),
                fetched_at: Utc::now(),
                ttl: TTL,
                stale: false,
                etag: None,
            })
            .unwrap();
        let calls = Arc::new(AtomicUsize::new(0));
        let http = HttpClient::with_backend(Box::new(Backend {
            calls: calls.clone(),
            body: String::new(),
            status,
        }));
        let (summary, result) = refresh_batch(
            &cache,
            &http,
            Some("secret"),
            ID,
            BatchOptions {
                app_ids: &[10, 11, 12],
                limit: 3,
                force: true,
                offline: false,
            },
            &RefreshControl::default(),
        )
        .unwrap();
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(summary.stop_reason, Some(expected));
        assert_eq!(summary.pending, 2);
        assert_eq!(summary.stale, 1);
        assert_eq!(summary.missing, 2);
        assert_eq!(result[0].unlocked, before.unlocked);
        assert_eq!(result[0].fetched_at, before.fetched_at);
        assert!(result[0].stale());
        assert_eq!(batch_status(&cache, OTHER, &[10]).unwrap().missing, 1);
        let calls_before = calls.load(Ordering::SeqCst);
        let (summary, _) = refresh_batch(
            &cache,
            &http,
            Some("secret"),
            ID,
            BatchOptions {
                app_ids: &[10, 11, 12],
                limit: 3,
                force: false,
                offline: false,
            },
            &RefreshControl::default(),
        )
        .unwrap();
        assert_eq!(summary.attempted, 0, "automatic failure cooldown");
        assert_eq!(
            summary.pending, 2,
            "provider cooldown also holds queued games"
        );
        assert_eq!(summary.stop_reason, Some(expected));
        assert_eq!(calls.load(Ordering::SeqCst), calls_before);
    }
    let temp = tempfile::tempdir().unwrap();
    let cache = DiskCache::new(temp.path());
    let http = HttpClient::with_backend(Box::new(FailingBackend));
    let (summary, _) = refresh_batch(
        &cache,
        &http,
        Some("secret"),
        ID,
        BatchOptions {
            app_ids: &[10, 11],
            limit: 2,
            force: true,
            offline: false,
        },
        &RefreshControl::default(),
    )
    .unwrap();
    assert_eq!(summary.stop_reason, Some(Status::TransportFailure));
    assert_eq!(summary.unavailable, 1);
    assert_eq!(summary.pending, 1);
    let (cached, _) = refresh_batch(
        &cache,
        &http,
        None,
        ID,
        BatchOptions {
            app_ids: &[10, 11],
            limit: 2,
            force: true,
            offline: false,
        },
        &RefreshControl::default(),
    )
    .unwrap();
    assert_eq!(cached.unavailable, 1);
    assert_eq!(cached.attempted, 0);
    assert_eq!(cached.pending, 0, "cache inspection does not queue work");
    assert_eq!(
        cached.stop_reason, None,
        "a cached failure is not a new provider stop"
    );
}

struct CancelBackend {
    control: RefreshControl,
    calls: Arc<AtomicUsize>,
}
impl HttpBackend for CancelBackend {
    fn execute(&self, _: &HttpRequest) -> Result<HttpResponse> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.control.cancel();
        Ok(HttpResponse {
            status: 200,
            headers: Default::default(),
            body: br#"{"game":{"availableGameStats":{"achievements":[{"name":"A"}]}}}"#.to_vec(),
        })
    }
}

#[test]
fn batch_cancellation_prevents_player_request_and_releases_account_owner() {
    let temp = tempfile::tempdir().unwrap();
    let cache = DiskCache::new(temp.path());
    let calls = Arc::new(AtomicUsize::new(0));
    let control = RefreshControl::default();
    let http = HttpClient::with_backend(Box::new(CancelBackend {
        control: control.clone(),
        calls: calls.clone(),
    }));
    assert!(
        refresh_batch(
            &cache,
            &http,
            Some("secret"),
            ID,
            BatchOptions {
                app_ids: &[10, 11],
                limit: 2,
                force: true,
                offline: false
            },
            &control
        )
        .is_err()
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(load(&cache, ID, 10).unwrap().is_none());
    let owner = batch_lock(&cache, ID).unwrap();
    assert!(batch_lock(&cache, ID).is_err());
    assert!(batch_lock(&cache, OTHER).is_ok());
    drop(owner);
    assert!(batch_lock(&cache, ID).is_ok());
    assert!(
        refresh_batch(
            &cache,
            &http,
            Some("secret"),
            ID,
            BatchOptions {
                app_ids: &[10],
                limit: 1,
                force: true,
                offline: false
            },
            &control
        )
        .is_err()
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[test]
fn batch_hard_cap_means_at_most_twenty_four_attempts() {
    let temp = tempfile::tempdir().unwrap();
    let cache = DiskCache::new(temp.path());
    let calls = Arc::new(AtomicUsize::new(0));
    let http = HttpClient::with_backend(Box::new(Backend {
        calls: calls.clone(),
        status: 200,
        body: format!(
            r#"{{"playerstats":{{"success":true,"steamID":"{ID}","achievements":[{{"apiname":"A","achieved":1}},{{"apiname":"B","achieved":0}}]}}}}"#
        ),
    }));
    let ids: Vec<_> = (1..=1500).collect();
    let (summary, result) = refresh_batch(
        &cache,
        &http,
        Some("secret"),
        ID,
        BatchOptions {
            app_ids: &ids,
            limit: 12,
            force: true,
            offline: false,
        },
        &RefreshControl::default(),
    )
    .unwrap();
    assert_eq!(summary.selected, 12);
    assert_eq!(summary.available, 12);
    assert_eq!(summary.attempted, 12);
    assert_eq!(calls.load(Ordering::SeqCst), 24);
    assert_eq!(
        result.iter().map(|p| p.app_id).collect::<Vec<_>>(),
        (1..=12).collect::<Vec<_>>()
    );
    assert!(
        refresh_batch(
            &cache,
            &http,
            Some("secret"),
            ID,
            BatchOptions {
                app_ids: &ids,
                limit: 13,
                force: true,
                offline: false
            },
            &RefreshControl::default()
        )
        .is_err()
    );
    assert_eq!(calls.load(Ordering::SeqCst), 24);
}

#[test]
#[ignore = "release benchmark, run explicitly"]
fn bench_library_progress_2000_games() {
    let temp = tempfile::tempdir().unwrap();
    let cache = DiskCache::new(temp.path().join("cache"));
    let story_root = temp.path().join("personal/story");
    let games: Vec<_> = (1..=2000u32).map(|id| owned_game(id, Some(100))).collect();
    let start = std::time::Instant::now();
    let summary = library_progress(&cache, &story_root, ID, &games).unwrap();
    let elapsed = start.elapsed();
    assert_eq!(summary.len(), 2000);
    println!("library_progress 2000 games: {elapsed:?}");
}

#[cfg(unix)]
#[test]
fn unreadable_story_storage_is_an_error_not_empty_progress() {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempfile::tempdir().unwrap();
    let cache = DiskCache::new(temp.path().join("cache"));
    let story_root = temp.path().join("personal/story");
    let account_dir = story_root.join(ID);
    std::fs::create_dir_all(&account_dir).unwrap();
    std::fs::set_permissions(&account_dir, std::fs::Permissions::from_mode(0o0)).unwrap();
    let games = vec![owned_game(10, Some(100))];
    let result = library_progress(&cache, &story_root, ID, &games);
    std::fs::set_permissions(&account_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(result.is_err());
}
