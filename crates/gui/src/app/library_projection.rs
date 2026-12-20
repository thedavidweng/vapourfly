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

fn contains_ignore_ascii_case_or_unicode(haystack: &str, needle_lower: &str) -> bool {
    if haystack.is_ascii() && needle_lower.is_ascii() {
        let h = haystack.as_bytes();
        let n = needle_lower.as_bytes();
        if n.len() > h.len() {
            return false;
        }
        return h.windows(n.len()).any(|w| {
            w.iter()
                .zip(n.iter())
                .all(|(a, b)| a.eq_ignore_ascii_case(b))
        });
    }
    haystack.to_lowercase().contains(needle_lower)
}

fn app_id_matches_digits(app_id: u32, needle: &str) -> bool {
    if needle.is_empty() || !needle.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    let mut buf = [0u8; 10];
    let mut rest = app_id;
    let mut pos = buf.len();
    loop {
        pos -= 1;
        buf[pos] = b'0' + (rest % 10) as u8;
        rest /= 10;
        if rest == 0 {
            break;
        }
    }
    buf[pos..]
        .windows(needle.len())
        .any(|w| w == needle.as_bytes())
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
        if !contains_ignore_ascii_case_or_unicode(&game.name, q)
            && !app_id_matches_digits(game.app_id, q)
        {
            return false;
        }
    }
    if !terms.genre.is_empty() {
        let g = &terms.genre;
        let has_genre = game.igdb.as_ref().is_some_and(|i| {
            i.genres
                .iter()
                .any(|x| contains_ignore_ascii_case_or_unicode(x, g))
        }) || game.steam_store.as_ref().is_some_and(|s| {
            s.genres
                .iter()
                .any(|x| contains_ignore_ascii_case_or_unicode(x, g))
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
        let has_tag = game.rawg.as_ref().is_some_and(|r| {
            r.tags
                .iter()
                .any(|x| contains_ignore_ascii_case_or_unicode(x, t))
        }) || game.igdb.as_ref().is_some_and(|i| {
            i.keywords
                .iter()
                .any(|x| contains_ignore_ascii_case_or_unicode(x, t))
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
    let mut idx: Vec<usize> = (0..games.len())
        .filter(|&i| matches_with_terms(&games[i], filters, &terms))
        .collect();

    let needs_names = filters.sort_by != LibrarySort::AppId;
    let mut names = vec![String::new(); games.len()];
    if needs_names {
        for &i in &idx {
            names[i] = games[i].name.to_lowercase();
        }
    }

    let cmp = |ai: &usize, bi: &usize| {
        let a = &games[*ai];
        let b = &games[*bi];
        match filters.sort_by {
            LibrarySort::InstalledThenPlaytime => b
                .installed
                .cmp(&a.installed)
                .then_with(|| {
                    b.playtime_minutes
                        .unwrap_or(0)
                        .cmp(&a.playtime_minutes.unwrap_or(0))
                })
                .then_with(|| names[*ai].cmp(&names[*bi])),
            LibrarySort::Name => names[*ai].cmp(&names[*bi]),
            LibrarySort::Playtime => b
                .playtime_minutes
                .unwrap_or(0)
                .cmp(&a.playtime_minutes.unwrap_or(0))
                .then_with(|| names[*ai].cmp(&names[*bi])),
            LibrarySort::Hltb => {
                let ha = signal::main_story_seconds(a).unwrap_or(0);
                let hb = signal::main_story_seconds(b).unwrap_or(0);
                hb.cmp(&ha).then_with(|| names[*ai].cmp(&names[*bi]))
            }
            LibrarySort::Rating => {
                let ra = a.rawg.as_ref().and_then(|r| r.rating_0_5).unwrap_or(0.0);
                let rb = b.rawg.as_ref().and_then(|r| r.rating_0_5).unwrap_or(0.0);
                rb.partial_cmp(&ra)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| names[*ai].cmp(&names[*bi]))
            }
            LibrarySort::AppId => a.app_id.cmp(&b.app_id),
        }
    };

    if filters.sort_desc && filters.sort_by != LibrarySort::InstalledThenPlaytime {
        idx.sort_by(|a, b| cmp(b, a));
    } else {
        idx.sort_by(|a, b| cmp(a, b));
    }

    idx.into_iter().map(|i| games[i].clone()).collect()
}

impl VapourflyApp {
    fn projection_memo_key(&self) -> u64 {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};
        let mut hasher = DefaultHasher::new();
        self.prepared_snapshot
            .as_ref()
            .map(|s| s.fingerprint)
            .unwrap_or(0)
            .hash(&mut hasher);
        self.preferences_generation.hash(&mut hasher);
        (self.progress_filter as u8).hash(&mut hasher);
        (self.library_scope as u8).hash(&mut hasher);
        (self.library_quick_view as u8).hash(&mut hasher);
        (self.library_sort_by as u8).hash(&mut hasher);
        self.library_sort_desc.hash(&mut hasher);
        self.filter_installed_only.hash(&mut hasher);
        self.filter_not_hidden.hash(&mut hasher);
        self.filter_not_junk.hash(&mut hasher);
        self.filter_deck_compatible.hash(&mut hasher);
        self.filter_controller_full.hash(&mut hasher);
        self.filter_unplayed_only.hash(&mut hasher);
        self.filter_proton_tier.map(|t| t as u8).hash(&mut hasher);
        self.search_query.hash(&mut hasher);
        self.filter_genre.hash(&mut hasher);
        self.filter_tag.hash(&mut hasher);
        self.filter_hltb_min.hash(&mut hasher);
        self.filter_hltb_max.hash(&mut hasher);
        self.filter_playtime_min.hash(&mut hasher);
        self.filter_playtime_max.hash(&mut hasher);
        hasher.finish()
    }
    pub(crate) fn filtered_games(&self) -> Rc<Vec<Game>> {
        let Some(games) = self.prepared_games(JunkMode::Default) else {
            return Rc::new(Vec::new());
        };
        let games: &[Game] = &games;

        let key = self.projection_memo_key();
        if let Some((k, cached)) = &*self.projection_memo.borrow() {
            if *k == key {
                return Rc::clone(cached);
            }
        }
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
    pub(crate) fn library_prepare_fingerprint(&self) -> u64 {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};
        let mut hasher = DefaultHasher::new();
        self.scan_generation.hash(&mut hasher);
        self.cache_refresh_generation.hash(&mut hasher);
        self.cache_dir.hash(&mut hasher);
        self.manual_overrides_path.hash(&mut hasher);
        self.active_account()
            .map(|a| a.steam_id64.as_str())
            .hash(&mut hasher);
        self.story_dir.hash(&mut hasher);
        self.preferences_dir.hash(&mut hasher);
        hasher.finish()
    }
    pub(crate) fn prepared_games(&self, junk_mode: JunkMode) -> Option<Arc<[Game]>> {
        let current_fp = self.library_prepare_fingerprint();
        let snap = self.prepared_snapshot.as_ref()?;
        if snap.fingerprint != current_fp {
            return None;
        }
        if junk_mode == JunkMode::Default {
            return Some(Arc::clone(&snap.games));
        }
        let mut games: Vec<Game> = snap.games.to_vec();
        apply_junk_flags(
            &mut games,
            &JunkRules::default(),
            &junk_mode,
            &snap.overrides,
        );
        Some(Arc::from(games))
    }
    pub(crate) fn library_ready(&self) -> bool {
        let current_fp = self.library_prepare_fingerprint();
        self.prepared_snapshot
            .as_ref()
            .is_some_and(|s| s.fingerprint == current_fp)
    }

    pub(crate) fn apply_library_scope(&mut self, scope: LibraryScope) {
        self.library_scope = scope;
        self.library_visible_count = 48;
    }
    pub(crate) fn apply_quick_view(&mut self, qv: QuickView) {
        self.library_quick_view = qv;
        self.library_visible_count = 48;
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
            QuickView::All | QuickView::ShortSessions => {}
        }
    }
}

#[cfg(test)]
mod bench {
    use super::*;
    use std::time::Instant;

    fn bench_game(app_id: u32) -> Game {
        Game {
            app_id,
            name: format!("Bench Game {app_id}"),
            app_type: SteamAppType::Game,
            installed: app_id.is_multiple_of(3),
            install_dir: None,
            library_folder: None,
            playtime_minutes: Some((app_id * 7) % 5000),
            playtime_2wks_minutes: None,
            playtime_disconnected_minutes: None,
            last_played_unix: None,
            steam_collections: Vec::new(),
            is_hidden: false,
            is_junk: false,
            hltb: None,
            igdb: None,
            rawg: None,
            protondb: None,
            pcgw: None,
            steam_store: None,
        }
    }

    #[test]
    #[ignore = "benchmark"]
    fn bench_library_projection_5000_games() {
        let games: Vec<Game> = (0..5000).map(bench_game).collect();
        let filters = LibraryFilters {
            search: "bench".into(),
            sort_by: LibrarySort::Name,
            ..Default::default()
        };
        let start = Instant::now();
        for _ in 0..100 {
            std::hint::black_box(project_library_games(
                std::hint::black_box(&games),
                std::hint::black_box(&filters),
            ));
        }
        println!("project_library_games x100: {:?}", start.elapsed());

        let mut app = VapourflyApp::new(None, true);
        app.populate_demo_data();
        app.inject_prepared_snapshot();
        if let Some(snap) = app.prepared_snapshot.as_mut() {
            snap.games = Arc::from(games);
        }
        app.search_query = "bench".into();
        app.library_sort_by = LibrarySort::Name;
        std::hint::black_box(app.filtered_games());
        let start = Instant::now();
        for _ in 0..1000 {
            std::hint::black_box(app.filtered_games());
        }
        println!("filtered_games memo x1000: {:?}", start.elapsed());
    }
}
