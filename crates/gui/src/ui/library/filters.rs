use super::*;

impl GuiRoot {
    pub(super) fn active_filter_labels(&self) -> Vec<(&'static str, String)> {
        let app = &self.app;
        let mut out = Vec::new();
        if app.progress_filter != vapourfly_core::progress::Filter::All {
            out.push(("progress", app.progress_filter.label().into()));
        }
        if app.library_quick_view != QuickView::All {
            out.push(("preset", app.library_quick_view.label().to_string()));
        }
        if app.filter_deck_compatible {
            out.push(("deck", "Steam Deck ready".into()));
        }
        if app.filter_controller_full {
            out.push(("controller", "Full controller".into()));
        }
        if let Some(tier) = app.filter_proton_tier {
            out.push(("proton", format!("Proton {}+", proton_tier_label(tier))));
        }
        if app.filter_not_junk {
            out.push(("junk", "Hide junk".into()));
        }
        if app.filter_not_hidden {
            out.push(("hidden", "Exclude hidden".into()));
        }
        if !app.filter_genre.trim().is_empty() {
            out.push(("genre", format!("Genre: {}", app.filter_genre.trim())));
        }
        if !app.filter_tag.trim().is_empty() {
            out.push(("tag", format!("Tag: {}", app.filter_tag.trim())));
        }
        if !app.filter_playtime_min.trim().is_empty() || !app.filter_playtime_max.trim().is_empty()
        {
            out.push(("playtime", "Playtime range".into()));
        }
        if !app.filter_hltb_min.trim().is_empty() || !app.filter_hltb_max.trim().is_empty() {
            out.push(("hltb", "Length range".into()));
        }
        out
    }

    pub(super) fn clear_filter(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        let app = &mut self.app;
        match key {
            "progress" => app.progress_filter = Default::default(),
            "preset" => {
                app.apply_quick_view(QuickView::All);
                self.reapply_scope();
            }
            "deck" => app.filter_deck_compatible = false,
            "controller" => app.filter_controller_full = false,
            "proton" => app.filter_proton_tier = None,
            "junk" => app.filter_not_junk = false,
            "hidden" => app.filter_not_hidden = false,
            "genre" => app.filter_genre.clear(),
            "tag" => app.filter_tag.clear(),
            "playtime" => {
                app.filter_playtime_min.clear();
                app.filter_playtime_max.clear();
            }
            "hltb" => {
                app.filter_hltb_min.clear();
                app.filter_hltb_max.clear();
            }
            _ => {}
        }
        self.sync_filter_inputs(window, cx);
        cx.notify();
    }

