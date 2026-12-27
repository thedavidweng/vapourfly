//! Playlist store, editor, and generator (Discover/Dynamic/Mood/junk) workflows.

use std::collections::HashMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use super::*;

/// GUI-owned generator identity for playlist-store slots.
///
/// Core engines produce playlists; the GUI assigns a **stable playlist id**
/// per identity and overwrites that slot on regenerate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GeneratorIdentity {
    /// Single Discover slot (seed is presentation-only; id does not vary).
    Discover,
    Dynamic(DynamicTemplate),
    Mood(EditorialMood),
}

impl GeneratorIdentity {
    /// Stable, readable playlist id for this generator slot.
    pub(crate) fn slot_id(self) -> String {
        match self {
            Self::Discover => "discover".into(),
            Self::Dynamic(template) => format!("dynamic-{}", template.id()),
            Self::Mood(mood) => format!("mood-{}", mood.id()),
        }
    }
}

/// Assign the stable slot id and write the playlist to `store_dir`.
///
/// Returns the playlist as stored (id rewritten to the slot id). Content
/// (name, description, app ids / rules) is otherwise left unchanged.
pub(crate) fn put_generator_slot(
    store_dir: &Path,
    identity: GeneratorIdentity,
    mut playlist: PlaylistFile,
) -> Result<PlaylistFile, String> {
    playlist.playlist.id = identity.slot_id();
    playlist_store::put(store_dir, &playlist).map_err(|e| e.to_string())?;
    Ok(playlist)
}

/// Result of a generator background job (Dynamic / Mood).
///
/// Carries the [`GeneratorIdentity`] captured at job start time so the
/// consumer can write the result to the correct stable slot even if the user
/// changes the chooser while the job is running. Without this, the poll would
/// re-read the current chooser and store the result under the wrong slot
/// (input drift). Input-drift protection is handled by the [`JobTicket`]
/// fingerprint compared in [`JobSlot::take_if`].
#[derive(Clone, Debug)]
pub(crate) struct GeneratorJobResult {
    pub(crate) identity: GeneratorIdentity,
    pub(crate) playlist: PlaylistFile,
}

/// Right-workspace tab in the Playlists master-detail.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) enum PlaylistDetailTab {
    #[default]
    Games,
    Rules,
    Match,
}

/// Match sub-tab in the Playlists right workspace.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(crate) enum PlaylistMatchTab {
    #[default]
    Owned,
    Missing,
}

/// Human-readable label for a single playlist rule.
pub(crate) fn rule_label(rule: &PlaylistRule) -> String {
    match rule {
        PlaylistRule::Installed => "Installed".into(),
        PlaylistRule::NotJunk => "Not junk".into(),
        PlaylistRule::NotHidden => "Not hidden".into(),
        PlaylistRule::ControllerSupportFull => "Full controller".into(),
        PlaylistRule::ProtonAtLeast { tier } => format!("Proton {}+", proton_tier_label(*tier)),
        PlaylistRule::HltbMaxMinutes { minutes } => {
            if *minutes >= 60 && *minutes % 60 == 0 {
                format!("HLTB ≤ {}h", minutes / 60)
            } else {
                format!("HLTB ≤ {minutes}m")
            }
        }
        PlaylistRule::PlaytimeBetween { min, max } => format!("Played {min}–{max}m"),
        PlaylistRule::RatingAtLeast { rating_0_5 } => format!("Rating ≥ {rating_0_5:.1}"),
        PlaylistRule::HasGenre { genre } => format!("Genre: {genre}"),
        PlaylistRule::HasTag { tag } => format!("Tag: {tag}"),
        PlaylistRule::And(rules) => format!("All of ({})", rules.len()),
        PlaylistRule::Or(rules) => format!("Any of ({})", rules.len()),
        PlaylistRule::Not(_) => "Not".into(),
    }
}

/// Recursively render a rule tree with remove buttons.
/// Nested And/Or/Not rules are rendered with indentation.
pub(crate) fn manual_playlist_app_ids_csv(pf: &PlaylistFile) -> String {
    match &pf.playlist.content {
        PlaylistContent::Manual { app_ids } => app_ids
            .iter()
            .map(|id| id.to_string())
            .collect::<Vec<_>>()
            .join(", "),
        PlaylistContent::Rules { .. } => String::new(),
    }
}

/// Render a playlist's rules as a pretty-printed JSON array string, or an
/// empty string for manual playlists. Used to populate the Rules JSON edit
/// field when loading an existing playlist.
pub(crate) fn playlist_rules_json(pf: &PlaylistFile) -> String {
    match &pf.playlist.content {
        PlaylistContent::Rules { rules } => serde_json::to_string_pretty(rules).unwrap_or_default(),
        PlaylistContent::Manual { .. } => String::new(),
    }
}

