//! Personal data: taste profile, preferences, story marks, progress, achievements.

use super::*;

pub(crate) fn library_taste_profile(
    cache: &vapourfly_api::cache::DiskCache,
    account: Option<&str>,
    games: &[Game],
    preferences: &Result<Preferences, String>,
    progress: &Result<std::collections::BTreeMap<u32, vapourfly_core::progress::Summary>, String>,
) -> Result<Arc<vapourfly_api::profile::AccountProfile>, String> {
    let id = account.ok_or("Scan the selected account's Library first.")?;
    let preferences = preferences.as_ref().map_err(Clone::clone)?;
    let progress = progress.as_ref().map_err(Clone::clone)?;
    let activity = vapourfly_api::activity::load(cache, id).map_err(|e| e.to_string())?;
    vapourfly_api::profile::derive(
        id,
        games,
        preferences,
        activity.as_ref(),
        progress,
        chrono::Utc::now().timestamp(),
    )
    .map(Arc::new)
    .map_err(|e| e.to_string())
}

pub(crate) fn load_library_preferences(
    root: &Path,
    account: Option<&str>,
    demo: bool,
) -> Result<Preferences, String> {
    if demo {
        return Ok(Preferences::new());
    }
    let id = account.ok_or("Scan the selected account's Library first.")?;
    preferences::load(root, id).map_err(|e| e.to_string())
}

impl VapourflyApp {
    pub(crate) fn achievement_refreshing(&self) -> bool {
        self.achievement_job_id.is_some()
    }

    pub(crate) fn achievement_coverage_summary(&self) -> String {
        let coverage = self.achievement_coverage.as_ref().map_or_else(
            || "coverage not inspected".into(),
            |coverage| format!(
                "{} selected; {} available; {} stale; {} unavailable; {} missing; {} attempted; stop {:?}",
                coverage.selected, coverage.available, coverage.stale, coverage.unavailable,
                coverage.missing, coverage.attempted, coverage.stop_reason,
            ),
        );
        format!(
            "Steam achievements (active subset): {coverage}; {} pending",
            self.achievement_pending
        )
    }

    pub(crate) fn achievement_summary(&self, app_id: u32) -> String {
        let summary = self.achievement_progress.get(&app_id).map_or_else(
            || "Steam achievements: unknown / not fetched".into(),
            |p| p.summary(),
        );
        if self.achievement_job_id.is_some() {
            format!("{summary}; loading")
        } else if let Some(message) = &self.achievement_msg {
            format!("{summary}; {message}")
        } else {
            summary
        }
    }

    pub(crate) fn game_progress(&self, app_id: u32) -> Option<&vapourfly_core::progress::Summary> {
        let snapshot = self.prepared_snapshot.as_ref()?;
        if snapshot.fingerprint != self.library_prepare_fingerprint() {
            return None;
        }
        snapshot.progress.as_ref().ok()?.get(&app_id)
    }

    pub(crate) fn game_progress_summary(&self, app_id: u32) -> String {
        let Some(snapshot) = self
            .prepared_snapshot
            .as_ref()
            .filter(|s| s.fingerprint == self.library_prepare_fingerprint())
        else {
            return "Progress evidence loading".into();
        };
        match &snapshot.progress {
            Ok(progress) => progress.get(&app_id).map_or_else(
                || "Progress unavailable: game is not in the prepared Library".into(),
                vapourfly_core::progress::Summary::label,
            ),
            Err(error) => format!("Progress unavailable: {error}"),
        }
    }

    pub(crate) fn progress_coverage(&self) -> String {
        let Some(snapshot) = self
            .prepared_snapshot
            .as_ref()
            .filter(|s| s.fingerprint == self.library_prepare_fingerprint())
        else {
            return "Progress evidence loading".into();
        };
        match &snapshot.progress {
            Ok(progress) => format!(
                "Progress: {}/{} with achievement counts; {} unknown activity. Story marks are local; near-perfect requires fresh 90%..<100%.",
                progress
                    .values()
                    .filter(|p| p.achievements.is_some())
                    .count(),
                progress.len(),
                progress
                    .values()
                    .filter(|p| p.activity == vapourfly_core::progress::Activity::Unknown)
                    .count(),
            ),
            Err(error) => format!("Progress unavailable: {error}"),
        }
    }

