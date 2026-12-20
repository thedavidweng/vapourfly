use std::collections::{BTreeMap, BTreeSet};

use vapourfly_core::error::{Result, VapourflyError};

use super::wire::refresh_owned;
use super::{BatchOptions, BatchSummary, DEFAULT_BATCH_LIMIT, Progress, SOURCE, Status, load};
use crate::activity::{RefreshControl, validate_steam_id64};
use crate::cache::DiskCache;
use crate::http::HttpClient;

fn validate_batch_limit(limit: usize) -> Result<()> {
    if !(1..=DEFAULT_BATCH_LIMIT).contains(&limit) {
        return Err(VapourflyError::InvalidInput(format!(
            "Achievement batch limit must be 1..={DEFAULT_BATCH_LIMIT}"
        )));
    }
    Ok(())
}

/// Cache-only priority hints: selected owned game, then most recently played
/// owned games. Activity hints may be stale; they never establish progress.
pub fn active_app_ids(
    owned: &[vapourfly_core::models::Game],
    recent: &[crate::activity::ActivityGame],
    selected: Option<u32>,
    limit: usize,
) -> Result<Vec<u32>> {
    validate_batch_limit(limit)?;
    let owned_ids: BTreeSet<_> = owned.iter().map(|game| game.app_id).collect();
    if selected.is_some_and(|id| id == 0 || !owned_ids.contains(&id)) {
        return Err(VapourflyError::InvalidInput(
            "Selected AppID is not in the local Library".into(),
        ));
    }
    let recent: BTreeMap<_, _> = recent.iter().map(|game| (game.app_id, game)).collect();
    let mut ranked: Vec<_> = owned
        .iter()
        .filter(|game| {
            game.app_id != 0
                && (game.last_played_unix.is_some_and(|time| time > 0)
                    || recent.contains_key(&game.app_id))
        })
        .map(|game| {
            let hint = recent.get(&game.app_id);
            (
                game.app_id,
                game.last_played_unix
                    .max(hint.and_then(|hint| hint.last_played_at)),
                hint.and_then(|hint| hint.recent_minutes),
            )
        })
        .collect();
    ranked.sort_by_key(|&(id, time, minutes)| {
        (std::cmp::Reverse(time), std::cmp::Reverse(minutes), id)
    });
    let mut seen = BTreeSet::new();
    Ok(selected
        .into_iter()
        .chain(ranked.into_iter().map(|(id, _, _)| id))
        .filter(|id| seen.insert(*id))
        .take(limit)
        .collect())
}

fn batch_ids(app_ids: &[u32], limit: usize) -> Result<Vec<u32>> {
    validate_batch_limit(limit)?;
    if app_ids.contains(&0) {
        return Err(VapourflyError::InvalidInput(
            "AppID must be positive".into(),
        ));
    }
    let mut seen = BTreeSet::new();
    Ok(app_ids
        .iter()
        .copied()
        .filter(|id| seen.insert(*id))
        .take(limit)
        .collect())
}

fn provider_stop(status: Status) -> bool {
    matches!(
        status,
        Status::Unauthorized | Status::RateLimited | Status::TransportFailure | Status::HttpError
    )
}

pub(crate) fn batch_lock(
    cache: &DiskCache,
    id: &str,
) -> Result<vapourfly_core::personal_store::AccountLock> {
    let path = cache.path_for(SOURCE, id);
    vapourfly_core::personal_store::lock_account(path.parent().expect("cache source directory"), id)
        .map_err(VapourflyError::from)
}

/// Inspect a bounded active set without any network requests.
pub fn batch_status(cache: &DiskCache, id: &str, app_ids: &[u32]) -> Result<BatchSummary> {
    validate_steam_id64(id)?;
    let selected = batch_ids(app_ids, DEFAULT_BATCH_LIMIT)?;
    let mut summary = BatchSummary {
        selected: selected.len(),
        ..Default::default()
    };
    for app_id in selected {
        match load(cache, id, app_id)? {
            None => summary.missing += 1,
            Some(progress) if !progress.stale() => summary.available += 1,
            Some(progress) if progress.fetched_at.is_some() => summary.stale += 1,
            Some(_) => summary.unavailable += 1,
        }
    }
    Ok(summary)
}

/// Refresh a bounded, ordered set of games for one account.
///
/// Work is deliberately sequential: one caller owns the control token, and
/// each game makes at most one schema and one player request. Background
/// callers skip fresh cache entries; explicit callers can force them.
pub fn refresh_batch(
    cache: &DiskCache,
    http: &HttpClient,
    api_key: Option<&str>,
    id: &str,
    options: BatchOptions<'_>,
    control: &RefreshControl,
) -> Result<(BatchSummary, Vec<Progress>)> {
    validate_steam_id64(id)?;
    let selected = batch_ids(options.app_ids, options.limit)?;
    control.check()?;
    let live = !options.offline && api_key.is_some_and(|key| !key.is_empty());
    if !live {
        let mut progress = Vec::new();
        for &app_id in &selected {
            control.check()?;
            if let Some(cached) = load(cache, id, app_id)? {
                progress.push(cached);
            }
        }
        return Ok((batch_status(cache, id, &selected)?, progress));
    }
    // OS lock ownership ends on drop, including cancellation or process exit.
    let _owner = if selected.is_empty() {
        None
    } else {
        Some(batch_lock(cache, id)?)
    };
    let mut attempted = 0;
    let mut pending = 0;
    let mut stop_reason = None;
    let mut progress = Vec::new();
    for (index, &app_id) in selected.iter().enumerate() {
        control.check()?;
        if !options.force
            && let Some(cached) = load(cache, id, app_id)?
            && !cached.automatic_refresh_due()
        {
            let stop = provider_stop(cached.status);
            if stop {
                stop_reason = Some(cached.status);
                pending = selected.len() - index - 1;
            }
            progress.push(cached);
            if stop {
                break;
            }
            continue;
        }
        if let Some(current) =
            refresh_owned(cache, http, api_key, id, app_id, options.offline, control)?
        {
            attempted += 1;
            let stop = provider_stop(current.status);
            if stop {
                stop_reason = Some(current.status);
            }
            progress.push(current);
            if stop {
                pending = selected.len() - index - 1;
                break;
            }
        }
    }
    control.check()?;
    let mut summary = batch_status(cache, id, &selected)?;
    summary.attempted = attempted;
    summary.pending = pending;
    summary.stop_reason = stop_reason;
    Ok((summary, progress))
}
