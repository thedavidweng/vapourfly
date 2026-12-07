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
#[cfg(test)]
mod tests;

pub(crate) use jobs_poll::*;
pub(crate) use library_projection::*;
pub(crate) use personal::*;
pub(crate) use playlists::*;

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
    // Core state
    pub(crate) scan_result: Option<ScanResult>,
    pub(crate) current_view: View,
    pub(crate) loading: bool,
    pub(crate) error: Option<String>,
    pub(crate) success_msg: Option<String>,
    pub(crate) fixtures_path: Option<PathBuf>,

    /// Demo mode (`--ui-demo`): deterministic fixture data, no real Steam writes.
    pub(crate) ui_demo: bool,

    /// Whether the once-per-launch automatic background populate (ADR-0009)
    /// has been kicked off after the first successful scan.
    pub(crate) auto_populate_started: bool,

    /// Light or dark visual system (ADR-0006).
    pub(crate) theme_mode: ThemeMode,

    // Config
    pub(crate) config: Option<VapourflyConfig>,

    /// Optional override for the playlist store directory (tests inject a temp dir).
    pub(crate) playlist_store_dir: Option<PathBuf>,
    /// Cache directory (temp dir in --ui-demo mode, default otherwise).
    pub(crate) cache_dir: PathBuf,
    pub(crate) story_dir: PathBuf,
    pub(crate) preferences_dir: PathBuf,
    pub(crate) preferences_generation: u64,
    pub(crate) progress_filter: vapourfly_core::progress::Filter,
    /// Optional override for the manual overrides JSON path. In --ui-demo mode
    /// this points inside the demo temp root so the real platform default path
    /// is never read.
    pub(crate) manual_overrides_path: Option<PathBuf>,
    /// Root of the --ui-demo temp tree (unique per launch). `None` outside demo.
    /// Kept so tests can assert demo I/O stays inside this root.
    #[allow(dead_code)]
    pub(crate) demo_root: Option<PathBuf>,

    // Library view
    pub(crate) search_query: String,
    /// When true, only installed games appear in the grid.
    pub(crate) filter_installed_only: bool,
    /// When true, hidden games are excluded.
    pub(crate) filter_not_hidden: bool,
    /// When true, junk-flagged games are excluded.
    pub(crate) filter_not_junk: bool,
    /// Advanced filter: genre text match (case-insensitive substring).
    pub(crate) filter_genre: String,
    /// Advanced filter: tag text match (RAWG tags or IGDB keywords).
    pub(crate) filter_tag: String,
    /// Advanced filter: ProtonDB tier threshold (show games at or above).
    pub(crate) filter_proton_tier: Option<ProtonTier>,
    /// Advanced filter: only games with full controller support (PCGW).
    pub(crate) filter_deck_compatible: bool,
    /// Advanced filter: only games with full controller support (alias).
    pub(crate) filter_controller_full: bool,
    /// Advanced filter: only unplayed games (0 playtime minutes).
    pub(crate) filter_unplayed_only: bool,
    /// Advanced filter: HLTB completion range (min minutes).
    pub(crate) filter_hltb_min: String,
    /// Advanced filter: HLTB completion range (max minutes).
    pub(crate) filter_hltb_max: String,
    /// Advanced filter: playtime range (min minutes).
    pub(crate) filter_playtime_min: String,
    /// Advanced filter: playtime range (max minutes).
    pub(crate) filter_playtime_max: String,
    /// Advanced filter: sort key.
    pub(crate) library_sort_by: LibrarySort,
    /// Advanced filter: sort descending.
    pub(crate) library_sort_desc: bool,
    /// Quick view selector for the Library grid.
    pub(crate) library_quick_view: QuickView,
    /// Primary scope selector beside Library search.
    pub(crate) library_scope: LibraryScope,
    /// "Load more" pagination: how many games to show (incremented by 48).
    pub(crate) library_visible_count: usize,
    /// Selected game card AppID (enables Recommend without hover).
    pub(crate) library_selected_app_id: Option<u32>,
    /// Junk is a Library panel (not a sidebar destination).
    pub(crate) show_junk_panel: bool,

    // Junk panel (opened from Library)
    pub(crate) junk_mode: JunkModeChoice,
    pub(crate) junk_results: Vec<JunkDecision>,
    pub(crate) junk_selected: std::collections::HashSet<u32>,
    pub(crate) junk_collection_name: String,
    pub(crate) junk_show_all_evaluated: bool,

    // Recommendations view
    pub(crate) recommend_minutes: String,
    pub(crate) recommend_finish_short_game: bool,
    pub(crate) recommend_count: String,
    pub(crate) recommend_seed: String,
    pub(crate) recommend_deck: bool,
    pub(crate) recommend_installed_only: bool,
    pub(crate) recommend_results: Vec<Recommendation>,
    /// The `RecommendRequest` captured when the current preview was started,
    /// so Match % is computed against the submitted inputs (e.g. Deck mode)
    /// rather than the current inputs which may have changed mid-job.
    pub(crate) recommend_request_at_start: Option<RecommendRequest>,
    /// Selected recommendation AppID for "Why this pick?" panel.
    pub(crate) recommend_selected: Option<u32>,
    /// Steam collection names excluded from recommendations.
    pub(crate) recommend_exclude_collections: Vec<String>,

    // Playlists view
    pub(crate) playlist_import_path: String,
    pub(crate) playlist_export_path: String,
    pub(crate) playlist_share_code_input: String,
    pub(crate) playlist_share_code_output: Option<String>,
    pub(crate) playlist_edit_id: String,
    /// Whether the ID field should auto-generate from the name (until user
    /// manually edits the ID field).
    pub(crate) playlist_id_auto: bool,
    /// Bumped when the editor is adopted or reset so GPUI InputStates resync.
    pub(crate) playlist_edit_generation: u64,
    pub(crate) playlist_edit_name: String,
    pub(crate) playlist_edit_description: String,
    pub(crate) playlist_edit_app_ids: String,
    /// Optional JSON rules array. When non-empty, "Save Playlist" creates a
    /// rule-based playlist instead of a manual one.
    pub(crate) playlist_edit_rules: String,
    pub(crate) playlist_last_import: Option<PlaylistFile>,
    /// Snapshot of the editor contents as last loaded or saved, used only to
    /// detect unsaved edits. Unlike `playlist_last_import`, this follows Save.
    pub(crate) playlist_saved_edit: Option<PlaylistFile>,
    pub(crate) playlist_match_report: Option<PlaylistMatchReport>,
    /// Ids present in the local playlist store (for Load existing).
    pub(crate) playlist_store_ids: Vec<String>,
    /// Whether [`playlist_store_ids`] has been loaded at least once this session.
    pub(crate) playlist_store_ids_loaded: bool,
    /// Rail model: loaded metadata for each stored playlist.
    /// Keyed by id; value is Ok(PlaylistFile) or Err(error message).
    pub(crate) playlist_rail_entries: Vec<(String, std::result::Result<PlaylistFile, String>)>,
    /// Selected id in the Load existing combo (empty = none).
    pub(crate) playlist_load_selected: String,
    /// Master-detail: active tab in the right workspace (Games/Rules/Match).
    pub(crate) playlist_detail_tab: PlaylistDetailTab,
    /// Master-detail: game search query for Add/Remove in Games tab.
    pub(crate) playlist_game_search: String,
    /// Master-detail: show Advanced JSON editor instead of visual rules.
    pub(crate) playlist_show_advanced_json: bool,
    /// Whether the Advanced CSV editor is expanded in the Games tab.
    pub(crate) playlist_show_advanced_csv: bool,
    /// Visual rule editor: genre input for parameterized HasGenre rule.
    pub(crate) playlist_rule_genre: String,
    /// Visual rule editor: tag input for parameterized HasTag rule.
    pub(crate) playlist_rule_tag: String,
    /// Visual rule editor: HLTB max minutes input.
    pub(crate) playlist_rule_hltb_max: String,
    /// Visual rule editor: ProtonDB tier for parameterized ProtonAtLeast rule.
    pub(crate) playlist_rule_proton_tier: Option<ProtonTier>,
    /// Visual rule editor: playtime min for PlaytimeBetween rule.
    pub(crate) playlist_rule_playtime_min: String,
    /// Visual rule editor: playtime max for PlaytimeBetween rule.
    pub(crate) playlist_rule_playtime_max: String,
    /// Visual rule editor: rating minimum for RatingAtLeast rule (0.0–5.0).
    pub(crate) playlist_rule_rating_min: String,
    /// Master-detail: pending duplicate-ID replacement (for confirm dialog).
    pub(crate) playlist_dup_id_confirm: Option<(String, PlaylistFile)>,
    /// Master-detail: active match sub-tab (Owned / Missing).
    pub(crate) playlist_match_sub_tab: PlaylistMatchTab,
    pub(crate) dynamic_template: String,
    pub(crate) dynamic_minutes: String,
    pub(crate) dynamic_count: String,
    pub(crate) editorial_mood: String,

    // Discover view (top-level; no longer nested under Playlists)
    pub(crate) discover_seed: String,
    pub(crate) discover_count: String,
    /// Last playlist generated from the Discover view (owned by Discover UI).
    pub(crate) discover_last_playlist: Option<PlaylistFile>,
    /// On-page Discover results with scores and reason codes.
    pub(crate) discover_results: Vec<DiscoverPick>,

    // Collections view
    pub(crate) collections: Vec<SteamCollection>,
    pub(crate) collections_export_path: String,

    // Setup / diagnostics (Settings view)
    pub(crate) setup_diagnostics: Option<String>,
    pub(crate) diagnostics_export_path: String,

    // Data Sources view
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

    // Backups (listed under Settings; not a top-level view)
    pub(crate) backups: Vec<BackupInfo>,

    // Settings view
    pub(crate) steam_dir_edit: String,
    pub(crate) account_edit: String,
    pub(crate) detected_accounts: Vec<SteamAccount>,
    pub(crate) account_list_msg: Option<String>,
    pub(crate) cc_edit: String,
    pub(crate) lang_edit: String,
    pub(crate) backup_retention_edit: String,
    /// Steam Web API key input (plain text — the key is shown in plaintext
    /// on Steam's own creation page; only *echoes* elsewhere are masked).
    pub(crate) steam_api_key_edit: String,
    /// The edit fields as last loaded from or saved to `config.toml`; Save
    /// is offered only when the fields differ from it.
    pub(crate) saved_settings: Vec<ConfigUpdate>,
    pub(crate) allow_steam_running: bool,
    pub(crate) settings_save_msg: Option<String>,

    // Write operations
    pub(crate) write_loading: bool,
    pub(crate) write_result: Option<Result<String, String>>,
    pub(crate) show_confirm_dialog: bool,
    pub(crate) pending_action: Option<PendingAction>,
    pub(crate) dry_run_plan: Option<vapourfly_core::write::PreviewedPlan>,
    pub(crate) dry_run_loading: bool,
    pub(crate) dry_run_error: Option<String>,

    // Cache refresh
    pub(crate) cache_refresh_loading: bool,
    pub(crate) cache_refresh_msg: Option<String>,

    // Background job runner (request IDs + stale-result protection)
    pub(crate) job_runner: JobRunner,
    /// Wakes the GPUI window after a background job completes. Tests use a no-op.
    pub(crate) repaint: RepaintHook,
    /// Whether insight rails should render below the main content (responsive
    /// layout: true at 1024–1279px window width). Updated each frame.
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
    /// Cached library snapshot (hydrated games, pre-junk-classification).
    /// Reused across frames when the fingerprint matches so the Library view
    /// does not re-hydrate from the disk cache every frame.
    pub(crate) prepared_snapshot: Option<PreparedLibrarySnapshot>,
    /// Prepare workers can outlive an app; their results belong only to its slot.
    pub(crate) prepare_result: Arc<JobSlot<PreparedLibrarySnapshot>>,
    /// JobId of an in-flight background library prepare.
    pub(crate) prepare_job_id: Option<JobTicket>,
    /// Fingerprint of the in-flight prepare (to set on the snapshot).
    pub(crate) prepare_fingerprint: Option<u64>,
    /// Memoized `filtered_games` projection, keyed by
    /// `(snapshot fingerprint, filters, progress filter)`; `RefCell` because
    /// projection happens from `&self` render paths.
    pub(crate) projection_memo: RefCell<Option<(u64, Rc<Vec<Game>>)>>,
    /// Increments each time a cache refresh completes, so the library snapshot
    /// is invalidated and re-hydrated with the new cache data.
    pub(crate) cache_refresh_generation: u64,
    /// Monotonic counter incremented every time a new scan result is accepted
    /// (real scan or demo refresh). Unlike `scan_job_id` (which is `None`
    /// after a scan completes) or the game count (which can stay the same when
    /// only content changes — playtime, hidden state, collections), this
    /// always changes, so the prepare fingerprint reliably invalidates the
    /// cached snapshot. See [`VapourflyApp::library_prepare_fingerprint`].
    pub(crate) scan_generation: u64,

    // Loading flags for off-frame operations
    pub(crate) junk_preview_loading: bool,
    pub(crate) recommend_loading: bool,
    pub(crate) discover_loading: bool,
    pub(crate) dynamic_loading: bool,
    pub(crate) mood_loading: bool,
    pub(crate) playlist_match_loading: bool,

    // In-app update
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

