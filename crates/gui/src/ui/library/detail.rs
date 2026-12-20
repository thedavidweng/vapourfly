use super::*;

impl GuiRoot {
    pub(crate) fn find_game(&self, id: u32) -> Option<Game> {
        self.app
            .prepared_games(JunkMode::Default)
            .and_then(|games| games.iter().find(|g| g.app_id == id).cloned())
            .or_else(|| {
                self.app
                    .scan_result
                    .as_ref()
                    .and_then(|s| s.games.iter().find(|g| g.app_id == id).cloned())
            })
    }

    pub(crate) fn find_similar(&mut self, id: u32, cx: &mut Context<Self>) {
        self.app.discover_seed = id.to_string();
        self.set_view(View::Discover, cx);
        self.app.start_discover_generate();
        self.arm_poll(cx);
        cx.notify();
    }

    pub(crate) fn open_game_sheet(&mut self, id: u32, window: &mut Window, cx: &mut Context<Self>) {
        self.app.library_selected_app_id = Some(id);
        self.app.inspect_achievements(id);
        self.arm_poll(cx);
        cx.notify();
        let entity = cx.entity();
        window.open_sheet(cx, move |sheet, _, cx| {
            let this = entity.read(cx);
            let Some(game) = this.find_game(id) else {
                return sheet.title("Game not found");
            };
            let body = this.game_detail(&game, entity.clone(), cx);
            sheet
                .title(SharedString::from(game.name.clone()))
                .size(px(520.))
                .child(body)
        });
    }

    pub(super) fn preference_controls(
        &self,
        id: u32,
        entity: Entity<Self>,
        cx: &App,
    ) -> AnyElement {
        let reset = entity.clone();
        let reset_all = entity.clone();
        v_flex()
            .gap_2()
            .child(widgets::caption(self.app.preference_summary(id), cx))
            .child(
                h_flex().gap_2().flex_wrap()
                    .children(vapourfly_core::preferences::Choice::ALL.into_iter().enumerate().map(|(index, choice)| {
                        let entity = entity.clone();
                        Button::new(("detail-preference", index)).outline().label(choice.label())
                            .disabled(self.app.ui_demo)
                            .on_click(move |_, window, cx| {
                                entity.update(cx, |this, cx| {
                                    match this.app.edit_preference(Some(id), Some(choice)) {
                                        Ok(()) => window.push_notification("Local preference updated", cx),
                                        Err(error) => window.push_notification(error, cx),
                                    }
                                    this.arm_poll(cx);
                                    cx.notify();
                                });
                            })
                    }))
                    .child(Button::new("detail-preference-reset").ghost().label("Reset this preference")
                        .disabled(self.app.ui_demo)
                        .on_click(move |_, window, cx| {
                            reset.update(cx, |this, cx| {
                                if let Err(error) = this.app.edit_preference(Some(id), None) {
                                    window.push_notification(error, cx);
                                }
                                this.arm_poll(cx);
                                cx.notify();
                            });
                        })),
            )
            .child(Button::new("detail-preference-reset-all").ghost().label("Reset all account preferences…")
                .disabled(self.app.ui_demo)
                .on_click(move |_, window, cx| {
                    let entity = reset_all.clone();
                    let account = entity.read(cx).app.active_account().map(|a| a.steam_id64.clone());
                    window.open_dialog(cx, move |dialog, _, _| {
                        let entity = entity.clone();
                        let account = account.clone();
                        dialog.title("Reset this account's local preferences?")
                            .child("Interested, Not interested and Not now choices will be removed. Story marks, Playlists and Steam files are unchanged. This cannot be undone.")
                            .footer(DialogFooter::new()
                                .child(Button::new("preferences-cancel").ghost().label("Cancel")
                                    .on_click(|_, window, cx| window.close_dialog(cx)))
                                .child(Button::new("preferences-confirm").primary().label("Reset preferences")
                                    .on_click(move |_, window, cx| {
                                        entity.update(cx, |this, cx| {
                                            if this.app.active_account().map(|a| &a.steam_id64) != account.as_ref() {
                                                window.push_notification("Account changed; reset cancelled", cx);
                                            } else if let Err(error) = this.app.edit_preference(None, None) {
                                                window.push_notification(error, cx);
                                            }
                                            this.arm_poll(cx);
                                            cx.notify();
                                        });
                                        window.close_dialog(cx);
                                    })))
                    });
                }))
            .into_any_element()
    }

