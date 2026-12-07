//! Administrative handlers: doctor, accounts, cache, sources, backup, diagnostics, settings.

use crate::cli::*;
use crate::commands::*;

pub(crate) fn cmd_doctor(cli: &Cli) -> Result<(), Box<dyn std::error::Error>> {
    let resolved = cli.resolved_config().ok();
    let steam_dir = resolved.as_ref().map(|config| config.steam_dir.clone());

    println!("Vapourfly Doctor");
    println!("================");

    if cli.verbose {
        println!("Version:       {VERSION}");
        println!("Git commit:    {GIT_HASH}");
        println!("Build date:    {BUILD_DATE}");
        println!();
    }

    match &steam_dir {
        Some(dir) => {
            if cli.verbose {
                println!("Steam dir:     {}", dir.display());
            } else {
                println!("Steam dir:     {}", steam::redact_path(dir));
            }

            let detected_users = steam::detect_accounts(dir).unwrap_or_default();
            let selected = steam::select_account(
                &detected_users,
                resolved
                    .as_ref()
                    .and_then(|config| config.account.as_deref()),
            )
            .ok();
            if detected_users.is_empty() {
                println!("Accounts:      not detected");
            } else {
                println!("Accounts:      detected");
            }
            if selected.is_some() {
                println!("Selected:      account detected");
            }

            let folders = steam::detect_library_folders(dir).unwrap_or_default();
            println!("Libraries:     {}", folders.len());
            if cli.verbose {
                for f in &folders {
                    println!("  - {}", f.display());
                }
            }

            if let Some(acc) = selected {
                let cloud_path = steam::cloud_storage_path(dir, &acc.steam_id64);
                if cloud_path.exists() {
                    println!("Cloud storage: available");
                } else {
                    println!("Cloud storage: not found");
                }

                let cache = vapourfly_api::cache::DiskCache::new(
                    vapourfly_core::config::default_cache_dir(),
                );
                match vapourfly_api::activity::load(&cache, &acc.steam_id64) {
                    Ok(Some(snapshot)) => {
                        println!("Activity:      cached snapshot");
                        println!("Activity:      {}", activity_status(&snapshot));
                    }
                    Ok(None) => println!("Activity:      no cached snapshot"),
                    Err(_) => println!("Activity:      cache unavailable"),
                }
            } else {
                println!("Cloud storage: (no account selected)");
            }

            let cache_dir = vapourfly_core::config::default_cache_dir();
            if cli.verbose {
                println!("Cache root:    {}", cache_dir.display());
            } else {
                println!("Cache root:    {}", steam::redact_path(&cache_dir));
            }
        }
        None => {
            println!("Steam dir:     (not detected)");
            println!("Hint: pass --steam-dir or set VAPOURFLY_STEAM_DIR");
        }
    }

    println!();
    println!("Credentials");
    println!("-----------");
    let (igdb_ok, rawg_ok) = credential_status();
    println!(
        "IGDB:          {}",
        if igdb_ok {
            "configured"
        } else {
            "not configured"
        }
    );
    println!(
        "RAWG:          {}",
        if rawg_ok {
            "configured"
        } else {
            "not configured"
        }
    );
    let steam_key_ok = vapourfly_core::config::resolve_steam_api_key().is_some();
    println!(
        "Steam Web API: {}",
        if steam_key_ok {
            "configured (instant name resolution)"
        } else {
            "not configured (local/cached names only; create a \
             free key at https://steamcommunity.com/dev/apikey and run \
             `vapourfly settings set steam_api_key <key>`)"
        }
    );

    if let Some(fixtures) = &cli.fixtures {
        if cli.verbose {
            println!("Fixtures:      {}", fixtures.display());
        } else {
            println!("Fixtures:      enabled");
        }
    }

    Ok(())
}

pub(crate) fn cmd_accounts_list(cli: &Cli) -> Result<(), Box<dyn std::error::Error>> {
    let resolved = cli.resolved_config()?;

    let detected_users = steam::detect_accounts(&resolved.steam_dir)?;
    let selected = steam::select_account(&detected_users, resolved.account.as_deref()).ok();

    for acc in &detected_users {
        let marker = if Some(&acc.steam_id64) == selected.map(|s| &s.steam_id64) {
            " *"
        } else {
            ""
        };
        println!("Steam account detected{marker}");
    }
    Ok(())
}

