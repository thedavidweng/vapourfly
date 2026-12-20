//! API enrichment service.
//!
//! Bridges the gap between local Steam library scans and external API data.
//! For each game, checks the disk cache first and fetches from network only
//! when data is missing or stale. Results are persisted to [`DiskCache`] so
//! subsequent runs are fast and offline-capable.

use std::time::Duration;

use vapourfly_core::models::{Game, IgdbData, PcgwData, ProtonDbData, SteamStoreDetails};

use crate::cache::DiskCache;
use crate::http::{CacheRecord, HttpClient};

mod hydrate;
mod status;
#[cfg(test)]
mod tests;

pub use hydrate::hydrate_from_cache;
pub use status::source_status;

// TTLs are sized for background repopulation (ADR-0009).
const IGDB_TTL: Duration = Duration::from_secs(14 * 24 * 3600); // ratings/keywords: slow-moving
const RAWG_TTL: Duration = Duration::from_secs(14 * 24 * 3600);
const PROTONDB_TTL: Duration = Duration::from_secs(7 * 24 * 3600); // tiers change rarely
const PCGW_TTL: Duration = Duration::from_secs(14 * 24 * 3600);
const STEAM_STORE_TTL: Duration = Duration::from_secs(3 * 24 * 3600); // prices/sales move fastest

pub const SOURCE_IGDB: &str = "igdb";
pub const SOURCE_RAWG: &str = "rawg";
pub const SOURCE_PROTONDB: &str = "protondb";
pub const SOURCE_PCGW: &str = "pcgw";
/// Legacy cache namespace retained so existing HLTB records remain readable.
/// It is intentionally absent from [`ALL_SOURCES`] and is never refreshed.
pub const SOURCE_HLTB: &str = "hltb";
pub const SOURCE_STEAM_STORE: &str = "steam-store";

/// All supported live sources in enrichment order. AppID-keyed sources run
/// first — Steam Store hydration backfills placeholder names ("App <id>"),
/// so the name-keyed RAWG source that follows can look those games up.
pub const ALL_SOURCES: &[&str] = &[
    SOURCE_STEAM_STORE,
    SOURCE_IGDB,
    SOURCE_PROTONDB,
    SOURCE_PCGW,
    SOURCE_RAWG,
];

const APPID_SOURCES: &[&str] = &[
    SOURCE_STEAM_STORE,
    SOURCE_IGDB,
    SOURCE_PROTONDB,
    SOURCE_PCGW,
];

/// Which sources to enrich from.
#[derive(Clone, Debug)]
pub struct EnrichmentOptions {
    pub sources: Vec<String>,
    /// When `true`, only read from cache; never make network requests.
    pub offline: bool,
    /// When `true`, force re-fetch even if cache is fresh.
    pub force: bool,
}

impl Default for EnrichmentOptions {
    fn default() -> Self {
        Self {
            sources: ALL_SOURCES.iter().map(|s| (*s).to_string()).collect(),
            offline: false,
            force: false,
        }
    }
}

/// Summary of a cache-only hydration pass.
#[derive(Clone, Debug, Default)]
pub struct HydrationSummary {
    pub games_processed: usize,
    pub fields_hydrated: usize,
    pub stale_fields_used: usize,
}

/// Summary of what the enrichment pass did.
#[derive(Clone, Debug, Default)]
pub struct EnrichmentSummary {
    /// Number of games processed.
    pub games_processed: usize,
    /// Number of cache hits (data was already fresh).
    pub cache_hits: usize,
    /// Number of network fetches performed.
    pub network_fetches: usize,
    /// Fetches that failed (logged, not fatal).
    pub errors: Vec<EnrichmentError>,
    /// Per-source stats.
    pub source_stats: Vec<SourceRefreshStats>,
}

/// Per-source refresh statistics.
#[derive(Clone, Debug)]
pub struct SourceRefreshStats {
    pub source: String,
    pub entries_refreshed: usize,
    pub entries_skipped: usize,
    pub errors: usize,
    pub last_success: Option<chrono::DateTime<chrono::Utc>>,
}

/// A non-fatal enrichment error for a single game+source.
#[derive(Clone, Debug)]
pub struct EnrichmentError {
    pub app_id: u32,
    pub source: String,
    pub message: String,
}

/// Status information about a single cached source.
#[derive(Clone, Debug)]
pub struct SourceStatus {
    pub name: String,
    pub cache_entries: usize,
    pub stale_entries: usize,
    pub last_success: Option<chrono::DateTime<chrono::Utc>>,
    pub cache_dir_exists: bool,
}

