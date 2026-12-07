//! Playlist handlers: create, import, share, discover, export, match, sync.

use crate::cli::*;
use crate::commands::*;

pub(crate) fn cmd_playlist_create(
    id: String,
    name: String,
    description: String,
    app_ids: Vec<u32>,
) -> Result<(), Box<dyn std::error::Error>> {
    let pf = PlaylistFile {
        vapourfly_schema: VAPOURFLY_PLAYLIST_SCHEMA.into(),
        created_by: "user".into(),
        playlist: vapourfly_core::models::Playlist {
            id,
            name,
            description,
            content: PlaylistContent::Manual { app_ids },
        },
    };

    store_playlist(&pf)?;
    println!("Created playlist: {}", pf.playlist.name);
    println!("  ID: {}", pf.playlist.id);
    Ok(())
}

pub(crate) fn cmd_playlist_create_rules(
    id: String,
    name: String,
    description: String,
    rules_path: PathBuf,
) -> Result<(), Box<dyn std::error::Error>> {
    let pf = build_rule_playlist_from_file(&id, &name, &description, &rules_path)?;
    store_playlist(&pf)?;
    println!("Created rule-based playlist: {}", pf.playlist.name);
    println!("  ID: {}", pf.playlist.id);
    match &pf.playlist.content {
        PlaylistContent::Rules { rules } => println!("  Rules: {}", rules.len()),
        PlaylistContent::Manual { .. } => {}
    }
    Ok(())
}

/// Parse a rules file and build a `PlaylistFile` for a rule-based playlist.
///
/// `rules_path` may point at either a bare JSON rules array (`[...]`) or a
/// full Vapourfly playlist JSON file (rules are extracted from
/// `content.value.rules`). The playlist is built with the given `id`, `name`,
/// and `description`; it is not persisted.
pub(crate) fn build_rule_playlist_from_file(
    id: &str,
    name: &str,
    description: &str,
    rules_path: &Path,
) -> Result<PlaylistFile, Box<dyn std::error::Error>> {
    let contents = std::fs::read_to_string(rules_path)
        .map_err(|_| format!("could not read rules file: {}", rules_path.display()))?;

    let rules = parse_rules_file_contents(&contents)?;
    let pf = PlaylistFile {
        vapourfly_schema: VAPOURFLY_PLAYLIST_SCHEMA.into(),
        created_by: "user".into(),
        playlist: vapourfly_core::models::Playlist {
            id: id.to_string(),
            name: name.to_string(),
            description: description.to_string(),
            content: PlaylistContent::Rules { rules },
        },
    };
    Ok(pf)
}

/// Parse rules from either a bare JSON rules array or a full playlist file.
pub(crate) fn parse_rules_file_contents(
    contents: &str,
) -> Result<Vec<PlaylistRule>, Box<dyn std::error::Error>> {
    // Accept either a bare rules array `[...]` or a full playlist file
    // (which contains `content.value.rules`).
    let rules: Vec<PlaylistRule> = if contents.trim_start().starts_with('[') {
        serde_json::from_str(contents)
            .map_err(|e| format!("rules file is not a valid JSON array of rules: {e}"))?
    } else {
        let pf: PlaylistFile = serde_json::from_str(contents)
            .map_err(|e| format!("rules file is neither a rules array nor a playlist file: {e}"))?;
        match pf.playlist.content {
            PlaylistContent::Rules { rules } => rules,
            PlaylistContent::Manual { .. } => {
                return Err("rules file is a manual playlist, not a rule-based playlist".into());
            }
        }
    };

    if rules.is_empty() {
        return Err("rules file contains no rules".into());
    }
    Ok(rules)
}

pub(crate) fn cmd_playlist_import(
    cli: &Cli,
    path: Option<PathBuf>,
    code: Option<String>,
) -> Result<(), Box<dyn std::error::Error>> {
    let pf = if let Some(code) = code {
        share_code::decode_share_code(&code)?
    } else if let Some(path) = path {
        playlist::import_playlist(&path)?
    } else {
        return Err("must specify a playlist file path or --code".into());
    };

    let stored_path = store_playlist(&pf)?;

    println!("Imported playlist: {}", pf.playlist.name);
    println!("  ID: {}", pf.playlist.id);
    if !pf.playlist.description.is_empty() {
        println!("  Description: {}", pf.playlist.description);
    }
    match &pf.playlist.content {
        PlaylistContent::Manual { app_ids } => {
            println!("  Type: manual ({} apps)", app_ids.len());
        }
        PlaylistContent::Rules { rules } => {
            println!("  Type: rules ({} rules)", rules.len());
        }
    }

    let scan_result = scan_library_hydrated(cli, JunkMode::Default)?;
    let report = match_playlist_with_missing(cli, &pf, &scan_result.games)?;

    println!();
    println!("Match summary:");
    print_match_counts(&report);
    println!();
    println!("Stored to {}", stored_path.display());
    Ok(())
}

