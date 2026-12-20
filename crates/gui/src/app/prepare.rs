use super::*;

impl VapourflyApp {
    /// Ensure a background library prepare is in flight if the snapshot is
    /// stale. Called once per frame from the UI update. The result is polled
    /// in [`poll_library_prepare`].
    pub(crate) fn ensure_library_prepared(&mut self) {
        if self.scan_result.is_none() {
            return;
        }
        let fp = self.library_prepare_fingerprint();
        if let Some(snap) = &self.prepared_snapshot {
            if snap.fingerprint == fp {
                return;
            }
        }
        if self.prepare_job_id.is_some() && self.prepare_fingerprint == Some(fp) {
            return;
        }
        let job_id = self
            .job_runner
            .next_ticket(WorkflowKind::Prepare, &format!("prepare:{fp}"));
        self.prepare_job_id = Some(job_id);
        self.prepare_fingerprint = Some(fp);
        self.prepare_result.clear();
        let prepare_result = Arc::clone(&self.prepare_result);

        let games = self
            .scan_result
            .as_ref()
            .map(|s| s.games.clone())
            .unwrap_or_default();
        let cache_dir = self.cache_dir.clone();
        let overrides_path = self.manual_overrides_path.clone();
        let story_dir = self.story_dir.clone();
        let preferences_dir = self.preferences_dir.clone();
        let ui_demo = self.ui_demo;
        let account = self
            .active_account()
            .filter(|a| {
                self.scan_result
                    .as_ref()
                    .is_some_and(|s| s.account == a.account_name)
            })
            .map(|a| a.steam_id64.clone());
        let repaint = self.repaint.clone();
        std::thread::spawn(move || {
            let mut games = games;
            let cache = vapourfly_api::cache::DiskCache::new(cache_dir);
            let progress = account
                .as_deref()
                .ok_or_else(|| "Scan the selected account's Library first.".to_string())
                .and_then(|id| {
                    vapourfly_api::achievements::library_progress(&cache, &story_dir, id, &games)
                        .map_err(|e| e.to_string())
                });
            let preferences =
                load_library_preferences(&preferences_dir, account.as_deref(), ui_demo);
            vapourfly_api::enrichment::hydrate_from_cache(&mut games, &cache);
            // Load overrides off-frame so prepared_games never touches the
            // overrides file on the UI frame.
            let overrides = match &overrides_path {
                Some(p) => vapourfly_core::junk::load_manual_overrides_or_default(p),
                None => load_default_manual_overrides(),
            };
            // Pre-classify with Default mode so the common rendering path
            // (Library, Recommendations, etc.) never reclassifies on-frame.
            apply_junk_flags(
                &mut games,
                &JunkRules::default(),
                &JunkMode::Default,
                &overrides,
            );
            let games: Arc<[Game]> = Arc::from(games);
            let taste =
                library_taste_profile(&cache, account.as_deref(), &games, &preferences, &progress);
            repaint.request();
            prepare_result.set(
                job_id,
                Ok(PreparedLibrarySnapshot {
                    fingerprint: fp,
                    games,
                    overrides,
                    progress,
                    preferences,
                    taste,
                }),
            );
        });
    }

