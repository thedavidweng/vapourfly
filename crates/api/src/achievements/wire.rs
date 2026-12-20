use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use chrono::Utc;
use serde::Deserialize;
use vapourfly_core::error::{Result, VapourflyError};

use super::batch::batch_lock;
use super::{Progress, SCHEMA_SOURCE, SOURCE, Status, TTL, load, validate_request};
use crate::activity::{RefreshControl, encode_query};
use crate::cache::DiskCache;
use crate::http::{CacheRecord, HttpClient};

const BASE: &str = "https://api.steampowered.com/ISteamUserStats";

#[derive(Deserialize)]
struct SchemaEnvelope {
    game: Option<SchemaGame>,
}

#[derive(Deserialize)]
struct SchemaGame {
    #[serde(rename = "availableGameStats")]
    stats: Option<SchemaStats>,
}

#[derive(Deserialize)]
struct SchemaStats {
    achievements: Option<Vec<SchemaAchievement>>,
}

#[derive(Deserialize)]
struct SchemaAchievement {
    name: String,
}

#[derive(Deserialize)]
struct PlayerEnvelope {
    playerstats: PlayerStats,
}

#[derive(Deserialize)]
struct PlayerStats {
    success: bool,
    #[serde(rename = "steamID")]
    steam_id: Option<String>,
    achievements: Option<Vec<PlayerAchievement>>,
}

#[derive(Deserialize)]
struct PlayerAchievement {
    apiname: String,
    achieved: u8,
    unlocktime: Option<i64>,
}

pub(super) fn schema(body: &[u8]) -> std::result::Result<BTreeSet<String>, Status> {
    let wire: SchemaEnvelope = serde_json::from_slice(body).map_err(|_| Status::Malformed)?;
    let game = wire.game.ok_or(Status::MissingSchema)?;
    let rows = game
        .stats
        .and_then(|stats| stats.achievements)
        .unwrap_or_default();
    let mut names = BTreeSet::new();
    for row in rows {
        if row.name.is_empty() {
            return Err(Status::Incomplete);
        }
        names.insert(row.name);
    }
    Ok(names)
}

pub(super) fn player(
    body: &[u8],
    id: &str,
    names: &BTreeSet<String>,
) -> std::result::Result<BTreeMap<String, Option<i64>>, Status> {
    let wire: PlayerEnvelope = serde_json::from_slice(body).map_err(|_| Status::Malformed)?;
    if !wire.playerstats.success {
        return Err(Status::RestrictedOrUnavailable);
    }
    if wire.playerstats.steam_id.as_deref() != Some(id) {
        return Err(Status::Incomplete);
    }
    let rows = wire.playerstats.achievements.ok_or(Status::Incomplete)?;
    let mut seen = BTreeMap::new();
    let mut unlocks = BTreeMap::new();
    for row in rows {
        if !names.contains(&row.apiname) || row.achieved > 1 {
            return Err(Status::Incomplete);
        }
        if let Some(previous) = seen.insert(row.apiname.clone(), row.achieved)
            && previous != row.achieved
        {
            return Err(Status::Incomplete);
        }
        if row.achieved == 1 {
            unlocks.insert(
                row.apiname,
                row.unlocktime
                    .filter(|&t| t > 0 && t <= Utc::now().timestamp()),
            );
        }
    }
    if seen.len() != names.len() {
        return Err(Status::Incomplete);
    }
    Ok(unlocks)
}

fn request(http: &HttpClient, url: &str) -> std::result::Result<Vec<u8>, Status> {
    let response = http
        .get_once("steam-web", url)
        .map_err(|_| Status::TransportFailure)?;
    match response.status {
        200 => Ok(response.body),
        401 => Err(Status::Unauthorized),
        403 => Err(Status::RestrictedOrUnavailable),
        429 => Err(Status::RateLimited),
        _ => Err(Status::HttpError),
    }
}