pub(crate) fn cmd_cache_refresh(
    cli: &Cli,
    source: String,
) -> Result<(), Box<dyn std::error::Error>> {
    let valid_sources = cache_refresh_valid_sources();
    if !valid_sources.contains(&source.as_str()) {
        return Err(format!(
            "Invalid source '{}'. Must be one of: {}",
            source,
            valid_sources.join(", ")
        )
        .into());
    }

    if cli.offline {
        return Err("Cannot refresh cache in offline mode.".into());
    }

    let steam_dir = cli.resolve_steam_dir()?;
    let scan_result = steam::scan_library(&steam::ScanOptions {
        steam_dir,
        account: cli.account.clone(),
        fixtures: cli.fixtures.clone(),
    })?;

    let cache = vapourfly_api::cache::DiskCache::new(vapourfly_core::config::default_cache_dir());

    let sources = if source == "all" {
        vapourfly_api::enrichment::ALL_SOURCES
            .iter()
            .map(|s| (*s).to_string())
            .collect()
    } else {
        vec![source.clone()]
    };

    let options = vapourfly_api::enrichment::EnrichmentOptions {
        sources,
        offline: false,
        force: true,
    };

    let mut games = scan_result.games;
    let summary = vapourfly_api::enrichment::enrich_games(&mut games, &cache, &options);

    println!("Cache refresh complete (source: {source})");
    println!("  Games processed: {}", summary.games_processed);
    println!("  Network fetches: {}", summary.network_fetches);
    println!("  Cache hits:      {}", summary.cache_hits);
    println!("  Errors:          {}", summary.errors.len());

    for stat in &summary.source_stats {
        println!(
            "  {}: {} refreshed, {} skipped, {} errors",
            stat.source, stat.entries_refreshed, stat.entries_skipped, stat.errors
        );
    }

    if !summary.errors.is_empty() {
        println!();
        println!("Errors (first 10):");
        for err in summary.errors.iter().take(10) {
            println!("  [{}:{}] {}", err.source, err.app_id, err.message);
        }
    }

    Ok(())
}

pub(crate) fn cmd_sources_status(
    _cli: &Cli,
    format: OutputFormat,
) -> Result<(), Box<dyn std::error::Error>> {
    let (igdb_configured, rawg_configured) = credential_status();
    let cache_root = vapourfly_core::config::default_cache_dir();
    let statuses = vapourfly_api::enrichment::source_status(&cache_root);

    match format {
        OutputFormat::Table => {
            println!(
                "{:<15} {:<15} {:<15} {:<8} {:<8} {:<10}",
                "Source", "Credentials", "Last Success", "Entries", "Stale", "Cached"
            );
            println!("{}", "-".repeat(75));
            for s in &statuses {
                let cred = credential_label(&s.name, igdb_configured, rawg_configured);
                let last = s.last_success.map_or_else(
                    || "n/a".into(),
                    |dt| dt.format("%Y-%m-%d %H:%M").to_string(),
                );
                let cached = if s.cache_dir_exists { "yes" } else { "no" };
                println!(
                    "{:<15} {:<15} {:<15} {:<8} {:<8} {:<10}",
                    s.name, cred, last, s.cache_entries, s.stale_entries, cached
                );
            }
        }
        OutputFormat::Json => {
            let json_sources: Vec<serde_json::Value> = statuses
                .iter()
                .map(|s| {
                    let cred = credential_label(&s.name, igdb_configured, rawg_configured);
                    serde_json::json!({
                        "name": s.name,
                        "credentials": cred,
                        "live_access_restriction": vapourfly_api::http::live_access_restriction(&s.name),
                        "last_success": s.last_success,
                        "cache_entries": s.cache_entries,
                        "stale_entries": s.stale_entries,
                        "cache_dir_exists": s.cache_dir_exists,
                    })
                })
                .collect();
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({ "sources": json_sources }))?
            );
        }
    }
    Ok(())
}

