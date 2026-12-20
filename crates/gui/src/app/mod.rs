//! Toolkit-independent GUI application state and workflows.
//!
//! Presentation lives in `ui` (GPUI). This module owns filters, demo isolation,
//! write gates, and vapourfly_api job orchestration so existing tests keep
//! driving the shipped functions.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use vapourfly_core::actions;
use vapourfly_core::config::{ConfigField, ConfigUpdate, VapourflyConfig};
use vapourfly_core::discover::{self, DiscoverOptions, DiscoverPick};
use vapourfly_core::display;
use vapourfly_core::disposition;
use vapourfly_core::dynamic::{self, DynamicTemplate, DynamicTemplateOptions};
use vapourfly_core::junk::{apply_junk_flags, evaluate_junk, load_default_manual_overrides};
use vapourfly_core::models::*;
use vapourfly_core::mood::{self, EditorialMood};
use vapourfly_core::playlist;
use vapourfly_core::playlist_store;
use vapourfly_core::preferences::{self, Choice, Preferences};
use vapourfly_core::recommend::recommend_personalized;
use vapourfly_core::signal;
use vapourfly_core::steam::BackupInfo;
use vapourfly_core::steam::backup::list_backups;
#[cfg(test)]
use vapourfly_core::steam::scan::{ScanOptions, scan_library};
use vapourfly_core::steam::{
    SteamAccount, detect_accounts, detect_library_folders, read_cloud_storage,
    read_user_collections, redact_path, select_account,
};

use crate::jobs::{JobRunner, JobSlot, JobTicket, WorkflowKind, fingerprint_u64};
use crate::theme::*;

mod demo;
mod jobs_poll;
mod library_projection;
mod personal;
mod playlists;
mod prepare;
mod settings;
#[cfg(test)]
mod tests;

pub(crate) use jobs_poll::*;
pub(crate) use library_projection::*;
pub(crate) use personal::*;
pub(crate) use playlists::*;
pub(crate) use settings::*;

/// Wakes the GPUI window after a background job stores a result.
#[derive(Clone)]
pub struct RepaintHook(Arc<dyn Fn() + Send + Sync>);

impl Default for RepaintHook {
    fn default() -> Self {
        Self(Arc::new(|| {}))
    }
}

impl RepaintHook {
    pub fn new(f: impl Fn() + Send + Sync + 'static) -> Self {
        Self(Arc::new(f))
    }

    pub fn request(&self) {
        (self.0)();
    }
}

/// Top-level destinations shown in the sidebar (ADR-0006).
/// Junk and Backups are intentionally absent — they live under Library and
/// Settings respectively.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum View {
    Library,
    Collections,
    Recommendations,
    Playlists,
    Discover,
    DataSources,
    Settings,
}

impl View {
    /// Canonical sidebar order. Tests lock this set and ordering.
    pub(crate) const ALL: &'static [View] = &[
        View::Library,
        View::Discover,
        View::Recommendations,
        View::Playlists,
        View::Collections,
        View::DataSources,
        View::Settings,
    ];

    /// Parse a lowercase, dash-separated label (`data-sources`).
    pub(crate) fn from_slug(slug: &str) -> Option<View> {
        View::ALL
            .iter()
            .copied()
            .find(|v| v.label().to_ascii_lowercase().replace(' ', "-") == slug)
    }

    pub(crate) fn label(self) -> &'static str {
        match self {
            View::Library => "Library",
            View::Collections => "Collections",
            View::Recommendations => "Recommendations",
            View::Playlists => "Playlists",
            View::Discover => "Discover",
            View::DataSources => "Data Sources",
            View::Settings => "Settings",
        }
    }
}

/// Quick filter preset for the Library grid. Selecting one sets the
/// appropriate filter toggles and clears the others.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) enum QuickView {
    #[default]
    All,
    Cozy,
    StoryRich,
    GreatOnDeck,
    ShortSessions,
}

/// Primary Library scope shown as the segmented control beside search.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) enum LibraryScope {
    #[default]
    All,
    Installed,
    Unplayed,
    Hidden,
}

impl LibraryScope {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Installed => "Installed",
            Self::Unplayed => "Unplayed",
            Self::Hidden => "Hidden",
        }
    }

    pub(crate) fn all() -> [Self; 4] {
        [Self::All, Self::Installed, Self::Unplayed, Self::Hidden]
    }
}

