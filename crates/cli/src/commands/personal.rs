//! Personal account data handlers: profile, preferences, progress, achievements, activity.

use crate::cli::*;
use crate::commands::*;

pub(crate) fn activity_json(
    snapshot: &vapourfly_api::activity::ActivitySnapshot,
) -> Result<String, serde_json::Error> {
    let mut value = serde_json::to_value(snapshot)?;
    let serde_json::Value::Object(ref mut object) = value else {
        unreachable!("ActivitySnapshot always serializes as an object");
    };
    object.insert(
        "freshness".into(),
        serde_json::json!({
            "owned": if snapshot.owned.stale() { "stale/limited" } else { "fresh" },
            "recent": if snapshot.recent.stale() { "stale/limited" } else { "fresh" },
        }),
    );
    serde_json::to_string_pretty(&value)
}

pub(crate) fn activity_status(snapshot: &vapourfly_api::activity::ActivitySnapshot) -> String {
    format!(
        "Owned: {}; Recent: {}",
        section_status(&snapshot.owned),
        section_status(&snapshot.recent)
    )
}

pub(crate) fn section_status(section: &vapourfly_api::activity::ActivitySection) -> String {
    let availability = match section.availability {
        vapourfly_api::activity::Availability::Available => "available",
        vapourfly_api::activity::Availability::Empty => "empty",
        vapourfly_api::activity::Availability::Incomplete => "incomplete",
        vapourfly_api::activity::Availability::RestrictedOrUnavailable => "restricted",
        vapourfly_api::activity::Availability::Unauthorized => "unauthorized",
        vapourfly_api::activity::Availability::RateLimited => "rate-limited",
        vapourfly_api::activity::Availability::TransportFailure => "transport-failure",
        vapourfly_api::activity::Availability::Malformed => "malformed",
        vapourfly_api::activity::Availability::HttpError => "http-error",
    };
    let freshness = if section.stale() {
        "stale/limited"
    } else {
        "fresh"
    };
    format!("{availability}; {freshness}")
}

pub(crate) fn selected_preference_account(
    cli: &Cli,
) -> Result<steam::SteamAccount, Box<dyn std::error::Error>> {
    Ok(personal_context(cli)?.account)
}

pub(crate) fn cmd_profile(
    cli: &Cli,
    format: OutputFormat,
) -> Result<(), Box<dyn std::error::Error>> {
    profile_with_paths(cli, format, &PersonalPaths::default())
}

pub(crate) fn profile_with_paths(
    cli: &Cli,
    format: OutputFormat,
    paths: &PersonalPaths,
) -> Result<(), Box<dyn std::error::Error>> {
    let resolved = cli.resolved_config()?;
    let account = selected_preference_account(cli)?;
    let scan = vapourfly_api::workflow::prepare(&vapourfly_api::workflow::WorkflowOptions {
        steam_dir: resolved.steam_dir,
        account: Some(account.steam_id64.clone()),
        fixtures: cli.fixtures.clone(),
        junk_mode: JunkMode::Default,
        offline: true,
        cache_root: Some(paths.cache.clone()),
    })?;
    if scan.account != account.account_name {
        return Err("Scan does not match the selected account".into());
    }
    let profile = personal_evidence_for_scan(cli, &scan, paths)?.profile;
    match format {
        OutputFormat::Json => println!("{}", serde_json::to_string_pretty(&profile)?),
        OutputFormat::Table => {
            println!("Top Tags ({})", profile.steam_id64);
            println!("{}", profile.activity_status);
            println!("{}", profile.taste.explanation);
            for item in &profile.traits {
                println!(
                    "Playstyle: {} — {}",
                    item.label,
                    if item.supported {
                        "supported"
                    } else {
                        "insufficient evidence"
                    }
                );
                println!("  Rule: {}", item.rule);
                for (label, examples) in [
                    ("Supporting", &item.supporting),
                    ("Contrary", &item.contrary),
                    ("Unknown", &item.unknown),
                ] {
                    println!("  {label}: {} titles", examples.len());
                    for example in examples {
                        println!(
                            "    {} [{}]: {}",
                            example.name, example.app_id, example.evidence
                        );
                    }
                }
            }
            println!(
                "Coverage: {:?}; as of {}",
                profile.taste.coverage, profile.taste.as_of
            );
            for (label, tags) in [
                ("Long-term", &profile.taste.long_term),
                ("Recent", &profile.taste.recent),
            ] {
                println!("{label}:");
                for tag in tags {
                    println!(
                        "  {} ({:?}): {:.1}% strength; {:.2}x library-relative lift",
                        tag.tag,
                        tag.kind,
                        tag.strength * 100.0,
                        tag.library_relative_lift
                    );
                    for title in &tag.supporting_titles {
                        println!(
                            "    {} [{}]: lifetime={}m recent={}m last={:?} interested={}; metadata={:?}; activity={:?}",
                            title.name,
                            title.app_id,
                            title.lifetime_minutes,
                            title.recent_minutes,
                            title.last_played_at,
                            title.interested,
                            title.metadata_sources,
                            title.activity
                        );
                    }
                }
            }
        }
    }
    Ok(())
}

