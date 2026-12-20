use crate::models::{ControllerSupport, Game, PlaylistRule, ProtonTier};
use crate::signal;

pub(crate) enum CompiledRule {
    ProtonAtLeast(ProtonTier),
    HltbMaxMinutes(u32),
    ControllerSupportFull,
    PlaytimeBetween(u32, u32),
    RatingAtLeast(f32),
    HasGenre(String),
    HasTag(String),
    Installed,
    NotJunk,
    NotHidden,
    And(Vec<CompiledRule>),
    Or(Vec<CompiledRule>),
    Not(Box<CompiledRule>),
}

pub(crate) fn compile_rule(rule: &PlaylistRule) -> CompiledRule {
    match rule {
        PlaylistRule::ProtonAtLeast { tier } => CompiledRule::ProtonAtLeast(*tier),
        PlaylistRule::HltbMaxMinutes { minutes } => CompiledRule::HltbMaxMinutes(*minutes),
        PlaylistRule::ControllerSupportFull => CompiledRule::ControllerSupportFull,
        PlaylistRule::PlaytimeBetween { min, max } => CompiledRule::PlaytimeBetween(*min, *max),
        PlaylistRule::RatingAtLeast { rating_0_5 } => CompiledRule::RatingAtLeast(*rating_0_5),
        PlaylistRule::HasGenre { genre } => CompiledRule::HasGenre(genre.to_lowercase()),
        PlaylistRule::HasTag { tag } => CompiledRule::HasTag(tag.to_lowercase()),
        PlaylistRule::Installed => CompiledRule::Installed,
        PlaylistRule::NotJunk => CompiledRule::NotJunk,
        PlaylistRule::NotHidden => CompiledRule::NotHidden,
        PlaylistRule::And(children) => {
            CompiledRule::And(children.iter().map(compile_rule).collect())
        }
        PlaylistRule::Or(children) => CompiledRule::Or(children.iter().map(compile_rule).collect()),
        PlaylistRule::Not(inner) => CompiledRule::Not(Box::new(compile_rule(inner))),
    }
}

pub(crate) fn compile_rules(rules: &[PlaylistRule]) -> Vec<CompiledRule> {
    rules.iter().map(compile_rule).collect()
}

fn any_eq_ci(items: &[String], lower: &str) -> bool {
    items
        .iter()
        .any(|s| s.eq_ignore_ascii_case(lower) || s.to_lowercase() == lower)
}

fn eval_compiled(rule: &CompiledRule, game: &Game) -> bool {
    match rule {
        CompiledRule::ProtonAtLeast(tier) => {
            game.protondb.as_ref().is_some_and(|pdb| pdb.tier >= *tier)
        }
        CompiledRule::HltbMaxMinutes(minutes) => {
            signal::main_story_seconds(game).is_some_and(|seconds| (seconds / 60) <= *minutes)
        }
        CompiledRule::ControllerSupportFull => game
            .pcgw
            .as_ref()
            .is_some_and(|pcgw| matches!(pcgw.controller_support, ControllerSupport::Full)),
        CompiledRule::PlaytimeBetween(min, max) => game
            .playtime_minutes
            .is_some_and(|minutes| minutes >= *min && minutes <= *max),
        CompiledRule::RatingAtLeast(rating_0_5) => {
            signal::effective_rating(game, None).is_some_and(|(rating, _)| rating >= *rating_0_5)
        }
        CompiledRule::HasGenre(lower) => {
            game.igdb
                .as_ref()
                .is_some_and(|ig| any_eq_ci(&ig.genres, lower))
                || game
                    .rawg
                    .as_ref()
                    .is_some_and(|r| any_eq_ci(&r.genres, lower))
        }
        CompiledRule::HasTag(lower) => {
            game.rawg
                .as_ref()
                .is_some_and(|r| any_eq_ci(&r.tags, lower))
                || game.igdb.as_ref().is_some_and(|ig| {
                    any_eq_ci(&ig.keywords, lower) || any_eq_ci(&ig.themes, lower)
                })
                || any_eq_ci(&game.steam_collections, lower)
        }
        CompiledRule::Installed => game.installed,
        CompiledRule::NotJunk => !game.is_junk,
        CompiledRule::NotHidden => !game.is_hidden,
        CompiledRule::And(children) => children.iter().all(|r| eval_compiled(r, game)),
        CompiledRule::Or(children) => children.iter().any(|r| eval_compiled(r, game)),
        CompiledRule::Not(inner) => !eval_compiled(inner, game),
    }
}

pub(crate) fn evaluate_compiled(rules: &[CompiledRule], game: &Game) -> bool {
    rules.iter().all(|r| eval_compiled(r, game))
}

/// Rules are implicitly ANDed: the game must satisfy every rule in the slice.
pub fn evaluate_rules(rules: &[PlaylistRule], game: &Game) -> bool {
    evaluate_compiled(&compile_rules(rules), game)
}