/// Stable hash of a playlist's full content (manual AppIDs or rules JSON), so
/// the Playlist Match fingerprint changes when the content is edited — not just
/// when the playlist id changes.
pub(crate) fn playlist_content_hash(pf: &PlaylistFile) -> u64 {
    match &pf.playlist.content {
        PlaylistContent::Manual { app_ids } => {
            let mut app_ids = app_ids.clone();
            app_ids.sort_unstable();
            app_ids.dedup();
            let mut hasher = DefaultHasher::new();
            "manual".hash(&mut hasher);
            app_ids.hash(&mut hasher);
            hasher.finish()
        }
        PlaylistContent::Rules { rules } => fingerprint_u64(&format!(
            "rules:{}",
            serde_json::to_string(rules).unwrap_or_default()
        )),
    }
}

/// Fingerprint for a dry-run job: the target action + all input AppIDs (junk
/// selection, recommend results, or playlist AppIDs). Used so a dry-run is
/// invalidated if the inputs change before the background job completes.
pub(crate) fn dry_run_fingerprint(
    action: &PendingAction,
    junk_selected: &std::collections::HashSet<u32>,
    recommend_results: &[Recommendation],
    scan_generation: u64,
) -> String {
    let mut app_ids: Vec<u32> = match action {
        PendingAction::JunkApply | PendingAction::JunkHide => {
            junk_selected.iter().copied().collect()
        }
        PendingAction::RecommendCollection => recommend_results.iter().map(|r| r.app_id).collect(),
        PendingAction::PlaylistSync(pf) => match &pf.playlist.content {
            PlaylistContent::Manual { app_ids } => app_ids.clone(),
            PlaylistContent::Rules { .. } => Vec::new(),
        },
        PendingAction::BackupRestore(_) => vec![],
    };
    app_ids.sort_unstable();
    format!("dry_run:{action:?}:apps={app_ids:?}:lib={scan_generation}")
}

/// Display label for the playlist content type.
pub(crate) fn playlist_content_type_label(content: &PlaylistContent) -> &'static str {
    match content {
        PlaylistContent::Manual { .. } => "Manual",
        PlaylistContent::Rules { .. } => "Rules",
    }
}

/// Deterministic number of games in a playlist (manual count, or rule count
/// from the match report when available).
pub(crate) fn playlist_game_count(
    content: &PlaylistContent,
    report: Option<&PlaylistMatchReport>,
) -> usize {
    match content {
        PlaylistContent::Manual { app_ids } => app_ids.len(),
        PlaylistContent::Rules { .. } => report.map(|r| r.owned.len()).unwrap_or(0),
    }
}

/// Deterministic cover AppID for a playlist: first explicit AppID for manual
/// playlists, or a hash-derived id for rule-based playlists so the cover is
/// stable across sessions.
pub(crate) fn playlist_cover_app_id(content: &PlaylistContent) -> u32 {
    match content {
        PlaylistContent::Manual { app_ids } => app_ids.first().copied().unwrap_or(0),
        PlaylistContent::Rules { .. } => 0,
    }
}

/// Average HLTB main-story time (in minutes) across the AppIDs in a playlist.
pub(crate) fn playlist_avg_hltb(
    content: &PlaylistContent,
    report: Option<&PlaylistMatchReport>,
    games: &[Game],
) -> Option<u32> {
    let ids: &[u32] = match content {
        PlaylistContent::Manual { app_ids } => app_ids,
        PlaylistContent::Rules { .. } => report.map(|r| r.owned.as_slice()).unwrap_or(&[]),
    };
    if ids.is_empty() {
        return None;
    }
    let mut sum = 0u64;
    let mut count = 0u32;
    let mut accumulate = |game: &Game| {
        if let Some(seconds) = signal::main_story_seconds(game) {
            sum += u64::from(seconds / 60);
            count += 1;
        }
    };
    // Count every playlist entry, including a duplicate AppID, so the average
    // matches the entry count shown next to it.
    if ids.len() <= 8 {
        for id in ids {
            if let Some(game) = games.iter().find(|game| game.app_id == *id) {
                accumulate(game);
            }
        }
    } else {
        let mut wanted: HashMap<u32, u32> = HashMap::new();
        for id in ids {
            *wanted.entry(*id).or_insert(0) += 1;
        }
        for game in games {
            if let Some(&times) = wanted.get(&game.app_id) {
                for _ in 0..times {
                    accumulate(game);
                }
            }
        }
    }
    if count == 0 {
        return None;
    }
    Some((sum / u64::from(count)) as u32)
}

impl VapourflyApp {
    pub(crate) fn junk_preview_fp(&self, mode: &JunkMode) -> String {
        // Covers mode + library generation + override/cache generation so a
        // rescan or cache refresh invalidates an in-flight preview.
        format!(
            "junk_preview:{mode:?}:lib={}:ovr={}",
            self.scan_generation, self.cache_refresh_generation
        )
    }

