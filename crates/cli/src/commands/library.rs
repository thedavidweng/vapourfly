//! Library handlers: scan, collections, junk cleanup, recommendations.

use crate::cli::*;
use crate::commands::*;
use crate::format;

pub(crate) fn cmd_scan(
    cli: &Cli,
    format: OutputFormat,
    enrich: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let steam_dir = cli.resolve_steam_dir()?;

    let opts = steam::ScanOptions {
        steam_dir,
        account: cli.account.clone(),
        fixtures: cli.fixtures.clone(),
    };

    let mut result = steam::scan_library(&opts)?;

    if enrich {
        let cache =
            vapourfly_api::cache::DiskCache::new(vapourfly_core::config::default_cache_dir());
        let options = vapourfly_api::enrichment::EnrichmentOptions {
            sources: vapourfly_api::enrichment::ALL_SOURCES
                .iter()
                .map(|s| (*s).to_string())
                .collect(),
            offline: cli.offline,
            force: false,
        };
        let summary = vapourfly_api::enrichment::enrich_games(&mut result.games, &cache, &options);
        // Apply cached entries (including stale ones) onto the games, exactly
        // as workflow::prepare does, so `scan --enrich --offline` surfaces
        // stale cache data instead of dropping it (ADR-0002 degradation).
        vapourfly_api::enrichment::hydrate_from_cache(&mut result.games, &cache);
        tracing::info!(
            processed = summary.games_processed,
            cache_hits = summary.cache_hits,
            network = summary.network_fetches,
            errors = summary.errors.len(),
            "enrichment complete"
        );
    }

    match format {
        OutputFormat::Table => {
            println!(
                "{:<10} {:<40} {:<10} {:<12} {:<12}",
                "AppID", "Name", "Installed", "Playtime", "Collections"
            );
            println!("{}", "-".repeat(86));
            for game in &result.games {
                let installed = if game.installed { "yes" } else { "no" };
                let playtime = game.playtime_minutes.unwrap_or(0);
                let coll_count = game.steam_collections.len();
                println!(
                    "{:<10} {:<40} {:<10} {:<12} {:<12}",
                    game.app_id,
                    format::truncate(&game.name, 38),
                    installed,
                    playtime,
                    coll_count
                );
            }
            println!();
            println!("{} games found", result.games.len());
            if !result.warnings.is_empty() {
                println!("Warnings:");
                for w in &result.warnings {
                    println!("  [{}] {}", w.code, w.message);
                }
            }
        }
        OutputFormat::Json => {
            let mut sorted: Vec<&_> = result.games.iter().collect();
            sorted.sort_by_key(|g| g.app_id);

            let games_json: Vec<serde_json::Value> = sorted
                .iter()
                .map(|g| {
                    let mut entry = serde_json::json!({
                        "app_id": g.app_id,
                        "name": g.name,
                        "installed": g.installed,
                        "playtime_minutes": g.playtime_minutes,
                        "playtime_2wks_minutes": g.playtime_2wks_minutes,
                        "collections": g.steam_collections,
                        "is_hidden": g.is_hidden,
                    });
                    if let Some(protondb) = &g.protondb {
                        entry["protondb"] = serde_json::to_value(protondb).unwrap_or_default();
                    }
                    if let Some(pcgw) = &g.pcgw {
                        entry["pcgw"] = serde_json::to_value(pcgw).unwrap_or_default();
                    }
                    if let Some(hltb) = &g.hltb {
                        entry["hltb"] = serde_json::to_value(hltb).unwrap_or_default();
                    }
                    if let Some(rawg) = &g.rawg {
                        entry["rawg"] = serde_json::to_value(rawg).unwrap_or_default();
                    }
                    if let Some(igdb) = &g.igdb {
                        entry["igdb"] = serde_json::to_value(igdb).unwrap_or_default();
                    }
                    entry
                })
                .collect();

            let output = serde_json::json!({
                "schema": VAPOURFLY_SCAN_SCHEMA,
                "steam_dir": result.steam_dir,
                "account": result.account,
                "games": games_json,
                "warnings": result.warnings,
            });
            println!("{}", serde_json::to_string_pretty(&output)?);
        }
    }
    Ok(())
}

