use super::*;

/// Grid geometry for a given content width.
#[derive(Clone, Copy)]
pub(super) struct GridMetrics {
    pub(super) columns: usize,
    pub(super) card_w: f32,
    pub(super) art_h: f32,
    pub(super) row_h: f32,
    pub(super) hero_h: f32,
}

impl GridMetrics {
    pub(super) fn for_width(width: f32) -> Self {
        let columns = (((width + GRID_GAP_X) / (CARD_MIN_W + GRID_GAP_X)).floor() as usize).max(1);
        let card_w = ((width - GRID_GAP_X * (columns as f32 - 1.)) / columns as f32).floor();
        // Steam portrait capsules are 600×900, drawn inside a 2px focus ring.
        let art_h = ((card_w - 8.) * 1.5).round() + 8.;
        Self {
            columns,
            card_w,
            art_h,
            row_h: art_h + 12. + CARD_TEXT_H + GRID_GAP_Y,
            hero_h: HERO_H,
        }
    }
}

/// One entry in the scrolling Library grid view.
#[derive(Clone, Debug)]
pub(crate) enum LibraryItem {
    Hero(usize),
    Shelf(Vec<usize>),
    AllHeader(usize),
    Row(usize),
}

fn recent_key(game: &Game) -> (i64, u32, u32) {
    (
        game.last_played_unix.unwrap_or(0),
        game.playtime_2wks_minutes.unwrap_or(0),
        game.playtime_minutes.unwrap_or(0),
    )
}

fn recent_cmp(a: &((i64, u32, u32), usize), b: &((i64, u32, u32), usize)) -> std::cmp::Ordering {
    b.0.cmp(&a.0).then(a.1.cmp(&b.1))
}

fn select_recent_indices(games: &[Game], limit: usize) -> Vec<usize> {
    let mut candidates: Vec<((i64, u32, u32), usize)> = games
        .iter()
        .enumerate()
        .filter(|(_, game)| {
            game.last_played_unix.unwrap_or(0) > 0 || game.playtime_2wks_minutes.unwrap_or(0) > 0
        })
        .map(|(index, game)| (recent_key(game), index))
        .collect();
    if candidates.len() > limit {
        candidates.select_nth_unstable_by(limit - 1, recent_cmp);
        candidates.truncate(limit);
    }
    candidates.sort_by(recent_cmp);
    candidates.into_iter().map(|(_, index)| index).collect()
}

impl GuiRoot {
    pub(super) fn library_skeleton(&self, m: GridMetrics, cx: &App) -> impl IntoElement {
        div()
            .px(px(PAGE_PX))
            .flex()
            .flex_wrap()
            .gap_x(px(GRID_GAP_X))
            .gap_y(px(GRID_GAP_Y))
            .children((0..m.columns * 2).map(|_| {
                v_flex()
                    .w(px(m.card_w))
                    .gap_2()
                    .child(
                        Skeleton::new()
                            .w_full()
                            .h(px(m.art_h))
                            .rounded(cx.theme().radius_lg),
                    )
                    .child(Skeleton::new().w(px(m.card_w * 0.7)).h(px(16.)))
                    .child(Skeleton::new().w(px(m.card_w * 0.4)).h(px(13.)))
            }))
    }