/// Credentials for the sources that need them, resolved once at the seam.
///
/// A source with missing credentials is skipped silently (its stats stay
/// zero) — the same graceful degradation as any other missing data.
#[derive(Clone, Debug, Default)]
pub struct SourceCredentials {
    pub rawg_key: Option<String>,
    pub igdb_client_id: Option<String>,
    pub igdb_client_secret: Option<String>,
    /// Steam Web API key (<https://steamcommunity.com/dev/apikey>): enables
    /// one-request bulk name resolution via `GetOwnedGames`.
    pub steam_api_key: Option<String>,
}

impl SourceCredentials {
    /// Resolve credentials from the `VAPOURFLY_*` environment variables only.
    pub fn from_env() -> Self {
        fn non_empty(var: &str) -> Option<String> {
            std::env::var(var).ok().filter(|v| !v.is_empty())
        }
        Self {
            rawg_key: non_empty("VAPOURFLY_RAWG_KEY"),
            igdb_client_id: non_empty("VAPOURFLY_IGDB_CLIENT_ID"),
            igdb_client_secret: non_empty("VAPOURFLY_IGDB_CLIENT_SECRET"),
            steam_api_key: non_empty("VAPOURFLY_STEAM_API_KEY"),
        }
    }

    /// Resolve credentials with the full documented precedence: environment
    /// variables first, then the user's `config.toml` (currently only the
    /// Steam Web API key is file-configurable — users create their own at
    /// <https://steamcommunity.com/dev/apikey> via the Settings UI or
    /// `vapourfly settings set steam_api_key <key>`).
    pub fn resolve() -> Self {
        let mut credentials = Self::from_env();
        if credentials.steam_api_key.is_none() {
            credentials.steam_api_key = vapourfly_core::config::resolve_steam_api_key();
        }
        credentials
    }
}

/// Enrich games from external APIs: fresh cache hits apply, otherwise fetch
/// (unless `offline`) and cache. Per-game errors collect into the summary.
pub fn enrich_games(
    games: &mut [Game],
    cache: &DiskCache,
    options: &EnrichmentOptions,
) -> EnrichmentSummary {
    enrich_games_with(
        games,
        cache,
        options,
        &SourceCredentials::from_env(),
        &HttpClient::new(),
    )
}

enum AppIdData {
    SteamStore(SteamStoreDetails),
    Igdb(IgdbData),
    ProtonDb(ProtonDbData),
    Pcgw(PcgwData),
}

struct AppIdEnrichmentResult {
    outcomes: Vec<Option<AppIdData>>,
    stats: SourceRefreshStats,
    errors: Vec<EnrichmentError>,
}

fn absorb_appid_enrichment(
    games: &mut [Game],
    summary: &mut EnrichmentSummary,
    result: AppIdEnrichmentResult,
) {
    for (game, data) in games.iter_mut().zip(result.outcomes) {
        match data {
            Some(AppIdData::SteamStore(data)) => game.steam_store = Some(data),
            Some(AppIdData::Igdb(data)) => game.igdb = Some(data),
            Some(AppIdData::ProtonDb(data)) => game.protondb = Some(data),
            Some(AppIdData::Pcgw(data)) => game.pcgw = Some(data),
            None => {}
        }
    }
    summary.cache_hits += result.stats.entries_skipped;
    summary.network_fetches += result.stats.entries_refreshed;
    summary.errors.extend(result.errors);
    summary.source_stats.push(result.stats);
}

/// [`enrich_games`] with injected credentials and HTTP client (testable seam).
pub fn enrich_games_with(
    games: &mut [Game],
    cache: &DiskCache,
    options: &EnrichmentOptions,
    credentials: &SourceCredentials,
    http: &HttpClient,
) -> EnrichmentSummary {
    let mut summary = EnrichmentSummary {
        games_processed: games.len(),
        ..Default::default()
    };

    let selected = |source: &str| options.sources.iter().any(|s| s == source);
    let games_ref: &[Game] = games;

    let appid_results = std::thread::scope(|scope| {
        APPID_SOURCES
            .iter()
            .filter(|&&source| selected(source))
            .map(|&source| {
                scope.spawn(move || {
                    collect_appid_enrichment(source, games_ref, cache, options, credentials, http)
                })
            })
            .collect::<Vec<_>>()
            .into_iter()
            .map(|handle| handle.join().expect("appid enrichment worker panicked"))
            .collect::<Vec<_>>()
    });

    for result in appid_results {
        absorb_appid_enrichment(games, &mut summary, result);
    }

    if selected(SOURCE_STEAM_STORE) {
        backfill_names_from_store(games);
    }
    if selected(SOURCE_RAWG) {
        let stats = enrich_rawg(
            games,
            cache,
            options,
            credentials,
            http,
            &mut summary.errors,
        );
        summary.cache_hits += stats.entries_skipped;
        summary.network_fetches += stats.entries_refreshed;
        summary.source_stats.push(stats);
    }

    summary
}