impl QuickView {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Cozy => "Cozy",
            Self::StoryRich => "Story-rich",
            Self::GreatOnDeck => "Great on Deck",
            Self::ShortSessions => "Short sessions",
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) enum PendingAction {
    JunkApply,
    JunkHide,
    RecommendCollection,
    PlaylistSync(PlaylistFile),
    BackupRestore(PathBuf),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum JunkModeChoice {
    Default,
    Strict,
    Aggressive,
}

impl JunkModeChoice {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Default => "Default",
            Self::Strict => "Strict",
            Self::Aggressive => "Aggressive",
        }
    }

    pub(crate) fn mode(self) -> JunkMode {
        match self {
            Self::Default => JunkMode::Default,
            Self::Strict => JunkMode::Strict,
            Self::Aggressive => JunkMode::Aggressive,
        }
    }
}

/// Cached library snapshot: hydrated games + the manual overrides that were
/// loaded alongside them, plus the fingerprint identifying the inputs used to
/// produce them. The games are **pre-classified with `JunkMode::Default`** so
/// the common path (Library, Recommendations, Discover, Playlist Match) never
/// needs to reclassify on the UI frame — it just clones the `Arc`. Non-Default
/// modes (Junk Preview Strict/Aggressive) reclassify inside their own background
/// job. The overrides are captured here so `prepared_games` never reads the
/// overrides file on the UI frame.
#[derive(Clone, Debug)]
pub(crate) struct PreparedLibrarySnapshot {
    pub(crate) fingerprint: u64,
    /// Games hydrated and pre-classified with `JunkMode::Default`.
    pub(crate) games: Arc<[Game]>,
    /// Manual overrides snapshot (for non-Default reclassification in background jobs).
    pub(crate) overrides: ManualOverrides,
    pub(crate) progress:
        Result<std::collections::BTreeMap<u32, vapourfly_core::progress::Summary>, String>,
    pub(crate) preferences: Result<Preferences, String>,
    pub(crate) taste: Result<Arc<vapourfly_api::profile::AccountProfile>, String>,
}