    pub(crate) fn taste_profile(
        &self,
    ) -> Result<&Arc<vapourfly_api::profile::AccountProfile>, String> {
        self.prepared_snapshot
            .as_ref()
            .filter(|s| s.fingerprint == self.library_prepare_fingerprint())
            .ok_or_else(|| "Prepare the selected account's Library first.".to_string())?
            .taste
            .as_ref()
            .map_err(Clone::clone)
    }

    pub(crate) fn prepared_preferences(&self) -> Result<&Preferences, String> {
        self.prepared_snapshot
            .as_ref()
            .filter(|s| s.fingerprint == self.library_prepare_fingerprint())
            .ok_or_else(|| "Prepare the selected account's Library first.".to_string())?
            .preferences
            .as_ref()
            .map_err(Clone::clone)
    }

    pub(crate) fn preference_summary(&self, app_id: u32) -> String {
        match self.prepared_preferences() {
            Ok(prefs) => prefs.get(&app_id).map_or_else(
                || "No explicit preference".into(),
                |p| p.label(chrono::Utc::now().timestamp()),
            ),
            Err(error) => format!("Preferences unavailable: {error}"),
        }
    }

    pub(crate) fn edit_preference(
        &mut self,
        app_id: Option<u32>,
        choice: Option<Choice>,
    ) -> Result<(), String> {
        if self.ui_demo {
            return Err("Preference edits are disabled in demo mode.".into());
        }
        let account = self.active_account().ok_or("Select a Steam account.")?;
        let snapshot = self
            .prepared_snapshot
            .as_ref()
            .filter(|s| s.fingerprint == self.library_prepare_fingerprint())
            .ok_or("Prepare the selected account's Library first.")?;
        if self
            .scan_result
            .as_ref()
            .is_none_or(|s| s.account != account.account_name)
        {
            return Err("Scan the selected account's Library first.".into());
        }
        let id = account.steam_id64.clone();
        let result = if let Some(app_id) = app_id {
            if !snapshot.games.iter().any(|g| g.app_id == app_id) {
                return Err("AppID is not in the selected account's Library.".into());
            }
            preferences::set(
                &self.preferences_dir,
                &id,
                app_id,
                choice,
                chrono::Utc::now().timestamp(),
            )
            .map(|_| ())
        } else {
            if choice.is_some() {
                return Err("Account-wide choices are not supported.".into());
            }
            preferences::reset_all(&self.preferences_dir, &id)
        };
        // Reload even on partial reset failure; never leave old feedback active in memory.
        let loaded = preferences::load(&self.preferences_dir, &id).map_err(|e| e.to_string());
        self.prepared_snapshot.as_mut().unwrap().preferences = loaded;
        let snapshot = self.prepared_snapshot.as_mut().unwrap();
        snapshot.taste = library_taste_profile(
            &vapourfly_api::cache::DiskCache::new(self.cache_dir.clone()),
            Some(&id),
            &snapshot.games,
            &snapshot.preferences,
            &snapshot.progress,
        );
        self.preferences_generation = self.preferences_generation.wrapping_add(1);
        let rerun_recommend = self.recommend_loading || !self.recommend_results.is_empty();
        self.clear_personalized_results();
        result.map_err(|e| e.to_string())?;
        self.prepared_preferences()?;
        if rerun_recommend {
            self.start_recommend_preview();
        }
        Ok(())
    }