enum RefreshFailure {
    Status(Status),
    Error(VapourflyError),
}

impl From<VapourflyError> for RefreshFailure {
    fn from(error: VapourflyError) -> Self {
        Self::Error(error)
    }
}

/// One schema request (unless fresh shared schema exists), one player request,
/// no retries. No key/offline/cancelled paths never issue further requests.
pub fn refresh(
    cache: &DiskCache,
    http: &HttpClient,
    api_key: Option<&str>,
    id: &str,
    app_id: u32,
    offline: bool,
    control: &RefreshControl,
) -> Result<Option<Progress>> {
    validate_request(id, app_id)?;
    let _owner = if !offline && api_key.is_some_and(|key| !key.is_empty()) {
        Some(batch_lock(cache, id)?)
    } else {
        None
    };
    refresh_owned(cache, http, api_key, id, app_id, offline, control)
}

// The batch already owns the same account lock for its full request sequence.
pub(super) fn refresh_owned(
    cache: &DiskCache,
    http: &HttpClient,
    api_key: Option<&str>,
    id: &str,
    app_id: u32,
    offline: bool,
    control: &RefreshControl,
) -> Result<Option<Progress>> {
    let cache_key = format!("{id}-{app_id}");
    let previous = load(cache, id, app_id)?;
    let Some(api_key) = api_key.filter(|k| !k.is_empty() && !offline) else {
        return Ok(previous);
    };
    control.check()?;
    let api_key = encode_query(api_key);
    let result: std::result::Result<_, RefreshFailure> = (|| {
        let cached = cache.get::<BTreeSet<String>>(SCHEMA_SOURCE, &app_id.to_string())?;
        let names = if let Some(cached) = cached.filter(|r| !r.stale) {
            cached.data
        } else {
            let body = request(
                http,
                &format!("{BASE}/GetSchemaForGame/v2/?key={api_key}&appid={app_id}"),
            )
            .map_err(RefreshFailure::Status)?;
            let names = schema(&body).map_err(RefreshFailure::Status)?;
            cache.put(&CacheRecord {
                source: SCHEMA_SOURCE.into(),
                key: app_id.to_string(),
                data: names.clone(),
                fetched_at: Utc::now(),
                ttl: Duration::from_secs(7 * 24 * 3600),
                stale: false,
                etag: None,
            })?;
            names
        };
        if names.is_empty() {
            return Ok((Status::NoAchievements, names, BTreeMap::new()));
        }
        control.check()?;
        let body = request(
            http,
            &format!("{BASE}/GetPlayerAchievements/v1/?key={api_key}&steamid={id}&appid={app_id}"),
        )
        .map_err(RefreshFailure::Status)?;
        let unlocks = player(&body, id, &names).map_err(RefreshFailure::Status)?;
        Ok((Status::Available, names, unlocks))
    })();
    control.check()?;
    let progress = match result {
        Ok((status, names, unlocks)) => Progress {
            steam_id64: id.into(),
            app_id,
            status,
            total: Some(names.len() as u32),
            unlocked: Some(unlocks.len() as u32),
            unlocks,
            checked_at: Utc::now(),
            fetched_at: Some(Utc::now()),
        },
        Err(RefreshFailure::Error(error)) => return Err(error),
        Err(RefreshFailure::Status(status)) => Progress {
            status,
            checked_at: Utc::now(),
            ..previous.unwrap_or(Progress {
                steam_id64: id.into(),
                app_id,
                status,
                total: None,
                unlocked: None,
                unlocks: BTreeMap::new(),
                checked_at: Utc::now(),
                fetched_at: None,
            })
        },
    };
    cache.put(&CacheRecord {
        source: SOURCE.into(),
        key: cache_key,
        data: progress.clone(),
        fetched_at: Utc::now(),
        ttl: TTL,
        stale: false,
        etag: None,
    })?;
    Ok(Some(progress))
}
