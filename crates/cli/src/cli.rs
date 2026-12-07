//! CLI definition: argument parsing, command enums, and shared resolution context.

use crate::commands::personal::PersonalClearScope;

pub(crate) use std::path::{Path, PathBuf};

pub(crate) use std::process;

pub(crate) use clap::{Parser, Subcommand};

/// Semver from Cargo.toml.
pub(crate) const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Short git commit hash, set by build.rs.
pub(crate) const GIT_HASH: &str = env!("VF_GIT_HASH");

/// Build date (UTC), set by build.rs.
pub(crate) const BUILD_DATE: &str = env!("VF_BUILD_DATE");

/// Full version string with git and build metadata.
pub(crate) fn long_version() -> &'static str {
    static INIT: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    INIT.get_or_init(|| format!("{VERSION} ({GIT_HASH}, {BUILD_DATE})"))
        .as_str()
}

pub(crate) use vapourfly_core::actions;

pub(crate) use vapourfly_core::config::{self, ConfigField, VapourflyConfig};

pub(crate) use vapourfly_core::discover::{self, DiscoverOptions};

pub(crate) use vapourfly_core::disposition;

pub(crate) use vapourfly_core::dynamic::{self, DynamicTemplate, DynamicTemplateOptions};

pub(crate) use vapourfly_core::junk::{
    JunkPreviewResult, evaluate_junk, load_default_manual_overrides,
};

pub(crate) use vapourfly_core::models::{
    JunkMode, JunkRules, PlaylistContent, PlaylistFile, PlaylistRule, RecommendRequest, ScanResult,
    VAPOURFLY_JUNK_PREVIEW_SCHEMA, VAPOURFLY_PLAYLIST_SCHEMA, VAPOURFLY_RECOMMENDATIONS_SCHEMA,
    VAPOURFLY_SCAN_SCHEMA,
};

pub(crate) use vapourfly_core::mood::{self, EditorialMood};

pub(crate) use vapourfly_core::playlist;

pub(crate) use vapourfly_core::playlist_store;

pub(crate) use vapourfly_core::recommend;

pub(crate) use vapourfly_core::share_code;

pub(crate) use vapourfly_core::steam;

pub(crate) use vapourfly_core::write;

#[derive(Parser)]
#[command(
    name = "vapourfly",
    version,
    long_version = long_version(),
    about = "Manage your Steam library like Spotify playlists"
)]
pub(crate) struct Cli {
    /// Path to a Steam installation fixture (for testing).
    #[arg(long, hide = true, global = true)]
    pub(crate) fixtures: Option<PathBuf>,

    /// Override the Steam installation directory.
    #[arg(long, global = true)]
    pub(crate) steam_dir: Option<PathBuf>,

    /// Override the Steam account identifier.
    #[arg(long, global = true)]
    pub(crate) account: Option<String>,

    /// Enable verbose output (shows full paths instead of redacted names).
    #[arg(long, global = true)]
    pub(crate) verbose: bool,

    /// Prohibit live network calls; use cache only.
    #[arg(long, global = true)]
    pub(crate) offline: bool,

    /// Allow writing to Steam files even when Steam is detected as running.
    #[arg(long, global = true)]
    pub(crate) allow_steam_running: bool,

    #[command(subcommand)]
    pub(crate) command: Commands,
}

impl Cli {
    /// Resolve the Steam directory from fixtures, CLI flag, or platform detection.
    pub(crate) fn resolve_steam_dir(&self) -> Result<PathBuf, Box<dyn std::error::Error>> {
        self.fixtures
            .clone()
            .or_else(|| self.steam_dir.clone())
            .or_else(|| steam::detect_steam_dirs(None).into_iter().next())
            .ok_or_else(|| "no Steam directory detected".into())
    }

    /// Resolve account and Steam directory settings with the same precedence
    /// as the settings and GUI paths. Hidden fixtures remain an explicit CLI
    /// override for tests.
    pub(crate) fn resolved_config(&self) -> Result<VapourflyConfig, Box<dyn std::error::Error>> {
        Ok(VapourflyConfig::from_cli_and_env(config::CliOverrides {
            steam_dir: self.fixtures.clone().or_else(|| self.steam_dir.clone()),
            account: self.account.clone(),
        })?)
    }