pub(crate) fn cmd_backup_list(
    cli: &Cli,
    format: OutputFormat,
) -> Result<(), Box<dyn std::error::Error>> {
    let cloud_path = cli.cloud_storage_path()?;
    let backups = steam::list_backups(&cloud_path)?;

    match format {
        OutputFormat::Table => {
            if backups.is_empty() {
                println!("No backups found.");
            } else {
                println!("{:<50} {:<20} {:<12}", "Path", "Created", "SHA256");
                println!("{}", "-".repeat(85));
                for backup in &backups {
                    let name = backup
                        .path
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default();
                    println!(
                        "{:<50} {:<20} {:<12}",
                        name,
                        backup.created_at.format("%Y%m%dT%H%M%SZ"),
                        &backup.sha256[..8]
                    );
                }
            }
        }
        OutputFormat::Json => {
            let json_backups: Vec<serde_json::Value> = backups
                .iter()
                .map(|b| {
                    serde_json::json!({
                        "path": b.path.display().to_string(),
                        "created_at": b.created_at,
                        "sha256": b.sha256,
                    })
                })
                .collect();
            println!("{}", serde_json::to_string_pretty(&json_backups)?);
        }
    }
    Ok(())
}

pub(crate) fn cmd_backup_restore(
    cli: &Cli,
    file: PathBuf,
    dry_run: bool,
    confirm: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    validate_write_flags(dry_run, confirm)?;
    let cloud_path = cli.cloud_storage_path()?;

    if dry_run {
        // Preview: show what would be restored without writing.
        let backup_bytes = std::fs::read(&file)
            .map_err(|e| format!("failed to read backup file {}: {e}", file.display()))?;
        let current_bytes = std::fs::read(&cloud_path).unwrap_or_default();
        let backup_hash = steam::compute_sha256(&backup_bytes);
        let current_hash = steam::compute_sha256(&current_bytes);
        println!("Dry run: restore backup");
        println!("  Backup:  {}", file.display());
        println!("  Target:  {}", cloud_path.display());
        println!("  Backup SHA-256:   {backup_hash}");
        println!("  Current SHA-256:  {current_hash}");
        if backup_hash == current_hash {
            println!("  (backup and current target are identical — no change)");
        }
        println!();
        println!("Dry run complete. No changes made.");
        return Ok(());
    }

    steam::check_write_safety(&cloud_path, cli.allow_steam_running)?;
    steam::restore_backup(&file, &cloud_path)?;
    println!(
        "Restored backup {} to {}",
        file.display(),
        cloud_path.display()
    );
    Ok(())
}

pub(crate) fn cmd_diagnostics_export(
    cli: &Cli,
    out: PathBuf,
) -> Result<(), Box<dyn std::error::Error>> {
    let (igdb_configured, rawg_configured) = credential_status();

    // Sanitized environment summary (PRIVACY.md "Diagnostics Export"):
    // paths are redacted unless --verbose; accounts and library folders are
    // reported as counts only, never as names or IDs.
    let steam_dir = cli.resolve_steam_dir().ok();
    let mut warnings: Vec<String> = Vec::new();

    let (steam_dir_str, account_count, library_folder_count) = match &steam_dir {
        Some(dir) => {
            let accounts = steam::detect_accounts(dir).unwrap_or_default();
            if accounts.is_empty() {
                warnings.push("no Steam accounts detected".into());
            }
            let folders = steam::detect_library_folders(dir).unwrap_or_default();
            if folders.is_empty() {
                warnings.push("no Steam library folders detected".into());
            }
            if let Ok(acc) = steam::select_account(&accounts, cli.account.as_deref()) {
                let cloud_path = steam::cloud_storage_path(dir, &acc.steam_id64);
                if !cloud_path.exists() {
                    warnings.push("cloud storage file not found for selected account".into());
                }
            }
            let dir_str = if cli.verbose {
                dir.display().to_string()
            } else {
                steam::redact_path(dir)
            };
            (Some(dir_str), accounts.len(), folders.len())
        }
        None => {
            warnings.push("Steam directory not detected".into());
            (None, 0, 0)
        }
    };

    let cache_dir = vapourfly_core::config::default_cache_dir();
    let cache_dir_str = if cli.verbose {
        cache_dir.display().to_string()
    } else {
        steam::redact_path(&cache_dir)
    };

    let diagnostics = serde_json::json!({
        "version": env!("CARGO_PKG_VERSION"),
        "platform": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "steam_dir": steam_dir_str,
        "accounts_detected": account_count,
        "library_folders": library_folder_count,
        "cache_dir": cache_dir_str,
        "sources": {
            "IGDB": if igdb_configured { "configured" } else { "not configured" },
            "RAWG": if rawg_configured { "configured" } else { "not configured" },
        },
        "warnings": warnings,
        "timestamp": chrono::Utc::now().to_rfc3339(),
    });

    let json = serde_json::to_string_pretty(&diagnostics)?;
    std::fs::write(&out, json)?;
    println!("Diagnostics exported to {}", out.display());
    Ok(())
}

