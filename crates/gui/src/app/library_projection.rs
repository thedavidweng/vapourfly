//! Library projection: filters, sorting, and the memoized prepared-snapshot
//! pipeline that feeds the Library grid.

use std::rc::Rc;

use super::*;

/// Library grid filters. Quick-view presets set the three toggles; advanced
/// filters add genre, ProtonDB tier, deck compatibility, and unplayed.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct LibraryFilters {
    pub(crate) installed_only: bool,
    pub(crate) not_hidden: bool,
    pub(crate) not_junk: bool,
    pub(crate) is_hidden_only: bool,
    pub(crate) is_junk_only: bool,
    pub(crate) search: String,
    pub(crate) genre: String,
    pub(crate) tag: String,
    pub(crate) proton_tier: Option<ProtonTier>,
    pub(crate) deck_compatible: bool,
    pub(crate) controller_full: bool,
    pub(crate) unplayed_only: bool,
    pub(crate) hltb_max_minutes: Option<u32>,
    pub(crate) hltb_min_minutes: Option<u32>,
    pub(crate) playtime_min_minutes: Option<u32>,
    pub(crate) playtime_max_minutes: Option<u32>,
    pub(crate) sort_by: LibrarySort,
    pub(crate) sort_desc: bool,
}

/// Sort key for the Library grid.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) enum LibrarySort {
    #[default]
    InstalledThenPlaytime,
    Name,
    Playtime,
    Hltb,
    Rating,
    AppId,
}

pub(crate) fn sort_label(sort: LibrarySort) -> &'static str {
    match sort {
        LibrarySort::InstalledThenPlaytime => "Installed + Playtime",
        LibrarySort::Name => "Name",
        LibrarySort::Playtime => "Playtime",
        LibrarySort::Hltb => "HLTB",
        LibrarySort::Rating => "Rating",
        LibrarySort::AppId => "AppID",
    }
}

/// Whether a single game matches the Library filters and search query.
#[cfg(test)]
pub(crate) fn game_matches_library_filters(game: &Game, filters: &LibraryFilters) -> bool {
    let terms = FilterTerms::compile(filters);
    matches_with_terms(game, filters, &terms)
}

/// Lowercased filter terms, compiled once per projection instead of once per
/// game per frame.
struct FilterTerms {
    pub(crate) search: String,
    pub(crate) genre: String,
    pub(crate) tag: String,
}

impl FilterTerms {
    fn compile(filters: &LibraryFilters) -> Self {
        Self {
            search: filters.search.to_lowercase(),
            genre: filters.genre.to_lowercase(),
            tag: filters.tag.to_lowercase(),
        }
    }
}