pub(crate) fn cmd_collections_list(cli: &Cli) -> Result<(), Box<dyn std::error::Error>> {
    let cloud_path = cli.cloud_storage_path()?;

    if !cloud_path.exists() {
        println!("No cloud storage file found.");
        return Ok(());
    }

    let cloud = steam::read_cloud_storage(&cloud_path)?;
    let collections = steam::read_user_collections(&cloud)?;

    let hidden_count = collections
        .iter()
        .find(|c| c.is_hidden_collection)
        .map_or(0, |c| c.app_ids.len());

    println!("{:<30} {:<10} {:<10}", "Name", "ID", "Apps");
    println!("{}", "-".repeat(55));
    for col in &collections {
        if col.is_hidden_collection {
            continue;
        }
        println!("{:<30} {:<10} {:<10}", col.name, col.id, col.app_ids.len());
    }
    println!();
    println!("Hidden: {hidden_count} apps");
    Ok(())
}

pub(crate) fn cmd_collections_dynamic(
    cli: &Cli,
    template: String,
    minutes: u32,
    out: Option<PathBuf>,
) -> Result<(), Box<dyn std::error::Error>> {
    let template = DynamicTemplate::parse(&template).ok_or_else(|| {
        format!("unknown dynamic template '{template}'. Expected one of: deck-session, finish-it")
    })?;

    let scan_result = scan_library_hydrated(cli, JunkMode::Default)?;
    let pf = dynamic::compile_dynamic_template(
        template,
        &scan_result.games,
        &DynamicTemplateOptions {
            session_minutes: minutes,
            count: 25,
        },
    );

    store_playlist(&pf)?;
    println!("Compiled dynamic template: {}", template.label());
    println!("  Playlist ID: {}", pf.playlist.id);
    println!("  Name:        {}", pf.playlist.name);
    match &pf.playlist.content {
        PlaylistContent::Manual { app_ids } => println!("  Games:       {}", app_ids.len()),
        PlaylistContent::Rules { rules } => println!("  Rules:       {}", rules.len()),
    }

    if let Some(out) = out {
        playlist::export_playlist(&pf, &out)?;
        println!("  Exported to {}", out.display());
    }

    Ok(())
}

pub(crate) fn cmd_collections_mood(
    cli: &Cli,
    mood: Option<String>,
    count: usize,
    out: Option<PathBuf>,
) -> Result<(), Box<dyn std::error::Error>> {
    // No mood name: list available moods.
    let Some(mood_name) = mood else {
        println!("Editorial Moods:");
        for m in EditorialMood::all() {
            println!("  {:<22} {}", m.id(), m.name());
            println!("  {:<22} {}", "", m.description());
        }
        println!();
        println!("Compile one with: vapourfly collections mood <id>");
        return Ok(());
    };

    let mood = EditorialMood::parse(&mood_name).ok_or_else(|| {
        format!(
            "unknown editorial mood '{mood_name}'. Expected one of: {}",
            EditorialMood::all()
                .iter()
                .map(|m| m.id())
                .collect::<Vec<_>>()
                .join(", ")
        )
    })?;

    let scan_result = scan_library_hydrated(cli, JunkMode::Default)?;
    let pf = mood::compile_editorial_mood(mood, &scan_result.games, count);

    store_playlist(&pf)?;
    println!("Compiled editorial mood: {}", mood.name());
    println!("  Playlist ID: {}", pf.playlist.id);
    println!("  Name:        {}", pf.playlist.name);
    println!("  Description: {}", pf.playlist.description);
    match &pf.playlist.content {
        PlaylistContent::Manual { app_ids } => println!("  Games:       {}", app_ids.len()),
        PlaylistContent::Rules { rules } => println!("  Rules:       {}", rules.len()),
    }

    if let Some(out) = out {
        playlist::export_playlist(&pf, &out)?;
        println!("  Exported to {}", out.display());
    }

    Ok(())
}

pub(crate) fn cmd_collections_export(
    cli: &Cli,
    out: PathBuf,
) -> Result<(), Box<dyn std::error::Error>> {
    let cloud_path = cli.cloud_storage_path()?;
    let cloud = steam::read_cloud_storage(&cloud_path)?;
    let collections = steam::read_user_collections(&cloud)?;

    let json = serde_json::to_string_pretty(&collections)?;
    std::fs::write(&out, json)?;
    println!(
        "Exported {} collections to {}",
        collections.len(),
        out.display()
    );
    Ok(())
}