pub(crate) struct VapourflyApp {
    pub(crate) scan_result: Option<ScanResult>,
    pub(crate) current_view: View,
    pub(crate) loading: bool,
    pub(crate) error: Option<String>,
    pub(crate) success_msg: Option<String>,
    pub(crate) fixtures_path: Option<PathBuf>,
    pub(crate) ui_demo: bool,
    pub(crate) auto_populate_started: bool,
    pub(crate) theme_mode: ThemeMode,
    pub(crate) config: Option<VapourflyConfig>,
    pub(crate) playlist_store_dir: Option<PathBuf>,
    pub(crate) cache_dir: PathBuf,
    pub(crate) story_dir: PathBuf,
    pub(crate) preferences_dir: PathBuf,
    pub(crate) preferences_generation: u64,
    pub(crate) progress_filter: vapourfly_core::progress::Filter,
    pub(crate) manual_overrides_path: Option<PathBuf>,
    #[allow(dead_code)]
    pub(crate) demo_root: Option<PathBuf>,
    pub(crate) search_query: String,
    pub(crate) filter_installed_only: bool,
    pub(crate) filter_not_hidden: bool,
    pub(crate) filter_not_junk: bool,
    pub(crate) filter_genre: String,
    pub(crate) filter_tag: String,
    pub(crate) filter_proton_tier: Option<ProtonTier>,
    pub(crate) filter_deck_compatible: bool,
    pub(crate) filter_controller_full: bool,
    pub(crate) filter_unplayed_only: bool,
    pub(crate) filter_hltb_min: String,
    pub(crate) filter_hltb_max: String,
    pub(crate) filter_playtime_min: String,
    pub(crate) filter_playtime_max: String,
    pub(crate) library_sort_by: LibrarySort,
    pub(crate) library_sort_desc: bool,
    pub(crate) library_quick_view: QuickView,
    pub(crate) library_scope: LibraryScope,
    pub(crate) library_visible_count: usize,
    pub(crate) library_selected_app_id: Option<u32>,
    pub(crate) show_junk_panel: bool,
    pub(crate) junk_mode: JunkModeChoice,
    pub(crate) junk_results: Vec<JunkDecision>,
    pub(crate) junk_selected: std::collections::HashSet<u32>,
    pub(crate) junk_collection_name: String,
    pub(crate) junk_show_all_evaluated: bool,
    pub(crate) recommend_minutes: String,
    pub(crate) recommend_finish_short_game: bool,
    pub(crate) recommend_count: String,
    pub(crate) recommend_seed: String,
    pub(crate) recommend_deck: bool,
    pub(crate) recommend_installed_only: bool,
    pub(crate) recommend_results: Vec<Recommendation>,
    pub(crate) recommend_request_at_start: Option<RecommendRequest>,
    pub(crate) recommend_selected: Option<u32>,
    pub(crate) recommend_exclude_collections: Vec<String>,
    pub(crate) playlist_import_path: String,
    pub(crate) playlist_export_path: String,
    pub(crate) playlist_share_code_input: String,
    pub(crate) playlist_share_code_output: Option<String>,
    pub(crate) playlist_edit_id: String,
    pub(crate) playlist_id_auto: bool,
    pub(crate) playlist_edit_generation: u64,
    pub(crate) playlist_edit_name: String,
    pub(crate) playlist_edit_description: String,
    pub(crate) playlist_edit_app_ids: String,
    pub(crate) playlist_edit_rules: String,
    pub(crate) playlist_last_import: Option<PlaylistFile>,
    pub(crate) playlist_saved_edit: Option<PlaylistFile>,
    pub(crate) playlist_match_report: Option<PlaylistMatchReport>,
    pub(crate) playlist_store_ids: Vec<String>,
    pub(crate) playlist_store_ids_loaded: bool,
    pub(crate) playlist_rail_entries: Vec<(String, std::result::Result<PlaylistFile, String>)>,
    pub(crate) playlist_load_selected: String,
    pub(crate) playlist_detail_tab: PlaylistDetailTab,
    pub(crate) playlist_game_search: String,
    pub(crate) playlist_show_advanced_json: bool,
    pub(crate) playlist_show_advanced_csv: bool,
    pub(crate) playlist_rule_genre: String,
    pub(crate) playlist_rule_tag: String,
    pub(crate) playlist_rule_hltb_max: String,
    pub(crate) playlist_rule_proton_tier: Option<ProtonTier>,
    pub(crate) playlist_rule_playtime_min: String,
    pub(crate) playlist_rule_playtime_max: String,
    pub(crate) playlist_rule_rating_min: String,
    pub(crate) playlist_dup_id_confirm: Option<(String, PlaylistFile)>,
    pub(crate) playlist_match_sub_tab: PlaylistMatchTab,
    pub(crate) dynamic_template: String,
    pub(crate) dynamic_minutes: String,
    pub(crate) dynamic_count: String,
    pub(crate) editorial_mood: String,
    pub(crate) discover_seed: String,
    pub(crate) discover_count: String,
    pub(crate) discover_last_playlist: Option<PlaylistFile>,
    pub(crate) discover_results: Vec<DiscoverPick>,
    pub(crate) collections: Vec<SteamCollection>,
    pub(crate) collections_export_path: String,
    pub(crate) setup_diagnostics: Option<String>,
    pub(crate) diagnostics_export_path: String,
    pub(crate) has_igdb: bool,
    pub(crate) has_rawg: bool,
    pub(crate) source_statuses: Vec<vapourfly_api::enrichment::SourceStatus>,
    pub(crate) offline_mode: bool,
    pub(crate) activity_snapshot: Option<vapourfly_api::activity::ActivitySnapshot>,
    pub(crate) activity_loading: bool,
    pub(crate) activity_msg: Option<String>,
    pub(crate) activity_account_id: Option<String>,
    pub(crate) achievement_progress: HashMap<u32, vapourfly_api::achievements::Progress>,
    pub(crate) achievement_msg: Option<String>,
    pub(crate) achievement_coverage: Option<vapourfly_api::achievements::BatchSummary>,
    pub(crate) achievement_pending: usize,
    pub(crate) achievement_job_id: Option<JobTicket>,
    pub(crate) achievement_control: vapourfly_api::activity::RefreshControl,
    pub(crate) backups: Vec<BackupInfo>,
    pub(crate) steam_dir_edit: String,
    pub(crate) account_edit: String,
    pub(crate) detected_accounts: Vec<SteamAccount>,
    pub(crate) account_list_msg: Option<String>,
    pub(crate) cc_edit: String,
    pub(crate) lang_edit: String,
    pub(crate) backup_retention_edit: String,
    pub(crate) steam_api_key_edit: String,
    pub(crate) saved_settings: Vec<ConfigUpdate>,
    pub(crate) allow_steam_running: bool,
    pub(crate) settings_save_msg: Option<String>,
    pub(crate) write_loading: bool,
    pub(crate) write_result: Option<Result<String, String>>,
    pub(crate) show_confirm_dialog: bool,
    pub(crate) pending_action: Option<PendingAction>,
    pub(crate) dry_run_plan: Option<vapourfly_core::write::PreviewedPlan>,
    pub(crate) dry_run_loading: bool,
    pub(crate) dry_run_error: Option<String>,
    pub(crate) cache_refresh_loading: bool,
    pub(crate) cache_refresh_msg: Option<String>,
    pub(crate) job_runner: JobRunner,
    pub(crate) repaint: RepaintHook,
    pub(crate) rails_below: bool,
    pub(crate) scan_job_id: Option<JobTicket>,
    pub(crate) write_job_id: Option<JobTicket>,
    pub(crate) enrich_job_id: Option<JobTicket>,
    pub(crate) activity_job_id: Option<JobTicket>,
    pub(crate) dry_run_job_id: Option<JobTicket>,
    pub(crate) junk_preview_job_id: Option<JobTicket>,
    pub(crate) recommend_job_id: Option<JobTicket>,
    pub(crate) discover_job_id: Option<JobTicket>,
    pub(crate) dynamic_job_id: Option<JobTicket>,
    pub(crate) mood_job_id: Option<JobTicket>,
    pub(crate) playlist_match_job_id: Option<JobTicket>,
    pub(crate) prepared_snapshot: Option<PreparedLibrarySnapshot>,
    pub(crate) prepare_result: Arc<JobSlot<PreparedLibrarySnapshot>>,
    pub(crate) prepare_job_id: Option<JobTicket>,
    pub(crate) prepare_fingerprint: Option<u64>,
    pub(crate) projection_memo: RefCell<Option<(u64, Rc<Vec<Game>>)>>,
    pub(crate) cache_refresh_generation: u64,
    pub(crate) scan_generation: u64,
    pub(crate) junk_preview_loading: bool,
    pub(crate) recommend_loading: bool,
    pub(crate) discover_loading: bool,
    pub(crate) dynamic_loading: bool,
    pub(crate) mood_loading: bool,
    pub(crate) playlist_match_loading: bool,
    pub(crate) update_available: Option<String>,
    pub(crate) update_dismissed: bool,
    pub(crate) update_installing: bool,
    pub(crate) update_check_job_id: Option<JobTicket>,
    pub(crate) update_install_job_id: Option<JobTicket>,
}

