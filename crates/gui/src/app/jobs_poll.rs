//! Background job orchestration: scans, enrichment, cache refreshes, write
//! plans, updater checks, and their polling.

use super::*;

pub(crate) static SCAN_RESULT: JobSlot<ScanResult> = JobSlot::new();
pub(crate) static WRITE_RESULT: JobSlot<String> = JobSlot::new();
pub(crate) static ENRICH_RESULT: JobSlot<vapourfly_api::enrichment::EnrichmentSummary> =
    JobSlot::new();
pub(crate) static ACTIVITY_RESULT: JobSlot<
    Result<Option<vapourfly_api::activity::ActivitySnapshot>, String>,
> = JobSlot::new();
pub(crate) type AchievementResult = (
    vapourfly_api::achievements::BatchSummary,
    Vec<vapourfly_api::achievements::Progress>,
);
pub(crate) static ACHIEVEMENT_RESULT: JobSlot<AchievementResult> = JobSlot::new();
pub(crate) static DRY_RUN_RESULT: JobSlot<vapourfly_core::write::PreviewedPlan> = JobSlot::new();
pub(crate) static JUNK_PREVIEW_RESULT: JobSlot<Vec<JunkDecision>> = JobSlot::new();
pub(crate) static RECOMMEND_RESULT: JobSlot<Vec<Recommendation>> = JobSlot::new();
pub(crate) static DISCOVER_RESULT: JobSlot<(Vec<DiscoverPick>, PlaylistFile)> = JobSlot::new();
pub(crate) static DYNAMIC_RESULT: JobSlot<GeneratorJobResult> = JobSlot::new();
pub(crate) static MOOD_RESULT: JobSlot<GeneratorJobResult> = JobSlot::new();
pub(crate) static PLAYLIST_MATCH_RESULT: JobSlot<PlaylistMatchReport> = JobSlot::new();
pub(crate) static UPDATE_CHECK_RESULT: JobSlot<Option<String>> = JobSlot::new();
pub(crate) static UPDATE_INSTALL_RESULT: JobSlot<()> = JobSlot::new();

pub(super) fn take_finished_job<T: Send + 'static>(
    slot: &JobSlot<T>,
    job_id: &mut Option<JobTicket>,
) -> Option<Result<T, String>> {
    let expected = (*job_id)?;
    let result = slot.take_if(expected)?;
    *job_id = None;
    Some(result)
}

fn selected_junk_decisions(
    junk_results: &[JunkDecision],
    junk_selected: &std::collections::HashSet<u32>,
) -> Vec<JunkDecision> {
    junk_results
        .iter()
        .filter(|decision| junk_selected.contains(&decision.app_id))
        .cloned()
        .collect()
}