    /// Resolve the config and selected Steam account in one step, replacing the
    /// repeated `resolved_config` + `detect_accounts` + `select_account` dance.
    pub(crate) fn context(&self) -> Result<CliContext, Box<dyn std::error::Error>> {
        let config = self.resolved_config()?;
        let accounts = steam::detect_accounts(&config.steam_dir)?;
        let account = steam::select_account(&accounts, config.account.as_deref())?.clone();
        Ok(CliContext { config, account })
    }

    /// Resolve the cloud storage path for the selected account.
    pub(crate) fn cloud_storage_path(&self) -> Result<PathBuf, Box<dyn std::error::Error>> {
        let ctx = self.context()?;
        Ok(steam::cloud_storage_path(
            &ctx.config.steam_dir,
            &ctx.account.steam_id64,
        ))
    }
}

/// Resolved configuration plus the selected Steam account, shared by handlers.
pub(crate) struct CliContext {
    pub(crate) config: VapourflyConfig,
    pub(crate) account: steam::SteamAccount,
}

/// Check credential status for IGDB and RAWG.
pub(crate) fn credential_status() -> (bool, bool) {
    let igdb = std::env::var("VAPOURFLY_IGDB_CLIENT_ID").is_ok()
        && std::env::var("VAPOURFLY_IGDB_CLIENT_SECRET").is_ok();
    let rawg = std::env::var("VAPOURFLY_RAWG_KEY").is_ok();
    (igdb, rawg)
}

/// Credential column label for a source in `sources status` output.
pub(crate) fn credential_label(
    source: &str,
    igdb_configured: bool,
    rawg_configured: bool,
) -> &'static str {
    if vapourfly_api::http::live_access_restriction(source).is_some() {
        return "cache only";
    }
    let configured = match source {
        "igdb" => igdb_configured,
        "rawg" => rawg_configured,
        _ => return "not required",
    };
    if configured { "configured" } else { "missing" }
}

pub(crate) fn cache_refresh_valid_sources() -> Vec<&'static str> {
    vapourfly_api::enrichment::ALL_SOURCES
        .iter()
        .copied()
        .chain(std::iter::once("all"))
        .collect()
}

#[derive(Subcommand)]
pub(crate) enum Commands {
    /// Diagnose Steam installation and configuration.
    Doctor,

    /// List detected Steam accounts.
    Accounts {
        #[command(subcommand)]
        action: AccountsAction,
    },

    /// Scan the Steam library.
    Scan {
        /// Output format.
        #[arg(long, value_enum, default_value = "table")]
        format: OutputFormat,

        /// Enrich scan results with external API data (uses cache, fetches if stale).
        #[arg(long)]
        enrich: bool,
    },

    /// Manage Steam collections.
    Collections {
        #[command(subcommand)]
        action: CollectionsAction,
    },

    /// Junk detection and management.
    Junk {
        #[command(subcommand)]
        action: JunkAction,
    },

    /// Get game recommendations.
    Recommend {
        /// Available sitting time in minutes (not full campaign length).
        #[arg(long)]
        minutes: u32,

        /// Require a known full completion estimate within the window instead of planning a session.
        #[arg(long)]
        finish_short_game: bool,

        /// Number of recommendations to return.
        #[arg(long, default_value = "5")]
        count: usize,

        /// Optimize for Steam Deck compatibility.
        #[arg(long)]
        deck: bool,

        /// Only recommend installed games.
        #[arg(long)]
        installed_only: bool,

        /// Deterministic seed for reproducible results.
        #[arg(long)]
        seed: Option<u64>,

        /// Exclude games in this Steam collection (by name; repeatable).
        #[arg(long = "exclude-collection", value_name = "NAME")]
        exclude_collections: Vec<String>,

        /// Write recommendations to a temporary Steam collection.
        #[arg(long)]
        to_collection: bool,

        /// Preview collection write without modifying Steam files.
        #[arg(long)]
        dry_run: bool,

        /// Confirm and write the temporary recommendation collection.
        #[arg(long)]
        confirm: bool,

        /// Output format.
        #[arg(long, value_enum, default_value = "table")]
        format: OutputFormat,
    },