pub(crate) fn proton_tier_label(tier: ProtonTier) -> &'static str {
    match tier {
        ProtonTier::Borked => "Borked",
        ProtonTier::Bronze => "Bronze",
        ProtonTier::Silver => "Silver",
        ProtonTier::Gold => "Gold",
        ProtonTier::Platinum => "Platinum",
        ProtonTier::Native => "Native",
        ProtonTier::Unknown => "Unknown",
    }
}
pub(crate) fn open_url_in_browser(url: &str) {
    #[cfg(target_os = "macos")]
    let cmd = "open";
    #[cfg(all(unix, not(target_os = "macos")))]
    let cmd = "xdg-open";
    #[cfg(target_os = "windows")]
    let cmd = "cmd";

    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new(cmd)
            .args(["/c", "start", "", url])
            .spawn();
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = std::process::Command::new(cmd).arg(url).spawn();
    }
}
pub(crate) fn relative_time_ago(unix: i64) -> String {
    if unix == 0 {
        return "unknown".into();
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let diff_secs = now.saturating_sub(unix);
    if diff_secs < 60 {
        "just now".into()
    } else if diff_secs < 3600 {
        let mins = diff_secs / 60;
        format!("{mins} min ago")
    } else if diff_secs < 86400 {
        let hours = diff_secs / 3600;
        format!("{} hour{} ago", hours, if hours == 1 { "" } else { "s" })
    } else {
        let days = diff_secs / 86400;
        format!("{} day{} ago", days, if days == 1 { "" } else { "s" })
    }
}
pub(crate) fn source_display_name(source_id: &str) -> &'static str {
    match source_id {
        "igdb" => "IGDB",
        "rawg" => "RAWG",
        "protondb" => "ProtonDB",
        "pcgw" => "PCGW",
        "steam-store" => "Steam Store",
        _ => "Unknown",
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CredentialSignal {
    Configured,
    Missing,
    CacheOnly,
    NotRequired,
}

impl CredentialSignal {
    pub(crate) fn label(self) -> &'static str {
        match self {
            CredentialSignal::Configured => "Configured",
            CredentialSignal::Missing => "Missing",
            CredentialSignal::NotRequired => "None needed",
            CredentialSignal::CacheOnly => "Cache only",
        }
    }
}
pub(crate) fn source_credential_signal(
    source_id: &str,
    has_igdb: bool,
    has_rawg: bool,
) -> CredentialSignal {
    if vapourfly_api::http::live_access_restriction(source_id).is_some() {
        return CredentialSignal::CacheOnly;
    }
    match source_id {
        "igdb" => {
            if has_igdb {
                CredentialSignal::Configured
            } else {
                CredentialSignal::Missing
            }
        }
        "rawg" => {
            if has_rawg {
                CredentialSignal::Configured
            } else {
                CredentialSignal::Missing
            }
        }
        "protondb" | "pcgw" | "steam-store" => CredentialSignal::NotRequired,
        _ => CredentialSignal::NotRequired,
    }
}
#[allow(clippy::fn_params_excessive_bools)] // pure gate over discrete UI flags
pub(crate) fn source_refresh_enabled(
    source_id: &str,
    has_igdb: bool,
    has_rawg: bool,
    offline: bool,
    loading: bool,
) -> bool {
    if offline || loading {
        return false;
    }
    match source_credential_signal(source_id, has_igdb, has_rawg) {
        CredentialSignal::Missing | CredentialSignal::CacheOnly => false,
        CredentialSignal::Configured | CredentialSignal::NotRequired => true,
    }
}
pub(crate) const ARTWORK_PALETTE: [(Rgb, Rgb); 8] = [
    (
        Rgb::from_rgb(0x3E, 0x86, 0xA0),
        Rgb::from_rgb(0x0C, 0x22, 0x2E),
    ),
    (
        Rgb::from_rgb(0xE0, 0x66, 0x3E),
        Rgb::from_rgb(0x5C, 0x1E, 0x2E),
    ),
    (
        Rgb::from_rgb(0x1F, 0xA5, 0x89),
        Rgb::from_rgb(0x0B, 0x3B, 0x3F),
    ),
    (
        Rgb::from_rgb(0xD9, 0xA4, 0x3B),
        Rgb::from_rgb(0x5A, 0x32, 0x15),
    ),
    (
        Rgb::from_rgb(0xC4, 0x4A, 0x3A),
        Rgb::from_rgb(0x36, 0x0E, 0x12),
    ),
    (
        Rgb::from_rgb(0x55, 0x74, 0x96),
        Rgb::from_rgb(0x12, 0x1A, 0x28),
    ),
    (
        Rgb::from_rgb(0xB8, 0x5A, 0x78),
        Rgb::from_rgb(0x2C, 0x10, 0x1E),
    ),
    (
        Rgb::from_rgb(0x5A, 0xA6, 0x5A),
        Rgb::from_rgb(0x16, 0x35, 0x1E),
    ),
];

pub(crate) fn unique_demo_root() -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let pid = std::process::id();
    std::env::temp_dir().join(format!("vapourfly-ui-demo-{nanos}-{pid}"))
}
#[derive(Clone, Default)]
pub(crate) struct GameSummary {
    pub(crate) hltb_minutes: Option<u32>,
    pub(crate) rating_0_5: Option<f32>,
    pub(crate) proton_tier: Option<ProtonTier>,
}