/// Generate a [`WritePlan`] without executing it, so the GUI can display a
/// dry-run diff before the user confirms.
///
/// Rule-based Playlist Sync is resolved here (off the UI frame) using the
/// prepared library `games`: the rule playlist is matched against the library
/// to produce the owned AppID set, which is then turned into a write operation.
pub(crate) fn generate_dry_run_plan(
    cloud_path: PathBuf,
    action: &PendingAction,
    junk_results: &[JunkDecision],
    junk_selected: &std::collections::HashSet<u32>,
    collection_name: &str,
    recommend_results: &[Recommendation],
    games: &[Game],
) -> Result<vapourfly_core::write::PreviewedPlan, String> {
    match action {
        PendingAction::JunkApply => {
            let effective_junk = selected_junk_decisions(junk_results, junk_selected);
            if effective_junk.is_empty() {
                return Err("No junk candidates selected.".into());
            }
            let junk_app_ids = disposition::junk_app_ids_from_decisions(&effective_junk);
            actions::preview_junk_apply(collection_name, junk_app_ids, &cloud_path)
                .map_err(|e| format!("Failed to generate write plan: {e}"))
        }
        PendingAction::JunkHide => {
            let effective_junk = selected_junk_decisions(junk_results, junk_selected);
            if effective_junk.is_empty() {
                return Err("No junk candidates selected.".into());
            }
            let junk_app_ids = disposition::junk_app_ids_from_decisions(&effective_junk);
            actions::preview_junk_hide(junk_app_ids, &cloud_path)
                .map_err(|e| format!("Failed to generate write plan: {e}"))
        }
        PendingAction::RecommendCollection => {
            let app_ids: Vec<u32> = recommend_results.iter().map(|r| r.app_id).collect();
            actions::preview_recommend_collection(app_ids, &cloud_path)
                .map_err(|e| format!("Failed to generate write plan: {e}"))
        }
        PendingAction::PlaylistSync(pf) => {
            // Rule-Playlist → owned-AppID resolution is owned by the sync
            // verb (shared with the CLI); this runs off-frame in the dry-run
            // job so rules are never matched on the UI frame.
            let sync = actions::preview_playlist_sync(pf, Some(games), &cloud_path)
                .map_err(|e| format!("Failed to generate write plan: {e}"))?;
            match sync {
                Some(sync) => Ok(sync.plan),
                None => Err("No app IDs to sync.".into()),
            }
        }
        PendingAction::BackupRestore(_) => {
            Err("Backups are restored directly; there's no preview.".into())
        }
    }
}

pub(crate) fn execute_backup_restore(
    backup_path: PathBuf,
    cloud_path: PathBuf,
    allow_steam_running: bool,
) -> Result<String, String> {
    vapourfly_core::steam::check_write_safety(&cloud_path, allow_steam_running)
        .map_err(|e| format!("Safety check failed: {e}"))?;

    vapourfly_core::steam::restore_backup(&backup_path, &cloud_path)
        .map_err(|e| format!("Restore failed: {e}"))?;

    let filename = backup_path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();

    Ok(format!("Restored backup '{filename}'"))
}

impl VapourflyApp {
    /// Start the once-per-launch update check when this installation format
    /// supports in-app updates. AppImages deliberately keep zsync updates.
    pub(crate) fn start_update_check(&mut self) {
        if !crate::updater::supported()
            || self.offline_mode
            || self.ui_demo
            || self.update_check_job_id.is_some()
        {
            return;
        }
        let ticket = self
            .job_runner
            .next_ticket(WorkflowKind::UpdateCheck, "once-per-launch");
        self.update_check_job_id = Some(ticket);
        UPDATE_CHECK_RESULT.clear();
        let repaint = self.repaint.clone();
        std::thread::spawn(move || {
            let result = crate::updater::latest_available_version();
            repaint.request();
            UPDATE_CHECK_RESULT.set(ticket, result);
        });
    }

    /// Start the signed update install. A successful install relaunches and
    /// exits from the worker thread, so no result is expected in that case.
    pub(crate) fn start_update_install(&mut self) {
        if self.update_installing {
            return;
        }
        if self.settings_dirty() || self.playlist_editor_dirty() {
            self.error = Some(
                "Save or discard unsaved playlist or settings changes before installing the update."
                    .into(),
            );
            return;
        }
        self.update_installing = true;
        let ticket = self
            .job_runner
            .next_ticket(WorkflowKind::UpdateInstall, "install-latest");
        self.update_install_job_id = Some(ticket);
        UPDATE_INSTALL_RESULT.clear();
        let repaint = self.repaint.clone();
        std::thread::spawn(move || {
            let result = crate::updater::install_and_relaunch();
            repaint.request();
            UPDATE_INSTALL_RESULT.set(ticket, result);
        });
    }

    pub(crate) fn dismiss_update(&mut self) {
        self.update_dismissed = true;
    }