pub(crate) fn cmd_junk_preview(
    cli: &Cli,
    format: OutputFormat,
    strict: bool,
    aggressive: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    if strict && aggressive {
        return Err("cannot specify both --strict and --aggressive".into());
    }

    let mode = if strict {
        JunkMode::Strict
    } else if aggressive {
        JunkMode::Aggressive
    } else {
        JunkMode::Default
    };

    let scan_result = scan_library_hydrated(cli, mode.clone())?;

    // Print scan warnings to stderr
    for w in &scan_result.warnings {
        eprintln!("warning: [{}] {}", w.code, w.message);
    }

    let rules = JunkRules::default();
    // Same overrides as workflow::prepare — never wipe with empty defaults.
    let overrides = load_default_manual_overrides();
    let decisions = evaluate_junk(&scan_result.games, &rules, &mode, &overrides);

    match format {
        OutputFormat::Table => {
            println!(
                "{:<10} {:<32} {:>10} {:>10}  Classification",
                "AppID", "Name", "Playtime", "Confidence"
            );
            println!("{}", "-".repeat(86));

            for (game, decision) in scan_result.games.iter().zip(decisions.iter()) {
                let playtime = game
                    .playtime_minutes
                    .map_or_else(|| "N/A".into(), |m| format!("{m} min"));

                let confidence = format!("{}%", (decision.confidence * 100.0) as u32);

                let classification = if decision.is_junk {
                    let reasons: Vec<String> = decision
                        .matched
                        .iter()
                        .map(format::format_junk_signal)
                        .collect();
                    format!("junk \u{2014} {}", reasons.join(", "))
                } else {
                    "ok".into()
                };

                println!(
                    "{:<10} {:<32} {:>10} {:>10}  {}",
                    game.app_id,
                    format::truncate(&game.name, 30),
                    playtime,
                    confidence,
                    classification
                );
            }

            let junk_count = decisions.iter().filter(|d| d.is_junk).count();
            println!();
            println!(
                "{} games scanned, {} junk candidates (mode: {})",
                decisions.len(),
                junk_count,
                format::format_junk_mode(&mode)
            );
        }
        OutputFormat::Json => {
            let result = JunkPreviewResult {
                schema: VAPOURFLY_JUNK_PREVIEW_SCHEMA.to_string(),
                decisions,
                rules,
                mode,
            };
            println!("{}", serde_json::to_string_pretty(&result)?);
        }
    }

    Ok(())
}

pub(crate) fn cmd_junk_apply(
    cli: &Cli,
    collection: String,
    dry_run: bool,
    confirm: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    validate_write_flags(dry_run, confirm)?;

    let cloud_path = cli.cloud_storage_path()?;
    let scan_result = scan_library_hydrated(cli, JunkMode::Default)?;

    let junk_app_ids = disposition::junk_app_ids_from_games(&scan_result.games);
    if junk_app_ids.is_empty() {
        println!("No junk candidates found.");
        return Ok(());
    }

    let plan = actions::preview_junk_apply(&collection, junk_app_ids.clone(), &cloud_path)?;

    println!("Junk Apply");
    println!("==========");
    println!("Collection: {collection}");
    println!("Junk games: {}", junk_app_ids.len());
    println!();

    println!("Diff:");
    for change in &plan.diff.collections_changed {
        println!("  Collection '{}': {}", change.id, change.action);
    }
    if !plan.diff.app_ids_added.is_empty() {
        println!("  App IDs to add: {}", plan.diff.app_ids_added.len());
    }
    if !plan.diff.app_ids_removed.is_empty() {
        println!("  App IDs to remove: {}", plan.diff.app_ids_removed.len());
    }
    println!("  Unchanged entries: {}", plan.diff.unchanged_count);

    finish_plan(&plan, cli, dry_run)
}

