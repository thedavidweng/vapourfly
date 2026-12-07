//! Command handler submodules and shared helpers.

pub(crate) mod admin;
pub(crate) mod library;
pub(crate) mod personal;
pub(crate) mod playlists;

use crate::cli::*;

pub(crate) use personal::{
    PersonalLibraryEvidence, PersonalPaths, PersonalSelectionError, activity_status,
};

/// Resolve config and account selection for personal-data handlers, mapping
/// failures to fixed diagnostics that never carry private names or paths.
pub(crate) fn personal_context(cli: &Cli) -> Result<CliContext, PersonalSelectionError> {
    let config = cli
        .resolved_config()
        .map_err(|_| PersonalSelectionError::Discovery)?;
    let accounts =
        steam::detect_accounts(&config.steam_dir).map_err(|_| PersonalSelectionError::Discovery)?;
    let account = steam::select_account(&accounts, config.account.as_deref())
        .map_err(|_| PersonalSelectionError::Selection)?
        .clone();
    Ok(CliContext { config, account })
}

pub(crate) fn personal_evidence_for_scan(
    cli: &Cli,
    scan: &ScanResult,
    paths: &PersonalPaths,
) -> Result<PersonalLibraryEvidence, Box<dyn std::error::Error>> {
    // Account parser/selection errors can contain private names, paths or VDF
    // input. Derived output preserves failure, never those diagnostic payloads.
    // Borrow one selection for validation and cache keys; do not return or clone
    // the complete account metadata through the derived-evidence boundary.
    let ctx = personal_context(cli)?;
    let selected = &ctx.account;
    if scan.account != selected.account_name {
        return Err("Scan does not match the selected account".into());
    }
    let preferences = vapourfly_core::preferences::load(&paths.preferences, &selected.steam_id64)?;
    let cache = vapourfly_api::cache::DiskCache::new(&paths.cache);
    let activity = vapourfly_api::activity::load(&cache, &selected.steam_id64)?;
    let progress = vapourfly_api::achievements::library_progress(
        &cache,
        &paths.story,
        &selected.steam_id64,
        &scan.games,
    )?;
    let now = chrono::Utc::now().timestamp();
    let profile = vapourfly_api::profile::derive(
        &selected.steam_id64,
        &scan.games,
        &preferences,
        activity.as_ref(),
        &progress,
        now,
    )?;
    Ok(PersonalLibraryEvidence {
        preferences,
        progress,
        profile,
        now,
    })
}

pub(crate) fn scan_library_hydrated(
    cli: &Cli,
    junk_mode: JunkMode,
) -> Result<ScanResult, Box<dyn std::error::Error>> {
    let resolved = cli.resolved_config()?;
    let result = vapourfly_api::workflow::prepare(&vapourfly_api::workflow::WorkflowOptions {
        steam_dir: resolved.steam_dir,
        account: resolved.account,
        fixtures: cli.fixtures.clone(),
        junk_mode,
        offline: cli.offline,
        cache_root: None,
    })?;
    Ok(result)
}

/// Run a playlist match with Steam Store details for missing entries,
/// so `completion_price` reflects the corrected semantics (missing
/// non-free entries only).
///
/// The two-pass match itself lives in [`vapourfly_api::workflow::match_playlist_full`];
/// this wrapper only sources the pricing locale from CLI config.
pub(crate) fn match_playlist_with_missing(
    cli: &Cli,
    pf: &PlaylistFile,
    games: &[vapourfly_core::models::Game],
) -> Result<vapourfly_core::models::PlaylistMatchReport, Box<dyn std::error::Error>> {
    let cache = vapourfly_api::cache::DiskCache::new(vapourfly_core::config::default_cache_dir());
    // Build config from the same CLI context that produced the scan — do NOT
    // use Default::default() which would re-run Steam detection and fail in
    // fixture-only or custom --steam-dir environments. If Steam dir
    // resolution fails (fixture-only without real Steam), fall back to the
    // default locale — completion price is best-effort, not critical.
    let (cc, lang) = match cli.resolve_steam_dir() {
        Ok(steam_dir) => {
            let overrides = vapourfly_core::config::CliOverrides {
                steam_dir: Some(steam_dir),
                account: cli.account.clone(),
            };
            let cfg = vapourfly_core::config::VapourflyConfig::from_cli_and_env(overrides)?;
            (cfg.cc, cfg.lang)
        }
        Err(_) => ("US".into(), "english".into()),
    };
    let report =
        vapourfly_api::workflow::match_playlist_full(pf, games, &cache, cli.offline, &cc, &lang)?;
    Ok(report)
}