pub(crate) fn cmd_settings_show(
    cli: &Cli,
    format: OutputFormat,
) -> Result<(), Box<dyn std::error::Error>> {
    let overrides = config::CliOverrides {
        steam_dir: cli.steam_dir.clone(),
        account: cli.account.clone(),
    };
    let cfg = VapourflyConfig::from_cli_and_env(overrides)?;
    let config_path = config::config_file_path();

    match format {
        OutputFormat::Table => {
            println!("Vapourfly Settings");
            println!("==================");
            if let Some(path) = &config_path {
                println!("Config file:    {}", path.display());
            } else {
                println!("Config file:    (platform config dir not available)");
            }
            println!();
            println!("{:<22} {}", "Steam dir:", cfg.steam_dir.display());
            println!(
                "{:<22} {}",
                "Account:",
                if cfg.account.is_some() {
                    "configured"
                } else {
                    "(auto)"
                },
            );
            println!("{:<22} {}", "Store country code:", cfg.cc);
            println!("{:<22} {}", "Store language:", cfg.lang);
            println!("{:<22} {}", "Backup retention:", cfg.backup_retention_count,);
            println!();
            println!("Credentials");
            println!("-----------");
            println!(
                "{:<22} {}",
                "IGDB:",
                if cfg.has_igdb_credentials {
                    "configured"
                } else {
                    "not configured"
                },
            );
            println!(
                "{:<22} {}",
                "RAWG:",
                if cfg.has_rawg_credentials {
                    "configured"
                } else {
                    "not configured"
                },
            );
            println!(
                "{:<22} {}",
                "Steam Web API key:",
                if cfg.steam_api_key.is_some() {
                    "configured"
                } else {
                    "not configured — create one at https://steamcommunity.com/dev/apikey"
                },
            );
            println!();
            println!(
                "Settable fields: steam_dir, account, cc, lang, backup_retention_count, \
                 steam_api_key"
            );
            println!("Use: vapourfly settings set <field> <value>");
            println!("     vapourfly settings unset <field>");
        }
        OutputFormat::Json => {
            let json = serde_json::json!({
                "config_file": config_path.map(|p| p.display().to_string()),
                "steam_dir": cfg.steam_dir.display().to_string(),
                "account": cfg.account.as_ref().map(|_| "configured"),
                "cc": cfg.cc,
                "lang": cfg.lang,
                "backup_retention_count": cfg.backup_retention_count,
                "has_igdb_credentials": cfg.has_igdb_credentials,
                "has_rawg_credentials": cfg.has_rawg_credentials,
                "has_steam_api_key": cfg.steam_api_key.is_some(),
            });
            println!("{}", serde_json::to_string_pretty(&json)?);
        }
    }
    Ok(())
}

pub(crate) fn cmd_settings_set(
    key: String,
    value: String,
) -> Result<(), Box<dyn std::error::Error>> {
    let field = ConfigField::from_key(&key).ok_or_else(|| {
        format!(
            "unknown field '{key}'. Valid fields: {}",
            ConfigField::all()
                .iter()
                .map(|f| f.as_key())
                .collect::<Vec<_>>()
                .join(", "),
        )
    })?;

    let normalised = field
        .normalise(&value)
        .map_err(|e| format!("invalid value for {key}: {e}"))?;
    config::set_config_field(field, &normalised)?;

    let path = config::config_file_path();
    // Configuration confirmations must not expose even a secret/identity suffix.
    let display_value = if matches!(field, ConfigField::SteamApiKey | ConfigField::Account) {
        "configured".to_owned()
    } else {
        normalised
    };
    println!("Set {key} = {display_value}");
    if let Some(path) = path {
        println!("  Written to {}", path.display());
    }
    Ok(())
}

pub(crate) fn cmd_settings_unset(key: String) -> Result<(), Box<dyn std::error::Error>> {
    let field = ConfigField::from_key(&key).ok_or_else(|| {
        format!(
            "unknown field '{key}'. Valid fields: {}",
            ConfigField::all()
                .iter()
                .map(|f| f.as_key())
                .collect::<Vec<_>>()
                .join(", "),
        )
    })?;

    config::unset_config_field(field)?;

    let path = config::config_file_path();
    println!("Unset {key}");
    if let Some(path) = path {
        println!("  Written to {}", path.display());
    }
    Ok(())
}