/// Open a URL in the user's default system browser.
/// Falls back silently on unsupported platforms.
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

/// Format a Unix timestamp as a relative time ago string (e.g. "3 days ago").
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

/// Human-facing label for an enrichment source id (`igdb` → `IGDB`).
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

/// Credential readiness signal for the Data Sources table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CredentialSignal {
    /// IGDB/RAWG env credentials are present.
    Configured,
    /// IGDB/RAWG env credentials are missing.
    Missing,
    /// Live access is disabled pending the audited provider requirements.
    CacheOnly,
    /// Source never needs credentials.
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

/// Map a source id to its credential signal given current env state.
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

/// Whether a per-source refresh action should be enabled (credentials + offline).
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

/// Each entry is a (light, deep) duotone for the generated cover shown when
/// no Steam artwork is available — distinct per game without any network fetch.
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

/// Settings edit values as config updates: trimmed, with empty meaning
/// "remove the key so the next layer (env, detection, default) applies".
fn settings_fields(
    steam_dir: &str,
    account: &str,
    cc: &str,
    lang: &str,
    backup_retention: &str,
    steam_api_key: &str,
) -> Vec<ConfigUpdate> {
    [
        (ConfigField::SteamDir, steam_dir),
        (ConfigField::Account, account),
        (ConfigField::Cc, cc),
        (ConfigField::Lang, lang),
        (ConfigField::BackupRetentionCount, backup_retention),
        (ConfigField::SteamApiKey, steam_api_key),
    ]
    .into_iter()
    .map(|(field, value)| {
        let value = value.trim();
        (field, (!value.is_empty()).then(|| value.to_string()))
    })
    .collect()
}

