use super::*;

impl GuiRoot {
    pub(crate) fn junk_panel(
        &mut self,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let t = theme::t();
        let selected = self.app.junk_selected.len();
        let evaluated = self.app.junk_results.len();
        let flagged = self.app.junk_results.iter().filter(|d| d.is_junk).count();
        let mode = self.app.junk_mode;
        let modes = [
            JunkModeChoice::Default,
            JunkModeChoice::Strict,
            JunkModeChoice::Aggressive,
        ];
        let writes_blocked = selected == 0 || self.app.ui_demo;
        let visible = self
            .app
            .junk_results
            .iter()
            .filter(|d| self.app.junk_show_all_evaluated || d.is_junk)
            .count();

        let back = Button::new("junk-back")
            .ghost()
            .icon(IconName::ArrowLeft)
            .label("Library")
            .on_click(cx.listener(|this, _, _, cx| {
                this.app.show_junk_panel = false;
                cx.notify();
            }));

        let list = if evaluated == 0 {
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .child(widgets::empty_state(
                    IconName::EyeOff,
                    "No preview yet",
                    "Run a preview to see which entries look like demos, tools or leftovers.",
                    Some(
                        Button::new("junk-empty-run")
                            .primary()
                            .label("Run preview")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.app.start_junk_preview();
                                this.arm_poll(cx);
                                cx.notify();
                            }))
                            .into_any_element(),
                    ),
                ))
                .into_any_element()
        } else {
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
                        .text_size(px(13.))
                        .font_medium()
                        .text_color(cx.theme().muted_foreground)
                        .child(div().w(px(20.)))
                        .child(div().w(px(86.)))
                        .child(div().flex_1().child("Game"))
                        .child(div().w(px(90.)).child("Verdict"))
                        .child(div().w(px(180.)).child("Confidence")),
                )
                .child(
                    uniform_list(
                        "junk-rows",
                        visible,
                        cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                            let rows: Vec<_> = this
                                .app
                                .junk_results
                                .iter()
                                .filter(|d| this.app.junk_show_all_evaluated || d.is_junk)
                                .cloned()
                                .collect();
                            range
                                .filter_map(|ix| rows.get(ix).cloned())
                                .map(|d| {
                                    let id = d.app_id;
                                    let checked = this.app.junk_selected.contains(&id);
                                    // The checkbox stops propagation so a click on it
                                    // does not also reach the row and toggle twice.
                                    let toggle = cx.listener(move |this, _: &bool, _, cx| {
                                        cx.stop_propagation();
                                        if !this.app.junk_selected.remove(&id) {
                                            this.app.junk_selected.insert(id);
                                        }
                                        cx.notify();
                                    });
                                    let row = h_flex()
                                        .id(("junk-row", id as usize))
                                        .w_full()
                                        .h(px(64.))
                                        .px_2()
                                        .gap_4()
                                        .rounded(cx.theme().radius)
                                        .cursor_pointer()
                                        .hover(|s| s.bg(cx.theme().list_hover))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if !this.app.junk_selected.remove(&id) {
                                                this.app.junk_selected.insert(id);
                                            }
                                            cx.notify();
                                        }))
                                        .child(
                                            div().w(px(20.)).child(
                                                Checkbox::new(("junk-cb", id as usize))
                                                    .checked(checked)
                                                    .on_click(toggle),
                                            ),
                                        )
                                        .child(
                                            div()
                                                .w(px(86.))
                                                .h(px(40.))
                                                .rounded(px(theme::CORNER_SM))
                                                .overflow_hidden()
                                                .child(widgets::cover(
                                                    this.artwork.header(id),
                                                    id,
                                                    &d.name,
                                                    None,
                                                )),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .text_size(px(15.))
                                                .truncate()
                                                .child(d.name.clone()),
                                        )
                                        .child(div().w(px(90.)).flex().when(d.is_junk, |this| {
                                            this.child(widgets::tone_tag(
                                                widgets::Tone::Danger,
                                                "Junk",
                                            ))
                                        }))
                                        .child(
                                            h_flex()
                                                .w(px(180.))
                                                .gap_3()
                                                .child(
                                                    div().flex_1().child(
                                                        Progress::new(("junk-conf", id as usize))
                                                            .value(d.confidence * 100.),
                                                    ),
                                                )
                                                .child(
                                                    div()
                                                        .w(px(36.))
                                                        .text_size(px(13.))
                                                        .text_color(cx.theme().muted_foreground)
                                                        .child(format!(
                                                            "{:.0}%",
                                                            d.confidence * 100.
                                                        )),
                                                ),
                                        );
                                    div().w_full().px(px(PAGE_PX)).child(row)
                                })
                                .collect()
                        }),
                    )
                    .flex_1()
                    .min_h_0(),
                )
                .into_any_element()
        };

        v_flex()
            .id("junk")
            .size_full()
            .child(div().px(px(PAGE_PX - 8.)).pt_4().child(back))
            .child(widgets::page_header(
                "Junk cleanup",
                "",
                h_flex()
                    .gap_2()
                    .child(
                        widgets::segmented(
                            "junk-mode",
                            modes.iter().map(|m| Tab::new().label(m.label())),
                            modes.iter().position(|m| *m == mode),
                        )
                        .on_click(cx.listener(
                            move |this, ix: &usize, _, cx| {
                                if let Some(m) = modes.get(*ix) {
                                    this.app.junk_mode = *m;
                                    cx.notify();
                                }
                            },
                        )),
                    )
                    .child(
                        Button::new("junk-preview")
                            .primary()
                            .icon(IconName::Play)
                            .label("Run preview")
                            .loading(self.app.junk_preview_loading)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.app.start_junk_preview();
                                this.arm_poll(cx);
                                cx.notify();
                            })),
                    ),
                cx,
            ))
            .when(evaluated > 0, |this| {
                this.child(
                    h_flex()
                        .px(px(PAGE_PX))
                        .pb_4()
                        .gap_3()
                        .child(widgets::stat_tile(
                            "Evaluated",
                            evaluated.to_string(),
                            None,
                            cx,
                        ))
                        .child(widgets::stat_tile(
                            "Flagged as junk",
                            flagged.to_string(),
                            Some(hx(t.error)),
                            cx,
                        ))
                        .child(widgets::stat_tile(
                            "Selected",
                            selected.to_string(),
                            Some(hx(t.accent_text)),
                            cx,
                        )),
                )
                .child(
                    h_flex().px(px(PAGE_PX)).pb_3().child(
                        Switch::new("junk-show-all")
                            .checked(self.app.junk_show_all_evaluated)
                            .label("Show games marked keep")
                            .on_click(cx.listener(|this, v: &bool, _, cx| {
                                this.app.junk_show_all_evaluated = *v;
                                cx.notify();
                            })),
                    ),
                )
            })
            .child(list)
            .when(evaluated > 0, |this| {
                this.child(
                    h_flex()
                        .px(px(PAGE_PX))
                        .py_3()
                        .gap_2()
                        .border_t_1()
                        .border_color(cx.theme().border)
                        .child(
                            div()
                                .text_size(px(15.))
                                .font_medium()
                                .child(format!("{selected} selected")),
                        )
                        .child(
                            Button::new("junk-all")
                                .ghost()
                                .label("Select all flagged")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.app.junk_selected = this
                                        .app
                                        .junk_results
                                        .iter()
                                        .filter(|d| d.is_junk)
                                        .map(|d| d.app_id)
                                        .collect();
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("junk-clear")
                                .ghost()
                                .label("Clear")
                                .disabled(selected == 0)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.app.junk_selected.clear();
                                    cx.notify();
                                })),
                        )
                        .child(div().flex_1())
                        .child(
                            Button::new("junk-apply")
                                .outline()
                                .icon(IconName::FolderInput)
                                .label("Add to Junk collection")
                                .disabled(writes_blocked)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.app.start_dry_run(PendingAction::JunkApply);
                                    this.arm_poll(cx);
                                    cx.notify();
                                })),
                        )
                        .child(
                            Button::new("junk-hide")
                                .danger()
                                .icon(IconName::EyeOff)
                                .label("Hide in Steam")
                                .disabled(writes_blocked)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.app.start_dry_run(PendingAction::JunkHide);
                                    this.arm_poll(cx);
                                    cx.notify();
                                })),
                        ),
                )
            })
    }
}