    pub(crate) fn poll_update_jobs(&mut self) {
        if let Some(result) = take_finished_job(&UPDATE_CHECK_RESULT, &mut self.update_check_job_id)
        {
            match result {
                Ok(Some(version)) => {
                    if !self.update_dismissed {
                        self.update_available = Some(version);
                    }
                }
                Ok(None) => {}
                Err(error) => eprintln!("vapourfly update check failed: {error}"),
            }
        }

        if let Some(result) =
            take_finished_job(&UPDATE_INSTALL_RESULT, &mut self.update_install_job_id)
        {
            self.update_installing = false;
            if let Err(error) = result {
                eprintln!("vapourfly update install failed: {error}");
            }
        }
    }

    pub(crate) fn start_scan(&mut self) {
        if self.loading {
            return;
        }

        // Demo mode: never scan the real Steam library. Re-populate the
        // deterministic demo data so "Refresh" stays a no-op on real data.
        if self.ui_demo {
            self.populate_demo_data();
            self.success_msg = Some("Demo library refreshed.".into());
            return;
        }

        self.loading = true;
        self.error = None;
        self.success_msg = None;

        // Fingerprint includes steam_dir, account, fixtures, and offline so
        // changing the scan config invalidates an in-flight scan.
        let (steam_dir, account) = self.scan_inputs();
        let offline = self.offline_mode;
        let scan_fp = self.current_scan_fingerprint();
        let job_id = self.job_runner.next_ticket(WorkflowKind::Scan, &scan_fp);
        self.scan_job_id = Some(job_id);
        SCAN_RESULT.clear();

        let repaint = self.repaint.clone();
        let fixtures = self.fixtures_path.clone();

        std::thread::spawn(move || {
            // Use the Workflow module (ADR-0002 lazy hydration + junk classification).
            // When offline mode is on (Data Sources toggle), the workflow skips
            // network fetches and uses cached metadata only.
            let opts = vapourfly_api::workflow::WorkflowOptions {
                steam_dir,
                account,
                fixtures,
                junk_mode: JunkMode::Default,
                offline,
                cache_root: None,
            };
            let result = vapourfly_api::workflow::prepare(&opts);
            SCAN_RESULT.set(job_id, result.map_err(|e| e.to_string()));
            repaint.request();
        });
    }

    /// Execute a pending write action in a background thread.
    ///
    /// Every plan-based action commits the [`vapourfly_core::write::PreviewedPlan`]
    /// generated during the dry-run step and stored in `self.dry_run_plan` —
    /// exactly the diff the user confirmed. Backup restore is the only action
    /// without a plan (it has no diff to preview).
    pub(crate) fn execute_pending_action(&mut self) {
        let Some(action) = self.pending_action.take() else {
            return;
        };

        self.show_confirm_dialog = false;

        // Backup restore never uses a dry-run WritePlan. Clear any leftover plan
        // so a prior junk/playlist confirm cannot be mis-committed here.
        if matches!(action, PendingAction::BackupRestore(_)) {
            self.dry_run_plan = None;
        }

        if let Some(plan) = self.dry_run_plan.take() {
            self.write_loading = true;
            self.write_result = None;
            self.success_msg = None;
            let allow_steam_running = self.allow_steam_running;
            let retention = self.backup_retention();

            let job_id = self
                .job_runner
                .next_ticket(WorkflowKind::Write, "execute_pending");
            self.write_job_id = Some(job_id);
            WRITE_RESULT.clear();

            std::thread::spawn(move || {
                let result = vapourfly_core::write::commit_with_retention(
                    &plan,
                    allow_steam_running,
                    retention,
                )
                .map_err(|e| format!("Write failed: {e}"))
                .map(|backup| format!("Write complete. Backup: {}", backup.display()));

                WRITE_RESULT.set(job_id, result);
            });
            return;
        }

        // Legacy path for BackupRestore (no dry-run diff). Every other
        // action commits only a stored PreviewedPlan — a Steam write whose
        // diff was never shown must not happen (confirmation gate).
        let Some(cloud_path) = self.ok_or_err(self.cloud_storage_path()) else {
            return;
        };

        self.write_loading = true;
        self.write_result = None;
        self.success_msg = None;

        let allow_steam_running = self.allow_steam_running;

        let job_id = self
            .job_runner
            .next_ticket(WorkflowKind::Write, "legacy_write");
        self.write_job_id = Some(job_id);
        WRITE_RESULT.clear();

        std::thread::spawn(move || {
            let result = match action {
                PendingAction::BackupRestore(backup_path) => {
                    execute_backup_restore(backup_path, cloud_path, allow_steam_running)
                }
                PendingAction::JunkApply | PendingAction::JunkHide => {
                    Err("Preview the change before applying it.".into())
                }
                PendingAction::RecommendCollection => {
                    Err("Preview the change before applying it.".into())
                }
                PendingAction::PlaylistSync(_) => {
                    Err("Preview the change before applying it.".into())
                }
            };

            WRITE_RESULT.set(job_id, result);
        });
    }