impl From<&Game> for GameSummary {
    fn from(g: &Game) -> Self {
        Self {
            hltb_minutes: signal::main_story_seconds(g).map(|s| s / 60),
            rating_0_5: g.rawg.as_ref().and_then(|r| r.rating_0_5),
            proton_tier: g.protondb.as_ref().map(|p| p.tier),
        }
    }
}
pub(crate) fn game_shows_deck_badge(game: &Game) -> bool {
    game.pcgw
        .as_ref()
        .is_some_and(|pcgw| pcgw.controller_support == ControllerSupport::Full)
}

pub(crate) fn empty_value_label() -> &'static str {
    "None"
}

pub(crate) fn parse_required<T: std::str::FromStr>(label: &str, input: &str) -> Result<T, String> {
    input
        .trim()
        .parse()
        .map_err(|_| format!("{label} must be a whole number."))
}

pub(crate) fn parse_optional<T: std::str::FromStr>(
    label: &str,
    input: &str,
) -> Result<Option<T>, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    trimmed
        .parse()
        .map(Some)
        .map_err(|_| format!("{label} must be a whole number."))
}

pub(crate) fn format_playtime(minutes: u32) -> String {
    if minutes == 0 {
        return "0m".to_string();
    }
    let hours = minutes / 60;
    let mins = minutes % 60;
    if hours == 0 {
        format!("{mins}m")
    } else if mins == 0 {
        format!("{hours}h")
    } else {
        format!("{hours}h {mins}m")
    }
}

