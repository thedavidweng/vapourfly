use std::collections::{HashMap, HashSet};

use vapourfly_core::models::{
    Game, HltbData, IgdbData, PcgwData, ProtonDbData, RawgData, SteamStoreDetails,
};

use super::{
    HydrationSummary, SOURCE_HLTB, SOURCE_IGDB, SOURCE_PCGW, SOURCE_PROTONDB, SOURCE_RAWG,
    SOURCE_STEAM_STORE, app_key, appid_key, backfill_names_from_store, name_key,
};
use crate::cache::DiskCache;

/// Apply one cached field onto a game, tracking hydration stats.
fn hydrate_field<T: serde::de::DeserializeOwned>(
    cache: &DiskCache,
    index: &HashMap<&str, HashSet<String>>,
    source: &'static str,
    key: &str,
    slot: &mut Option<T>,
    summary: &mut HydrationSummary,
) {
    if !index
        .get(source)
        .is_some_and(|files| files.contains(&DiskCache::filename_for_key(key).to_lowercase()))
    {
        return;
    }
    if let Ok(Some(record)) = cache.get::<T>(source, key) {
        *slot = Some(record.data);
        summary.fields_hydrated += 1;
        if record.stale {
            summary.stale_fields_used += 1;
        }
    }
}

fn hydrate_game_chunk(
    games: &mut [Game],
    cache: &DiskCache,
    index: &HashMap<&str, HashSet<String>>,
) -> HydrationSummary {
    let mut summary = HydrationSummary {
        games_processed: games.len(),
        ..Default::default()
    };

    for game in games.iter_mut() {
        let app = app_key(game);
        let appid = appid_key(game);

        // AppID-keyed fields first: Steam Store details backfill placeholder
        // names, so the name-keyed lookups below use the real title.
        hydrate_field::<ProtonDbData>(
            cache,
            index,
            SOURCE_PROTONDB,
            &app,
            &mut game.protondb,
            &mut summary,
        );
        hydrate_field::<PcgwData>(
            cache,
            index,
            SOURCE_PCGW,
            &app,
            &mut game.pcgw,
            &mut summary,
        );
        hydrate_field::<IgdbData>(
            cache,
            index,
            SOURCE_IGDB,
            &appid,
            &mut game.igdb,
            &mut summary,
        );
        hydrate_field::<SteamStoreDetails>(
            cache,
            index,
            SOURCE_STEAM_STORE,
            &app,
            &mut game.steam_store,
            &mut summary,
        );
        backfill_names_from_store(std::slice::from_mut(game));

        let name = name_key(game);
        // HLTB is legacy cache data only: it is readable for compatibility,
        // but has no live enrichment path or refresh action.
        hydrate_field::<HltbData>(
            cache,
            index,
            SOURCE_HLTB,
            &name,
            &mut game.hltb,
            &mut summary,
        );
        hydrate_field::<RawgData>(
            cache,
            index,
            SOURCE_RAWG,
            &name,
            &mut game.rawg,
            &mut summary,
        );
    }

    summary
}

/// Load cached external metadata onto game records without network calls.
///
/// Fresh and stale cache entries are both applied. Missing cache entries are
/// left unset so callers can still degrade gracefully. Keys come from the
/// same per-source derivation the enrichment writer uses.
pub fn hydrate_from_cache(games: &mut [Game], cache: &DiskCache) -> HydrationSummary {
    let mut summary = HydrationSummary {
        games_processed: games.len(),
        ..Default::default()
    };
    if games.is_empty() {
        return summary;
    }

    let index: HashMap<&str, HashSet<String>> = [
        SOURCE_PROTONDB,
        SOURCE_PCGW,
        SOURCE_IGDB,
        SOURCE_STEAM_STORE,
        SOURCE_HLTB,
        SOURCE_RAWG,
    ]
    .into_iter()
    .map(|source| (source, cache.filenames_for_source(source)))
    .collect();

    let worker_count = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .min(games.len());
    let chunk_size = games.len().div_ceil(worker_count);
    let summaries = std::thread::scope(|scope| {
        games
            .chunks_mut(chunk_size)
            .map(|chunk| scope.spawn(|| hydrate_game_chunk(chunk, cache, &index)))
            .collect::<Vec<_>>()
            .into_iter()
            .map(|handle| handle.join().expect("cache hydration worker panicked"))
            .collect::<Vec<_>>()
    });

    for chunk_summary in summaries {
        summary.fields_hydrated += chunk_summary.fields_hydrated;
        summary.stale_fields_used += chunk_summary.stale_fields_used;
    }

    summary
}
