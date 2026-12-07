//! Vapourfly CLI — Steam library manager.
//!
//! Implemented commands: doctor, scan, collections, junk, recommend,
//! playlist, sync, cache, sources, backup, diagnostics.

mod cli;
mod commands;
pub(crate) mod format;

use cli::*;
use commands::admin::*;
use commands::library::*;
use commands::personal::*;
use commands::playlists::*;
use commands::*;

fn main() {
    let cli = Cli::parse();

    let level = if cli.verbose { "debug" } else { "warn" };
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new(level)),
        )
        .init();

    let result = match &cli.command {
        Commands::Doctor => cmd_doctor(&cli),
        Commands::Accounts { action } => match action {
            AccountsAction::List => cmd_accounts_list(&cli),
            AccountsAction::Inventory { format } => {
                inventory_with_paths(&cli, *format, &PersonalPaths::default())
            }
            AccountsAction::Clear { scope, confirm } => {
                clear_personal_with_paths(&cli, *scope, *confirm, &PersonalPaths::default())
            }
            AccountsAction::Profile { format } => cmd_profile(&cli, *format),
            AccountsAction::Preferences { action } => cmd_preferences(&cli, action),
            AccountsAction::Progress {
                app_id,
                story,
                filter,
                format,
            } => cmd_progress(&cli, *app_id, *story, *filter, *format),
            AccountsAction::Achievements {
                app_id,
                refresh,
                format,
            } => cmd_achievements(&cli, *app_id, *refresh, *format),
            AccountsAction::AchievementCoverage {
                app_id,
                limit,
                refresh,
                format,
            } => cmd_achievement_coverage(&cli, *app_id, *limit as usize, *refresh, *format),
            AccountsAction::Activity { action } => match action {
                ActivityAction::Refresh { format } => cmd_account_activity(&cli, true, *format),
                ActivityAction::Status { format } => cmd_account_activity(&cli, false, *format),
            },
        },
        Commands::Scan { format, enrich } => cmd_scan(&cli, *format, *enrich),
        Commands::Collections { action } => match action {
            CollectionsAction::List => cmd_collections_list(&cli),
            CollectionsAction::Export { out } => cmd_collections_export(&cli, out.clone()),
            CollectionsAction::Dynamic {
                template,
                minutes,
                out,
            } => cmd_collections_dynamic(&cli, template.clone(), *minutes, out.clone()),
            CollectionsAction::Mood { mood, count, out } => {
                cmd_collections_mood(&cli, mood.clone(), *count, out.clone())
            }
        },
        Commands::Junk { action } => match action {
            JunkAction::Preview {
                format,
                strict,
                aggressive,
            } => cmd_junk_preview(&cli, *format, *strict, *aggressive),
            JunkAction::Apply {
                collection,
                dry_run,
                confirm,
            } => cmd_junk_apply(&cli, collection.clone(), *dry_run, *confirm),
            JunkAction::Hide { dry_run, confirm } => cmd_junk_hide(&cli, *dry_run, *confirm),
        },
        Commands::Recommend {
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
        } => cmd_recommend(
            &cli,
            RecommendArgs {
                minutes: *minutes,
                finish_short_game: *finish_short_game,
                count: *count,
                deck: *deck,
                installed_only: *installed_only,
                seed: *seed,
                exclude_collections: exclude_collections.clone(),
                to_collection: *to_collection,
                dry_run: *dry_run,
                confirm: *confirm,
                format: *format,
            },
        ),
        Commands::Playlist { action } => match action {
            PlaylistAction::Create {
                id,
                name,
                description,
                app_ids,
            } => cmd_playlist_create(
                id.clone(),
                name.clone(),
                description.clone(),
                app_ids.clone(),
            ),
            PlaylistAction::CreateRules {
                id,
                name,
                description,
                rules,
            } => cmd_playlist_create_rules(
                id.clone(),
                name.clone(),
                description.clone(),
                rules.clone(),
            ),
            PlaylistAction::Import { path, code } => {
                cmd_playlist_import(&cli, path.clone(), code.clone())
            }
            PlaylistAction::Export { id, out } => {
                cmd_playlist_export(&cli, id.clone(), out.clone())
            }
            PlaylistAction::Share { id } => cmd_playlist_share(&cli, id.clone()),
            PlaylistAction::Discover { seed, count, out } => {
                cmd_playlist_discover(&cli, *seed, *count, out.clone())
            }
            PlaylistAction::Match { path, format } => {
                cmd_playlist_match(&cli, path.clone(), *format)
            }
        },
        Commands::Sync { action } => match action {
            SyncAction::Collection {
                id,
                dry_run,
                confirm,
            } => cmd_sync_collection(&cli, id.clone(), *dry_run, *confirm),
        },
        Commands::Cache { action } => match action {
            CacheAction::Refresh { source } => cmd_cache_refresh(&cli, source.clone()),
        },
        Commands::Sources { action } => match action {
            SourcesAction::Status { format } => cmd_sources_status(&cli, *format),
        },
        Commands::Backup { action } => match action {
            BackupAction::List { format } => cmd_backup_list(&cli, *format),
            BackupAction::Restore {
                file,
                dry_run,
                confirm,
            } => cmd_backup_restore(&cli, file.clone(), *dry_run, *confirm),
        },
        Commands::Diagnostics { action } => match action {
            DiagnosticsAction::Export { out } => cmd_diagnostics_export(&cli, out.clone()),
        },
        Commands::Settings { action } => match action {
            SettingsAction::Show { format } => cmd_settings_show(&cli, *format),
            SettingsAction::Set { key, value } => cmd_settings_set(key.clone(), value.clone()),
            SettingsAction::Unset { key } => cmd_settings_unset(key.clone()),
        },
    };

    if let Err(e) = result {
        eprintln!("Error: {e}");
        process::exit(1);
    }
}

#[cfg(test)]
mod tests;