impl VapourflyApp {
    pub(crate) fn new(fixtures_path: Option<PathBuf>, ui_demo: bool) -> Self {
        // In --ui-demo mode, build an isolated in-memory config rooted at a
        // unique temp directory. The real Vapourfly config file, Steam paths,
        // account directories, and API credentials are NEVER read.
        let (config, playlist_store_dir, cache_root, manual_overrides_path, demo_root) = if ui_demo
        {
            let root = unique_demo_root();
            let _ = std::fs::create_dir_all(&root);
            let playlists = root.join("playlists");
            let cache = root.join("cache");
            let steam = root.join("steam");
            let overrides = root.join("manual_overrides.json");
            let _ = std::fs::create_dir_all(&playlists);
            let _ = std::fs::create_dir_all(&cache);
            let _ = std::fs::create_dir_all(&steam);
            let demo_config = VapourflyConfig {
                steam_dir: steam,
                account: Some("demo_user".into()),
                cache_root: root.clone(),
                app_data_root: root.clone(),
                has_igdb_credentials: false,
                has_rawg_credentials: false,
                cc: "US".into(),
                lang: "english".into(),
                backup_retention_count: 5,
                steam_api_key: None,
            };
            (
                Some(demo_config),
                Some(playlists),
                cache,
                Some(overrides),
                Some(root),
            )
        } else {
            let cfg = VapourflyConfig::from_cli_and_env(vapourfly_core::config::CliOverrides {
                steam_dir: fixtures_path.clone(),
                account: None,
            })
            .ok();
            (
                cfg,
                None,
                vapourfly_core::config::default_cache_dir(),
                None,
                None,
            )
        };

        // Settings edit what is written in config.toml, not the resolved
        // config: seeding env vars, detected paths or defaults into the
        // fields would pin them into the file on the next save. Demo mode
        // has no file, so it shows its in-memory config.
        let stored = |field: ConfigField, demo: Option<String>| -> String {
            if ui_demo {
                demo.unwrap_or_default()
            } else {
                vapourfly_core::config::stored_config_value(field).unwrap_or_default()
            }
        };
        let demo = config.as_ref().filter(|_| ui_demo);
        let steam_dir_edit = stored(
            ConfigField::SteamDir,
            demo.map(|c| c.steam_dir.to_string_lossy().to_string()),
        );
        let account_edit = stored(ConfigField::Account, demo.and_then(|c| c.account.clone()));
        let steam_api_key_edit = stored(
            ConfigField::SteamApiKey,
            demo.and_then(|c| c.steam_api_key.clone()),
        );
        let cc_edit = stored(ConfigField::Cc, demo.map(|c| c.cc.clone()));
        let lang_edit = stored(ConfigField::Lang, demo.map(|c| c.lang.clone()));
        let backup_retention_edit = stored(
            ConfigField::BackupRetentionCount,
            demo.map(|c| c.backup_retention_count.to_string()),
        );
        let saved_settings = settings_fields(
            &steam_dir_edit,
            &account_edit,
            &cc_edit,
            &lang_edit,
            &backup_retention_edit,
            &steam_api_key_edit,
        );

        let has_igdb = config.as_ref().is_some_and(|c| c.has_igdb_credentials);

        let has_rawg = config.as_ref().is_some_and(|c| c.has_rawg_credentials);

        let source_statuses = vapourfly_api::enrichment::source_status(&cache_root);

        Self {
            scan_result: None,
            current_view: View::Library,
            loading: false,
            error: None,
            success_msg: None,
            fixtures_path,
            ui_demo,
            auto_populate_started: false,
            theme_mode: ThemeMode::Light,
            repaint: RepaintHook::default(),

            config,
            playlist_store_dir,
            story_dir: demo_root
                .as_ref()
                .map_or_else(vapourfly_core::config::default_story_dir, |root| {
                    root.join("personal/story")
                }),
            progress_filter: Default::default(),
            preferences_dir: demo_root
                .as_ref()
                .map_or_else(vapourfly_core::config::default_preferences_dir, |root| {
                    root.join("personal/preferences")
                }),
            preferences_generation: 0,
            cache_dir: cache_root,
            manual_overrides_path,
            demo_root,

            search_query: String::new(),
            filter_installed_only: false,
            filter_not_hidden: false,
            filter_not_junk: false,
            filter_genre: String::new(),
            filter_tag: String::new(),
            filter_proton_tier: None,
            filter_deck_compatible: false,
            filter_controller_full: false,
            filter_unplayed_only: false,
            filter_hltb_min: String::new(),
            filter_hltb_max: String::new(),
            filter_playtime_min: String::new(),
            filter_playtime_max: String::new(),
            library_sort_by: LibrarySort::default(),
            library_sort_desc: false,
            library_quick_view: QuickView::All,
            library_scope: LibraryScope::All,
            library_visible_count: 48,
            library_selected_app_id: None,
            show_junk_panel: false,

            junk_mode: JunkModeChoice::Default,
            junk_results: Vec::new(),
            junk_selected: std::collections::HashSet::new(),
            junk_collection_name: "junk".into(),
            junk_show_all_evaluated: false,

            recommend_minutes: "120".into(),
            recommend_finish_short_game: false,
            recommend_count: "5".into(),
            recommend_seed: String::new(),
            recommend_deck: false,
            recommend_installed_only: false,
            recommend_results: Vec::new(),
            recommend_request_at_start: None,
            recommend_selected: None,
            recommend_exclude_collections: Vec::new(),

            playlist_import_path: String::new(),
            playlist_export_path: String::new(),
            playlist_share_code_input: String::new(),
            playlist_share_code_output: None,
            playlist_edit_id: String::new(),
            playlist_id_auto: true,
            playlist_edit_generation: 0,
            playlist_edit_name: String::new(),
            playlist_edit_description: String::new(),
            playlist_edit_app_ids: String::new(),
            playlist_edit_rules: String::new(),
            playlist_last_import: None,
            playlist_saved_edit: None,
            playlist_match_report: None,
            playlist_store_ids: Vec::new(),
            playlist_store_ids_loaded: false,
            playlist_rail_entries: Vec::new(),
            playlist_load_selected: String::new(),
            playlist_detail_tab: PlaylistDetailTab::Games,
            playlist_game_search: String::new(),
            playlist_show_advanced_json: false,
            playlist_show_advanced_csv: false,
            playlist_rule_genre: String::new(),
            playlist_rule_tag: String::new(),
            playlist_rule_hltb_max: String::new(),
            playlist_rule_proton_tier: None,
            playlist_rule_playtime_min: String::new(),
            playlist_rule_playtime_max: String::new(),
            playlist_rule_rating_min: String::new(),
            playlist_dup_id_confirm: None,
            playlist_match_sub_tab: PlaylistMatchTab::Owned,
            dynamic_template: DynamicTemplate::DeckSession.id().into(),
            dynamic_minutes: "90".into(),
            dynamic_count: "25".into(),
            editorial_mood: EditorialMood::all().first().map_or("", |m| m.id()).into(),

            discover_seed: String::new(),
            discover_count: "20".into(),
            discover_last_playlist: None,
            discover_results: Vec::new(),

            collections: Vec::new(),
            collections_export_path: String::new(),

            setup_diagnostics: None,
            diagnostics_export_path: String::new(),

            has_igdb,
            has_rawg,
            source_statuses,
            offline_mode: false,
            activity_snapshot: None,
            activity_loading: false,
            activity_msg: None,
            activity_account_id: None,
            achievement_progress: HashMap::new(),
            achievement_msg: None,
            achievement_coverage: None,
            achievement_pending: 0,
            achievement_job_id: None,
            achievement_control: Default::default(),

            backups: Vec::new(),

            steam_dir_edit,
            account_edit,
            detected_accounts: Vec::new(),
            account_list_msg: None,
            cc_edit,
            lang_edit,
            backup_retention_edit,
            steam_api_key_edit,
            saved_settings,
            allow_steam_running: false,
            settings_save_msg: None,

            write_loading: false,
            write_result: None,
            show_confirm_dialog: false,
            pending_action: None,
            dry_run_plan: None,
            dry_run_loading: false,
            dry_run_error: None,

            cache_refresh_loading: false,
            cache_refresh_msg: None,

            job_runner: JobRunner::new(),
            rails_below: false,
            scan_job_id: None,
            write_job_id: None,
            enrich_job_id: None,
            activity_job_id: None,
            dry_run_job_id: None,
            junk_preview_job_id: None,
            recommend_job_id: None,
            discover_job_id: None,
            dynamic_job_id: None,
            mood_job_id: None,
            playlist_match_job_id: None,
            prepared_snapshot: None,
            prepare_result: Arc::new(JobSlot::new()),
            prepare_job_id: None,
            prepare_fingerprint: None,
            projection_memo: RefCell::new(None),
            cache_refresh_generation: 0,
            scan_generation: 0,
            junk_preview_loading: false,
            recommend_loading: false,
            discover_loading: false,
            dynamic_loading: false,
            mood_loading: false,
            playlist_match_loading: false,
            update_available: None,
            update_dismissed: false,
            update_installing: false,
            update_check_job_id: None,
            update_install_job_id: None,
        }
    }