fn matches_with_terms(game: &Game, filters: &LibraryFilters, terms: &FilterTerms) -> bool {
    if filters.installed_only && !game.installed {
        return false;
    }
    if filters.not_hidden && game.is_hidden {
        return false;
    }
    if filters.not_junk && game.is_junk {
        return false;
    }
    if filters.is_hidden_only && !game.is_hidden {
        return false;
    }
    if filters.is_junk_only && !game.is_junk {
        return false;
    }
    if filters.unplayed_only && game.playtime_minutes.unwrap_or(0) > 0 {
        return false;
    }
    if !terms.search.is_empty() {
        let q = &terms.search;
        if !game.name.to_lowercase().contains(q) && !game.app_id.to_string().contains(q.as_str()) {
            return false;
        }
    }
    if !terms.genre.is_empty() {
        let g = &terms.genre;
        let has_genre = game.igdb.as_ref().is_some_and(|i| {
            i.genres
                .iter()
                .any(|x| x.to_lowercase().contains(g.as_str()))
        }) || game.steam_store.as_ref().is_some_and(|s| {
            s.genres
                .iter()
                .any(|x| x.to_lowercase().contains(g.as_str()))
        });
        if !has_genre {
            return false;
        }
    }
    if let Some(tier) = filters.proton_tier {
        let matches = game.protondb.as_ref().is_some_and(|p| {
            // Native > Platinum > Gold > Silver > Bronze > Borked
            let order = |t: ProtonTier| match t {
                ProtonTier::Native => 6,
                ProtonTier::Platinum => 5,
                ProtonTier::Gold => 4,
                ProtonTier::Silver => 3,
                ProtonTier::Bronze => 2,
                ProtonTier::Borked => 1,
                ProtonTier::Unknown => 0,
            };
            order(p.tier) >= order(tier)
        });
        if !matches {
            return false;
        }
    }
    if filters.deck_compatible {
        let gold_or_better = game.protondb.as_ref().is_some_and(|p| {
            matches!(
                p.tier,
                ProtonTier::Gold | ProtonTier::Platinum | ProtonTier::Native
            )
        });
        if !gold_or_better {
            return false;
        }
    }
    if filters.controller_full
        && !game
            .pcgw
            .as_ref()
            .is_some_and(|p| p.controller_support == ControllerSupport::Full)
    {
        return false;
    }
    if !terms.tag.is_empty() {
        let t = &terms.tag;
        let has_tag = game
            .rawg
            .as_ref()
            .is_some_and(|r| r.tags.iter().any(|x| x.to_lowercase().contains(t.as_str())))
            || game.igdb.as_ref().is_some_and(|i| {
                i.keywords
                    .iter()
                    .any(|x| x.to_lowercase().contains(t.as_str()))
            });
        if !has_tag {
            return false;
        }
    }
    let completion_minutes = || signal::main_story_seconds(game).map(|secs| secs / 60);
    if let Some(max_minutes) = filters.hltb_max_minutes
        && completion_minutes().is_none_or(|m| m > max_minutes)
    {
        return false;
    }
    if let Some(min_minutes) = filters.hltb_min_minutes
        && completion_minutes().is_none_or(|m| m < min_minutes)
    {
        return false;
    }
    if let Some(min_pt) = filters.playtime_min_minutes {
        let pt = game.playtime_minutes.unwrap_or(0);
        if pt < min_pt {
            return false;
        }
    }
    if let Some(max_pt) = filters.playtime_max_minutes {
        let pt = game.playtime_minutes.unwrap_or(0);
        if pt > max_pt {
            return false;
        }
    }
    true
}

/// Filter + sort games for the Library poster grid.
pub(crate) fn project_library_games(games: &[Game], filters: &LibraryFilters) -> Vec<Game> {
    let terms = FilterTerms::compile(filters);
    // Decorate each game with its lowercased name once so the comparator does
    // not allocate per comparison (O(n log n) allocations per frame before).
    let mut games: Vec<(String, Game)> = games
        .iter()
        .filter(|g| matches_with_terms(g, filters, &terms))
        .map(|g| (g.name.to_lowercase(), g.clone()))
        .collect();

    let cmp = |a: &(String, Game), b: &(String, Game)| match filters.sort_by {
        LibrarySort::InstalledThenPlaytime => {
            b.1.installed
                .cmp(&a.1.installed)
                .then_with(|| {
                    b.1.playtime_minutes
                        .unwrap_or(0)
                        .cmp(&a.1.playtime_minutes.unwrap_or(0))
                })
                .then_with(|| a.0.cmp(&b.0))
        }
        LibrarySort::Name => a.0.cmp(&b.0),
        LibrarySort::Playtime => {
            b.1.playtime_minutes
                .unwrap_or(0)
                .cmp(&a.1.playtime_minutes.unwrap_or(0))
                .then_with(|| a.0.cmp(&b.0))
        }
        LibrarySort::Hltb => {
            let ha = signal::main_story_seconds(&a.1).unwrap_or(0);
            let hb = signal::main_story_seconds(&b.1).unwrap_or(0);
            hb.cmp(&ha).then_with(|| a.0.cmp(&b.0))
        }
        LibrarySort::Rating => {
            let ra = a.1.rawg.as_ref().and_then(|r| r.rating_0_5).unwrap_or(0.0);
            let rb = b.1.rawg.as_ref().and_then(|r| r.rating_0_5).unwrap_or(0.0);
            rb.partial_cmp(&ra)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.0.cmp(&b.0))
        }
        LibrarySort::AppId => a.1.app_id.cmp(&b.1.app_id),
    };

    if filters.sort_desc && filters.sort_by != LibrarySort::InstalledThenPlaytime {
        games.sort_by(|a, b| cmp(b, a));
    } else {
        games.sort_by(|a, b| cmp(a, b));
    }

    games.into_iter().map(|(_, g)| g).collect()
}