    pub(crate) fn preview_personal_clear(
        &self,
        scope: vapourfly_api::personal_data::ClearScope,
    ) -> Result<vapourfly_api::personal_data::ClearPlan, String> {
        if self.ui_demo || self.activity_loading || self.achievement_refreshing() {
            return Err("Cleanup unavailable in demo mode or during personal refresh; finish or cancel refresh first.".into());
        }
        let account = self.active_account().ok_or("Select a Steam account.")?;
        vapourfly_api::personal_data::prepare_clear(
            &vapourfly_api::cache::DiskCache::new(&self.cache_dir),
            &self.story_dir,
            &self.preferences_dir,
            &account.steam_id64,
            scope,
        )
        .map_err(|error| error.to_string())
    }

    pub(crate) fn confirm_personal_clear(
        &mut self,
        plan: vapourfly_api::personal_data::ClearPlan,
    ) -> Result<(), String> {
        if self.ui_demo
            || self
                .active_account()
                .is_none_or(|a| !plan.is_for(&a.steam_id64))
        {
            return Err("Account changed or demo mode enabled; cleanup cancelled.".into());
        }
        if self.activity_loading || self.achievement_refreshing() {
            return Err("Finish or cancel personal refresh before clearing records.".into());
        }
        let result = plan.clear().map_err(|error| error.to_string());
        // A partial deletion also invalidates all derived/late results. Reload
        // cache-only evidence, never rescan or automatically fetch cleared data.
        self.activity_snapshot = None;
        self.activity_account_id = None;
        self.activity_msg = None;
        self.achievement_progress.clear();
        self.achievement_coverage = None;
        self.achievement_pending = 0;
        self.achievement_msg = None;
        self.cache_refresh_generation = self.cache_refresh_generation.wrapping_add(1);
        self.preferences_generation = self.preferences_generation.wrapping_add(1);
        self.prepared_snapshot = None;
        self.prepare_job_id = None;
        self.prepare_fingerprint = None;
        self.prepare_result.clear();
        self.clear_personalized_results();
        self.ensure_library_prepared();
        result
    }

    pub(crate) fn clear_personalized_results(&mut self) {
        self.recommend_results.clear();
        self.recommend_selected = None;
        self.recommend_job_id = None;
        self.recommend_loading = false;
        self.discover_results.clear();
        self.discover_last_playlist = None;
        self.discover_job_id = None;
        self.discover_loading = false;
    }

    pub(crate) fn set_story_completed(
        &mut self,
        app_id: u32,
        completed: bool,
    ) -> Result<(), String> {
        if self.ui_demo {
            return Err("Story edits are disabled in demo mode.".into());
        }
        let account = self.active_account().ok_or("Select a Steam account.")?;
        if self
            .scan_result
            .as_ref()
            .is_none_or(|s| s.account != account.account_name)
            || self.game_progress(app_id).is_none()
        {
            return Err("Prepare the selected account's owned Library first.".into());
        }
        vapourfly_core::progress::set_story_completed(
            &self.story_dir,
            &account.steam_id64,
            app_id,
            completed,
        )
        .map_err(|e| e.to_string())?;
        if let Some(summary) = self
            .prepared_snapshot
            .as_mut()
            .and_then(|s| s.progress.as_mut().ok())
            .and_then(|p| p.get_mut(&app_id))
        {
            summary.story_completed = completed;
        }
        if let Some(snapshot) = self.prepared_snapshot.as_mut()
            && let (Ok(profile), Ok(progress)) = (&mut snapshot.taste, &snapshot.progress)
        {
            let profile = Arc::make_mut(profile);
            profile.traits = vapourfly_core::traits::derive(&profile.taste, progress);
        }
        // A story edit changes ranking evidence; late pre-edit jobs cannot be accepted.
        self.preferences_generation = self.preferences_generation.wrapping_add(1);
        let rerun_recommend = self.recommend_loading || !self.recommend_results.is_empty();
        self.clear_personalized_results();
        if rerun_recommend {
            self.start_recommend_preview();
        }
        Ok(())
    }
}