    /// Resolve the cloud storage path for the current config.
    pub(crate) fn cloud_storage_path(&self) -> Result<PathBuf, String> {
        let config = self
            .config
            .as_ref()
            .ok_or("Configuration not loaded. Set Steam directory in Settings.")?;

        let accounts = vapourfly_core::steam::detect_accounts(&config.steam_dir)
            .map_err(|e| format!("Failed to detect Steam accounts: {e}"))?;

        let selected = vapourfly_core::steam::select_account(&accounts, config.account.as_deref())
            .map_err(|e| format!("Failed to select account: {e}"))?;

        Ok(vapourfly_core::steam::cloud_storage_path(
            &config.steam_dir,
            &selected.steam_id64,
        ))
    }

    /// Current scan fingerprint — used at poll time to detect scan-config
    /// drift (steam_dir, account, fixtures, offline changed mid-scan).
    /// Steam dir + account used for a scan (config, else detection, else the
    /// conventional `~/.steam/steam` fallback).
    pub(crate) fn scan_inputs(&self) -> (PathBuf, Option<String>) {
        let steam_dir = self
            .config
            .as_ref()
            .map(|c| c.steam_dir.clone())
            .or_else(vapourfly_core::config::VapourflyConfig::detect_steam_dir)
            .unwrap_or_else(|| {
                dirs::home_dir()
                    .unwrap_or_default()
                    .join(".steam")
                    .join("steam")
            });
        (
            steam_dir,
            self.config.as_ref().and_then(|c| c.account.clone()),
        )
    }