    /// Poll every background job slot and kick first-paint work. Called once
    /// per GPUI frame (and from tests that wait on jobs). Does not block.
    pub fn tick(&mut self) {
        self.poll_update_jobs();
        let active_account_id = self
            .active_account()
            .map(|account| account.steam_id64.clone());
        if self.activity_account_id != active_account_id {
            self.clear_personalized_results();
            self.achievement_control.cancel();
            self.achievement_job_id = None;
            self.achievement_progress.clear();
            self.achievement_msg = None;
            self.achievement_coverage = None;
            self.achievement_pending = 0;
            self.library_selected_app_id = None;
            self.activity_account_id = active_account_id.clone();
            self.activity_msg = None;
            self.activity_snapshot = active_account_id.as_deref().and_then(|id| {
                match vapourfly_api::activity::load(
                    &vapourfly_api::cache::DiskCache::new(self.cache_dir.clone()),
                    id,
                ) {
                    Ok(snapshot) => snapshot,
                    Err(error) => {
                        self.activity_msg =
                            Some(format!("Account activity cache unavailable: {error}"));
                        None
                    }
                }
            });
        } else if self.activity_snapshot.as_ref().is_some_and(|snapshot| {
            active_account_id
                .as_deref()
                .is_none_or(|id| id != snapshot.steam_id64)
        }) {
            self.activity_snapshot = None;
            self.activity_msg = None;
        }
        if let Some(expected) = self.activity_job_id {
            let current = self
                .active_account()
                .map(|a| fingerprint_u64(&a.steam_id64));
            if current != Some(expected.fingerprint) {
                self.activity_loading = false;
                self.activity_job_id = None;
                ACTIVITY_RESULT.clear();
            } else if let Some(result) = ACTIVITY_RESULT.take_if(expected) {
                self.activity_loading = false;
                self.activity_job_id = None;
                self.cache_refresh_generation = self.cache_refresh_generation.wrapping_add(1);
                match result {
                    Ok(Ok(snapshot)) => {
                        self.activity_snapshot = snapshot;
                        self.activity_msg = None;
                    }
                    Ok(Err(error)) => {
                        self.activity_msg = Some(format!("Account refresh failed: {error}"));
                    }
                    Err(error) => {
                        self.activity_msg = Some(format!("Account refresh failed: {error}"));
                    }
                }
            }
        }

        if self.offline_mode && self.achievement_pending > 0 && self.achievement_job_id.is_some() {
            self.achievement_control.cancel();
        }
        if let Some(ticket) = self.achievement_job_id
            && let Some(result) = ACHIEVEMENT_RESULT.take_if(ticket)
        {
            self.achievement_job_id = None;
            self.achievement_pending = 0;
            match result {
                Ok((coverage, progress)) => {
                    self.cache_refresh_generation = self.cache_refresh_generation.wrapping_add(1);
                    self.achievement_pending = coverage.pending;
                    self.achievement_coverage = Some(coverage);
                    for progress in progress {
                        if Some(progress.steam_id64.as_str()) == active_account_id.as_deref() {
                            self.achievement_progress.insert(progress.app_id, progress);
                        }
                    }
                }
                Err(error) => {
                    self.achievement_msg = Some(format!("Achievements unavailable: {error}"));
                }
            }
        }

        if self.loading
            && let Some(expected) = self.scan_job_id
        {
            let current_scan_fp = self.current_scan_fingerprint();
            if expected.fingerprint != fingerprint_u64(&current_scan_fp) {
                self.loading = false;
                self.scan_job_id = None;
            } else if let Some(result) = SCAN_RESULT.take_if(expected) {
                self.loading = false;
                self.scan_job_id = None;
                match result {
                    Ok(scan) => {
                        self.scan_result = Some(scan);
                        self.scan_generation = self.scan_generation.wrapping_add(1);
                        self.prepared_snapshot = None;
                        match self.load_collections_from_cloud() {
                            Ok(collections) => self.collections = collections,
                            Err(e) => self.error = Some(e),
                        }
                        self.start_background_populate();
                        self.start_achievement_coverage(false);
                    }
                    Err(e) => self.error = Some(e),
                }
            }
        }

        if self.write_loading
            && let Some(expected) = self.write_job_id
            && let Some(result) = WRITE_RESULT.take_if(expected)
        {
            self.write_loading = false;
            self.write_job_id = None;
            match result {
                Ok(msg) => {
                    self.success_msg = Some(msg);
                    self.start_scan();
                }
                Err(e) => self.error = Some(e),
            }
        }

        if self.cache_refresh_loading
            && let Some(expected) = self.enrich_job_id
            && let Some(result) = ENRICH_RESULT.take_if(expected)
        {
            self.cache_refresh_loading = false;
            self.enrich_job_id = None;
            match result {
                Ok(summary) => {
                    self.cache_refresh_msg = Some(format!(
                        "Refresh complete: {} games processed, {} network fetches, {} cache hits, {} errors",
                        summary.games_processed,
                        summary.network_fetches,
                        summary.cache_hits,
                        summary.errors.len()
                    ));
                    self.reload_source_statuses();
                    self.cache_refresh_generation = self.cache_refresh_generation.wrapping_add(1);
                }
                Err(e) => self.cache_refresh_msg = Some(format!("Error: {e}")),
            }
        }

        if self.dry_run_loading
            && let Some(expected) = self.dry_run_job_id
        {
            let action = self.pending_action.as_ref();
            let current_fp = if let Some(action) = action {
                dry_run_fingerprint(
                    action,
                    &self.junk_selected,
                    &self.recommend_results,
                    self.scan_generation,
                )
            } else {
                String::new()
            };
            if !current_fp.is_empty() && expected.fingerprint != fingerprint_u64(&current_fp) {
                self.dry_run_loading = false;
                self.dry_run_job_id = None;
            } else if let Some(result) = DRY_RUN_RESULT.take_if(expected) {
                self.dry_run_loading = false;
                self.dry_run_job_id = None;
                match result {
                    Ok(plan) => {
                        self.dry_run_plan = Some(plan);
                        self.dry_run_error = None;
                        self.show_confirm_dialog = true;
                    }
                    Err(e) => {
                        self.dry_run_error = Some(e);
                        self.pending_action = None;
                    }
                }
            }
        }

        if self.junk_preview_loading
            && let Some(expected) = self.junk_preview_job_id
        {
            let current_fp = self.junk_preview_fp(&self.junk_mode.mode());
            if expected.fingerprint != fingerprint_u64(&current_fp) {
                self.junk_preview_loading = false;
                self.junk_preview_job_id = None;
            } else if let Some(result) = JUNK_PREVIEW_RESULT.take_if(expected) {
                self.junk_preview_loading = false;
                self.junk_preview_job_id = None;
                match result {
                    Ok(results) => {
                        self.junk_results = results;
                        self.junk_selected = self
                            .junk_results
                            .iter()
                            .filter(|d| d.is_junk)
                            .map(|d| d.app_id)
                            .collect();
                    }
                    Err(e) => self.error = Some(e),
                }
            }
        }

        if self.recommend_loading
            && let Some(expected) = self.recommend_job_id
        {
            let current_fp = self
                .recommend_request_from_inputs()
                .map(|req| self.recommend_fp(&req))
                .unwrap_or_default();
            if !current_fp.is_empty() && expected.fingerprint != fingerprint_u64(&current_fp) {
                self.recommend_loading = false;
                self.recommend_job_id = None;
            } else if let Some(result) = RECOMMEND_RESULT.take_if(expected) {
                self.recommend_loading = false;
                self.recommend_job_id = None;
                match result {
                    Ok(results) => {
                        self.recommend_results = results;
                        self.recommend_selected = self.recommend_results.first().map(|r| r.app_id);
                    }
                    Err(e) => self.error = Some(e),
                }
            }
        }

        if self.discover_loading
            && let Some(expected) = self.discover_job_id
        {
            let current_fp = self
                .discover_options_from_inputs()
                .map(|opts| self.discover_fp(&opts))
                .unwrap_or_default();
            if !current_fp.is_empty() && expected.fingerprint != fingerprint_u64(&current_fp) {
                self.discover_loading = false;
                self.discover_job_id = None;
            } else if let Some(result) = DISCOVER_RESULT.take_if(expected) {
                self.discover_loading = false;
                self.discover_job_id = None;
                match result {
                    Ok((picks, pf)) => {
                        match self.store_generator_playlist(GeneratorIdentity::Discover, pf) {
                            Ok(stored) => {
                                self.discover_results = picks;
                                self.discover_last_playlist = Some(stored.clone());
                                self.adopt_playlist_for_edit(&stored);
                                self.refresh_playlist_store_ids();
                            }
                            Err(e) => self.error = Some(e),
                        }
                    }
                    Err(e) => self.error = Some(e),
                }
            }
        }

        self.poll_generator_results();
        self.poll_library_prepare();
        self.ensure_library_prepared();

        if self.playlist_match_loading
            && let Some(expected) = self.playlist_match_job_id
        {
            let current_fp = self.current_playlist_match_fp();
            if current_fp.is_empty() || expected.fingerprint != fingerprint_u64(&current_fp) {
                self.playlist_match_loading = false;
                self.playlist_match_job_id = None;
            } else if let Some(result) = PLAYLIST_MATCH_RESULT.take_if(expected) {
                self.playlist_match_loading = false;
                self.playlist_match_job_id = None;
                match result {
                    Ok(report) => self.playlist_match_report = Some(report),
                    Err(e) => self.error = Some(e),
                }
            }
        }

        if let Some(err) = self.dry_run_error.take()
            && !self.show_confirm_dialog
        {
            self.error = Some(err);
        }

        if self.scan_result.is_none() && !self.loading && self.error.is_none() {
            self.start_scan();
        }
    }