pub(crate) fn cmd_preferences(
    cli: &Cli,
    action: &PreferenceAction,
) -> Result<(), Box<dyn std::error::Error>> {
    run_preference_action(
        cli,
        action,
        &config::default_preferences_dir(),
        chrono::Utc::now().timestamp(),
    )
}

pub(crate) fn run_preference_action(
    cli: &Cli,
    action: &PreferenceAction,
    root: &Path,
    now: i64,
) -> Result<(), Box<dyn std::error::Error>> {
    use vapourfly_core::preferences;
    let account = selected_preference_account(cli)?;
    match action {
        PreferenceAction::List { format } => {
            let prefs = preferences::load(root, &account.steam_id64)?;
            match format {
                OutputFormat::Json => println!("{}", serde_json::to_string_pretty(&prefs)?),
                OutputFormat::Table => {
                    println!("Local preferences (Not now expires after 30 days; no Steam writes):");
                    for (id, p) in prefs {
                        println!("{id}: {}", p.label(now));
                    }
                }
            }
        }
        PreferenceAction::Set { app_id, choice } => {
            let resolved = cli.resolved_config()?;
            let scan = steam::scan_library(&steam::ScanOptions {
                steam_dir: resolved.steam_dir,
                account: Some(account.steam_id64.clone()),
                fixtures: cli.fixtures.clone(),
            })?;
            if !scan.games.iter().any(|g| g.app_id == *app_id) {
                return Err("AppID is not in the selected account's Library".into());
            }
            preferences::set(
                root,
                &account.steam_id64,
                *app_id,
                Some((*choice).into()),
                now,
            )?;
            println!("Local preference updated.");
        }
        PreferenceAction::Reset { app_id } => {
            preferences::set(root, &account.steam_id64, *app_id, None, now)?;
            println!("Local preference reset.");
        }
        PreferenceAction::ResetAll { confirm } => {
            if !confirm {
                return Err("Reset all requires --confirm".into());
            }
            preferences::reset_all(root, &account.steam_id64)?;
            println!("Selected account's local preferences reset.");
        }
    }
    Ok(())
}

pub(crate) struct PersonalPaths {
    pub(crate) cache: PathBuf,
    pub(crate) story: PathBuf,
    pub(crate) preferences: PathBuf,
    pub(crate) playlists: PathBuf,
}

impl Default for PersonalPaths {
    fn default() -> Self {
        Self {
            cache: config::default_cache_dir(),
            story: config::default_story_dir(),
            preferences: config::default_preferences_dir(),
            playlists: config::default_playlists_dir(),
        }
    }
}

pub(crate) struct PersonalLibraryEvidence {
    pub(crate) preferences: vapourfly_core::preferences::Preferences,
    pub(crate) progress: std::collections::BTreeMap<u32, vapourfly_core::progress::Summary>,
    pub(crate) profile: vapourfly_api::profile::AccountProfile,
    pub(crate) now: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PersonalSelectionError {
    Discovery,
    Selection,
}

impl std::fmt::Display for PersonalSelectionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Discovery => "Could not read Steam accounts; check the selected Steam directory",
            Self::Selection => {
                "Could not select a Steam account; pass --account with a name from the Steam client"
            }
        })
    }
}

impl std::error::Error for PersonalSelectionError {}

pub(crate) fn inventory_with_paths(
    cli: &Cli,
    format: OutputFormat,
    paths: &PersonalPaths,
) -> Result<(), Box<dyn std::error::Error>> {
    let ctx = personal_context(cli)?;
    let selected = &ctx.account;
    let inventory = vapourfly_api::personal_data::inspect(
        &vapourfly_api::cache::DiskCache::new(&paths.cache),
        &paths.story,
        &paths.preferences,
        &selected.steam_id64,
    )?;
    let configured = ctx.config.steam_api_key.is_some();
    let refresh = if cli.offline {
        "disabled offline"
    } else if configured {
        "explicit activity/achievement refresh available; provider permission/visibility still required"
    } else {
        "requires an authorized Steam Web API key"
    };
    match format {
        OutputFormat::Json => println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::json!({
                "inventory": inventory,
                "steam_key_configured": configured,
                "refresh": refresh,
                "local_selection_grants_remote_permission": false,
                "read_only": true,
            }))?
        ),
        OutputFormat::Table => {
            println!("Selected-account personal storage (read-only; no network)");
            for line in inventory.summary() {
                println!("{line}");
            }
            println!("Steam key configured: {configured}; refresh: {refresh}");
            println!(
                "Local account selection does not grant remote permission. Shared metadata, Playlists, settings and Steam contents are separate."
            );
        }
    }
    Ok(())
}