    pub(crate) fn recommend_fp(&self, request: &RecommendRequest) -> String {
        format!(
            "recommend:{request:?}:lib={}:prefs={}",
            self.library_prepare_fingerprint(),
            self.preferences_generation
        )
    }

    pub(crate) fn discover_fp(&self, options: &DiscoverOptions) -> String {
        format!(
            "discover:{options:?}:lib={}:prefs={}",
            self.library_prepare_fingerprint(),
            self.preferences_generation
        )
    }

    pub(crate) fn dynamic_fp(
        &self,
        template: DynamicTemplate,
        session_minutes: u32,
        count: usize,
    ) -> String {
        format!(
            "dynamic:{}:{session_minutes}:{count}:lib={}",
            template.id(),
            self.scan_generation
        )
    }

    pub(crate) fn mood_fp(&self, mood: EditorialMood) -> String {
        format!("mood:{}:lib={}", mood.id(), self.scan_generation)
    }

    pub(crate) fn playlist_match_fp(&self, pf: &PlaylistFile) -> String {
        // Covers the playlist id + a hash of the full content (manual AppIDs
        // or rules) + library generation + price-cache generation, so editing
        // the playlist, rescanning, or refreshing the cache invalidates an
        // in-flight match.
        format!(
            "playlist_match:{}:content={:x}:lib={}:price={}",
            pf.playlist.id,
            playlist_content_hash(pf),
            self.scan_generation,
            self.cache_refresh_generation
        )
    }

    pub(crate) fn current_playlist_match_fp(&self) -> String {
        self.build_playlist_from_edit_fields()
            .ok()
            .map(|pf| self.playlist_match_fp(&pf))
            .unwrap_or_default()
    }

    /// Start Junk Preview in a background thread.
    pub(crate) fn start_junk_preview(&mut self) {
        if self.junk_preview_loading {
            return;
        }
        let mode = self.junk_mode.mode();
        // Always use the Default snapshot (pre-classified, Arc clone is
        // cheap). The non-Default classification happens inside
        // evaluate_junk which reads signals directly — it does NOT read
        // game.is_junk — so we don't need apply_junk_flags at all for the
        // preview. This keeps all heavy work off the UI thread.
        let Some(games) = self.prepared_games(JunkMode::Default) else {
            return;
        };
        let overrides = self
            .prepared_snapshot
            .as_ref()
            .map(|s| s.overrides.clone())
            .unwrap_or_default();

        self.junk_preview_loading = true;
        let fingerprint = self.junk_preview_fp(&mode);
        let job_id = self
            .job_runner
            .next_ticket(WorkflowKind::JunkPreview, &fingerprint);
        self.junk_preview_job_id = Some(job_id);
        JUNK_PREVIEW_RESULT.clear();

        let repaint = self.repaint.clone();
        std::thread::spawn(move || {
            let results = evaluate_junk(&games, &JunkRules::default(), &mode, &overrides);
            repaint.request();
            JUNK_PREVIEW_RESULT.set(job_id, Ok(results));
        });
    }

    /// Start Recommendations Preview in a background thread.
    pub(crate) fn start_recommend_preview(&mut self) {
        self.start_recommend_preview_at(chrono::Utc::now().timestamp());
    }

    pub(crate) fn start_recommend_preview_at(&mut self, now: i64) {
        if self.recommend_loading {
            return;
        }
        let Some(request) = self.ok_or_err(self.recommend_request_from_inputs()) else {
            return;
        };
        let Some(games) = self.prepared_games(JunkMode::Default) else {
            return;
        };

        self.recommend_loading = true;
        let preferences = match self.prepared_preferences() {
            Ok(prefs) => prefs.clone(),
            Err(error) => {
                self.recommend_loading = false;
                self.error = Some(error);
                return;
            }
        };
        let profile = match self.taste_profile() {
            Ok(profile) => Arc::clone(profile),
            Err(error) => {
                self.recommend_loading = false;
                self.error = Some(error);
                return;
            }
        };
        let progress = match &self.prepared_snapshot.as_ref().unwrap().progress {
            Ok(progress) => progress.clone(),
            Err(error) => {
                self.recommend_loading = false;
                self.error = Some(error.clone());
                return;
            }
        };
        // The request is captured at start time (recommend_request_at_start)
        // so Match % is computed against the request the user actually
        // submitted, not the current inputs (e.g. if Deck mode changes mid-job).
        let fingerprint = self.recommend_fp(&request);
        let job_id = self
            .job_runner
            .next_ticket(WorkflowKind::RecommendPreview, &fingerprint);
        self.recommend_job_id = Some(job_id);
        self.recommend_request_at_start = Some(request.clone());
        RECOMMEND_RESULT.clear();

        let repaint = self.repaint.clone();
        std::thread::spawn(move || {
            let results = recommend_personalized(
                &games,
                &request,
                &preferences,
                &profile.taste,
                &progress,
                now,
            );
            repaint.request();
            RECOMMEND_RESULT.set(job_id, Ok(results));
        });
    }