// Cache key derivation is owned here so writers and readers cannot drift.
fn app_key_for(app_id: u32) -> String {
    format!("app/{app_id}")
}

fn app_key(game: &Game) -> String {
    app_key_for(game.app_id)
}

fn appid_key(game: &Game) -> String {
    format!("appid/{}", game.app_id)
}

fn name_key(game: &Game) -> String {
    format!("name/{}", game.name)
}

/// One hydration source behind the enrichment seam. `fetch` returning
/// `Ok(None)` means "no data for this game" — skipped, never cached or error.
struct SourceAdapter<'a, T> {
    source: &'static str,
    ttl: Duration,
    key: fn(&Game) -> String,
    field: fn(&mut Game) -> &mut Option<T>,
    fetch: &'a dyn Fn(&Game) -> vapourfly_core::error::Result<Option<T>>,
}

/// Persist a fresh record; write failures are logged, never fatal.
fn put_fresh_record<T: Clone + serde::Serialize>(
    cache: &DiskCache,
    source: &str,
    key: &str,
    ttl: Duration,
    data: &T,
) {
    let record = CacheRecord {
        source: source.to_string(),
        key: key.to_string(),
        fetched_at: chrono::Utc::now(),
        ttl,
        data: data.clone(),
        stale: false,
        etag: None,
    };
    if let Err(e) = cache.put(&record) {
        tracing::warn!(error = %e, "failed to cache {}/{} record", record.source, record.key);
    }
}

/// The per-source enrichment protocol: fresh cache hit applies and skips,
/// `offline` leaves the field for hydration, otherwise fetch + cache + apply
/// with stale-cache fallback on error.
fn enrich_with<T>(
    games: &mut [Game],
    cache: &DiskCache,
    adapter: SourceAdapter<'_, T>,
    options: &EnrichmentOptions,
    stats: &mut SourceRefreshStats,
    errors: &mut Vec<EnrichmentError>,
) where
    T: Clone + serde::Serialize + serde::de::DeserializeOwned,
{
    let field = adapter.field;
    let (outcomes, collected_stats, mut collected_errors) =
        collect_enrichment(games, cache, adapter, options);
    for (game, data) in games.iter_mut().zip(outcomes) {
        if let Some(data) = data {
            *field(game) = Some(data);
        }
    }
    *stats = collected_stats;
    errors.append(&mut collected_errors);
}

/// Collect one source's outcomes without mutating `games`, so independent
/// AppID-keyed sources can fetch concurrently.
fn collect_enrichment<T>(
    games: &[Game],
    cache: &DiskCache,
    adapter: SourceAdapter<'_, T>,
    options: &EnrichmentOptions,
) -> (Vec<Option<T>>, SourceRefreshStats, Vec<EnrichmentError>)
where
    T: Clone + serde::Serialize + serde::de::DeserializeOwned,
{
    let mut stats = SourceRefreshStats {
        source: adapter.source.to_string(),
        entries_refreshed: 0,
        entries_skipped: 0,
        errors: 0,
        last_success: None,
    };
    let mut errors = Vec::new();
    let mut outcomes = vec![None; games.len()];
    let mut filenames = cache.filenames_for_source(adapter.source);

    for (index, game) in games.iter().enumerate() {
        let key = (adapter.key)(game);
        let indexed = cache.contains_indexed(&filenames, &key);
        let cached = if indexed {
            cache.get::<T>(adapter.source, &key).ok().flatten()
        } else {
            None
        };
        if !options.force && cached.as_ref().is_some_and(|record| !record.stale) {
            outcomes[index] = Some(cached.expect("checked above").data);
            stats.entries_skipped += 1;
            continue;
        }
        if options.offline {
            continue;
        }
        match (adapter.fetch)(game) {
            Ok(Some(data)) => {
                put_fresh_record(cache, adapter.source, &key, adapter.ttl, &data);
                filenames.insert(DiskCache::filename_for_key(&key).to_lowercase());
                outcomes[index] = Some(data);
                stats.entries_refreshed += 1;
                stats.last_success = Some(chrono::Utc::now());
            }
            Ok(None) => {
                stats.entries_skipped += 1;
            }
            Err(e) => {
                errors.push(EnrichmentError {
                    app_id: game.app_id,
                    source: adapter.source.to_string(),
                    message: e.to_string(),
                });
                stats.errors += 1;
                // Stale-cache fallback: degrade gracefully (ADR-0002). Reuses
                // the record already read above instead of parsing it twice.
                if let Some(record) = cached {
                    outcomes[index] = Some(record.data);
                }
            }
        }
    }

    (outcomes, stats, errors)
}