    /// Playlist import/export/match.
    Playlist {
        #[command(subcommand)]
        action: PlaylistAction,
    },

    /// Sync collections to Steam.
    Sync {
        #[command(subcommand)]
        action: SyncAction,
    },

    /// Manage API data cache.
    Cache {
        #[command(subcommand)]
        action: CacheAction,
    },

    /// Show external data source status.
    Sources {
        #[command(subcommand)]
        action: SourcesAction,
    },

    /// Manage backups.
    Backup {
        #[command(subcommand)]
        action: BackupAction,
    },

    /// Export sanitized diagnostics.
    Diagnostics {
        #[command(subcommand)]
        action: DiagnosticsAction,
    },

    /// Show or edit Vapourfly settings stored in config.toml.
    Settings {
        #[command(subcommand)]
        action: SettingsAction,
    },
}

#[derive(Subcommand)]
pub(crate) enum AccountsAction {
    /// List detected accounts.
    List,
    /// Inspect selected-account personal storage (read-only, no network).
    Inventory {
        #[arg(long, value_enum, default_value = "table")]
        format: OutputFormat,
    },
    /// Preview personal cleanup; deletion requires --confirm (never writes Steam).
    Clear {
        #[arg(long, value_enum)]
        scope: PersonalClearScope,
        /// Permanently remove records after printing the selected scope preview.
        #[arg(long)]
        confirm: bool,
    },
    /// Derive Top Tags from this account's local/cached evidence (never fetches).
    Profile {
        #[arg(long, value_enum, default_value = "table")]
        format: OutputFormat,
    },
    /// Inspect or change local tastes (no network or Steam writes).
    Preferences {
        #[command(subcommand)]
        action: PreferenceAction,
    },
    /// Inspect local story/achievement evidence, optionally mark or undo story completion.
    Progress {
        /// Owned AppID; omit to inspect/filter the whole local Library.
        app_id: Option<u32>,
        /// Set or undo the local narrative mark (never a Steam write).
        #[arg(long, value_enum, requires = "app_id")]
        story: Option<StoryAction>,
        #[arg(long, value_enum, default_value = "all")]
        filter: ProgressFilter,
        #[arg(long, value_enum, default_value = "table")]
        format: OutputFormat,
    },
    /// Inspect cached official achievement progress for an owned AppID.
    Achievements {
        app_id: u32,
        /// Explicitly refresh; at most one schema and one player request.
        #[arg(long)]
        refresh: bool,
        #[arg(long, value_enum, default_value = "table")]
        format: OutputFormat,
    },
    /// Inspect or refresh bounded achievement coverage for active owned games.
    AchievementCoverage {
        /// Prioritize this owned AppID before recently played games.
        #[arg(long)]
        app_id: Option<u32>,
        /// Maximum games in this batch (1..=12; at most two requests per game).
        #[arg(long, default_value_t = 12, value_parser = clap::value_parser!(u32).range(1..=12))]
        limit: u32,
        /// Explicit refresh; otherwise read cache only.
        #[arg(long)]
        refresh: bool,
        #[arg(long, value_enum, default_value = "table")]
        format: OutputFormat,
    },
    /// Refresh or inspect the selected account's cached activity snapshot.
    Activity {
        #[command(subcommand)]
        action: ActivityAction,
    },
}

#[derive(Clone, Copy, clap::ValueEnum)]
pub(crate) enum StoryAction {
    Completed,
    Undo,
}

#[derive(Subcommand)]
pub(crate) enum PreferenceAction {
    /// List explicit choices, including expired Not now choices.
    List {
        #[arg(long, value_enum, default_value = "table")]
        format: OutputFormat,
    },
    /// Set an owned game's local choice; last choice wins.
    Set {
        app_id: u32,
        #[arg(value_enum)]
        choice: PreferenceChoice,
    },
    /// Remove one local choice, including a game no longer in the Library.
    Reset { app_id: u32 },
    /// Remove only this account's explicit choices (irreversible).
    ResetAll {
        #[arg(long, required = true)]
        confirm: bool,
    },
}

#[derive(Clone, Copy, clap::ValueEnum)]
pub(crate) enum PreferenceChoice {
    Interested,
    NotInterested,
    NotNow,
}