    pub(super) fn library_feed(
        &mut self,
        games: Rc<Vec<Game>>,
        m: GridMetrics,
        cx: &mut Context<Self>,
        is_home: bool,
    ) -> impl IntoElement {
        let cached_home = self.library_signature.0 & 1 == usize::from(is_home);
        if Rc::ptr_eq(&self.library_games, &games)
            && self.library_signature.1 == m.columns
            && self.library_signature.3 == m.hero_h.to_bits()
            && cached_home
        {
            return list(
                self.library_scroll.clone(),
                cx.processor(move |this, ix: usize, _, cx| this.library_item(ix, m, cx)),
            )
            .flex_1()
            .min_h_0();
        }

        let mut items = Vec::new();
        let mut hero = None;
        if is_home {
            let recent = select_recent_indices(&games, 1 + m.columns);
            if let Some(&first) = recent.first() {
                hero = Some(games[first].app_id);
                items.push(LibraryItem::Hero(first));
            }
            let shelf: Vec<usize> = recent.into_iter().skip(1).collect();
            if !shelf.is_empty() {
                items.push(LibraryItem::Shelf(shelf));
            }
            items.push(LibraryItem::AllHeader(games.len()));
        }
        let rows = games.len().div_ceil(m.columns);
        items.extend((0..rows).map(LibraryItem::Row));

        let signature = (
            items.len() * 2 + usize::from(is_home),
            m.columns,
            hero,
            m.hero_h.to_bits(),
        );
        if signature != self.library_signature {
            self.library_signature = signature;
            self.library_scroll.reset(items.len());
        }
        self.library_items = items;
        self.library_games = games;

        list(
            self.library_scroll.clone(),
            cx.processor(move |this, ix: usize, _, cx| this.library_item(ix, m, cx)),
        )
        .flex_1()
        .min_h_0()
    }

    pub(super) fn library_item(
        &self,
        ix: usize,
        m: GridMetrics,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let Some(item) = self.library_items.get(ix) else {
            return div().into_any_element();
        };
        let games = Rc::clone(&self.library_games);
        match item {
            LibraryItem::Hero(index) => match games.get(*index) {
                Some(game) => self.library_hero(game, m.hero_h, cx),
                None => div().into_any_element(),
            },
            LibraryItem::Shelf(indices) => v_flex()
                .w_full()
                .pt(px(36.))
                .pb(px(8.))
                .gap_4()
                .child(shelf_heading("Recently played", None, cx))
                .child(
                    h_flex()
                        .px(px(PAGE_PX))
                        .gap(px(GRID_GAP_X))
                        .items_start()
                        .children(
                            indices
                                .iter()
                                .filter_map(|index| games.get(*index))
                                .map(|g| self.game_card(g, m, "shelf", cx)),
                        ),
                )
                .into_any_element(),
            LibraryItem::AllHeader(count) => div()
                .w_full()
                .pt(px(28.))
                .pb_4()
                .child(shelf_heading(
                    "All games",
                    Some(format!(
                        "{count} · {}",
                        sort_label(self.app.library_sort_by)
                    )),
                    cx,
                ))
                .into_any_element(),
            LibraryItem::Row(row) => h_flex()
                .id(("grid-row", *row))
                .w_full()
                .h(px(m.row_h))
                .px(px(PAGE_PX))
                .gap(px(GRID_GAP_X))
                .items_start()
                .children(
                    games
                        .iter()
                        .skip(row * m.columns)
                        .take(m.columns)
                        .map(|g| self.game_card(g, m, "grid", cx)),
                )
                .into_any_element(),
        }
    }

