use super::*;

/// Settings edit values as config updates: trimmed, with empty meaning
/// "remove the key so the next layer (env, detection, default) applies".
pub(crate) fn settings_fields(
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

impl VapourflyApp {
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
            self.settings_save_msg =
                Some("Failed to save: Backups to keep must be a whole number, 0 or more.".into());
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
}