impl VapourflyApp {
    /// Projected Library games, memoized on
    /// `(prepared_snapshot.fingerprint, filters, progress_filter)` so repeat
    /// scroll/hover frames are O(1) instead of re-filtering and re-sorting the
    /// whole library every frame.
    pub(crate) fn filtered_games(&self) -> Rc<Vec<Game>> {
        let Some(games) = self.prepared_games(JunkMode::Default) else {
            return Rc::new(Vec::new());
        };
        let games: &[Game] = &games;

        // Quick-view ShortSessions preset overrides the HLTB max filter.
        let hltb_max = if self.library_quick_view == QuickView::ShortSessions {
            Some(120)
        } else {
            self.filter_hltb_max.parse::<u32>().ok()
        };
        let hltb_min = self.filter_hltb_min.parse::<u32>().ok();
        let playtime_min = self.filter_playtime_min.parse::<u32>().ok();
        let playtime_max = self.filter_playtime_max.parse::<u32>().ok();

        let filters = LibraryFilters {
            installed_only: self.filter_installed_only
                || self.library_scope == LibraryScope::Installed,
            not_hidden: self.filter_not_hidden,
            not_junk: self.filter_not_junk,
            is_hidden_only: self.library_scope == LibraryScope::Hidden,
            is_junk_only: false,
            search: self.search_query.clone(),
            genre: self.filter_genre.clone(),
            tag: self.filter_tag.clone(),
            proton_tier: self.filter_proton_tier,
            deck_compatible: self.filter_deck_compatible,
            controller_full: self.filter_controller_full,
            unplayed_only: self.filter_unplayed_only
                || self.library_scope == LibraryScope::Unplayed,
            hltb_max_minutes: hltb_max,
            hltb_min_minutes: hltb_min,
            playtime_min_minutes: playtime_min,
            playtime_max_minutes: playtime_max,
            sort_by: self.library_sort_by,
            sort_desc: self.library_sort_desc,
        };
        let snapshot_fp = self
            .prepared_snapshot
            .as_ref()
            .map(|s| s.fingerprint)
            .unwrap_or(0);
        let key = fingerprint_u64(&format!(
            "proj:{snapshot_fp}:{gen}:{filters:?}:{progress:?}",
            gen = self.preferences_generation,
            progress = self.progress_filter
        ));
        if let Some((k, cached)) = &*self.projection_memo.borrow() {
            if *k == key {
                return Rc::clone(cached);
            }
        }
        let projected: Vec<Game> = project_library_games(games, &filters)
            .into_iter()
            .filter(|game| {
                self.progress_filter == vapourfly_core::progress::Filter::All
                    || self
                        .game_progress(game.app_id)
                        .is_some_and(|p| p.matches(self.progress_filter))
            })
            .collect();
        let projected = Rc::new(projected);
        *self.projection_memo.borrow_mut() = Some((key, Rc::clone(&projected)));
        projected
    }

    /// Fingerprint identifying the current library snapshot inputs. Changes
    /// when: a new scan result is accepted (`scan_generation` bumps), the cache
    /// is refreshed, or the cache / overrides paths change. Two matching
    /// fingerprints mean the cached hydrated games are still valid.
    ///
    /// Uses `scan_generation` rather than `scan_job_id` + game count: the job
    /// id is `None` after a scan completes, and the game count can stay the
    /// same when only content changes (playtime, hidden state, collections),
    /// so those would let a stale snapshot survive a rescan. `scan_generation`
    /// increments on every accepted scan result regardless of content.
    pub(crate) fn library_prepare_fingerprint(&self) -> u64 {
        let scan_gen = self.scan_generation;
        let refresh_gen = self.cache_refresh_generation;
        let cache_dir = self.cache_dir.to_string_lossy();
        let account = self.active_account().map(|a| a.steam_id64.as_str());
        let story_dir = self.story_dir.to_string_lossy();
        let preferences_dir = self.preferences_dir.to_string_lossy();
        let overrides = self
            .manual_overrides_path
            .as_ref()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();
        fingerprint_u64(&format!(
            "prepare:scan_gen={scan_gen}:gen={refresh_gen}:cache={cache_dir}:ovr={overrides}:account={account:?}:story={story_dir}:preferences={preferences_dir}"
        ))
    }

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