    /// Start Discover generate in a background thread.
    pub(crate) fn start_discover_generate(&mut self) {
        if self.discover_loading {
            return;
        }
        self.discover_results.clear();
        self.discover_last_playlist = None;
        let Some(options) = self.ok_or_err(self.discover_options_from_inputs()) else {
            return;
        };
        let Some(games) = self.prepared_games(JunkMode::Default) else {
            return;
        };

        self.discover_loading = true;
        let preferences = match self.prepared_preferences() {
            Ok(prefs) => prefs.clone(),
            Err(error) => {
                self.discover_loading = false;
                self.error = Some(error);
                return;
            }
        };
        let profile = match self.taste_profile() {
            Ok(profile) => profile.clone(),
            Err(error) => {
                self.discover_loading = false;
                self.error = Some(error);
                return;
            }
        };
        let progress = match &self.prepared_snapshot.as_ref().unwrap().progress {
            Ok(progress) => progress.clone(),
            Err(error) => {
                self.discover_loading = false;
                self.error = Some(error.clone());
                return;
            }
        };
        let fingerprint = self.discover_fp(&options);
        let job_id = self
            .job_runner
            .next_ticket(WorkflowKind::Discover, &fingerprint);
        self.discover_job_id = Some(job_id);
        DISCOVER_RESULT.clear();

        let repaint = self.repaint.clone();
        std::thread::spawn(move || {
            let picks = discover::rank_discover_personalized(
                &games,
                &options,
                &preferences,
                &profile.taste,
                &progress,
                chrono::Utc::now().timestamp(),
            );
            let pf = discover::playlist_from_discover_picks(&games, &options, &picks);
            repaint.request();
            DISCOVER_RESULT.set(job_id, Ok((picks, pf)));
        });
    }

    /// Start Dynamic generate in a background thread.
    pub(crate) fn start_dynamic_generate(&mut self) {
        if self.dynamic_loading {
            return;
        }
        let Some(template) = DynamicTemplate::parse(&self.dynamic_template) else {
            self.error = Some("Unknown template. Use deck-session or finish-it.".into());
            return;
        };
        let Some(session_minutes) =
            self.ok_or_err(parse_required("Session minutes", &self.dynamic_minutes))
        else {
            return;
        };
        let Some(count) = self.ok_or_err(parse_required("Count", &self.dynamic_count)) else {
            return;
        };
        let Some(games) = self.prepared_games(JunkMode::Default) else {
            return;
        };

        self.dynamic_loading = true;
        let fingerprint = self.dynamic_fp(template, session_minutes, count);
        let job_id = self
            .job_runner
            .next_ticket(WorkflowKind::Dynamic, &fingerprint);
        self.dynamic_job_id = Some(job_id);
        let identity = GeneratorIdentity::Dynamic(template);
        DYNAMIC_RESULT.clear();

        let repaint = self.repaint.clone();
        std::thread::spawn(move || {
            let pf = dynamic::compile_dynamic_template(
                template,
                &games,
                &DynamicTemplateOptions {
                    session_minutes,
                    count,
                },
            );
            repaint.request();
            DYNAMIC_RESULT.set(
                job_id,
                Ok(GeneratorJobResult {
                    identity,
                    playlist: pf,
                }),
            );
        });
    }

    /// Start Mood generate in a background thread.
    pub(crate) fn start_mood_generate(&mut self) {
        if self.mood_loading {
            return;
        }
        let Some(mood) = EditorialMood::parse(&self.editorial_mood) else {
            self.error = Some("Unknown mood. Pick one from the list.".into());
            return;
        };
        let Some(games) = self.prepared_games(JunkMode::Default) else {
            return;
        };

        self.mood_loading = true;
        let fingerprint = self.mood_fp(mood);
        let job_id = self
            .job_runner
            .next_ticket(WorkflowKind::Mood, &fingerprint);
        self.mood_job_id = Some(job_id);
        // Capture identity at start time; input-drift protection is handled by
        // the JobTicket fingerprint (compared on poll).
        let identity = GeneratorIdentity::Mood(mood);
        MOOD_RESULT.clear();

        let repaint = self.repaint.clone();
        std::thread::spawn(move || {
            let pf = mood::compile_editorial_mood(mood, &games, 25);
            repaint.request();
            MOOD_RESULT.set(
                job_id,
                Ok(GeneratorJobResult {
                    identity,
                    playlist: pf,
                }),
            );
        });
    }