    /// Generate a dry-run WritePlan for the pending action and show the diff
    /// modal before committing to disk.
    pub(crate) fn start_dry_run(&mut self, action: PendingAction) {
        // Backup restore has no WritePlan. Confirm + execute_backup_restore
        // is the only legal path; a dry-run job always errors and tick()
        // would clear pending_action.
        if matches!(action, PendingAction::BackupRestore(_)) {
            return;
        }

        // Demo mode prohibits real Steam writes (spec: --ui-demo safety).
        if self.ui_demo {
            self.error = Some(
                "Write actions are disabled in demo mode (--ui-demo). \
                 Run without --ui-demo to modify Steam files."
                    .into(),
            );
            return;
        }

        // Rule-based Playlist Sync is resolved off-frame inside the dry-run
        // job (see `generate_dry_run_plan`), so `resolve_dry_run_action` no
        // longer matches rules on the UI frame. Capture the prepared library
        // so the background job can resolve rules there.
        let Some(action) = self.ok_or_err(self.resolve_dry_run_action(action)) else {
            return;
        };
        let games = self.prepared_games(JunkMode::Default).unwrap_or_default();

        let Some(cloud_path) = self.ok_or_err(self.cloud_storage_path()) else {
            return;
        };

        self.dry_run_loading = true;
        self.dry_run_error = None;
        self.dry_run_plan = None;
        self.pending_action = Some(action.clone());

        let dry_run_fp = dry_run_fingerprint(
            &action,
            &self.junk_selected,
            &self.recommend_results,
            self.scan_generation,
        );
        let job_id = self
            .job_runner
            .next_ticket(WorkflowKind::DryRun, &dry_run_fp);
        self.dry_run_job_id = Some(job_id);
        DRY_RUN_RESULT.clear();

        let junk_results = self.junk_results.clone();
        let junk_selected = self.junk_selected.clone();
        let collection_name = self.junk_collection_name.clone();
        let recommend_results = self.recommend_results.clone();

        std::thread::spawn(move || {
            let result = generate_dry_run_plan(
                cloud_path,
                &action,
                &junk_results,
                &junk_selected,
                &collection_name,
                &recommend_results,
                &games,
            );
            DRY_RUN_RESULT.set(job_id, result);
        });
    }

    /// Start an explicit cache refresh for the given source (or all
    /// sources). Forced: re-fetches even fresh entries.
    pub(crate) fn start_cache_refresh(&mut self, source: Option<String>) {
        self.start_enrich_job(source, true);
    }