fn wrap_appid_result<T>(
    result: (Vec<Option<T>>, SourceRefreshStats, Vec<EnrichmentError>),
    wrap: fn(T) -> AppIdData,
) -> AppIdEnrichmentResult {
    let (outcomes, stats, errors) = result;
    AppIdEnrichmentResult {
        outcomes: outcomes
            .into_iter()
            .map(|outcome| outcome.map(wrap))
            .collect(),
        stats,
        errors,
    }
}

fn empty_appid_result(source: &str, game_count: usize) -> AppIdEnrichmentResult {
    AppIdEnrichmentResult {
        outcomes: (0..game_count).map(|_| None).collect(),
        stats: SourceRefreshStats {
            source: source.to_string(),
            entries_refreshed: 0,
            entries_skipped: 0,
            errors: 0,
            last_success: None,
        },
        errors: Vec::new(),
    }
}

fn collect_appid_enrichment(
    source: &str,
    games: &[Game],
    cache: &DiskCache,
    options: &EnrichmentOptions,
    credentials: &SourceCredentials,
    http: &HttpClient,
) -> AppIdEnrichmentResult {
    match source {
        SOURCE_STEAM_STORE => {
            let client = crate::steam_store::SteamStoreClient::with_http(http.clone());
            let (cc, lang) = ("us", "english");
            wrap_appid_result(
                collect_enrichment(
                    games,
                    cache,
                    SourceAdapter {
                        source: SOURCE_STEAM_STORE,
                        ttl: STEAM_STORE_TTL,
                        key: app_key,
                        field: |g| &mut g.steam_store,
                        fetch: &|g| client.fetch_appdetails(g.app_id, cc, lang).map(Some),
                    },
                    options,
                ),
                AppIdData::SteamStore,
            )
        }
        SOURCE_IGDB => {
            let (Some(id), Some(secret)) = (
                credentials.igdb_client_id.clone(),
                credentials.igdb_client_secret.clone(),
            ) else {
                return empty_appid_result(source, games.len());
            };
            // resolve_by_steam_appid maps Steam AppID -> IGDB ID via
            // external_games, then fetches game details and time-to-beat.
            // Calling fetch_game_details directly would treat the Steam
            // AppID as an IGDB game ID, returning wrong/empty data.
            let client = crate::igdb::IgdbClient::new(id, secret, http.clone());
            wrap_appid_result(
                collect_enrichment(
                    games,
                    cache,
                    SourceAdapter {
                        source: SOURCE_IGDB,
                        ttl: IGDB_TTL,
                        key: appid_key,
                        field: |g| &mut g.igdb,
                        fetch: &|g| client.resolve_by_steam_appid(g.app_id),
                    },
                    options,
                ),
                AppIdData::Igdb,
            )
        }
        SOURCE_PROTONDB => {
            let client = crate::protondb::ProtonDbClient::with_http(http.clone());
            wrap_appid_result(
                collect_enrichment(
                    games,
                    cache,
                    SourceAdapter {
                        source: SOURCE_PROTONDB,
                        ttl: PROTONDB_TTL,
                        key: app_key,
                        field: |g| &mut g.protondb,
                        fetch: &|g| client.fetch_summary(g.app_id).map(Some),
                    },
                    options,
                ),
                AppIdData::ProtonDb,
            )
        }
        SOURCE_PCGW => {
            let client = crate::pcgw::PcgwClient::with_http(http.clone());
            wrap_appid_result(
                collect_enrichment(
                    games,
                    cache,
                    SourceAdapter {
                        source: SOURCE_PCGW,
                        ttl: PCGW_TTL,
                        key: app_key,
                        field: |g| &mut g.pcgw,
                        fetch: &|g| client.fetch_by_appid(g.app_id).map(Some),
                    },
                    options,
                ),
                AppIdData::Pcgw,
            )
        }
        _ => empty_appid_result(source, games.len()),
    }
}