impl From<PreferenceChoice> for vapourfly_core::preferences::Choice {
    fn from(value: PreferenceChoice) -> Self {
        match value {
            PreferenceChoice::Interested => Self::Interested,
            PreferenceChoice::NotInterested => Self::NotInterested,
            PreferenceChoice::NotNow => Self::NotNow,
        }
    }
}

#[derive(Clone, Copy, clap::ValueEnum)]
pub(crate) enum ProgressFilter {
    All,
    Unfinished,
    NearPerfect,
}

impl From<ProgressFilter> for vapourfly_core::progress::Filter {
    fn from(value: ProgressFilter) -> Self {
        match value {
            ProgressFilter::All => Self::All,
            ProgressFilter::Unfinished => Self::Unfinished,
            ProgressFilter::NearPerfect => Self::NearPerfect,
        }
    }
}

#[derive(Subcommand)]
pub(crate) enum ActivityAction {
    /// Fetch at most one owned-games and one recently-played response.
    Refresh {
        #[arg(long, value_enum, default_value = "table")]
        format: OutputFormat,
    },
    /// Read the selected account's cached activity without network access.
    Status {
        #[arg(long, value_enum, default_value = "table")]
        format: OutputFormat,
    },
}

#[derive(Subcommand)]
pub(crate) enum CollectionsAction {
    /// List active collections.
    List,

    /// Export collections to a Vapourfly JSON file.
    Export {
        /// Output file path.
        #[arg(long)]
        out: PathBuf,
    },

    /// Compile a dynamic collection template into a playlist.
    Dynamic {
        /// Template name: deck-session, finish-it.
        template: String,

        /// Session length in minutes (deck-session).
        #[arg(long, default_value = "90")]
        minutes: u32,

        /// Output playlist JSON path.
        #[arg(long)]
        out: Option<PathBuf>,
    },

    /// Compile an Editorial Mood into a playlist (ADR-0004).
    ///
    /// With no mood name, lists the available moods. With a mood name,
    /// compiles it against the current library and stores the resulting
    /// playlist.
    Mood {
        /// Mood id (e.g. "todays-biggest-hits"). Omit to list available moods.
        mood: Option<String>,

        /// Maximum number of games to include.
        #[arg(long, default_value = "25")]
        count: usize,

        /// Output playlist JSON path.
        #[arg(long)]
        out: Option<PathBuf>,
    },
}

#[derive(Subcommand)]
pub(crate) enum JunkAction {
    /// Preview junk candidates with explanations.
    Preview {
        /// Output format.
        #[arg(long, value_enum, default_value = "table")]
        format: OutputFormat,

        /// Require all three signals (playtime + short completion + low rating).
        #[arg(long)]
        strict: bool,

        /// Lower threshold: playtime + any one negative signal.
        #[arg(long)]
        aggressive: bool,
    },

    /// Apply junk classification to a Steam collection.
    Apply {
        /// Collection ID to write.
        #[arg(long)]
        collection: String,

        /// Preview changes without writing.
        #[arg(long)]
        dry_run: bool,

        /// Confirm and execute the write.
        #[arg(long)]
        confirm: bool,
    },

    /// Add junk games to the hidden collection.
    Hide {
        /// Preview changes without writing.
        #[arg(long)]
        dry_run: bool,

        /// Confirm and execute the write.
        #[arg(long)]
        confirm: bool,
    },
}

#[derive(Subcommand)]
pub(crate) enum PlaylistAction {
    /// Create and store a manual playlist.
    Create {
        /// Playlist ID.
        #[arg(long)]
        id: String,

        /// Playlist display name.
        #[arg(long)]
        name: String,

        /// Optional description.
        #[arg(long, default_value = "")]
        description: String,

        /// Comma-separated Steam AppIDs.
        #[arg(long, value_delimiter = ',')]
        app_ids: Vec<u32>,
    },

    /// Create and store a rule-based playlist from a JSON rules file.
    CreateRules {
        /// Playlist ID.
        #[arg(long)]
        id: String,

        /// Playlist display name.
        #[arg(long)]
        name: String,

        /// Optional description.
        #[arg(long, default_value = "")]
        description: String,

        /// Path to a JSON file containing the rules array (the value of
        /// `content.value.rules` in a Vapourfly playlist file).
        #[arg(long)]
        rules: PathBuf,
    },

