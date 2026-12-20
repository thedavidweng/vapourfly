//! Library: toolbar, filters, the cover grid / row list, the game detail
//! sheet, and the Junk cleanup workflow that branches off it.

mod detail;
mod feed;
mod filters;
mod junk;

use feed::GridMetrics;
pub(crate) use feed::LibraryItem;

use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme, Colorize, Disableable, Selectable, Sizable, StyledExt, WindowExt,
    button::{Button, ButtonCustomVariant, ButtonVariants},
    checkbox::Checkbox,
    description_list::DescriptionList,
    dialog::DialogFooter,
    h_flex,
    input::Input,
    menu::{ContextMenuExt, DropdownMenu, PopupMenu, PopupMenuItem},
    popover::Popover,
    progress::Progress,
    skeleton::Skeleton,
    switch::Switch,
    tab::Tab,
    tag::Tag,
    v_flex,
};
use gpui_kit::{
    Anchor, AnyElement, App, ClipboardItem, Context, Entity, Hsla, InteractiveElement, IntoElement,
    ObjectFit, ParentElement, ScrollHandle, SharedString, Styled, StyledImage, Window, div, img,
    linear_color_stop, linear_gradient, list, prelude::*, px, rgb, uniform_list,
};
use vapourfly_core::models::{ControllerSupport, Game, JunkMode, ProtonTier};
use vapourfly_core::signal;

use super::controller::CardScope;
use super::widgets::{self, PAGE_PX};
use super::{GuiRoot, LibraryLayout, hx};
use crate::app::{
    JunkModeChoice, LibraryScope, LibrarySort, PendingAction, QuickView, View, format_playtime,
    game_shows_deck_badge, open_url_in_browser, proton_tier_label, relative_time_ago, sort_label,
};
use crate::theme;

const GRID_GAP_X: f32 = 20.;
const GRID_GAP_Y: f32 = 30.;
const CARD_MIN_W: f32 = 168.;
/// Title and meta lines under a portrait capsule.
const CARD_TEXT_H: f32 = 46.;
const HERO_H: f32 = 400.;
/// Shortest hero, used on 800px-tall screens such as the Steam Deck.
const HERO_MIN_H: f32 = 300.;

pub(super) fn evidence_scroll_offset(key: &str, current: f32, max: f32, page: f32) -> Option<f32> {
    let next = match key {
        "down" => current - 40.,
        "up" => current + 40.,
        "pagedown" => current - page * 0.9,
        "pageup" => current + page * 0.9,
        "home" => 0.,
        "end" => -max,
        _ => return None,
    };
    Some(next.clamp(-max, 0.))
}

/// Hero height for a window `viewport_h` tall: full size on desktop, cut
/// down on short screens so the Recently played shelf starts above the fold.
fn hero_height(viewport_h: f32) -> f32 {
    (viewport_h * 0.4).round().clamp(HERO_MIN_H, HERO_H)
}
const LIST_ROW_H: f32 = 72.;

const SORTS: [LibrarySort; 6] = [
    LibrarySort::InstalledThenPlaytime,
    LibrarySort::Name,
    LibrarySort::Playtime,
    LibrarySort::Hltb,
    LibrarySort::Rating,
    LibrarySort::AppId,
];

const PRESETS: [QuickView; 4] = [
    QuickView::Cozy,
    QuickView::StoryRich,
    QuickView::GreatOnDeck,
    QuickView::ShortSessions,
];

fn card_status(game: &Game) -> (&'static str, gpui_kit::Hsla) {
    let t = theme::t();
    if game.is_junk {
        ("Junk", hx(t.error))
    } else if game.is_hidden {
        ("Hidden", hx(t.text_muted))
    } else if game.installed {
        ("Installed", hx(t.success))
    } else {
        ("Not installed", hx(t.text_muted).opacity(0.6))
    }
}

fn played_label(game: &Game) -> String {
    match game.playtime_minutes.unwrap_or(0) {
        0 => "Unplayed".into(),
        m => format!("{} played", format_playtime(m)),
    }
}

fn hltb_minutes(game: &Game) -> Option<u32> {
    signal::main_story_seconds(game).map(|s| s / 60)
}

fn genres(game: &Game) -> Vec<String> {
    let from_store = game
        .steam_store
        .as_ref()
        .map(|s| s.genres.clone())
        .unwrap_or_default();
    let mut out = if from_store.is_empty() {
        game.rawg
            .as_ref()
            .map(|r| r.genres.clone())
            .filter(|g| !g.is_empty())
            .or_else(|| game.igdb.as_ref().map(|i| i.genres.clone()))
            .unwrap_or_default()
    } else {
        from_store
    };
    out.truncate(4);
    out
}

