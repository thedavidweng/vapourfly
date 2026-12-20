//! Documented user-key achievement reads. Cached reads never use the network.

use std::collections::BTreeMap;
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use vapourfly_core::error::{Result, VapourflyError};

use crate::activity::validate_steam_id64;
use crate::cache::DiskCache;

pub const SOURCE: &str = "steam-achievements";
const SCHEMA_SOURCE: &str = "steam-achievement-schema";
const TTL: Duration = Duration::from_secs(24 * 3600);
pub const DEFAULT_BATCH_LIMIT: usize = 12;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Available,
    NoAchievements,
    Incomplete,
    MissingSchema,
    RestrictedOrUnavailable,
    Unauthorized,
    RateLimited,
    TransportFailure,
    Malformed,
    HttpError,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Progress {
    pub steam_id64: String,
    pub app_id: u32,
    pub status: Status,
    pub total: Option<u32>,
    pub unlocked: Option<u32>,
    pub unlocks: BTreeMap<String, Option<i64>>,
    pub checked_at: DateTime<Utc>,
    pub fetched_at: Option<DateTime<Utc>>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BatchSummary {
    pub selected: usize,
    pub available: usize,
    pub stale: usize,
    pub unavailable: usize,
    pub missing: usize,
    pub attempted: usize,
    pub pending: usize,
    pub stop_reason: Option<Status>,
}

pub struct BatchOptions<'a> {
    pub app_ids: &'a [u32],
    pub limit: usize,
    pub force: bool,
    pub offline: bool,
}

pub(crate) mod batch;
#[cfg(test)]
mod tests;
mod wire;

pub use batch::{active_app_ids, batch_status, refresh_batch};
pub use wire::refresh;

impl Progress {
    /// Only complete authoritative counts establish completion evidence.
    pub fn completion_evidence(&self) -> Option<vapourfly_core::progress::AchievementEvidence> {
        match (self.status, self.unlocked, self.total) {
            (Status::Available, Some(unlocked), Some(total)) if total > 0 && unlocked <= total => {
                Some(vapourfly_core::progress::AchievementEvidence {
                    unlocked,
                    total,
                    stale: self.stale(),
                })
            }
            _ => None,
        }
    }

    pub fn automatic_refresh_due(&self) -> bool {
        self.stale()
            && (matches!(self.status, Status::Available | Status::NoAchievements)
                || Utc::now()
                    .signed_duration_since(self.checked_at)
                    .num_seconds()
                    >= 3600)
    }

    pub fn stale(&self) -> bool {
        !matches!(self.status, Status::Available | Status::NoAchievements)
            || self.fetched_at.is_none_or(|time| {
                Utc::now().signed_duration_since(time).num_seconds() > TTL.as_secs() as i64
            })
    }

    pub fn percentage(&self) -> Option<f64> {
        match (self.status, self.unlocked, self.total) {
            (Status::Available, Some(unlocked), Some(total)) if total > 0 => {
                Some(100.0 * f64::from(unlocked) / f64::from(total))
            }
            _ => None,
        }
    }

    pub fn perfected(&self) -> bool {
        self.status == Status::Available
            && self.total.is_some_and(|n| n > 0)
            && self.unlocked == self.total
    }

    pub fn summary(&self) -> String {
        format!(
            "Steam achievements: {:?}; {}/{}; {}; {} (user-key API)",
            self.status,
            self.unlocked.map_or_else(|| "?".into(), |n| n.to_string()),
            self.total.map_or_else(|| "?".into(), |n| n.to_string()),
            self.percentage()
                .map_or_else(|| "percentage unknown".into(), |n| format!("{n:.1}%")),
            if self.stale() {
                "stale/limited"
            } else {
                "fresh"
            },
        )
    }
}

/// Cache-only Library progress shared by CLI and the GUI background prepare.
pub fn library_progress(
    cache: &DiskCache,
    story_root: &std::path::Path,
    id: &str,
    games: &[vapourfly_core::models::Game],
) -> Result<BTreeMap<u32, vapourfly_core::progress::Summary>> {
    validate_steam_id64(id)?;
    let story_dir = story_root.join(id);
    let story_files: Option<std::collections::HashSet<String>> =
        match std::fs::symlink_metadata(&story_dir) {
            Ok(metadata) if metadata.is_dir() => match std::fs::read_dir(&story_dir) {
                Ok(entries) => Some(
                    entries
                        .flatten()
                        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
                        .filter_map(|entry| entry.file_name().into_string().ok())
                        .collect(),
                ),
                Err(_) => None,
            },
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Some(Default::default()),
            Ok(_) | Err(_) => None,
        };
    let filenames = cache.filenames_for_source(SOURCE);
    games
        .iter()
        .map(|game| {
            let story = if story_files
                .as_ref()
                .is_none_or(|files| files.contains(&format!("{}.json", game.app_id)))
            {
                vapourfly_core::progress::story_completed(story_root, id, game.app_id)?
            } else {
                false
            };
            let key = format!("{id}-{}", game.app_id);
            let evidence = if cache.contains_indexed(&filenames, &key) {
                load(cache, id, game.app_id)?.and_then(|p| p.completion_evidence())
            } else {
                None
            };
            Ok((
                game.app_id,
                vapourfly_core::progress::Summary::new(game.playtime_minutes, story, evidence),
            ))
        })
        .collect()
}

fn validate_request(id: &str, app_id: u32) -> Result<()> {
    validate_steam_id64(id)?;
    if app_id == 0 {
        return Err(VapourflyError::InvalidInput(
            "AppID must be positive".into(),
        ));
    }
    Ok(())
}

pub fn load(cache: &DiskCache, id: &str, app_id: u32) -> Result<Option<Progress>> {
    validate_request(id, app_id)?;
    let record = match cache.get::<Progress>(SOURCE, &format!("{id}-{app_id}")) {
        Ok(record) => record,
        // A corrupt cache cannot establish progress; an explicit refresh can replace it.
        Err(VapourflyError::ParseError { .. }) => return Ok(None),
        Err(error) => return Err(error),
    };
    match record {
        Some(record) if record.data.steam_id64 != id || record.data.app_id != app_id => Ok(None),
        other => Ok(other.map(|r| r.data)),
    }
}