pub(crate) fn cmd_junk_hide(
    cli: &Cli,
    dry_run: bool,
    confirm: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    validate_write_flags(dry_run, confirm)?;

    let cloud_path = cli.cloud_storage_path()?;
    let scan_result = scan_library_hydrated(cli, JunkMode::Default)?;

    let junk_app_ids = disposition::junk_app_ids_from_games(&scan_result.games);
    if junk_app_ids.is_empty() {
        println!("No junk candidates found.");
        return Ok(());
    }

    let plan = actions::preview_junk_hide(junk_app_ids.clone(), &cloud_path)?;

    println!("Junk Hide");
    println!("=========");
    println!("Junk games: {}", junk_app_ids.len());
    println!();

    println!("Diff:");
    if !plan.diff.hidden_app_ids_added.is_empty() {
        println!(
            "  Hidden app IDs to add: {}",
            plan.diff.hidden_app_ids_added.len()
        );
    }
    println!("  Unchanged entries: {}", plan.diff.unchanged_count);

    finish_plan(&plan, cli, dry_run)
}

pub(crate) fn cmd_recommend(
    cli: &Cli,
    args: RecommendArgs,
) -> Result<(), Box<dyn std::error::Error>> {
    recommend_with_paths(cli, args, &PersonalPaths::default())
}

pub(crate) fn recommend_with_paths(
    cli: &Cli,
    args: RecommendArgs,
    paths: &PersonalPaths,
) -> Result<(), Box<dyn std::error::Error>> {
    let RecommendArgs {
        minutes,
        finish_short_game,
        count,
        deck,
        installed_only,
        seed,
        exclude_collections,
        to_collection,
        dry_run,
        confirm,
        format,
    } = args;

    if to_collection {
        validate_write_flags(dry_run, confirm)?;
    }

    let scan_result = scan_personal_library(cli, paths)?;

    let request = RecommendRequest {
        available_minutes: minutes,
        intent: if finish_short_game {
            vapourfly_core::models::RecommendIntent::FinishShortGame
        } else {
            vapourfly_core::models::RecommendIntent::Session
        },
        count,
        deck_mode: deck,
        include_installed_only: installed_only,
        seed,
        exclude_collections,
    };

    let PersonalLibraryEvidence {
        preferences,
        profile,
        progress,
        now,
    } = personal_evidence_for_scan(cli, &scan_result, paths)?;
    let recommendations = recommend::recommend_personalized(
        &scan_result.games,
        &request,
        &preferences,
        &profile.taste,
        &progress,
        now,
    );

    if to_collection {
        let app_ids: Vec<u32> = recommendations.iter().map(|r| r.app_id).collect();
        if app_ids.is_empty() {
            println!("No recommendations to write.");
            return Ok(());
        }

        let cloud_path = cli.cloud_storage_path()?;
        let plan = actions::preview_recommend_collection(app_ids.clone(), &cloud_path)?;

        println!("Temporary recommendation collection");
        println!("===============================");
        println!("Collection ID: {}", disposition::RECOMMEND_COLLECTION_ID);
        println!("Games:         {}", app_ids.len());
        println!();
        println!("Diff:");
        for change in &plan.diff.collections_changed {
            println!("  Collection '{}': {}", change.id, change.action);
        }
        if !plan.diff.app_ids_added.is_empty() {
            println!("  App IDs to add: {}", plan.diff.app_ids_added.len());
        }
        println!("  Unchanged entries: {}", plan.diff.unchanged_count);

        return finish_plan(&plan, cli, dry_run);
    }

    match format {
        OutputFormat::Table => {
            println!("{}", recommend::intent_guidance(&request));
            println!("{:<10} {:<40} {:>8}  Reasons", "AppID", "Name", "Score");
            println!("{}", "-".repeat(86));
            for rec in &recommendations {
                println!(
                    "{:<10} {:<40} {:>8.2}  {}",
                    rec.app_id,
                    format::truncate(&rec.name, 38),
                    rec.score,
                    recommend::explanation(rec)
                );
            }
            println!();
            println!(
                "{} recommendations ({} games scanned)",
                recommendations.len(),
                scan_result.games.len()
            );
        }
        OutputFormat::Json => {
            let result = serde_json::json!({
                "schema": VAPOURFLY_RECOMMENDATIONS_SCHEMA,
                "request": {
                    "available_minutes": minutes,
                    "intent": request.intent,
                    "guidance": recommend::intent_guidance(&request),
                    "count": count,
                    "deck_mode": deck,
                    "installed_only": installed_only,
                    "seed": seed,
                },
                "recommendations": recommendations,
            });
            println!("{}", serde_json::to_string_pretty(&result)?);
        }
    }
    Ok(())
}