fn shelf_heading(title: &'static str, detail: Option<String>, cx: &App) -> impl IntoElement {
    h_flex()
        .px(px(PAGE_PX))
        .gap_3()
        .items_baseline()
        .child(
            div()
                .text_size(px(21.))
                .font_semibold()
                .text_color(cx.theme().foreground)
                .child(title),
        )
        .when_some(detail, |this, detail| {
            this.child(
                div()
                    .text_size(px(14.))
                    .text_color(cx.theme().muted_foreground)
                    .child(detail),
            )
        })
}

/// Height of the hero / detail call-to-action buttons. The stock Large
/// button is 32px; Steam's game-page actions are a controller-sized 48px.
const HERO_BUTTON_H: f32 = 48.;

/// Steam's green call to action, kept identical in both themes. A stock
/// `Button` (so focus ring, Enter/Space and tab order come from the toolkit)
/// painted with the client's GreenPlay gradient, rgb(138,195,41) to
/// rgb(74,122,22); the variant supplies the hover and pressed fills.
fn play_button(id: &'static str, installed: bool, cx: &App) -> Button {
    let light: Hsla = rgb(0x8ac329).into();
    let deep: Hsla = rgb(0x4a7a16).into();
    Button::new(id)
        .custom(
            ButtonCustomVariant::new(cx)
                .color(deep)
                .foreground(gpui_kit::white())
                .hover(light)
                .active(deep.darken(0.05))
                .shadow(true),
        )
        .icon(if installed {
            IconName::Play
        } else {
            IconName::Download
        })
        .label(if installed { "Play" } else { "Install" })
        .h(px(HERO_BUTTON_H))
        .px(px(30.))
        .text_size(px(17.))
        .font_semibold()
        .bg(linear_gradient(
            90.,
            linear_color_stop(light, 0.),
            linear_color_stop(deep, 0.6),
        ))
}

/// Translucent stock `Button` for use on top of hero artwork in either theme.
fn overlay_button(id: &'static str, icon: IconName, label: &'static str, cx: &App) -> Button {
    Button::new(id)
        .custom(
            ButtonCustomVariant::new(cx)
                .color(gpui_kit::white().opacity(0.14))
                .foreground(gpui_kit::white())
                .hover(gpui_kit::white().opacity(0.26))
                .active(gpui_kit::white().opacity(0.1)),
        )
        .icon(icon)
        .label(label)
        .h(px(HERO_BUTTON_H))
        .px(px(22.))
        .text_size(px(16.))
        .font_medium()
}

/// Hand the game to Steam: run it when installed, otherwise open the
/// install dialog. The demo library has no Steam to hand off to.
pub(super) fn launch_game(
    id: u32,
    name: &str,
    installed: bool,
    demo: bool,
    window: &mut Window,
    cx: &mut App,
) {
    if demo {
        window.push_notification(format!("Demo library: Steam would start {name}"), cx);
        return;
    }
    let verb = if installed { "rungameid" } else { "install" };
    open_url_in_browser(&format!("steam://{verb}/{id}"));
}

/// Context-menu actions shared by grid cards, rows and the detail sheet.
fn game_menu(menu: PopupMenu, entity: Entity<GuiRoot>, id: u32) -> PopupMenu {
    let details = entity.clone();
    let similar = entity;
    menu.item(
        PopupMenuItem::new("View details")
            .icon(IconName::PanelRight)
            .on_click(move |_, window, cx| {
                details.update(cx, |this, cx| this.open_game_sheet(id, window, cx));
            }),
    )
    .item(
        PopupMenuItem::new("Find similar games")
            .icon(IconName::Compass)
            .on_click(move |_, _, cx| {
                similar.update(cx, |this, cx| this.find_similar(id, cx));
            }),
    )
    .separator()
    .item(
        PopupMenuItem::new("Copy App ID")
            .icon(IconName::Copy)
            .on_click(move |_, window, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(id.to_string()));
                window.push_notification(format!("Copied App ID {id}"), cx);
            }),
    )
    .item(
        PopupMenuItem::new("Open store page")
            .icon(IconName::ExternalLink)
            .on_click(move |_, _, _| {
                open_url_in_browser(&format!("https://store.steampowered.com/app/{id}"));
            }),
    )
}