/// Enrich from RAWG through the shared state-machine.
fn enrich_rawg(
    games: &mut [Game],
    cache: &DiskCache,
    options: &EnrichmentOptions,
    credentials: &SourceCredentials,
    http: &HttpClient,
    errors: &mut Vec<EnrichmentError>,
) -> SourceRefreshStats {
    let mut stats = SourceRefreshStats {
        source: SOURCE_RAWG.to_string(),
        entries_refreshed: 0,
        entries_skipped: 0,
        errors: 0,
        last_success: None,
    };
    let Some(rawg_key) = credentials.rawg_key.clone() else {
        return stats;
    };
    let client = crate::rawg::RawgClient::new(rawg_key, http.clone());
    enrich_with(
        games,
        cache,
        SourceAdapter {
            source: SOURCE_RAWG,
            ttl: RAWG_TTL,
            key: name_key,
            field: |g| &mut g.rawg,
            // Placeholder names would query (and cache) garbage.
            fetch: &|g| {
                if g.has_placeholder_name() {
                    Ok(None)
                } else {
                    client.search_by_name(&g.name)
                }
            },
        },
        options,
        &mut stats,
        errors,
    );
    stats
}
/// Replace `"App <id>"` placeholder names with the Steam Store name.
fn backfill_names_from_store(games: &mut [Game]) {
    for game in games.iter_mut() {
        if game.has_placeholder_name()
            && let Some(store) = &game.steam_store
            && !store.name.is_empty()
        {
            game.name = store.name.clone();
        }
    }
}
/// Read cached Steam Store details for a set of AppIDs that are **not** in the
/// owned library (missing Playlist entries).
///
/// Uses cache-only lookups — no network calls. When online, the caller may
/// additionally fetch missing entries via [`SteamStoreClient`](crate::steam_store::SteamStoreClient)
/// before calling this function to populate the cache.
///
/// Returns a map of AppID → SteamStoreDetails for entries that have a cache
/// record (stale or fresh). AppIDs without a cache entry are simply absent
/// from the map.
pub fn missing_store_details(
    app_ids: &[u32],
    cache: &DiskCache,
) -> std::collections::HashMap<u32, SteamStoreDetails> {
    let mut map = std::collections::HashMap::new();
    let filenames = cache.filenames_for_source(SOURCE_STEAM_STORE);
    for &app_id in app_ids {
        let key = app_key_for(app_id);
        if !cache.contains_indexed(&filenames, &key) {
            continue;
        }
        if let Ok(Some(record)) = cache.get::<SteamStoreDetails>(SOURCE_STEAM_STORE, &key) {
            map.insert(app_id, record.data);
        }
    }
    map
}

/// Resolve Steam Store details for missing Playlist entries.
///
/// This is the shared API used by both CLI and GUI for completion-price
/// calculation. In **online mode** it fetches uncached AppIDs via
/// [`SteamStoreClient`](crate::steam_store::SteamStoreClient), writes each
/// result to `cache`, then returns the full map. In **offline mode** it
/// performs cache-only lookups (same as [`missing_store_details`]) and does
/// not issue any network requests.
///
/// `cc` and `lang` control pricing locale (e.g. `"us"`, `"english"`).
///
/// Returns a map of AppID → SteamStoreDetails for every AppID that has either
/// a cache entry or a successful network fetch. AppIDs that fail to fetch
/// (404, network error) are simply absent from the map.
pub fn resolve_missing_store_details(
    app_ids: &[u32],
    cache: &DiskCache,
    offline: bool,
    cc: &str,
    lang: &str,
) -> std::collections::HashMap<u32, SteamStoreDetails> {
    resolve_missing_store_details_with_http(app_ids, cache, offline, cc, lang, &HttpClient::new())
}

/// [`resolve_missing_store_details`] with an injected HTTP client (testable).
pub fn resolve_missing_store_details_with_http(
    app_ids: &[u32],
    cache: &DiskCache,
    offline: bool,
    cc: &str,
    lang: &str,
    http: &HttpClient,
) -> std::collections::HashMap<u32, SteamStoreDetails> {
    let mut map = missing_store_details(app_ids, cache);

    if offline || app_ids.is_empty() {
        return map;
    }

    let client = crate::steam_store::SteamStoreClient::with_http(http.clone());
    for &app_id in app_ids {
        if map.contains_key(&app_id) {
            continue;
        }
        match client.fetch_appdetails(app_id, cc, lang) {
            Ok(data) => {
                put_fresh_record(
                    cache,
                    SOURCE_STEAM_STORE,
                    &app_key_for(app_id),
                    STEAM_STORE_TTL,
                    &data,
                );
                map.insert(app_id, data);
            }
            Err(e) => {
                tracing::warn!(error = %e, app_id, "failed to fetch Steam Store details for missing AppID");
            }
        }
    }

    map
}