    /// Refresh the selected account's bounded Steam activity snapshot without
    /// coupling it to library enrichment or first paint.
    pub(crate) fn start_account_activity_refresh(&mut self) {
        if self.activity_loading || self.ui_demo || self.offline_mode {
            self.activity_msg = Some(if self.ui_demo {
                "Account refresh is disabled in demo mode.".into()
            } else if self.offline_mode {
                "Offline mode is on; cached account activity is unchanged.".into()
            } else {
                "Account refresh is already running.".into()
            });
            return;
        }
        let Some(account) = self.active_account().cloned() else {
            self.activity_msg = Some("Select a Steam account before refreshing activity.".into());
            return;
        };
        let Some(key) = self
            .steam_api_key_edit
            .trim()
            .is_empty()
            .then(vapourfly_core::config::resolve_steam_api_key)
            .flatten()
            .or_else(|| Some(self.steam_api_key_edit.trim().to_string()).filter(|k| !k.is_empty()))
        else {
            self.activity_msg =
                Some("Configure a Steam Web API key to refresh account activity.".into());
            return;
        };
        self.activity_loading = true;
        self.activity_msg = None;
        let ticket = self
            .job_runner
            .next_ticket(WorkflowKind::AccountActivity, &account.steam_id64);
        ACTIVITY_RESULT.clear();
        let cache_root = self.cache_dir.clone();
        let offline = self.offline_mode;
        let repaint = self.repaint.clone();
        self.activity_job_id = Some(ticket);
        std::thread::spawn(move || {
            let cache = vapourfly_api::cache::DiskCache::new(cache_root);
            let result = vapourfly_api::activity::refresh(
                &cache,
                &vapourfly_api::http::HttpClient::new(),
                Some(&key),
                &account.steam_id64,
                offline,
                &vapourfly_api::activity::RefreshControl::default(),
            )
            .map_err(|e| e.to_string());
            ACTIVITY_RESULT.set(ticket, Ok(result));
            repaint.request();
        });
    }

    pub(crate) fn inspect_achievements(&mut self, app_id: u32) {
        let Some(id) = self.active_account().map(|a| a.steam_id64.clone()) else {
            self.achievement_msg = Some("Select a matching Steam account.".into());
            return;
        };
        let cache = vapourfly_api::cache::DiskCache::new(self.cache_dir.clone());
        match vapourfly_api::achievements::load(&cache, &id, app_id) {
            Ok(Some(progress)) => {
                self.achievement_progress.insert(app_id, progress);
            }
            Ok(None) => {
                self.achievement_progress.remove(&app_id);
            }
            Err(error) => {
                self.achievement_msg = Some(format!("Achievement cache unavailable: {error}"));
                return;
            }
        }
        if self.ui_demo
            || self.offline_mode
            || self.achievement_job_id.is_some()
            || self
                .achievement_progress
                .get(&app_id)
                .is_some_and(|p| !p.automatic_refresh_due())
        {
            return;
        }
        self.start_achievement_job(vec![app_id], false);
    }

    /// Selection uses local/cache hints only; the worker performs all batch I/O.
    pub(crate) fn start_achievement_coverage(&mut self, force: bool) {
        if self.achievement_job_id.is_some() {
            return;
        }
        let Some(account) = self.active_account() else {
            self.achievement_msg =
                Some("Select a Steam account before refreshing achievements.".into());
            return;
        };
        let Some(scan) = self
            .scan_result
            .as_ref()
            .filter(|scan| scan.account == account.account_name)
        else {
            self.achievement_msg = Some("Scan the selected account's Library first.".into());
            return;
        };
        let recent = self
            .activity_snapshot
            .as_ref()
            .filter(|snapshot| snapshot.steam_id64 == account.steam_id64)
            .map_or(&[][..], |snapshot| snapshot.recent.games.as_slice());
        match vapourfly_api::achievements::active_app_ids(
            &scan.games,
            recent,
            self.library_selected_app_id,
            vapourfly_api::achievements::DEFAULT_BATCH_LIMIT,
        ) {
            Ok(ids) => self.start_achievement_job(ids, force),
            Err(error) => self.achievement_msg = Some(error.to_string()),
        }
    }