pub(crate) fn scan_personal_library(
    cli: &Cli,
    paths: &PersonalPaths,
) -> Result<ScanResult, Box<dyn std::error::Error>> {
    // Validate with fixed diagnostics, without passing private account metadata
    // through the scan result. The workflow resolves the same configured choice.
    let ctx = personal_context(cli)?;
    let resolved = ctx.config;
    Ok(vapourfly_api::workflow::prepare(
        &vapourfly_api::workflow::WorkflowOptions {
            steam_dir: resolved.steam_dir,
            account: resolved.account,
            fixtures: cli.fixtures.clone(),
            junk_mode: JunkMode::Default,
            offline: cli.offline,
            cache_root: Some(paths.cache.clone()),
        },
    )?)
}

/// Return the directory where imported playlists are stored.
pub(crate) fn playlist_store_dir() -> PathBuf {
    vapourfly_core::config::default_playlists_dir()
}

/// Persist a playlist to the local playlist store; returns the written path.
pub(crate) fn store_playlist(pf: &PlaylistFile) -> Result<PathBuf, Box<dyn std::error::Error>> {
    Ok(playlist_store::put(&playlist_store_dir(), pf)?)
}

/// Load a stored playlist by ID from the local playlist store.
pub(crate) fn load_stored_playlist(id: &str) -> Result<PlaylistFile, Box<dyn std::error::Error>> {
    match playlist_store::get(&playlist_store_dir(), id) {
        Ok(pf) => Ok(pf),
        Err(_) => Err(format!(
            "playlist '{id}' not found. Import it first with: vapourfly playlist import <file>"
        )
        .into()),
    }
}

/// Backup retention from config when available, else write default.
pub(crate) fn backup_retention() -> u32 {
    vapourfly_core::config::VapourflyConfig::from_cli_and_env(Default::default())
        .map(|c| c.backup_retention_count)
        .unwrap_or(vapourfly_core::write::DEFAULT_BACKUP_RETENTION)
}

/// Validate that exactly one of `--dry-run` / `--confirm` is set.
pub(crate) fn validate_write_flags(
    dry_run: bool,
    confirm: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    if !dry_run && !confirm {
        return Err("must specify either --dry-run or --confirm".into());
    }
    if dry_run && confirm {
        return Err("cannot specify both --dry-run and --confirm".into());
    }
    Ok(())
}

/// Shared epilogue for write commands: report a dry run, or commit the plan
/// (with backup retention) and report the backup path.
pub(crate) fn finish_plan(
    plan: &vapourfly_core::write::PreviewedPlan,
    cli: &Cli,
    dry_run: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    if dry_run {
        println!();
        println!("Dry run complete. No changes made.");
    } else {
        let backup =
            write::commit_with_retention(plan, cli.allow_steam_running, backup_retention())?;
        println!();
        println!("Write complete.");
        println!("  Backup: {}", backup.display());
    }
    Ok(())
}

/// Print the shared owned/missing/played/... counts of a Playlist match
/// report, including the completion-price line.
pub(crate) fn print_match_counts(report: &vapourfly_core::models::PlaylistMatchReport) {
    println!("  Owned:    {}", report.owned.len());
    println!("  Missing:  {}", report.missing.len());
    println!("  Played:   {}", report.played.len());
    println!("  Unplayed: {}", report.unplayed.len());
    println!("  Hidden:   {}", report.hidden.len());
    println!("  Junk:     {}", report.junk.len());
    match &report.completion_price {
        Some(price) => println!("  Completion price: {}", price.format()),
        None => println!(
            "  Completion price: (unavailable — missing entries may be free, unpriced, or not cached)"
        ),
    }
}