pub(crate) fn unique_demo_root() -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let pid = std::process::id();
    std::env::temp_dir().join(format!("vapourfly-ui-demo-{nanos}-{pid}"))
}

/// Lightweight metadata extracted from a Game for rendering recommendation
/// cards without keeping a borrow on the scan result.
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

/// Deck badge when PCGW reports full controller support (hydrated cache only).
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

    /// Steam dir from config, falling back to auto-detection — except in
    /// --ui-demo mode, which must never detect the real Steam install.
    pub(crate) fn detected_steam_dir(&self) -> Option<PathBuf> {
        let configured = self.config.as_ref().map(|c| c.steam_dir.clone());
        if self.ui_demo {
            configured
        } else {
            configured.or_else(VapourflyConfig::detect_steam_dir)
        }
    }

    pub(crate) fn run_setup_diagnostics(&mut self) {
        let steam_dir = self.detected_steam_dir();

        let mut lines = vec!["Vapourfly Setup Diagnostics".to_string()];

        match steam_dir {
            Some(dir) => {
                lines.push(format!("Steam dir: {}", redact_path(&dir)));

                let accounts = detect_accounts(&dir).unwrap_or_default();
                let selected = select_account(
                    &accounts,
                    self.config.as_ref().and_then(|c| c.account.as_deref()),
                )
                .ok();
                lines.push(format!("Accounts: {} detected", accounts.len()));
                if let Some(acc) = selected {
                    lines.push(format!(
                        "Selected: {} (***) [{}]",
                        acc.persona_name,
                        display::mask_id(&acc.steam_id64)
                    ));

                    let cloud_path =
                        vapourfly_core::steam::cloud_storage_path(&dir, &acc.steam_id64);
                    lines.push(format!(
                        "Cloud storage: {}",
                        if cloud_path.exists() {
                            "available"
                        } else {
                            "not found"
                        }
                    ));
                } else {
                    lines.push("Cloud storage: (no account selected)".into());
                }

                let folders = detect_library_folders(&dir).unwrap_or_default();
                lines.push(format!("Libraries: {}", folders.len()));
            }
            None => {
                lines.push("Steam dir: (not detected)".into());
                lines.push("Hint: set Steam directory in Settings.".into());
            }
        }

        let cache_dir = &self.cache_dir;
        lines.push(format!("Cache root: {}", redact_path(cache_dir)));
        lines.push(String::new());
        lines.push("Credentials".into());
        lines.push(format!(
            "IGDB: {}",
            if self.has_igdb {
                "configured"
            } else {
                "not configured"
            }
        ));
        lines.push(format!(
            "RAWG: {}",
            if self.has_rawg {
                "configured"
            } else {
                "not configured"
            }
        ));

        if self.fixtures_path.is_some() {
            lines.push("Fixtures: enabled".into());
        }

        self.setup_diagnostics = Some(lines.join("\n"));
    }

    pub(crate) fn export_diagnostics(&self) -> Result<(), String> {
        if self.diagnostics_export_path.trim().is_empty() {
            return Err("Choose an export path before exporting diagnostics.".into());
        }

        // Sanitized environment summary (PRIVACY.md "Diagnostics Export"):
        // paths are always redacted in the GUI; accounts and library folders
        // are counts only. Demo mode never touches the real Steam install.
        let steam_dir = self.detected_steam_dir();
        let mut warnings: Vec<String> = Vec::new();
        let (steam_dir_str, account_count, library_folder_count) = match &steam_dir {
            Some(dir) => {
                let accounts = detect_accounts(dir).unwrap_or_default();
                if accounts.is_empty() {
                    warnings.push("no Steam accounts detected".into());
                }
                let folders = detect_library_folders(dir).unwrap_or_default();
                if folders.is_empty() {
                    warnings.push("no Steam library folders detected".into());
                }
                if let Ok(acc) = select_account(
                    &accounts,
                    self.config.as_ref().and_then(|c| c.account.as_deref()),
                ) {
                    let cloud_path =
                        vapourfly_core::steam::cloud_storage_path(dir, &acc.steam_id64);
                    if !cloud_path.exists() {
                        warnings.push("cloud storage file not found for selected account".into());
                    }
                }
                (Some(redact_path(dir)), accounts.len(), folders.len())
            }
            None => {
                warnings.push("Steam directory not detected".into());
                (None, 0, 0)
            }
        };

        let diagnostics = serde_json::json!({
            "version": env!("CARGO_PKG_VERSION"),
            "platform": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
            "steam_dir": steam_dir_str,
            "accounts_detected": account_count,
            "library_folders": library_folder_count,
            "cache_dir": redact_path(&self.cache_dir),
            "sources": {
                "IGDB": if self.has_igdb { "configured" } else { "not configured" },
                "RAWG": if self.has_rawg { "configured" } else { "not configured" },
            },
            "warnings": warnings,
            "timestamp": chrono::Utc::now().to_rfc3339(),
        });

        let json = serde_json::to_string_pretty(&diagnostics)
            .map_err(|e| format!("Failed to serialize diagnostics: {e}"))?;
        std::fs::write(self.diagnostics_export_path.trim(), json)
            .map_err(|e| format!("Failed to write diagnostics export: {e}"))
    }

    /// Backup retention for write commits: Settings edit field when valid,
    /// else resolved config, else write default. Keeps UI and write path aligned.
    pub(crate) fn backup_retention(&self) -> u32 {
        if let Ok(n) = self.backup_retention_edit.trim().parse::<u32>() {
            return n;
        }
        self.config
            .as_ref()
            .map(|c| c.backup_retention_count)
            .unwrap_or(vapourfly_core::write::DEFAULT_BACKUP_RETENTION)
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

    pub(crate) fn refresh_detected_accounts(&mut self) {
        if self.ui_demo {
            self.account_list_msg =
                Some("Account detection is disabled in demo mode (--ui-demo).".into());
            return;
        }
        let Some(steam_dir) = self.detected_steam_dir() else {
            self.error = Some("Steam directory not detected. Set it in Settings first.".into());
            return;
        };

        match detect_accounts(&steam_dir) {
            Ok(accounts) => {
                let count = accounts.len();
                self.detected_accounts = accounts;
                self.activity_account_id = None;
                self.account_list_msg = Some(format!("{count} account(s) detected."));
            }
            Err(e) => {
                self.error = Some(format!("Failed to detect Steam accounts: {e}"));
            }
        }
    }

    /// Load accounts for the sidebar profile without surfacing errors; a
    /// missing Steam install just leaves the profile on its placeholder.
    pub(crate) fn load_accounts_quietly(&mut self) {
        if self.ui_demo || !self.detected_accounts.is_empty() {
            return;
        }
        if let Some(steam_dir) = self.detected_steam_dir()
            && let Ok(accounts) = detect_accounts(&steam_dir)
        {
            self.detected_accounts = accounts;
            self.activity_account_id = None;
        }
    }

    /// The account Vapourfly acts for: the configured one (matched by
    /// SteamID64, account name or persona), else Steam's most recent login.
    /// An unmatched explicit selection must never expose another account.
    pub(crate) fn active_account(&self) -> Option<&SteamAccount> {
        if let Some(preferred) = self.config.as_ref().and_then(|c| c.account.as_deref()) {
            return self.detected_accounts.iter().find(|a| {
                a.steam_id64 == preferred
                    || a.account_name.eq_ignore_ascii_case(preferred)
                    || a.persona_name.eq_ignore_ascii_case(preferred)
            });
        }
        self.detected_accounts
            .iter()
            .find(|a| a.most_recent)
            .or_else(|| self.detected_accounts.first())
    }

    /// Steam's locally cached avatar for `account`, when the client has one.
    pub(crate) fn avatar_path(&self, account: &SteamAccount) -> Option<PathBuf> {
        if self.ui_demo {
            return None;
        }
        let path = self
            .detected_steam_dir()?
            .join("config")
            .join("avatarcache")
            .join(format!("{}.png", account.steam_id64));
        path.is_file().then_some(path)
    }

    /// The Settings edit fields as config updates (empty means unset).
    fn settings_now(&self) -> Vec<ConfigUpdate> {
        settings_fields(
            &self.steam_dir_edit,
            &self.account_edit,
            &self.cc_edit,
            &self.lang_edit,
            &self.backup_retention_edit,
            &self.steam_api_key_edit,
        )
    }

    /// Fields the user changed since the last load or save.
    pub(crate) fn changed_settings(&self) -> Vec<ConfigUpdate> {
        self.settings_now()
            .into_iter()
            .filter(|update| !self.saved_settings.contains(update))
            .collect()
    }

    pub(crate) fn settings_dirty(&self) -> bool {
        !self.changed_settings().is_empty()
    }

    pub(crate) fn save_settings(&mut self) {
        use vapourfly_core::config::apply_config_updates;

        if self.ui_demo {
            self.settings_save_msg =
                Some("Saving settings is disabled in demo mode (--ui-demo).".into());
            return;
        }

        let updates = self.changed_settings();
        if updates.is_empty() {
            self.settings_save_msg = Some("No changes to save.".into());
            return;
        }
        let bad_retention = updates.iter().any(|(field, value)| {
            *field == ConfigField::BackupRetentionCount
                && value.as_ref().is_some_and(|v| v.parse::<u32>().is_err())
        });
        if bad_retention {
            self.settings_save_msg = Some(
                "Failed to save: backup_retention_count: must be a non-negative integer".into(),
            );
            return;
        }

        if let Err(e) = apply_config_updates(&updates) {
            self.settings_save_msg = Some(format!("Failed to save: {e}"));
            return;
        }
        self.saved_settings = self.settings_now();

        let path = vapourfly_core::config::config_file_path();
        self.settings_save_msg = Some(match path {
            Some(p) => format!("Saved to {}", p.display()),
            None => "Saved.".into(),
        });
        self.config =
            VapourflyConfig::from_cli_and_env(vapourfly_core::config::CliOverrides::default()).ok();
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