    pub(super) fn library_hero(
        &self,
        game: &Game,
        hero_h: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = game.app_id;
        let name = game.name.clone();
        let installed = game.installed;
        let demo = self.app.ui_demo;
        let backdrop = match self.artwork.hero(id).or_else(|| self.artwork.header(id)) {
            Some(path) => {
                let fallback = move || widgets::backdrop(id).into_any_element();
                img(path)
                    .size_full()
                    .object_fit(ObjectFit::Cover)
                    .with_fallback(fallback)
                    .with_loading(fallback)
                    .into_any_element()
            }
            None => widgets::backdrop(id).into_any_element(),
        };
        let title = match self.artwork.logo(id) {
            Some(path) => img(path)
                .h(px(112.))
                .max_w(px(440.))
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            None => div()
                .text_size(px(46.))
                .line_height(px(52.))
                .font_bold()
                .text_color(gpui_kit::white())
                .child(name.clone())
                .into_any_element(),
        };
        let mut meta = vec![game.last_played_unix.map_or_else(
            || "Played recently".into(),
            |t| format!("Last played {}", relative_time_ago(t)),
        )];
        if let Some(m) = game.playtime_minutes.filter(|m| *m > 0) {
            meta.push(format!("{} played", format_playtime(m)));
        }
        if let Some(m) = hltb_minutes(game) {
            meta.push(format!("{} to beat", format_playtime(m)));
        }

        let dark = self.app.theme_mode.is_dark();
        let foot = if dark {
            cx.theme().background
        } else {
            gpui_kit::black()
        };
        div()
            .id("library-hero")
            .relative()
            .w_full()
            .h(px(hero_h))
            .overflow_hidden()
            .bg(gpui_kit::black())
            .child(backdrop)
            .child(div().absolute().inset_0().bg(linear_gradient(
                90.,
                linear_color_stop(gpui_kit::black().opacity(0.85), 0.),
                linear_color_stop(gpui_kit::black().opacity(0.), 0.72),
            )))
            // Dark fades into the page; light keeps a dark foot so the white
            // hero text stays readable.
            .child(div().absolute().inset_0().bg(linear_gradient(
                180.,
                linear_color_stop(foot.opacity(0.), 0.45),
                linear_color_stop(foot.opacity(if dark { 1. } else { 0.75 }), 1.),
            )))
            .child(
                v_flex()
                    .absolute()
                    .left(px(PAGE_PX + 8.))
                    .bottom(px(44.))
                    .max_w(px(640.))
                    .gap_4()
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_semibold()
                            .text_color(gpui_kit::white().opacity(0.72))
                            .child("CONTINUE PLAYING"),
                    )
                    .child(title)
                    .child(
                        div()
                            .text_size(px(16.))
                            .text_color(gpui_kit::white().opacity(0.85))
                            .child(meta.join("  ·  ")),
                    )
                    .child(
                        h_flex()
                            .pt_2()
                            .gap_3()
                            .child(play_button("hero-play", installed, cx).on_click(
                                move |_, window, cx| {
                                    launch_game(id, &name, installed, demo, window, cx);
                                },
                            ))
                            .child(
                                overlay_button("hero-details", IconName::Info, "Details", cx)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.open_game_sheet(id, window, cx);
                                    })),
                            )
                            .child(
                                overlay_button(
                                    "hero-similar",
                                    IconName::Compass,
                                    "More like this",
                                    cx,
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        this.find_similar(id, cx);
                                    },
                                )),
                            ),
                    ),
            )
            .into_any_element()
    }

    pub(super) fn game_card(
        &self,
        game: &Game,
        m: GridMetrics,
        scope: &'static str,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = game.app_id;
        let selected = self.app.library_selected_app_id == Some(id);
        let (status, tone) = card_status(game);
        let focus = if self.app.theme_mode.is_dark() {
            gpui_kit::white()
        } else {
            cx.theme().primary
        };
        let border = if selected {
            cx.theme().primary
        } else {
            gpui_kit::transparent_black()
        };
        let entity = cx.entity();
        let group = SharedString::from(format!("{scope}-card-{id}"));
        let focus_handle = self.card_handle(CardScope::from_label(scope), id, cx);

        v_flex()
            .id(SharedString::from(format!("{scope}-{id}")))
            .group(group.clone())
            .w(px(m.card_w))
            .gap_3()
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_game_sheet(id, window, cx);
            }))
            .child(
                // The capsule frame, not the whole card, is the tab stop so
                // the focus ring lands where hover draws it. It handles its
                // own click and stops propagation so the card's click (for
                // the title area) does not fire a second time.
                div()
                    .id(SharedString::from(format!("{scope}-art-{id}")))
                    .relative()
                    .w_full()
                    .h(px(m.art_h))
                    .rounded(px(theme::CORNER_LG))
                    .p(px(2.))
                    .border_2()
                    .border_color(border)
                    .track_focus(&focus_handle)
                    .when(!selected, |this| {
                        this.group_hover(group.clone(), move |s| s.border_color(focus))
                    })
                    .focus_visible(move |s| s.border_color(focus))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.open_game_sheet(id, window, cx);
                    }))
                    .child(
                        div()
                            .relative()
                            .size_full()
                            .rounded(px(theme::CORNER_SM))
                            .overflow_hidden()
                            .shadow_md()
                            .child(widgets::poster(
                                self.artwork.portrait(id),
                                id,
                                &game.name,
                                theme::CORNER_SM,
                            ))
                            .when(game_shows_deck_badge(game), |this| {
                                this.child(
                                    div()
                                        .absolute()
                                        .top(px(8.))
                                        .left(px(8.))
                                        .child(widgets::art_pill("Deck")),
                                )
                            }),
                    ),
            )
            .child(
                v_flex()
                    .px_1()
                    .gap_1()
                    .child(
                        div()
                            .text_size(px(15.))
                            .line_height(px(20.))
                            .font_medium()
                            .truncate()
                            .child(game.name.clone()),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .child(widgets::status(status, tone, cx))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .text_color(cx.theme().muted_foreground)
                                    .truncate()
                                    .child(played_label(game)),
                            ),
                    ),
            )
            .context_menu(move |menu, _, _| game_menu(menu, entity.clone(), id))
            .into_any_element()
    }

    pub(super) fn library_list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let total = self.library_games.len();
        let head = |label: &'static str, w: Option<f32>| {
            let cell = div()
                .text_size(px(13.))
                .font_medium()
                .text_color(cx.theme().muted_foreground)
                .child(label);
            match w {
                Some(w) => cell.w(px(w)),
                None => cell.flex_1(),
            }
        };
        v_flex()
            .flex_1()
            .min_h_0()
            .child(
                h_flex()
                    .mx(px(PAGE_PX))
                    .px_2()
                    .pb_2()
                    .gap_4()
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(div().w(px(120.)))
                    .child(head("Game", None))
                    .child(head("Status", Some(120.)))
                    .child(head("Played", Some(96.)))
                    .child(head("Last played", Some(110.)))
                    .child(head("Time to beat", Some(100.))),
            )
            .child(
                uniform_list(
                    "library-rows",
                    total,
                    cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                        let games = Rc::clone(&this.library_games);
                        range
                            .filter_map(|ix| games.get(ix))
                            .map(|g| this.library_row(g, cx))
                            .collect()
                    }),
                )
                .track_scroll(&self.library_rows_scroll)
                .flex_1()
                .min_h_0(),
            )
    }

    pub(super) fn library_row(&self, game: &Game, cx: &mut Context<Self>) -> AnyElement {
        let id = game.app_id;
        let selected = self.app.library_selected_app_id == Some(id);
        let (status, tone) = card_status(game);
        let entity = cx.entity();
        let muted = cx.theme().muted_foreground;
        let cell = |text: String, w: f32| {
            div()
                .w(px(w))
                .text_size(px(15.))
                .text_color(muted)
                .truncate()
                .child(text)
        };
        let content = h_flex()
            .w_full()
            .gap_4()
            .child(
                div()
                    .flex_none()
                    .w(px(120.))
                    .h(px(56.))
                    .rounded(px(theme::CORNER_SM))
                    .overflow_hidden()
                    .child(widgets::cover(
                        self.artwork.header(id),
                        id,
                        &game.name,
                        None,
                    )),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(px(15.))
                    .font_medium()
                    .truncate()
                    .child(game.name.clone()),
            )
            .child(div().w(px(120.)).child(widgets::status(status, tone, cx)))
            .child(cell(
                match game.playtime_minutes.unwrap_or(0) {
                    0 => "—".into(),
                    m => format_playtime(m),
                },
                96.,
            ))
            .child(cell(
                game.last_played_unix
                    .map_or_else(|| "Never".into(), relative_time_ago),
                110.,
            ))
            .child(cell(
                hltb_minutes(game).map_or_else(|| "—".into(), format_playtime),
                100.,
            ));
        let focus_handle = self.card_handle(CardScope::Row, id, cx);
        let row = widgets::focus_row_tracked(("row", id as usize), selected, &focus_handle, cx)
            .w_full()
            .h(px(LIST_ROW_H))
            .px_2()
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_game_sheet(id, window, cx);
            }))
            .child(content)
            .context_menu(move |menu, _, _| game_menu(menu, entity.clone(), id));
        div().w_full().px(px(PAGE_PX)).child(row).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vapourfly_core::models::SteamAppType;

    fn game(index: usize, last_played: i64, recent: u32) -> Game {
        Game {
            app_id: index as u32,
            name: format!("Game {index}"),
            app_type: SteamAppType::Game,
            installed: false,
            install_dir: None,
            library_folder: None,
            playtime_minutes: Some(recent),
            playtime_2wks_minutes: Some(recent),
            playtime_disconnected_minutes: None,
            last_played_unix: Some(last_played),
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
    fn select_recent_indices_returns_descending_top_k() {
        let games = vec![game(0, 2, 10), game(1, 9, 1), game(2, 5, 30), game(3, 0, 0)];
        assert_eq!(select_recent_indices(&games, 2), vec![1, 2]);
    }

    #[test]
    fn select_recent_indices_ignores_unplayed_games() {
        let games = vec![game(0, 0, 0), game(1, 0, 4), game(2, 3, 0)];
        assert_eq!(select_recent_indices(&games, 3), vec![2, 1]);
    }

    fn legacy_feed_build(games: &[Game], columns: usize) -> usize {
        let mut recent: Vec<&Game> = games
            .iter()
            .filter(|g| {
                g.last_played_unix.unwrap_or(0) > 0 || g.playtime_2wks_minutes.unwrap_or(0) > 0
            })
            .collect();
        recent.sort_by_key(|g| {
            std::cmp::Reverse((
                g.last_played_unix.unwrap_or(0),
                g.playtime_2wks_minutes.unwrap_or(0),
                g.playtime_minutes.unwrap_or(0),
            ))
        });
        let mut items = Vec::new();
        if let Some(first) = recent.first() {
            items.push(first.app_id as usize);
        }
        let shelf: Vec<u32> = recent
            .iter()
            .skip(1)
            .take(columns)
            .map(|g| g.app_id)
            .collect();
        if !shelf.is_empty() {
            items.push(shelf.len());
        }
        items.push(games.len());
        let rows = games.len().div_ceil(columns);
        items.extend(0..rows);
        items.len() + items.iter().sum::<usize>()
    }

    #[test]
    #[ignore = "benchmark"]
    fn bench_library_feed_build_5000_games() {
        use std::hint::black_box;
        let games: Vec<Game> = (0..5000)
            .map(|index| {
                game(
                    index,
                    (index as i64 * 2654435761) % 100000,
                    (index as u32 * 7919) % 3000,
                )
            })
            .collect();
        let columns = 8;
        let rows = games.len().div_ceil(columns);

        let start = std::time::Instant::now();
        let mut acc = 0usize;
        for _ in 0..100 {
            acc += black_box(legacy_feed_build(black_box(&games), columns));
        }
        let legacy = start.elapsed();

        let start = std::time::Instant::now();
        let mut acc2 = 0usize;
        for frame in 0..100 {
            if frame == 0 {
                let recent = select_recent_indices(black_box(&games), 1 + columns);
                let rows_vec: Vec<usize> = (0..rows).collect();
                acc2 += recent.len() + rows_vec.len() + recent.first().copied().unwrap_or(0);
            }
        }
        let fast_path = start.elapsed();

        println!(
            "100 frames x 5000 games: legacy rebuild {legacy:?} ({:?}/frame), fast path (1 build + 99 cache hits) {fast_path:?} ({:?}/frame), speedup {:.1}x",
            legacy / 100,
            fast_path / 100,
            legacy.as_secs_f64() / fast_path.as_secs_f64().max(1e-9),
        );
        assert!(acc > 0 && acc2 > 0);
    }
}