    pub(super) fn game_detail(
        &self,
        game: &Game,
        entity: Entity<Self>,
        cx: &App,
    ) -> impl IntoElement {
        let id = game.app_id;
        let t = theme::t();
        let (status, tone) = card_status(game);
        let last_played = game
            .last_played_unix
            .map_or_else(|| "Never".to_string(), relative_time_ago);
        let controller = game
            .pcgw
            .as_ref()
            .map_or("Unknown", |p| match p.controller_support {
                ControllerSupport::Full => "Full support",
                ControllerSupport::Partial => "Partial support",
                _ => "None",
            });
        let rating = game
            .rawg
            .as_ref()
            .and_then(|r| r.rating_0_5)
            .or_else(|| {
                game.igdb
                    .as_ref()
                    .and_then(|i| i.rating_0_100)
                    .map(|r| r / 20.)
            })
            .map_or_else(|| "—".to_string(), |r| format!("{r:.1} / 5"));
        let description = game
            .steam_store
            .as_ref()
            .and_then(|s| s.short_description.clone());
        let developer = game
            .steam_store
            .as_ref()
            .and_then(|s| s.developers.first().cloned());

        let similar = entity.clone();
        let story_action = entity.clone();
        let progress = self.app.game_progress(id);
        let story_completed = progress.is_some_and(|p| p.story_completed);
        let demo = self.app.ui_demo;
        let installed = game.installed;
        let name = game.name.clone();
        v_flex()
            .gap_5()
            .pb_6()
            .child(
                div()
                    .w_full()
                    .h(px(220.))
                    .rounded(cx.theme().radius_lg)
                    .overflow_hidden()
                    .border_1()
                    .border_color(cx.theme().border)
                    .child(widgets::cover(
                        self.artwork.hero(id).or_else(|| self.artwork.header(id)),
                        id,
                        &game.name,
                        Some(26.),
                    )),
            )
            .child(
                v_flex()
                    .gap_2()
                    .child(
                        h_flex()
                            .gap_3()
                            .child(widgets::status(status, tone, cx))
                            .when_some(developer, |this, dev| {
                                this.child(widgets::caption(dev, cx))
                            }),
                    )
                    .child(
                        h_flex()
                            .gap_1()
                            .flex_wrap()
                            .children(genres(game).into_iter().map(|g| Tag::secondary().child(g)))
                            .when(game_shows_deck_badge(game), |this| {
                                this.child(widgets::tone_tag(widgets::Tone::Accent, "Steam Deck"))
                            }),
                    ),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(play_button("detail-play", installed, cx).on_click(
                        move |_, window, cx| {
                            launch_game(id, &name, installed, demo, window, cx);
                        },
                    ))
                    .child(
                        Button::new("detail-similar")
                            .outline()
                            .icon(IconName::Compass)
                            .label("Find similar")
                            .on_click(move |_, window, cx| {
                                window.close_sheet(cx);
                                similar.update(cx, |this, cx| this.find_similar(id, cx));
                            }),
                    )
                    .child(
                        Button::new("detail-store")
                            .outline()
                            .icon(IconName::ExternalLink)
                            .label("Store page")
                            .on_click(move |_, _, _| {
                                open_url_in_browser(&format!(
                                    "https://store.steampowered.com/app/{id}"
                                ));
                            }),
                    )
                    .child(
                        Button::new("detail-copy")
                            .ghost()
                            .icon(IconName::Copy)
                            .tooltip("Copy App ID")
                            .on_click(move |_, window, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(id.to_string()));
                                window.push_notification(format!("Copied App ID {id}"), cx);
                            }),
                    ),
            )
            .child(
                Button::new("detail-story")
                    .outline()
                    .label(if story_completed {
                        "Undo story completion"
                    } else {
                        "Mark story completed"
                    })
                    .disabled(self.app.ui_demo || progress.is_none())
                    .on_click(move |_, window, cx| {
                        story_action.update(cx, |this, cx| {
                            match this.app.set_story_completed(id, !story_completed) {
                                Ok(()) => {
                                    window.push_notification("Local story completion updated", cx);
                                }
                                Err(error) => window.push_notification(error, cx),
                            }
                            cx.notify();
                        });
                    }),
            )
            .child(self.preference_controls(id, entity.clone(), cx))
            .when_some(description, |this, text| {
                this.child(
                    div()
                        .text_size(px(15.))
                        .line_height(px(21.))
                        .text_color(cx.theme().muted_foreground)
                        .child(text),
                )
            })
            .child(
                DescriptionList::vertical()
                    .columns(2)
                    .bordered(false)
                    .item(
                        "Playtime",
                        format_playtime(game.playtime_minutes.unwrap_or(0)),
                        1,
                    )
                    .item(
                        "Last two weeks",
                        format_playtime(game.playtime_2wks_minutes.unwrap_or(0)),
                        1,
                    )
                    .item("Last played", last_played, 1)
                    .item("Achievements", self.app.achievement_summary(id), 2)
                    .item("Progress", self.app.game_progress_summary(id), 2)
                    .item(
                        "Time to beat",
                        hltb_minutes(game).map_or_else(|| "—".to_string(), format_playtime),
                        1,
                    )
                    .item(
                        "ProtonDB",
                        game.protondb
                            .as_ref()
                            .map_or("—", |p| proton_tier_label(p.tier)),
                        1,
                    )
                    .item("Controller", controller, 1)
                    .item("Rating", rating, 1)
                    .item("App ID", id.to_string(), 1)
                    .item(
                        "Steam collections",
                        if game.steam_collections.is_empty() {
                            "None".to_string()
                        } else {
                            game.steam_collections.join(", ")
                        },
                        2,
                    ),
            )
            .child(
                h_flex()
                    .gap_1p5()
                    .text_size(px(13.))
                    .text_color(hx(t.text_muted))
                    .child(widgets::inline_icon(IconName::Info, hx(t.text_muted)))
                    .child("Metadata comes from your local cache. Refresh it in Data Sources."),
            )
    }
}
