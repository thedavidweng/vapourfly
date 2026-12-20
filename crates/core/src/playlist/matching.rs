use std::collections::{HashMap, HashSet};

use crate::error::Result;
use crate::models::{
    CompletionPrice, Game, Money, PlaylistContent, PlaylistFile, PlaylistMatchReport,
    PriceCoverage, SteamStoreDetails,
};

use super::rules::{compile_rules, evaluate_compiled};

/// Evaluate a playlist against a full game library and produce a match report.
///
/// `completion_price` sums Steam Store final prices for missing, non-free
/// manual entries with available price data; `None` when none exist or the
/// playlist is rule-based. `price_coverage` counts price availability across
/// missing entries; `None` when there are no missing entries at all.
pub fn match_playlist(
    playlist: &PlaylistFile,
    games: &[Game],
    missing_store_details: &HashMap<u32, SteamStoreDetails>,
) -> Result<PlaylistMatchReport> {
    let mut owned: Vec<u32> = Vec::new();
    let mut missing: Vec<u32> = Vec::new();
    let mut played: Vec<u32> = Vec::new();
    let mut unplayed: Vec<u32> = Vec::new();
    let mut hidden: Vec<u32> = Vec::new();
    let mut junk: Vec<u32> = Vec::new();

    let mut classify_owned = |game: &Game| {
        owned.push(game.app_id);
        if crate::eligibility::is_unplayed(game) {
            unplayed.push(game.app_id);
        } else {
            played.push(game.app_id);
        }
        if game.is_hidden {
            hidden.push(game.app_id);
        }
        if game.is_junk {
            junk.push(game.app_id);
        }
    };

    match &playlist.playlist.content {
        PlaylistContent::Manual { app_ids } => {
            let by_id: HashMap<u32, &Game> = games.iter().map(|g| (g.app_id, g)).collect();
            let id_set: HashSet<u32> = app_ids.iter().copied().collect();
            for &id in &id_set {
                match by_id.get(&id) {
                    Some(game) => classify_owned(game),
                    None => missing.push(id),
                }
            }
        }
        PlaylistContent::Rules { rules } => {
            let compiled = compile_rules(rules);
            for game in games {
                if evaluate_compiled(&compiled, game) {
                    classify_owned(game);
                }
            }
        }
    }

    owned.sort_unstable();
    missing.sort_unstable();
    played.sort_unstable();
    unplayed.sort_unstable();
    hidden.sort_unstable();
    junk.sort_unstable();

    // Mixed currencies are never summed into one total.
    let (completion_price, price_coverage) = {
        let is_manual = matches!(playlist.playlist.content, PlaylistContent::Manual { .. });

        if !is_manual || missing.is_empty() {
            (None, None)
        } else {
            let mut confirmed_free: usize = 0;
            let mut confirmed_non_free_priced: usize = 0;
            let mut confirmed_non_free_unpriced: usize = 0;
            let mut unknown: usize = 0;
            let mut totals: HashMap<String, u64> = HashMap::new();

            for &id in &missing {
                let Some(store) = missing_store_details.get(&id) else {
                    unknown += 1;
                    continue;
                };

                if store.is_free {
                    confirmed_free += 1;
                    continue;
                }

                if let Some(price) = &store.price_overview {
                    confirmed_non_free_priced += 1;
                    *totals.entry(price.currency.clone()).or_default() +=
                        u64::from(price.final_price_cents);
                } else {
                    confirmed_non_free_unpriced += 1;
                }
            }

            let total_confirmed_non_free = confirmed_non_free_priced + confirmed_non_free_unpriced;

            let price_coverage =
                if total_confirmed_non_free > 0 || confirmed_free > 0 || unknown > 0 {
                    Some(PriceCoverage {
                        confirmed_free,
                        confirmed_non_free_priced,
                        confirmed_non_free_unpriced,
                        unknown,
                    })
                } else {
                    None
                };

            let completion_price = if totals.is_empty() {
                None
            } else if totals.len() == 1 {
                let (currency, amount) = totals.into_iter().next().unwrap();
                Some(CompletionPrice::Single(Money {
                    amount_cents: amount,
                    currency,
                }))
            } else {
                let grouped: Vec<Money> = totals
                    .into_iter()
                    .map(|(currency, amount_cents)| Money {
                        amount_cents,
                        currency,
                    })
                    .collect();
                Some(CompletionPrice::Mixed(grouped))
            };

            (completion_price, price_coverage)
        }
    };

    Ok(PlaylistMatchReport {
        owned,
        missing,
        played,
        unplayed,
        hidden,
        junk,
        completion_price,
        price_coverage,
    })
}