impl GuiRoot {
    pub(super) fn top_tags_panel(&self, cx: &App) -> AnyElement {
        let profile = match self.app.taste_profile() {
            Ok(profile) => profile.clone(),
            Err(error) => {
                return div()
                    .px(px(PAGE_PX))
                    .pb_2()
                    .child(widgets::caption(
                        format!("Top Tags unavailable: {error}"),
                        cx,
                    ))
                    .into_any_element();
            }
        };
        let summary = |label: &str, tags: &[vapourfly_core::taste::TagStrength]| {
            format!(
                "{label}: {}",
                if tags.is_empty() {
                    "none yet".into()
                } else {
                    tags.iter()
                        .take(3)
                        .map(|tag| format!("{} {:.0}%", tag.tag, tag.strength * 100.0))
                        .collect::<Vec<_>>()
                        .join(" / ")
                }
            )
        };
        let long = summary("Your top tags", &profile.taste.long_term);
        let recent = summary("Recently", &profile.taste.recent);
        let supported = profile
            .traits
            .iter()
            .filter(|t| t.supported)
            .map(|t| t.label.as_str())
            .collect::<Vec<_>>();
        let traits = if supported.is_empty() {
            "No supported playstyle yet.".into()
        } else {
            format!("Playstyle: {}", supported.join(" / "))
        };
        v_flex().px(px(PAGE_PX)).pb_2().gap_1()
            .child(h_flex().gap_3().flex_wrap()
                .child(v_flex().flex_1().min_w_0().gap_1()
                    .child(widgets::caption(long, cx))
                    .child(widgets::caption(recent, cx)))
                .child(Button::new("top-tags-evidence").ghost().label("Evidence")
                    .on_click(move |_, window, cx| {
                        let profile = profile.clone();
                        let scroll = ScrollHandle::new();
                        window.open_dialog(cx, move |dialog, _, cx| {
                            let keyboard_scroll = scroll.clone();
                            let date = |ts: Option<i64>| {
                                ts.and_then(|ts| chrono::DateTime::from_timestamp(ts, 0))
                                    .map_or_else(|| "unknown".to_string(), |d| d.format("%Y-%m-%d").to_string())
                            };
                            let mut rows = vec![
                                profile.taste.explanation.clone(),
                                format!("As of {}. {}", date(Some(profile.taste.as_of)), profile.activity_status),
                            ];
                            for (label, tags) in [("Long-term", &profile.taste.long_term), ("Recent", &profile.taste.recent)] {
                                for tag in tags {
                                    let kind = match tag.kind {
                                        vapourfly_core::taste::TagKind::Genre => "genre",
                                        vapourfly_core::taste::TagKind::Descriptor => "descriptor",
                                    };
                                    rows.push(format!("{label}: {} ({kind}). Found in {:.0}% of what you play, {:.1}x its share of your library with known metadata.", tag.tag, tag.strength * 100.0, tag.library_relative_lift));
                                    for title in &tag.supporting_titles {
                                        let sources = title.metadata_sources.iter().map(String::as_str).collect::<Vec<_>>().join(", ");
                                        rows.push(format!(
                                            "{}: {} min played, {} min in the last two weeks; last played {}; Interested: {}; tags from {}",
                                            title.name,
                                            title.lifetime_minutes,
                                            title.recent_minutes,
                                            date(title.last_played_at),
                                            if title.interested { "yes" } else { "no" },
                                            if sources.is_empty() { "none" } else { sources.as_str() },
                                        ));
                                    }
                                }
                            }
                            for item in &profile.traits {
                                rows.push(format!("{}: {}. Rule: {}", item.label, if item.supported { "yes" } else { "not supported" }, item.rule));
                                for (label, examples) in [("Supporting", &item.supporting), ("Contrary", &item.contrary), ("Unknown", &item.unknown)] {
                                    rows.push(format!("{label}: {} titles", examples.len()));
                                    for example in examples {
                                        rows.push(format!("{} [{}]: {}", example.name, example.app_id, example.evidence));
                                    }
                                }
                            }
                            dialog.title("Top Tags and playstyle evidence").child(
                                v_flex().id("top-tags-evidence-scroll").max_h(px(480.)).overflow_y_scroll().gap_3()
                                    .focusable().tab_index(0).track_scroll(&scroll)
                                    .on_key_down(move |event, window, cx| {
                                        if let Some(y) = evidence_scroll_offset(
                                            &event.keystroke.key,
                                            keyboard_scroll.offset().y.into(),
                                            keyboard_scroll.max_offset().y.into(),
                                            keyboard_scroll.bounds().size.height.into(),
                                        ) {
                                            let mut offset = keyboard_scroll.offset();
                                            offset.y = px(y);
                                            keyboard_scroll.set_offset(offset);
                                            cx.stop_propagation();
                                            window.refresh();
                                        }
                                    })
                                    .child(widgets::caption("Tab into evidence; arrows, Page Up/Down and Home/End scroll. Escape closes.", cx))
                                    .children(rows.into_iter().map(|row| widgets::caption(row, cx)))
                            )
                        });
                    })))
            .child(widgets::caption(traits, cx))
            .into_any_element()
    }