    pub(super) fn reset_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.app.progress_filter = Default::default();
        self.app.apply_quick_view(QuickView::All);
        self.app.filter_not_junk = false;
        self.app.filter_not_hidden = false;
        self.reapply_scope();
        self.sync_filter_inputs(window, cx);
        cx.notify();
    }

    pub(super) fn set_scope(&mut self, scope: LibraryScope) {
        self.app.apply_library_scope(scope);
        self.reapply_scope();
    }

    pub(super) fn reapply_scope(&mut self) {
        let app = &mut self.app;
        match app.library_scope {
            LibraryScope::All => {
                app.filter_installed_only = false;
                app.filter_unplayed_only = false;
            }
            LibraryScope::Installed => {
                app.filter_installed_only = true;
                app.filter_unplayed_only = false;
            }
            LibraryScope::Unplayed => {
                app.filter_unplayed_only = true;
                app.filter_installed_only = false;
            }
            LibraryScope::Hidden => {
                app.filter_installed_only = false;
                app.filter_unplayed_only = false;
            }
        }
    }
    /// True when the page shows the whole library unfiltered, which is when
    /// the "continue playing" hero and the recent shelf make sense.
    pub(super) fn library_is_home(&self, labels: &[(&'static str, String)]) -> bool {
        self.app.library_scope == LibraryScope::All
            && self.app.search_query.trim().is_empty()
            && labels.is_empty()
    }

    pub(super) fn library_toolbar(
        &mut self,
        labels: &[(&'static str, String)],
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let scope = self.app.library_scope;
        let layout = self.library_layout;
        let filter_count = labels.len();
        let sort = self.app.library_sort_by;
        let desc = self.app.library_sort_desc;
        let entity = cx.entity();

        h_flex()
            .px(px(PAGE_PX))
            .pb_5()
            .gap_2()
            .child(
                Input::new(&self.search)
                    .prefix(widgets::inline_icon(
                        IconName::Search,
                        cx.theme().muted_foreground,
                    ))
                    .cleanable(true)
                    .w(px(260.)),
            )
            .child(
                widgets::segmented(
                    "scope",
                    LibraryScope::all()
                        .iter()
                        .map(|s| Tab::new().label(s.label())),
                    LibraryScope::all().iter().position(|s| *s == scope),
                )
                .on_click(cx.listener(|this, ix: &usize, _, cx| {
                    if let Some(scope) = LibraryScope::all().get(*ix).copied() {
                        this.set_scope(scope);
                        cx.notify();
                    }
                })),
            )
            .child(div().flex_1())
            .child(self.filters_popover(filter_count, entity.clone()))
            .child(
                Button::new("sort")
                    .outline()
                    .icon(IconName::ArrowUpDown)
                    .label(sort_label(sort))
                    .dropdown_caret(true)
                    .dropdown_menu_with_anchor(Anchor::TopRight, move |menu, _, _| {
                        let mut menu = menu.label("Sort by");
                        for option in SORTS {
                            let entity = entity.clone();
                            menu = menu.item(
                                PopupMenuItem::new(sort_label(option))
                                    .checked(option == sort)
                                    .on_click(move |_, _, cx| {
                                        entity.update(cx, |this, cx| {
                                            this.app.library_sort_by = option;
                                            cx.notify();
                                        });
                                    }),
                            );
                        }
                        menu = menu.separator().label("Order");
                        for (label, value) in [("Ascending", false), ("Descending", true)] {
                            let entity = entity.clone();
                            menu = menu.item(
                                PopupMenuItem::new(label).checked(desc == value).on_click(
                                    move |_, _, cx| {
                                        entity.update(cx, |this, cx| {
                                            this.app.library_sort_desc = value;
                                            cx.notify();
                                        });
                                    },
                                ),
                            );
                        }
                        menu
                    }),
            )
            .child(
                widgets::segmented(
                    "layout",
                    [
                        Tab::new().icon(IconName::LayoutGrid).aria_label("Grid"),
                        Tab::new().icon(IconName::List).aria_label("List"),
                    ],
                    Some(usize::from(layout == LibraryLayout::List)),
                )
                .on_click(cx.listener(|this, ix: &usize, _, cx| {
                    this.library_layout = if *ix == 1 {
                        LibraryLayout::List
                    } else {
                        LibraryLayout::Grid
                    };
                    cx.notify();
                })),
            )
    }

    pub(super) fn filters_popover(&self, count: usize, entity: Entity<Self>) -> impl IntoElement {
        let inputs = [
            self.genre_input.clone(),
            self.tag_input.clone(),
            self.playtime_min_input.clone(),
            self.playtime_max_input.clone(),
            self.hltb_min_input.clone(),
            self.hltb_max_input.clone(),
        ];
        Popover::new("filters")
            .anchor(Anchor::TopRight)
            .trigger(
                Button::new("filters-btn")
                    .outline()
                    .icon(IconName::SlidersHorizontal)
                    .label(if count > 0 {
                        format!("Filters · {count}")
                    } else {
                        "Filters".to_string()
                    }),
            )
            .content(move |_, _, cx| {
                let app = &entity.read(cx).app;
                let preset = app.library_quick_view;
                let progress_filter = app.progress_filter;
                let deck = app.filter_deck_compatible;
                let controller = app.filter_controller_full;
                let not_junk = app.filter_not_junk;
                let not_hidden = app.filter_not_hidden;
                let proton = app.filter_proton_tier;
                let [genre, tag, pt_min, pt_max, hltb_min, hltb_max] = inputs.clone();
                let tiers = [
                    None,
                    Some(ProtonTier::Bronze),
                    Some(ProtonTier::Silver),
                    Some(ProtonTier::Gold),
                    Some(ProtonTier::Platinum),
                ];

                let toggle = |id: &'static str,
                              label: &'static str,
                              checked: bool,
                              write: fn(&mut GuiRoot, bool)| {
                    let entity = entity.clone();
                    Switch::new(id).checked(checked).label(label).on_click(
                        move |value: &bool, _, cx| {
                            let value = *value;
                            entity.update(cx, |this, cx| {
                                write(this, value);
                                cx.notify();
                            });
                        },
                    )
                };

                v_flex()
                    .w(px(340.))
                    .gap_4()
                    .p_1()
                    .child(
                        v_flex()
                            .gap_2()
                            .child(widgets::section_label("Progress", cx))
                            .child(
                                h_flex().gap_1p5().flex_wrap().children(
                                    vapourfly_core::progress::Filter::ALL.into_iter().map(
                                        |filter| {
                                            let entity = entity.clone();
                                            Button::new(SharedString::from(format!(
                                                "progress-{}",
                                                filter.label()
                                            )))
                                            .small()
                                            .outline()
                                            .label(filter.label())
                                            .selected(progress_filter == filter)
                                            .on_click(move |_, _, cx| {
                                                entity.update(cx, |this, cx| {
                                                    this.app.progress_filter = filter;
                                                    cx.notify();
                                                });
                                            })
                                        },
                                    ),
                                ),
                            ),
                    )
                    .child(
                        v_flex()
                            .gap_2()
                            .child(widgets::section_label("Presets", cx))
                            .child(h_flex().gap_1p5().flex_wrap().children(
                                PRESETS.into_iter().map(|qv| {
                                    let entity = entity.clone();
                                    Button::new(SharedString::from(format!(
                                        "preset-{}",
                                        qv.label()
                                    )))
                                    .small()
                                    .outline()
                                    .label(qv.label())
                                    .selected(preset == qv)
                                    .on_click(
                                        move |_, window, cx| {
                                            entity.update(cx, |this, cx| {
                                                let next = if this.app.library_quick_view == qv {
                                                    QuickView::All
                                                } else {
                                                    qv
                                                };
                                                this.app.apply_quick_view(next);
                                                this.reapply_scope();
                                                this.sync_filter_inputs(window, cx);
                                                cx.notify();
                                            });
                                        },
                                    )
                                }),
                            )),
                    )
                    .child(
                        v_flex()
                            .gap_2p5()
                            .child(widgets::section_label("Compatibility", cx))
                            .child(toggle("f-deck", "Steam Deck ready", deck, |this, v| {
                                this.app.filter_deck_compatible = v;
                            }))
                            .child(toggle(
                                "f-controller",
                                "Full controller support",
                                controller,
                                |this, v| this.app.filter_controller_full = v,
                            ))
                            .child(
                                v_flex()
                                    .gap_1p5()
                                    .child(widgets::caption("Minimum ProtonDB tier", cx))
                                    .child(
                                        widgets::segmented(
                                            "f-proton",
                                            tiers.iter().map(|tier| {
                                                Tab::new()
                                                    .label(tier.map_or("Any", proton_tier_label))
                                            }),
                                            tiers.iter().position(|tier| *tier == proton),
                                        )
                                        .small()
                                        .on_click({
                                            let entity = entity.clone();
                                            move |ix: &usize, _, cx| {
                                                let tier = tiers.get(*ix).copied().flatten();
                                                entity.update(cx, |this, cx| {
                                                    this.app.filter_proton_tier = tier;
                                                    cx.notify();
                                                });
                                            }
                                        }),
                                    ),
                            ),
                    )
                    .child(
                        v_flex()
                            .gap_2p5()
                            .child(widgets::section_label("Library", cx))
                            .child(toggle("f-junk", "Hide junk", not_junk, |this, v| {
                                this.app.filter_not_junk = v;
                            }))
                            .child(toggle(
                                "f-hidden",
                                "Exclude hidden games",
                                not_hidden,
                                |this, v| {
                                    this.app.filter_not_hidden = v;
                                },
                            )),
                    )
                    .child(
                        v_flex()
                            .gap_2()
                            .child(widgets::section_label("Metadata", cx))
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(Input::new(&genre).cleanable(true).flex_1())
                                    .child(Input::new(&tag).cleanable(true).flex_1()),
                            )
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(
                                        div()
                                            .w(px(110.))
                                            .child(widgets::caption("Playtime (min)", cx)),
                                    )
                                    .child(Input::new(&pt_min).flex_1())
                                    .child(Input::new(&pt_max).flex_1()),
                            )
                            .child(
                                h_flex()
                                    .gap_2()
                                    .child(
                                        div()
                                            .w(px(110.))
                                            .child(widgets::caption("Length (min)", cx)),
                                    )
                                    .child(Input::new(&hltb_min).flex_1())
                                    .child(Input::new(&hltb_max).flex_1()),
                            ),
                    )
                    .child(h_flex().justify_end().child(
                        Button::new("f-reset").ghost().label("Reset all").on_click({
                            let entity = entity.clone();
                            move |_, window, cx| {
                                entity.update(cx, |this, cx| this.reset_filters(window, cx));
                            }
                        }),
                    ))
            })
    }
    pub(super) fn active_filter_chips(
        &self,
        labels: Vec<(&'static str, String)>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        h_flex()
            .px(px(PAGE_PX))
            .gap_1p5()
            .flex_wrap()
            .when(!labels.is_empty(), |this| this.pb_3())
            .children(labels.into_iter().map(|(key, label)| {
                Button::new(SharedString::from(format!("chip-{key}")))
                    .small()
                    .secondary()
                    .label(label)
                    .icon(IconName::X)
                    .tooltip("Remove filter")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.clear_filter(key, window, cx);
                    }))
            }))
    }
}