    pub fn has_background_work(&self) -> bool {
        self.loading
            || self.write_loading
            || self.cache_refresh_loading
            || self.activity_loading
            || self.achievement_job_id.is_some()
            || self.dry_run_loading
            || self.junk_preview_loading
            || self.recommend_loading
            || self.discover_loading
            || self.dynamic_loading
            || self.mood_loading
            || self.playlist_match_loading
            || self.prepare_job_id.is_some()
            || self.update_check_job_id.is_some()
            || self.update_install_job_id.is_some()
    }

    /// Consume a finished background library prepare result.
    pub(crate) fn poll_library_prepare(&mut self) {
        if let Some(expected) = self.prepare_job_id
            && let Some(result) = self.prepare_result.take_if(expected)
        {
            self.prepare_job_id = None;
            self.prepare_fingerprint = None;
            // Hydration errors are non-fatal: keep the old snapshot.
            if let Ok(snap) = result {
                self.prepared_snapshot = Some(snap);
            }
        }
    }

    /// Test helper: synchronously build and install a prepared snapshot from the
    /// current scan result + overrides, so tests can exercise `prepared_games`
    /// and its consumers without running the UI loop or the background thread.
    #[cfg(test)]
    pub(crate) fn inject_prepared_snapshot(&mut self) {
        let fp = self.library_prepare_fingerprint();
        let mut games = self
            .scan_result
            .as_ref()
            .map(|s| s.games.clone())
            .unwrap_or_default();
        let cache = vapourfly_api::cache::DiskCache::new(self.cache_dir.clone());
        vapourfly_api::enrichment::hydrate_from_cache(&mut games, &cache);
        let progress = self
            .active_account()
            .filter(|a| {
                self.scan_result
                    .as_ref()
                    .is_some_and(|s| s.account == a.account_name)
            })
            .ok_or_else(|| "Scan the selected account's Library first.".to_string())
            .and_then(|a| {
                vapourfly_api::achievements::library_progress(
                    &cache,
                    &self.story_dir,
                    &a.steam_id64,
                    &games,
                )
                .map_err(|e| e.to_string())
            });
        let overrides = self.manual_overrides();
        apply_junk_flags(
            &mut games,
            &JunkRules::default(),
            &JunkMode::Default,
            &overrides,
        );
        let games: Arc<[Game]> = Arc::from(games);
        let preferences = load_library_preferences(
            &self.preferences_dir,
            self.active_account()
                .filter(|a| {
                    self.scan_result
                        .as_ref()
                        .is_some_and(|s| s.account == a.account_name)
                })
                .map(|a| a.steam_id64.as_str()),
            self.ui_demo,
        );
        self.prepared_snapshot = Some(PreparedLibrarySnapshot {
            fingerprint: fp,
            taste: library_taste_profile(
                &cache,
                self.active_account().map(|a| a.steam_id64.as_str()),
                &games,
                &preferences,
                &progress,
            ),
            games,
            overrides,
            progress,
            preferences,
        });
    }
}