    /// Hydrated + junk-classified games for the requested mode, sourced from
    /// the background-prepared snapshot. Returns `None` when the snapshot is not
    /// yet ready (first frames after a scan/rescan, or while rehydrating after a
    /// cache refresh): callers must show a loading state and disable dependent
    /// operations instead of synchronously hydrating on the UI frame.
    ///
    /// For `JunkMode::Default` (the common path used by Library,
    /// Recommendations, Discover, and Playlist Match) this returns the
    /// pre-classified `Arc<[Game]>` with **no per-frame clone or
    /// reclassification** — just a cheap Arc reference count bump.
    ///
    /// For non-Default modes (Strict/Aggressive, used only by Junk Preview),
    /// this clones the slice and reclassifies. The Junk Preview runs in a
    /// background thread so this cost is not on the UI frame.
    ///
    /// Tests inject a snapshot via [`VapourflyApp::inject_prepared_snapshot`]
    /// rather than relying on a production fallback.
    pub(crate) fn prepared_games(&self, junk_mode: JunkMode) -> Option<Arc<[Game]>> {
        let current_fp = self.library_prepare_fingerprint();
        let snap = self.prepared_snapshot.as_ref()?;
        if snap.fingerprint != current_fp {
            return None;
        }
        if junk_mode == JunkMode::Default {
            return Some(Arc::clone(&snap.games));
        }
        // Non-Default mode: clone + reclassify. This path is only for
        // callers that need mutated is_junk flags on the games themselves
        // (e.g. write plans). Junk preview uses evaluate_junk directly on
        // the Default snapshot inside the spawned thread, so it never
        // hits this path.
        let mut games: Vec<Game> = snap.games.to_vec();
        apply_junk_flags(
            &mut games,
            &JunkRules::default(),
            &junk_mode,
            &snap.overrides,
        );
        Some(Arc::from(games))
    }

    /// Whether the prepared library snapshot is fresh and ready to serve
    /// `prepared_games`. UI that depends on the prepared library should show a
    /// loading state and disable actions while this is false.
    pub(crate) fn library_ready(&self) -> bool {
        let current_fp = self.library_prepare_fingerprint();
        self.prepared_snapshot
            .as_ref()
            .is_some_and(|s| s.fingerprint == current_fp)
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

    pub(crate) fn apply_library_scope(&mut self, scope: LibraryScope) {
        self.library_scope = scope;
        self.library_visible_count = 48;
    }

    /// Apply a quick-view preset by setting/clearing the filter toggles.
    pub(crate) fn apply_quick_view(&mut self, qv: QuickView) {
        self.library_quick_view = qv;
        self.library_visible_count = 48;
        // Core filters are always shown and user-controllable; quick views
        // set the advanced filters on top of whatever core filters are active.
        self.filter_genre.clear();
        self.filter_tag.clear();
        self.filter_proton_tier = None;
        self.filter_deck_compatible = false;
        self.filter_controller_full = false;
        self.filter_unplayed_only = false;
        self.filter_hltb_min.clear();
        self.filter_hltb_max.clear();
        self.filter_playtime_min.clear();
        self.filter_playtime_max.clear();
        match qv {
            QuickView::Cozy => self.filter_genre = "Cozy".into(),
            QuickView::StoryRich => self.filter_genre = "Story Rich".into(),
            QuickView::GreatOnDeck => {
                self.filter_proton_tier = Some(ProtonTier::Gold);
                self.filter_controller_full = true;
            }
            // ShortSessions (HLTB <= 120 min) is applied via hltb_max_minutes
            // in `filtered_games`, not stored in a filter field.
            QuickView::All | QuickView::ShortSessions => {}
        }
    }
}