    pub(crate) fn current_scan_fingerprint(&self) -> String {
        let (steam_dir, account) = self.scan_inputs();
        format!(
            "scan:dir={}:acct={}:fix={}:offline={}",
            steam_dir.display(),
            account.as_deref().unwrap_or(""),
            self.fixtures_path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            self.offline_mode
        )
    }

    /// Unwrap a result, routing the error message to the UI error banner.
    pub(crate) fn ok_or_err<T>(&mut self, result: Result<T, String>) -> Option<T> {
        match result {
            Ok(v) => Some(v),
            Err(e) => {
                self.error = Some(e);
                None
            }
        }
    }

    // Job-input fingerprints, built identically at job start and at poll time
    // so any input change mid-job invalidates the in-flight result.

    /// True when CDN fetches are banned (demo mode or offline mode).
    pub(crate) fn demo_or_offline(&self) -> bool {
        self.ui_demo || self.offline_mode
    }

    /// Reload source cache statuses from disk.
    pub(crate) fn reload_source_statuses(&mut self) {
        self.source_statuses = vapourfly_api::enrichment::source_status(&self.cache_dir);
    }

    pub(crate) fn load_collections_from_cloud(&self) -> Result<Vec<SteamCollection>, String> {
        let cloud_path = self.cloud_storage_path()?;
        if !cloud_path.exists() {
            return Ok(Vec::new());
        }

        let cloud = read_cloud_storage(&cloud_path)
            .map_err(|e| format!("Failed to read cloud storage: {e}"))?;
        read_user_collections(&cloud).map_err(|e| format!("Failed to read collections: {e}"))
    }

    pub(crate) fn refresh_backups(&mut self) {
        if self.ui_demo {
            return;
        }
        if let Ok(cloud) = self.cloud_storage_path() {
            match list_backups(&cloud) {
                Ok(list) => self.backups = list,
                Err(e) => self.error = Some(format!("Failed to list backups: {e}")),
            }
        }
    }

    pub(crate) fn export_collections(&self) -> Result<(), String> {
        if self.collections_export_path.trim().is_empty() {
            return Err("Choose an export path before exporting.".into());
        }

        let collections = self.load_collections_from_cloud()?;
        let json = serde_json::to_string_pretty(&collections)
            .map_err(|e| format!("Failed to serialize collections: {e}"))?;
        std::fs::write(self.collections_export_path.trim(), json)
            .map_err(|e| format!("Failed to write collections export: {e}"))
    }

    /// Load manual overrides from the configured path. In --ui-demo mode this
    /// is the demo temp root; otherwise the platform default path. Keeps demo
    /// mode from reading the user's real overrides file.
    #[cfg(test)]
    pub(crate) fn manual_overrides(&self) -> ManualOverrides {
        match &self.manual_overrides_path {
            Some(p) => vapourfly_core::junk::load_manual_overrides_or_default(p),
            None => load_default_manual_overrides(),
        }
    }

    /// Confirm-only restore: no dry-run job. Confirm then [`execute_backup_restore`].
    pub(crate) fn begin_backup_restore(&mut self, path: PathBuf) {
        if self.ui_demo {
            self.error = Some(
                "Write actions are disabled in demo mode (--ui-demo). \
                 Run without --ui-demo to modify Steam files."
                    .into(),
            );
            return;
        }
        self.dry_run_plan = None;
        self.dry_run_loading = false;
        self.dry_run_error = None;
        self.dry_run_job_id = None;
        self.pending_action = Some(PendingAction::BackupRestore(path));
        self.show_confirm_dialog = true;
    }
}