#[derive(Clone, Copy, clap::ValueEnum)]
pub(crate) enum PersonalClearScope {
    Cached,
    Authored,
}

impl From<PersonalClearScope> for vapourfly_api::personal_data::ClearScope {
    fn from(scope: PersonalClearScope) -> Self {
        match scope {
            PersonalClearScope::Cached => Self::Cached,
            PersonalClearScope::Authored => Self::Authored,
        }
    }
}

pub(crate) fn clear_personal_with_paths(
    cli: &Cli,
    scope: PersonalClearScope,
    confirm: bool,
    paths: &PersonalPaths,
) -> Result<(), Box<dyn std::error::Error>> {
    let ctx = personal_context(cli)?;
    let selected = &ctx.account;
    let plan = vapourfly_api::personal_data::prepare_clear(
        &vapourfly_api::cache::DiskCache::new(&paths.cache),
        &paths.story,
        &paths.preferences,
        &selected.steam_id64,
        scope.into(),
    )?;
    println!("{}", plan.scope.warning());
    for line in plan.inventory.summary() {
        println!("{line}");
    }
    println!("Shared metadata, saved Playlists, settings and Steam files are unchanged.");
    if confirm {
        plan.clear()?;
        println!(
            "Personal cleanup complete. Subsequent profile/ranking commands reload local evidence."
        );
    } else {
        println!("Preview only; no records removed. Re-run with --confirm to clear this scope.");
    }
    Ok(())
}

pub(crate) fn cmd_progress(
    cli: &Cli,
    app_id: Option<u32>,
    story: Option<StoryAction>,
    filter: ProgressFilter,
    format: OutputFormat,
) -> Result<(), Box<dyn std::error::Error>> {
    let ctx = cli.context()?;
    let resolved = ctx.config;
    let selected = &ctx.account;
    let scan = steam::scan_library(&steam::ScanOptions {
        steam_dir: resolved.steam_dir,
        account: Some(selected.steam_id64.clone()),
        fixtures: cli.fixtures.clone(),
    })?;
    if app_id.is_some_and(|id| !scan.games.iter().any(|g| g.app_id == id)) {
        return Err("AppID is not in the selected account's local Library".into());
    }
    let story_root = config::default_story_dir();
    if let (Some(id), Some(action)) = (app_id, story) {
        vapourfly_core::progress::set_story_completed(
            &story_root,
            &selected.steam_id64,
            id,
            matches!(action, StoryAction::Completed),
        )?;
    }
    let cache = vapourfly_api::cache::DiskCache::new(config::default_cache_dir());
    let progress = vapourfly_api::achievements::library_progress(
        &cache,
        &story_root,
        &selected.steam_id64,
        &scan.games,
    )?;
    let rows: Vec<_> = scan
        .games
        .iter()
        .filter_map(|game| {
            let summary = progress.get(&game.app_id)?;
            (app_id.is_none_or(|id| id == game.app_id) && summary.matches(filter.into()))
                .then_some((game.app_id, summary))
        })
        .collect();
    match format {
        OutputFormat::Table => {
            println!(
                "Progress evidence: {}/{} games; near-perfect uses fresh authoritative 90%..<100%; story marks are local",
                progress
                    .values()
                    .filter(|p| p.achievements.is_some())
                    .count(),
                progress.len()
            );
            for (id, summary) in rows {
                println!("{id}: {}", summary.label());
            }
        }
        OutputFormat::Json => {
            let rows: Vec<_> = rows
                .into_iter()
                .map(|(id, summary)| serde_json::json!({"app_id":id,"progress":summary}))
                .collect();
            println!("{}", serde_json::to_string_pretty(&rows)?);
        }
    }
    Ok(())
}