    /// Consume finished Dynamic + Mood generator results.
    ///
    /// Each result carries the [`GeneratorIdentity`] and input fingerprint
    /// captured at job start time. The result is written to the slot named by
    /// the **start-time** identity — never the current chooser — so changing
    /// the chooser mid-job cannot redirect the result (input drift). Input-drift
    /// protection is handled by the [`JobTicket`] fingerprint compared in
    /// [`JobSlot::take_if`]: a result computed for different inputs is discarded
    /// before reaching here.
    pub(crate) fn poll_generator_results(&mut self) {
        // Validate fingerprints against the current chooser inputs + library
        // generation so a rescan or chooser change invalidates an in-flight job.
        if self.dynamic_loading
            && let Some(expected) = self.dynamic_job_id
        {
            let template = DynamicTemplate::parse(&self.dynamic_template);
            let session_minutes = parse_required("Session minutes", &self.dynamic_minutes).ok();
            let count = parse_required("Count", &self.dynamic_count).ok();
            let current_fp = match (template, session_minutes, count) {
                (Some(t), Some(sm), Some(c)) => self.dynamic_fp(t, sm, c),
                _ => String::new(),
            };
            if current_fp.is_empty() || expected.fingerprint != fingerprint_u64(&current_fp) {
                self.dynamic_loading = false;
                self.dynamic_job_id = None;
            } else if let Some(result) =
                super::jobs_poll::take_finished_job(&DYNAMIC_RESULT, &mut self.dynamic_job_id)
            {
                self.dynamic_loading = false;
                self.apply_generator_result(result);
            }
        }

        if self.mood_loading
            && let Some(expected) = self.mood_job_id
        {
            let current_fp = EditorialMood::parse(&self.editorial_mood)
                .map(|m| self.mood_fp(m))
                .unwrap_or_default();
            if current_fp.is_empty() || expected.fingerprint != fingerprint_u64(&current_fp) {
                self.mood_loading = false;
                self.mood_job_id = None;
            } else if let Some(result) =
                super::jobs_poll::take_finished_job(&MOOD_RESULT, &mut self.mood_job_id)
            {
                self.mood_loading = false;
                self.apply_generator_result(result);
            }
        }
    }

    /// Store a finished generator playlist in its stable slot and adopt it
    /// into the Playlists edit surface.
    pub(crate) fn apply_generator_result(&mut self, result: Result<GeneratorJobResult, String>) {
        match result {
            Ok(job_result) => {
                match self.store_generator_playlist(job_result.identity, job_result.playlist) {
                    Ok(stored) => {
                        self.adopt_playlist_for_edit(&stored);
                        self.refresh_playlist_store_ids();
                    }
                    Err(e) => self.error = Some(e),
                }
            }
            Err(e) => self.error = Some(e),
        }
    }

    /// Start Playlist Match in a background thread.
    pub(crate) fn start_playlist_match(&mut self, pf: PlaylistFile) {
        if self.playlist_match_loading {
            return;
        }
        let Some(games) = self.prepared_games(JunkMode::Default) else {
            return;
        };

        self.playlist_match_loading = true;
        let fingerprint = self.playlist_match_fp(&pf);
        let job_id = self
            .job_runner
            .next_ticket(WorkflowKind::PlaylistMatch, &fingerprint);
        self.playlist_match_job_id = Some(job_id);
        PLAYLIST_MATCH_RESULT.clear();

        let repaint = self.repaint.clone();
        let cache_dir = self.cache_dir.clone();
        let offline = self.offline_mode;
        let (cc, lang) = self
            .config
            .as_ref()
            .map(|c| (c.cc.clone(), c.lang.clone()))
            .unwrap_or_else(|| ("us".to_string(), "english".to_string()));
        std::thread::spawn(move || {
            // Two-pass match with missing-entry store details is owned by
            // the workflow module (shared with the CLI).
            let cache = vapourfly_api::cache::DiskCache::new(cache_dir);
            let result = vapourfly_api::workflow::match_playlist_full(
                &pf, &games, &cache, offline, &cc, &lang,
            )
            .map_err(|e| format!("Match failed: {e}"));
            repaint.request();
            PLAYLIST_MATCH_RESULT.set(job_id, result);
        });
    }

    pub(crate) fn recommend_request_from_inputs(&self) -> Result<RecommendRequest, String> {
        Ok(RecommendRequest {
            available_minutes: parse_required("Available minutes", &self.recommend_minutes)?,
            intent: if self.recommend_finish_short_game {
                vapourfly_core::models::RecommendIntent::FinishShortGame
            } else {
                vapourfly_core::models::RecommendIntent::Session
            },
            count: parse_required("Count", &self.recommend_count)?,
            deck_mode: self.recommend_deck,
            include_installed_only: self.recommend_installed_only,
            seed: parse_optional("Seed", &self.recommend_seed)?,
            exclude_collections: self.recommend_exclude_collections.clone(),
        })
    }

