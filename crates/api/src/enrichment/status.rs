use std::path::Path;
use std::time::Duration;

use super::{ALL_SOURCES, SourceStatus};

#[derive(serde::Deserialize)]
struct CacheHeader {
    fetched_at: chrono::DateTime<chrono::Utc>,
    ttl: Duration,
}

fn status_for_source(
    cache_root: &Path,
    name: &str,
    now: chrono::DateTime<chrono::Utc>,
) -> SourceStatus {
    let dir = cache_root.join(name);
    let cache_dir_exists = dir.exists();

    let mut entries = 0usize;
    let mut stale = 0usize;
    let mut last_success: Option<chrono::DateTime<chrono::Utc>> = None;

    if cache_dir_exists {
        for entry in walkdir::WalkDir::new(&dir).into_iter().flatten() {
            if !entry.file_type().is_file() || entry.path().extension().is_none_or(|e| e != "json")
            {
                continue;
            }
            entries += 1;
            let Ok(bytes) = std::fs::read(entry.path()) else {
                continue;
            };
            let Ok(header) = serde_json::from_slice::<CacheHeader>(&bytes) else {
                continue;
            };
            let fetched = header.fetched_at;
            if last_success.is_none_or(|existing| existing < fetched) {
                last_success = Some(fetched);
            }
            // Staleness is computed from fetched_at + ttl (mirroring
            // CacheRecord::is_expired). The persisted `stale` field only
            // records the fallback state at write time, which the normal
            // put path always writes as false.
            let age = now.signed_duration_since(fetched);
            if age > chrono::Duration::from_std(header.ttl).unwrap_or(chrono::Duration::MAX) {
                stale += 1;
            }
        }
    }

    SourceStatus {
        name: name.to_string(),
        cache_entries: entries,
        stale_entries: stale,
        last_success,
        cache_dir_exists,
    }
}

/// Read the cache directory and compute status for each known source.
pub fn source_status(cache_root: &Path) -> Vec<SourceStatus> {
    let now = chrono::Utc::now();
    std::thread::scope(|scope| {
        ALL_SOURCES
            .iter()
            .map(|&name| scope.spawn(move || status_for_source(cache_root, name, now)))
            .collect::<Vec<_>>()
            .into_iter()
            .map(|handle| handle.join().expect("source status worker panicked"))
            .collect()
    })
}