pub(crate) fn cmd_playlist_share(_cli: &Cli, id: String) -> Result<(), Box<dyn std::error::Error>> {
    let pf = load_stored_playlist(&id)?;
    let code = share_code::encode_share_code(&pf)?;
    println!("Share code for '{}':", pf.playlist.name);
    println!("{code}");
    Ok(())
}

pub(crate) fn cmd_playlist_discover(
    cli: &Cli,
    seed: Option<u32>,
    count: usize,
    out: Option<PathBuf>,
) -> Result<(), Box<dyn std::error::Error>> {
    discover_with_paths(cli, seed, count, out, &PersonalPaths::default())
}

pub(crate) fn discover_with_paths(
    cli: &Cli,
    seed: Option<u32>,
    count: usize,
    out: Option<PathBuf>,
    paths: &PersonalPaths,
) -> Result<(), Box<dyn std::error::Error>> {
    let scan_result = scan_personal_library(cli, paths)?;
    let PersonalLibraryEvidence {
        preferences,
        profile,
        progress,
        now,
    } = personal_evidence_for_scan(cli, &scan_result, paths)?;
    let options = DiscoverOptions {
        seed_app_id: seed,
        count,
    };
    let picks = discover::rank_discover_personalized(
        &scan_result.games,
        &options,
        &preferences,
        &profile.taste,
        &progress,
        now,
    );
    let pf = discover::playlist_from_discover_picks(&scan_result.games, &options, &picks);

    playlist_store::put(&paths.playlists, &pf)?;
    println!("{}", profile.activity_status);
    for pick in &picks {
        println!(
            "{} [{}]: {}",
            pick.name,
            pick.app_id,
            discover::explanation(pick)
        );
    }
    println!("Generated Discover playlist: {}", pf.playlist.name);
    println!("  ID: {}", pf.playlist.id);
    match &pf.playlist.content {
        PlaylistContent::Manual { app_ids } => println!("  Games: {}", app_ids.len()),
        PlaylistContent::Rules { .. } => {}
    }

    if let Some(out) = out {
        playlist::export_playlist(&pf, &out)?;
        println!("  Exported to {}", out.display());
    }

    Ok(())
}

pub(crate) fn cmd_playlist_export(
    _cli: &Cli,
    id: String,
    out: PathBuf,
) -> Result<(), Box<dyn std::error::Error>> {
    let pf = load_stored_playlist(&id)?;
    playlist::export_playlist(&pf, &out)?;
    println!(
        "Exported playlist '{}' to {}",
        pf.playlist.name,
        out.display()
    );
    Ok(())
}

pub(crate) fn cmd_playlist_match(
    cli: &Cli,
    path: PathBuf,
    format: OutputFormat,
) -> Result<(), Box<dyn std::error::Error>> {
    let pf = playlist::import_playlist(&path)?;
    let scan_result = scan_library_hydrated(cli, JunkMode::Default)?;
    let report = match_playlist_with_missing(cli, &pf, &scan_result.games)?;

    match format {
        OutputFormat::Table => {
            println!("Playlist: {}", pf.playlist.name);
            println!("  ID:       {}", pf.playlist.id);
            println!();
            println!("Match report:");
            print_match_counts(&report);
        }
        OutputFormat::Json => {
            let output = serde_json::json!({
                "schema": VAPOURFLY_PLAYLIST_SCHEMA,
                "playlist_id": pf.playlist.id,
                "playlist_name": pf.playlist.name,
                "report": report,
            });
            println!("{}", serde_json::to_string_pretty(&output)?);
        }
    }
    Ok(())
}

pub(crate) fn cmd_sync_collection(
    cli: &Cli,
    id: String,
    dry_run: bool,
    confirm: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    validate_write_flags(dry_run, confirm)?;

    // Load the stored playlist to get app IDs to sync.
    let pf = load_stored_playlist(&id)?;

    // Rules playlists need a prepared library for resolution; manual
    // playlists don't, so skip the (potentially network-hydrating) scan.
    let library = match &pf.playlist.content {
        PlaylistContent::Manual { .. } => None,
        PlaylistContent::Rules { .. } => Some(scan_library_hydrated(cli, JunkMode::Default)?.games),
    };

    let cloud_path = cli.cloud_storage_path()?;
    let Some(sync) = actions::preview_playlist_sync(&pf, library.as_deref(), &cloud_path)? else {
        println!("No app IDs to sync.");
        return Ok(());
    };
    let plan = sync.plan;

    println!("Sync playlist '{}' to Steam collection", pf.playlist.name);
    println!("  Playlist ID:   {}", pf.playlist.id);
    println!("  Collection ID: {}", sync.collection_id);
    println!("  App IDs:       {}", sync.app_ids.len());
    println!("  Target:        {}", cloud_path.display());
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