    pub(crate) fn discover_options_from_inputs(&self) -> Result<DiscoverOptions, String> {
        Ok(DiscoverOptions {
            seed_app_id: self.resolve_discover_seed()?,
            count: parse_required("Discover count", &self.discover_count)?,
        })
    }

    /// Accept a numeric AppID or a library game name (case-insensitive).
    pub(crate) fn resolve_discover_seed(&self) -> Result<Option<u32>, String> {
        let raw = self.discover_seed.trim();
        if raw.is_empty() {
            return Ok(None);
        }
        if let Ok(id) = raw.parse::<u32>() {
            return Ok(Some(id));
        }
        let query = raw.to_lowercase();
        let games = self
            .scan_result
            .as_ref()
            .map(|s| s.games.as_slice())
            .unwrap_or(&[]);
        if let Some(exact) = games.iter().find(|g| g.name.eq_ignore_ascii_case(raw)) {
            return Ok(Some(exact.app_id));
        }
        let matches: Vec<&Game> = games
            .iter()
            .filter(|g| g.name.to_lowercase().contains(&query))
            .collect();
        match matches.as_slice() {
            [one] => Ok(Some(one.app_id)),
            [] => Err(format!(
                "No library game matches “{raw}”. Try a fuller name or AppID."
            )),
            many => Err(format!(
                "{} games match “{raw}”. Use a fuller name or AppID.",
                many.len()
            )),
        }
    }

    /// Whether the playlist editor differs semantically from the playlist it
    /// last loaded or saved. Formatting-only edits (CSV spacing or JSON pretty
    /// printing) do not count as unsaved changes.
    pub(crate) fn playlist_editor_dirty(&self) -> bool {
        let Some(saved) = &self.playlist_saved_edit else {
            return !self.playlist_edit_id.is_empty()
                || !self.playlist_edit_name.is_empty()
                || !self.playlist_edit_description.is_empty()
                || !self.playlist_edit_app_ids.is_empty()
                || !self.playlist_edit_rules.is_empty();
        };
        match self.build_playlist_from_edit_fields() {
            Ok(current) => {
                let mut saved_playlist = saved.playlist.clone();
                if let PlaylistContent::Manual { app_ids } = &mut saved_playlist.content {
                    app_ids.sort_unstable();
                    app_ids.dedup();
                }
                if current.playlist != saved_playlist {
                    return true;
                }
                // Manual entries typed alongside a rule playlist cannot be
                // represented by the playlist format, but they are still
                // user-visible editor contents that an update relaunch would
                // discard. Treat them as unsaved rather than dropping them
                // silently.
                matches!(current.playlist.content, PlaylistContent::Rules { .. })
                    && !self.playlist_edit_app_ids.trim().is_empty()
            }
            Err(_) => true,
        }
    }

    pub(crate) fn playlist_store_path(&self) -> PathBuf {
        self.playlist_store_dir
            .clone()
            .unwrap_or_else(vapourfly_core::config::default_playlists_dir)
    }