    fn start_achievement_job(&mut self, ids: Vec<u32>, force: bool) {
        if self.ui_demo || self.achievement_job_id.is_some() {
            return;
        }
        let Some(id) = self
            .active_account()
            .map(|account| account.steam_id64.clone())
        else {
            return;
        };
        let key = self
            .config
            .as_ref()
            .and_then(|config| config.steam_api_key.clone());
        let offline = self.offline_mode;
        self.achievement_msg = if offline {
            Some("Offline mode; cached achievement evidence only.".into())
        } else if key.is_none() {
            Some("No Steam Web API key; cached achievement evidence only.".into())
        } else {
            None
        };
        self.achievement_pending = if offline || key.is_none() {
            0
        } else {
            ids.len()
        };
        let ticket = self.job_runner.next_ticket(WorkflowKind::Achievements, &id);
        let control = vapourfly_api::activity::RefreshControl::default();
        self.achievement_control = control.clone();
        self.achievement_job_id = Some(ticket);
        ACHIEVEMENT_RESULT.clear();
        let cache = vapourfly_api::cache::DiskCache::new(self.cache_dir.clone());
        let repaint = self.repaint.clone();
        std::thread::spawn(move || {
            let result = vapourfly_api::achievements::refresh_batch(
                &cache,
                &vapourfly_api::http::HttpClient::new(),
                key.as_deref(),
                &id,
                vapourfly_api::achievements::BatchOptions {
                    app_ids: &ids,
                    limit: vapourfly_api::achievements::DEFAULT_BATCH_LIMIT,
                    force,
                    offline,
                },
                &control,
            )
            .map_err(|e| e.to_string());
            ACHIEVEMENT_RESULT.set(ticket, result);
            repaint.request();
        });
    }

    pub(crate) fn cancel_achievement_refresh(&mut self) {
        self.achievement_control.cancel();
        self.achievement_msg =
            Some("Achievement refresh cancelled; cached evidence retained.".into());
    }

    /// Start the automatic background populate after a scan (ADR-0009):
    /// fetch missing/stale entries only, once per launch. Silent no-op in
    /// demo/offline mode or when a job is already running — the library is
    /// already rendered; this only warms the cache behind it.
    pub(crate) fn start_background_populate(&mut self) {
        if self.auto_populate_started
            || self.ui_demo
            || self.offline_mode
            || self.cache_refresh_loading
        {
            return;
        }
        self.auto_populate_started = true;
        self.start_enrich_job(None, false);
    }

    /// Shared enrichment job body: `force` distinguishes an explicit
    /// refresh (re-fetch everything) from the background populate
    /// (missing/stale only).
    pub(crate) fn start_enrich_job(&mut self, source: Option<String>, force: bool) {
        if self.cache_refresh_loading {
            return;
        }

        // Demo mode: no network fetches, no real cache writes.
        if self.ui_demo {
            self.cache_refresh_msg =
                Some("Cache refresh is disabled in demo mode (--ui-demo).".into());
            return;
        }

        if self.offline_mode {
            self.cache_refresh_msg =
                Some("Offline mode is on. Cache refresh requires network access.".into());
            return;
        }

        let games = match &self.scan_result {
            Some(scan) => scan.games.clone(),
            None => {
                self.cache_refresh_msg =
                    Some("Scan your library first to enable cache refresh.".into());
                return;
            }
        };

        self.cache_refresh_loading = true;
        self.cache_refresh_msg = None;
        self.success_msg = None;

        let fingerprint = format!("cache_refresh:{source:?}:{force}");
        let job_id = self
            .job_runner
            .next_ticket(WorkflowKind::CacheRefresh, &fingerprint);
        self.enrich_job_id = Some(job_id);
        ENRICH_RESULT.clear();

        let cache_root = self.cache_dir.clone();
        let repaint = self.repaint.clone();

        std::thread::spawn(move || {
            let cache = vapourfly_api::cache::DiskCache::new(cache_root);

            let sources = match source {
                Some(s) => vec![s],
                None => vapourfly_api::enrichment::ALL_SOURCES
                    .iter()
                    .map(|s| (*s).to_string())
                    .collect(),
            };

            let options = vapourfly_api::enrichment::EnrichmentOptions {
                sources,
                offline: false,
                force,
            };

            let mut games = games;
            let summary = vapourfly_api::enrichment::enrich_games(&mut games, &cache, &options);

            repaint.request();
            ENRICH_RESULT.set(job_id, Ok(summary));
        });
    }
}