pub(crate) fn cmd_achievements(
    cli: &Cli,
    app_id: u32,
    refresh: bool,
    format: OutputFormat,
) -> Result<(), Box<dyn std::error::Error>> {
    let ctx = cli.context()?;
    let resolved = ctx.config;
    let selected = &ctx.account;
    let scan = steam::scan_library(&steam::ScanOptions {
        steam_dir: resolved.steam_dir.clone(),
        account: Some(selected.steam_id64.clone()),
        fixtures: cli.fixtures.clone(),
    })?;
    if !scan.games.iter().any(|g| g.app_id == app_id) {
        return Err("AppID is not in the selected account's local Library".into());
    }
    let cache = vapourfly_api::cache::DiskCache::new(vapourfly_core::config::default_cache_dir());
    let progress = if refresh {
        vapourfly_api::achievements::refresh(
            &cache,
            &vapourfly_api::http::HttpClient::new(),
            resolved.steam_api_key.as_deref(),
            &selected.steam_id64,
            app_id,
            cli.offline,
            &vapourfly_api::activity::RefreshControl::default(),
        )?
    } else {
        vapourfly_api::achievements::load(&cache, &selected.steam_id64, app_id)?
    };
    match format {
        OutputFormat::Table => {
            let summary = progress.as_ref().map_or_else(
                || "Steam achievements: unknown / not fetched".into(),
                vapourfly_api::achievements::Progress::summary,
            );
            println!("{summary}");
        }
        OutputFormat::Json => {
            let output = progress.as_ref().map(|p| serde_json::json!({
                "app_id": p.app_id, "status": p.status, "total": p.total, "unlocked": p.unlocked,
                "percentage": p.percentage(), "perfected": p.perfected(), "stale": p.stale(),
                "checked_at": p.checked_at, "fetched_at": p.fetched_at, "source": "Steam user-key API",
            }));
            println!("{}", serde_json::to_string_pretty(&output)?);
        }
    }
    Ok(())
}

pub(crate) fn cmd_achievement_coverage(
    cli: &Cli,
    app_id: Option<u32>,
    limit: usize,
    refresh: bool,
    format: OutputFormat,
) -> Result<(), Box<dyn std::error::Error>> {
    use vapourfly_api::achievements;
    let ctx = cli.context()?;
    let resolved = ctx.config;
    let selected = &ctx.account;
    let scan = steam::scan_library(&steam::ScanOptions {
        steam_dir: resolved.steam_dir.clone(),
        account: Some(selected.steam_id64.clone()),
        fixtures: cli.fixtures.clone(),
    })?;
    let cache = vapourfly_api::cache::DiskCache::new(config::default_cache_dir());
    let activity = vapourfly_api::activity::load(&cache, &selected.steam_id64)?;
    let recent = activity
        .as_ref()
        .map_or(&[][..], |snapshot| snapshot.recent.games.as_slice());
    let ids = achievements::active_app_ids(&scan.games, recent, app_id, limit)?;
    let coverage = if refresh {
        achievements::refresh_batch(
            &cache,
            &vapourfly_api::http::HttpClient::new(),
            resolved.steam_api_key.as_deref(),
            &selected.steam_id64,
            achievements::BatchOptions {
                app_ids: &ids,
                limit,
                force: true,
                offline: cli.offline,
            },
            &vapourfly_api::activity::RefreshControl::default(),
        )?
        .0
    } else {
        achievements::batch_status(&cache, &selected.steam_id64, &ids)?
    };
    let output = achievement_coverage_output(&coverage, format)?;
    println!("{output}");
    Ok(())
}

pub(crate) fn achievement_coverage_output(
    coverage: &vapourfly_api::achievements::BatchSummary,
    format: OutputFormat,
) -> Result<String, serde_json::Error> {
    match format {
        OutputFormat::Json => serde_json::to_string_pretty(coverage),
        OutputFormat::Table => Ok(format!(
            "Steam achievements (user-key API): {} selected; {} available; {} stale; {} unavailable; {} missing; {} attempted; {} pending; stop {:?}",
            coverage.selected,
            coverage.available,
            coverage.stale,
            coverage.unavailable,
            coverage.missing,
            coverage.attempted,
            coverage.pending,
            coverage.stop_reason,
        )),
    }
}

pub(crate) fn cmd_account_activity(
    cli: &Cli,
    refresh: bool,
    format: OutputFormat,
) -> Result<(), Box<dyn std::error::Error>> {
    let ctx = cli.context()?;
    let selected = &ctx.account;
    let cache = vapourfly_api::cache::DiskCache::new(vapourfly_core::config::default_cache_dir());
    let snapshot = if refresh {
        let control = vapourfly_api::activity::RefreshControl::default();
        vapourfly_api::activity::refresh(
            &cache,
            &vapourfly_api::http::HttpClient::new(),
            vapourfly_core::config::resolve_steam_api_key().as_deref(),
            &selected.steam_id64,
            cli.offline,
            &control,
        )?
    } else {
        vapourfly_api::activity::load(&cache, &selected.steam_id64)?
    };
    let Some(snapshot) = snapshot else {
        return Err("No account activity snapshot is cached; configure a Steam Web API key and run without --offline.".into());
    };
    match format {
        OutputFormat::Table => {
            println!("Account activity snapshot:");
            println!("{}", activity_status(&snapshot));
        }
        OutputFormat::Json => println!("{}", activity_json(&snapshot)?),
    }
    Ok(())
}