    pub(crate) fn store_playlist(&self, pf: &PlaylistFile) -> Result<(), String> {
        playlist_store::put(&self.playlist_store_path(), pf)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// Write a generator result to its stable playlist slot (ADR-0007).
    pub(crate) fn store_generator_playlist(
        &self,
        identity: GeneratorIdentity,
        playlist: PlaylistFile,
    ) -> Result<PlaylistFile, String> {
        put_generator_slot(&self.playlist_store_path(), identity, playlist)
    }

    /// Load a playlist into the Playlists edit/match surface (and last-import).
    pub(crate) fn adopt_playlist_for_edit(&mut self, pf: &PlaylistFile) {
        self.playlist_last_import = Some(pf.clone());
        self.playlist_saved_edit = Some(pf.clone());
        self.playlist_edit_id = pf.playlist.id.clone();
        self.playlist_id_auto = false;
        self.playlist_edit_name = pf.playlist.name.clone();
        self.playlist_edit_description = pf.playlist.description.clone();
        self.playlist_edit_app_ids = manual_playlist_app_ids_csv(pf);
        self.playlist_edit_rules = playlist_rules_json(pf);
        self.playlist_edit_generation = self.playlist_edit_generation.wrapping_add(1);
        // Playlist Match runs entirely off-frame: clear any stale report and
        // launch a background match (no on-frame first pass).
        self.playlist_match_report = None;
        self.start_playlist_match_from_stored_ctx(pf);
    }

    /// Type into the name field. While `playlist_id_auto`, also slugifies id.
    pub(crate) fn apply_playlist_name_edit(&mut self, name: String) {
        self.playlist_edit_name = name;
        if self.playlist_id_auto {
            self.playlist_edit_id = playlist::slugify(&self.playlist_edit_name);
        }
    }

    /// Type into the id field; stops auto-slug from the name.
    pub(crate) fn apply_playlist_id_edit(&mut self, id: String) {
        self.playlist_edit_id = id;
        self.playlist_id_auto = false;
    }

    /// Blank the editor so Save creates a new playlist (FEATURES create/edit).
    pub(crate) fn reset_playlist_editor(&mut self) {
        self.playlist_last_import = None;
        self.playlist_saved_edit = None;
        self.playlist_edit_id.clear();
        self.playlist_edit_name.clear();
        self.playlist_edit_description.clear();
        self.playlist_edit_app_ids.clear();
        self.playlist_edit_rules.clear();
        self.playlist_match_report = None;
        self.playlist_id_auto = true;
        self.playlist_edit_generation = self.playlist_edit_generation.wrapping_add(1);
    }

    /// Store an imported playlist (file or share code) and adopt it, routing
    /// duplicate ids through the Replace confirm dialog.
    pub(crate) fn adopt_imported_playlist(&mut self, pf: PlaylistFile, success_msg: String) {
        if self.playlist_store_ids.contains(&pf.playlist.id) {
            self.playlist_dup_id_confirm = Some((pf.playlist.id.clone(), pf));
        } else if let Err(e) = self.store_playlist(&pf) {
            self.error = Some(e);
        } else {
            self.adopt_playlist_for_edit(&pf);
            self.refresh_playlist_store_ids();
            self.playlist_load_selected = pf.playlist.id.clone();
            self.success_msg = Some(success_msg);
        }
    }

    /// Parse the current rules JSON field into a Vec<PlaylistRule>.
    ///
    /// Returns an error if the JSON is invalid — never falls back to an
    /// empty array. This prevents visual rule mutations from silently
    /// wiping existing content when the JSON is malformed.
    pub(crate) fn parse_current_rules(&self) -> Result<Vec<PlaylistRule>, String> {
        let trimmed = self.playlist_edit_rules.trim();
        if trimmed.is_empty() {
            return Ok(Vec::new());
        }
        serde_json::from_str(trimmed).map_err(|e| format!("Invalid Rules JSON: {e}"))
    }

    /// Append a rule to the current rules JSON and update the edit field.
    /// Uses `parse_current_rules` to avoid data loss on invalid JSON.
    pub(crate) fn append_rule_to_json(&mut self, rule: PlaylistRule) -> Result<(), String> {
        let mut rules = self.parse_current_rules()?;
        rules.push(rule);
        self.playlist_edit_rules = serde_json::to_string_pretty(&rules).unwrap_or_default();
        Ok(())
    }

    /// Build a `PlaylistFile` from the current edit fields.
    ///
    /// When `playlist_edit_rules` is non-empty, it is parsed as a JSON rules
    /// array and a rule-based playlist is produced (App IDs are ignored).
    /// Otherwise the App IDs field is parsed into a manual playlist.
    pub(crate) fn build_playlist_from_edit_fields(&self) -> Result<PlaylistFile, String> {
        let id = self.playlist_edit_id.trim();
        if id.is_empty() {
            return Err("Playlist ID is required.".into());
        }
        // Validate ID for safe filesystem use (path traversal prevention).
        playlist_store::validate_playlist_id(id)?;
        let name = self.playlist_edit_name.trim();
        if name.is_empty() {
            return Err("Playlist name is required.".into());
        }

        let content = if self.playlist_edit_rules.trim().is_empty() {
            // Strict per-token AppID parsing — no silent drops, no empty tokens.
            let raw = self.playlist_edit_app_ids.trim();
            let mut app_ids = Vec::new();
            if !raw.is_empty() {
                let parts: Vec<&str> = raw.split(',').collect();
                for (i, part) in parts.iter().enumerate() {
                    let trimmed = part.trim();
                    if trimmed.is_empty() {
                        return Err(format!(
                            "Empty AppID at position {} — remove trailing commas or extra commas",
                            i + 1
                        ));
                    }
                    let parsed: u32 = trimmed.parse().map_err(|_| {
                        format!(
                            "Invalid AppID at position {}: '{trimmed}' is not a number",
                            i + 1
                        )
                    })?;
                    if parsed == 0 {
                        return Err(format!(
                            "Invalid AppID at position {}: 0 is not a valid Steam AppID",
                            i + 1
                        ));
                    }
                    app_ids.push(parsed);
                }
                // Sort + deduplicate for set semantics.
                app_ids.sort_unstable();
                app_ids.dedup();
            }
            PlaylistContent::Manual { app_ids }
        } else {
            let rules: Vec<PlaylistRule> = serde_json::from_str(self.playlist_edit_rules.trim())
                .map_err(|e| format!("Invalid Rules JSON: {e}"))?;
            if rules.is_empty() {
                return Err("Rules JSON must contain at least one rule.".into());
            }
            PlaylistContent::Rules { rules }
        };

        Ok(PlaylistFile {
            vapourfly_schema: VAPOURFLY_PLAYLIST_SCHEMA.into(),
            created_by: "user".into(),
            playlist: Playlist {
                id: id.to_string(),
                name: name.to_string(),
                description: self.playlist_edit_description.clone(),
                content,
            },
        })
    }

    pub(crate) fn export_loaded_playlist(&self) -> Result<(), String> {
        let pf = self
            .playlist_last_import
            .as_ref()
            .ok_or("Load or save a playlist before exporting.")?;
        if self.playlist_export_path.trim().is_empty() {
            return Err("Choose an export path before exporting.".into());
        }

        playlist::export_playlist(pf, Path::new(self.playlist_export_path.trim()))
            .map_err(|e| e.to_string())
    }

    pub(crate) fn resolve_dry_run_action(
        &self,
        action: PendingAction,
    ) -> Result<PendingAction, String> {
        // Rule-based Playlist Sync is now resolved off-frame inside the
        // background dry-run job (`generate_dry_run_plan`), so this no longer
        // matches rules on the UI frame. The action passes through unchanged;
        // any rule-resolution error surfaces as `dry_run_error` from the job.
        match action {
            PendingAction::PlaylistSync(pf) => {
                if matches!(pf.playlist.content, PlaylistContent::Rules { .. })
                    && !self.library_ready()
                {
                    return Err("Scan your library before syncing a rule-based playlist.".into());
                }
                Ok(PendingAction::PlaylistSync(pf))
            }
            other => Ok(other),
        }
    }

    /// Launch a background Playlist Match using the ctx captured on the last
    /// frame. Used by non-UI methods (e.g. `adopt_playlist_for_edit`) that do
    /// not receive an `window handle` directly. No-op before the first frame.
    pub(crate) fn start_playlist_match_from_stored_ctx(&mut self, pf: &PlaylistFile) {
        self.start_playlist_match(pf.clone());
    }

    /// Playlist Match with cache lookup, called from UI handlers that have ctx.
    /// Runs entirely off-frame (no on-frame first pass): clears any stale report
    /// and launches the background match.
    pub(crate) fn match_playlist_against_library_background(&mut self, pf: &PlaylistFile) {
        self.playlist_match_report = None;
        self.start_playlist_match(pf.clone());
    }

    /// Refresh the Load existing combo from the local playlist store.
    pub(crate) fn refresh_playlist_store_ids(&mut self) {
        // Always mark loaded so a transient failure does not re-list every frame.
        self.playlist_store_ids_loaded = true;
        match playlist_store::list_ids(&self.playlist_store_path()) {
            Ok(ids) => self.playlist_store_ids = ids,
            Err(e) => self.error = Some(format!("Failed to list playlists: {e}")),
        }
        match playlist_store::list_all(&self.playlist_store_path()) {
            Ok(entries) => self.playlist_rail_entries = entries,
            Err(e) => {
                // list_all only fails if the directory itself can't be read;
                // clear the rail rather than crashing the view.
                self.playlist_rail_entries = Vec::new();
                self.error = Some(format!("Failed to load playlist rail: {e}"));
            }
        }
    }

    /// Load a playlist id from the store into the edit/match surface.
    pub(crate) fn load_playlist_from_store(&mut self, id: &str) -> Result<(), String> {
        let pf = playlist_store::get(&self.playlist_store_path(), id).map_err(|e| e.to_string())?;
        self.adopt_playlist_for_edit(&pf);
        self.playlist_load_selected = id.to_string();
        Ok(())
    }

    /// Generate Discover playlist into the stable slot and populate on-page results.
    #[cfg(test)]
    pub(crate) fn run_discover_generate(&mut self) -> Result<PlaylistFile, String> {
        let options = self.discover_options_from_inputs()?;
        let games = self
            .prepared_games(JunkMode::Default)
            .ok_or_else(|| "Scan your library before generating.".to_string())?;
        let preferences = self.prepared_preferences()?;
        let picks = discover::rank_discover_personalized(
            &games,
            &options,
            preferences,
            &self.taste_profile()?.taste,
            self.prepared_snapshot
                .as_ref()
                .unwrap()
                .progress
                .as_ref()
                .map_err(Clone::clone)?,
            chrono::Utc::now().timestamp(),
        );
        let pf = discover::playlist_from_discover_picks(&games, &options, &picks);
        let stored = self.store_generator_playlist(GeneratorIdentity::Discover, pf)?;
        self.discover_results = picks;
        self.discover_last_playlist = Some(stored.clone());
        // Load into Playlists state so "Open in Playlists" is seamless.
        self.adopt_playlist_for_edit(&stored);
        self.refresh_playlist_store_ids();
        Ok(stored)
    }
}