    fn content_width(&self, window: &Window) -> f32 {
        let width: f32 = window.viewport_size().width.into();
        // Page inset (8) + panel border (2) + page padding on both sides.
        width - self.sidebar_width(window) - 10. - PAGE_PX * 2.
    }
    pub(super) fn library(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let ready = self.app.library_ready();
        let games = if ready {
            self.app.filtered_games()
        } else {
            Rc::new(Vec::new())
        };
        let all = self
            .app
            .scan_result
            .as_ref()
            .map(|s| s.games.as_slice())
            .unwrap_or(&[]);
        let (installed, playtime) = all.iter().fold((0, 0u32), |(installed, playtime), game| {
            (
                installed + usize::from(game.installed),
                playtime + game.playtime_minutes.unwrap_or(0),
            )
        });
        let active_filter_labels = self.active_filter_labels();
        let subtitle = if self.app.loading && all.is_empty() {
            "Scanning your Steam library…".to_string()
        } else if all.is_empty() {
            "Connect your Steam library to get started.".to_string()
        } else {
            format!(
                "{} games · {installed} installed · {} played",
                all.len(),
                format_playtime(playtime)
            )
        };

        let actions = h_flex()
            .gap_2()
            .child(
                Button::new("junk-open")
                    .outline()
                    .icon(IconName::EyeOff)
                    .label("Clean up")
                    .tooltip("Find and tuck away junk entries")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.app.show_junk_panel = true;
                        cx.notify();
                    })),
            )
            .child(
                Button::new("refresh")
                    .outline()
                    .icon(IconName::RefreshCw)
                    .loading(self.app.loading)
                    .tooltip("Rescan Steam library")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.app.start_scan();
                        this.arm_poll(cx);
                        cx.notify();
                    })),
            );

        let width = self.content_width(window);
        let mut m = GridMetrics::for_width(width);
        m.hero_h = hero_height(window.viewport_size().height.into());
        let body = if !ready {
            self.library_skeleton(m, cx).into_any_element()
        } else if games.is_empty() {
            let has_filters = !active_filter_labels.is_empty() || !self.app.search_query.is_empty();
            div()
                .flex_1()
                .flex()
                .items_center()
                .justify_center()
                .child(widgets::empty_state(
                    IconName::SearchX,
                    if has_filters {
                        "No games match"
                    } else {
                        "Your library is empty"
                    },
                    if has_filters {
                        "Try a different search or clear some filters."
                    } else {
                        "Point Vapourfly at your Steam folder in Settings, then rescan."
                    },
                    has_filters.then(|| {
                        Button::new("empty-reset")
                            .outline()
                            .label("Clear filters")
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.reset_filters(window, cx);
                                this.search.update(cx, |s, cx| s.set_value("", window, cx));
                            }))
                            .into_any_element()
                    }),
                ))
                .into_any_element()
        } else {
            match self.library_layout {
                LibraryLayout::Grid => {
                    let is_home = self.library_is_home(&active_filter_labels);
                    self.library_feed(games, m, cx, is_home).into_any_element()
                }
                LibraryLayout::List => {
                    if !Rc::ptr_eq(&self.library_games, &games) {
                        self.library_signature = (0, 0, None, 0);
                    }
                    self.library_games = games;
                    self.library_list(cx).into_any_element()
                }
            }
        };

        v_flex()
            .id("library")
            .size_full()
            .child(widgets::page_header("Library", subtitle, actions, cx))
            .child(self.library_toolbar(&active_filter_labels, cx))
            .child(self.top_tags_panel(cx))
            .child(
                div()
                    .px(px(PAGE_PX))
                    .pb_2()
                    .child(widgets::caption(self.app.progress_coverage(), cx)),
            )
            .child(self.active_filter_chips(active_filter_labels, cx))
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::{HERO_H, HERO_MIN_H, evidence_scroll_offset, hero_height};

    #[test]
    fn evidence_keyboard_scroll_reaches_both_ends_and_clamps() {
        assert_eq!(
            evidence_scroll_offset("pagedown", 0., 1000., 480.),
            Some(-432.)
        );
        assert_eq!(
            evidence_scroll_offset("pageup", -1000., 1000., 480.),
            Some(-568.)
        );
        assert_eq!(evidence_scroll_offset("end", 0., 1000., 480.), Some(-1000.));
        assert_eq!(
            evidence_scroll_offset("home", -1000., 1000., 480.),
            Some(0.)
        );
        assert_eq!(
            evidence_scroll_offset("down", -990., 1000., 480.),
            Some(-1000.)
        );
        assert_eq!(evidence_scroll_offset("up", -10., 1000., 480.), Some(0.));
        assert_eq!(evidence_scroll_offset("end", 0., 0., 480.), Some(0.));
        assert_eq!(evidence_scroll_offset("escape", 0., 1000., 480.), None);
        assert_eq!(evidence_scroll_offset("tab", 0., 1000., 480.), None);
    }

    #[test]
    fn hero_shrinks_on_short_screens() {
        assert_eq!(hero_height(1080.), HERO_H);
        assert_eq!(hero_height(800.), 320.);
        assert_eq!(hero_height(600.), HERO_MIN_H);
    }
}
