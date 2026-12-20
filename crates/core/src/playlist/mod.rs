//! Playlist import, export, rule evaluation, and match reporting.
//!
//! A playlist is either **manual** (explicit AppIDs) or **rule-based** (a
//! boolean expression tree over game metadata). Positive rule predicates fail
//! closed when data is missing; negated predicates pass through.

mod matching;
mod rules;

pub use matching::match_playlist;
pub use rules::evaluate_rules;

use std::fs;
use std::path::Path;

use crate::error::{Result, SafePath, VapourflyError};
use crate::models::{PlaylistContent, PlaylistFile, PlaylistRule, VAPOURFLY_PLAYLIST_SCHEMA};

const MAX_RULE_DEPTH: usize = 16;

/// Lowercased, hyphen-separated slug suitable for Steam collection IDs.
pub fn slugify(name: &str) -> String {
    name.split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|s| !s.is_empty())
        .map(str::to_ascii_lowercase)
        .collect::<Vec<_>>()
        .join("-")
}

fn validate_rule_depth(rules: &[PlaylistRule], current: usize) -> Result<()> {
    if current > MAX_RULE_DEPTH {
        return Err(VapourflyError::InvalidInput(format!(
            "rule nesting depth exceeds maximum of {MAX_RULE_DEPTH}"
        )));
    }
    for rule in rules {
        match rule {
            PlaylistRule::And(children) | PlaylistRule::Or(children) => {
                validate_rule_depth(children, current + 1)?;
            }
            PlaylistRule::Not(inner) => {
                validate_rule_depth(std::slice::from_ref(inner), current + 1)?;
            }
            _ => {}
        }
    }
    Ok(())
}

fn validate_app_ids(app_ids: &[u32]) -> Result<()> {
    if app_ids.contains(&0) {
        return Err(VapourflyError::InvalidInput(
            "playlist contains invalid AppID 0".into(),
        ));
    }
    Ok(())
}

pub(crate) fn validate_playlist_file(pf: &PlaylistFile) -> Result<()> {
    if pf.vapourfly_schema != VAPOURFLY_PLAYLIST_SCHEMA {
        return Err(VapourflyError::InvalidInput(format!(
            "unsupported playlist schema '{}', expected '{}'",
            pf.vapourfly_schema, VAPOURFLY_PLAYLIST_SCHEMA,
        )));
    }

    if pf.playlist.id.trim().is_empty() {
        return Err(VapourflyError::InvalidInput(
            "playlist id must not be empty".into(),
        ));
    }

    if pf.playlist.name.trim().is_empty() {
        return Err(VapourflyError::InvalidInput(
            "playlist name must not be empty".into(),
        ));
    }

    match &pf.playlist.content {
        PlaylistContent::Manual { app_ids } => {
            validate_app_ids(app_ids)?;
        }
        PlaylistContent::Rules { rules } => {
            validate_rule_depth(rules, 1)?;
        }
    }

    Ok(())
}

pub fn import_playlist(path: &Path) -> Result<PlaylistFile> {
    let content = fs::read_to_string(path).map_err(|_| VapourflyError::FileNotFound {
        path: SafePath::new(path),
    })?;

    let pf: PlaylistFile =
        serde_json::from_str(&content).map_err(|e| VapourflyError::ParseError {
            path: SafePath::new(path),
            format: "JSON".into(),
            reason: e.to_string(),
        })?;

    validate_playlist_file(&pf)?;
    Ok(pf)
}

/// Write a playlist with sorted manual AppIDs and pretty-printed JSON.
pub fn export_playlist(playlist: &PlaylistFile, path: &Path) -> Result<()> {
    validate_playlist_file(playlist)?;

    let mut pf = playlist.clone();

    if let PlaylistContent::Manual { ref mut app_ids } = pf.playlist.content {
        app_ids.sort_unstable();
    }

    let json = serde_json::to_string_pretty(&pf)
        .map_err(|e| VapourflyError::Internal(format!("failed to serialize playlist: {e}")))?;

    fs::write(path, json).map_err(|e| {
        VapourflyError::Internal(format!(
            "failed to write playlist to {}: {e}",
            path.display()
        ))
    })?;

    Ok(())
}

#[cfg(test)]
mod tests;