    /// Import a playlist from a JSON file or share code.
    Import {
        /// Path to the playlist file.
        path: Option<PathBuf>,

        /// Vapourfly share code (VF1:...).
        #[arg(long)]
        code: Option<String>,
    },

    /// Export a playlist to a JSON file.
    Export {
        /// Playlist ID to export.
        id: String,

        /// Output file path.
        #[arg(long)]
        out: PathBuf,
    },

    /// Emit a share code for a stored playlist.
    Share {
        /// Playlist ID to share.
        id: String,
    },

    /// Generate a Discover playlist from taste similarity.
    Discover {
        /// Optional seed AppID.
        #[arg(long)]
        seed: Option<u32>,

        /// Number of games to include.
        #[arg(long, default_value = "20")]
        count: usize,

        /// Output playlist JSON path.
        #[arg(long)]
        out: Option<PathBuf>,
    },

    /// Match a playlist against the local library.
    Match {
        /// Path to the playlist file.
        path: PathBuf,

        /// Output format.
        #[arg(long, value_enum, default_value = "table")]
        format: OutputFormat,
    },
}

#[derive(Subcommand)]
pub(crate) enum SyncAction {
    /// Sync a playlist or collection to Steam cloud storage.
    Collection {
        /// Playlist or collection ID to sync.
        id: String,

        /// Preview changes without writing.
        #[arg(long)]
        dry_run: bool,

        /// Confirm and execute the write.
        #[arg(long)]
        confirm: bool,
    },
}

#[derive(Subcommand)]
pub(crate) enum CacheAction {
    /// Refresh cached data from external sources.
    Refresh {
        /// Source to refresh: igdb, rawg, protondb, pcgw, steam-store, or all.
        #[arg(long)]
        source: String,
    },
}

#[derive(Subcommand)]
pub(crate) enum SourcesAction {
    /// Show status of external data sources.
    Status {
        /// Output format.
        #[arg(long, value_enum, default_value = "table")]
        format: OutputFormat,
    },
}

#[derive(Subcommand)]
pub(crate) enum BackupAction {
    /// List available backups.
    List {
        /// Output format.
        #[arg(long, value_enum, default_value = "table")]
        format: OutputFormat,
    },

    /// Restore a backup.
    Restore {
        /// Path to the backup file.
        file: PathBuf,

        /// Preview the restore without writing.
        #[arg(long)]
        dry_run: bool,

        /// Confirm and execute the restore.
        #[arg(long)]
        confirm: bool,
    },
}

#[derive(Subcommand)]
pub(crate) enum DiagnosticsAction {
    /// Export sanitized diagnostics.
    Export {
        /// Output file path.
        #[arg(long)]
        out: PathBuf,
    },
}

#[derive(Subcommand)]
pub(crate) enum SettingsAction {
    /// Show the resolved Vapourfly configuration and the config file path.
    Show {
        /// Output format.
        #[arg(long, value_enum, default_value = "table")]
        format: OutputFormat,
    },

    /// Set a config field in config.toml.
    Set {
        /// Field key: steam_dir, account, cc, lang, backup_retention_count.
        key: String,

        /// Value to store.
        value: String,
    },

    /// Remove a config field from config.toml.
    Unset {
        /// Field key: steam_dir, account, cc, lang, backup_retention_count.
        key: String,
    },
}

#[derive(Clone, Copy, Debug, clap::ValueEnum)]
pub(crate) enum OutputFormat {
    Table,
    Json,
}

/// Bundled arguments for `cmd_recommend` so the function stays under clippy's
/// argument-count threshold.
#[derive(Clone, Debug)]
pub(crate) struct RecommendArgs {
    pub(crate) minutes: u32,
    pub(crate) finish_short_game: bool,
    pub(crate) count: usize,
    pub(crate) deck: bool,
    pub(crate) installed_only: bool,
    pub(crate) seed: Option<u64>,
    pub(crate) exclude_collections: Vec<String>,
    pub(crate) to_collection: bool,
    pub(crate) dry_run: bool,
    pub(crate) confirm: bool,
    pub(crate) format: OutputFormat,
}
