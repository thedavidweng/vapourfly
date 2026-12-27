//! Steam artwork for library capsules, hero banners and logos.
//!
//! Steam already keeps library art on disk under `appcache/librarycache`,
//! so the common case needs no network at all. Anything missing there is
//! fetched once from the Steam CDN on a small background pool and kept under
//! Vapourfly's cache directory. A miss is remembered with an empty marker
//! file so it is not retried every launch.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use std::time::SystemTime;

/// One piece of Steam library art.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ArtKind {
    /// 460×215 landscape capsule; every app has one.
    Header,
    /// 600×900 portrait library capsule.
    Portrait,
    /// 3840×1240 library hero banner.
    Hero,
    /// Transparent title logo drawn over the hero.
    Logo,
}

impl ArtKind {
    /// File name Steam uses for this art, both in the CDN path and inside
    /// the per-app library cache folder.
    fn file_name(self) -> &'static str {
        match self {
            Self::Header => "header.jpg",
            Self::Portrait => "library_600x900.jpg",
            Self::Hero => "library_hero.jpg",
            Self::Logo => "logo.png",
        }
    }

    fn cdn_uri(self, app_id: u32) -> String {
        format!(
            "https://cdn.cloudflare.steamstatic.com/steam/apps/{app_id}/{}",
            self.file_name()
        )
    }
}

type Key = (u32, ArtKind);

enum DownloadOutcome {
    Artwork(PathBuf),
    Missing,
    Retryable,
}

type Finished = Arc<Mutex<Vec<(Key, DownloadOutcome)>>>;

const WORKERS: usize = 4;
const MAX_IMAGE_BYTES: u64 = 8 * 1024 * 1024;

type Wake = Arc<dyn Fn() + Send + Sync>;

struct Inner {
    steam_dir: Option<PathBuf>,
    network: bool,
    resolved: HashMap<Key, Option<PathBuf>>,
    inflight: HashSet<Key>,
    queue: Option<Sender<Key>>,
    steam_flat_files: HashSet<OsString>,
    steam_app_dirs: HashSet<u32>,
    steam_index_ready: bool,
    cache_files: HashSet<OsString>,
    cache_index_ready: bool,
    steam_index_mtime: Option<SystemTime>,
    cache_index_mtime: Option<SystemTime>,
}

impl Inner {
    fn ensure_steam_index(&mut self) {
        let dir = self
            .steam_dir
            .as_deref()
            .map(|steam_dir| steam_dir.join("appcache").join("librarycache"));
        let mtime = dir.as_deref().and_then(dir_mtime);
        if self.steam_index_ready && mtime == self.steam_index_mtime {
            return;
        }
        self.steam_index_mtime = mtime;
        self.steam_flat_files.clear();
        self.steam_app_dirs.clear();
        if let Some(steam_dir) = self.steam_dir.as_deref() {
            scan_steam_index(
                &steam_dir.join("appcache").join("librarycache"),
                &mut self.steam_flat_files,
                &mut self.steam_app_dirs,
            );
        }
        self.steam_index_ready = true;
    }

    fn ensure_cache_index(&mut self, cache_dir: &Path) {
        let mtime = dir_mtime(cache_dir);
        if self.cache_index_ready && mtime == self.cache_index_mtime {
            return;
        }
        self.cache_index_mtime = mtime;
        self.cache_files.clear();
        if let Ok(entries) = std::fs::read_dir(cache_dir) {
            self.cache_files
                .extend(entries.flatten().map(|entry| entry.file_name()));
        }
        self.cache_index_ready = true;
    }
}

fn dir_mtime(dir: &Path) -> Option<SystemTime> {
    std::fs::metadata(dir).and_then(|meta| meta.modified()).ok()
}

fn scan_steam_index(cache: &Path, flat_files: &mut HashSet<OsString>, app_dirs: &mut HashSet<u32>) {
    let Ok(entries) = std::fs::read_dir(cache) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let is_dir = match entry.file_type() {
            Ok(file_type) if file_type.is_dir() => true,
            Ok(file_type) if file_type.is_symlink() => entry.path().is_dir(),
            _ => false,
        };
        if is_dir {
            if let Some(app_id) = name.to_str().and_then(|name| name.parse::<u32>().ok()) {
                app_dirs.insert(app_id);
            }
        } else {
            flat_files.insert(name);
        }
    }
}

pub(crate) struct ArtworkStore {
    cache_dir: PathBuf,
    inner: RefCell<Inner>,
    finished: Finished,
    wake: Wake,
}

impl ArtworkStore {
    pub(crate) fn new(cache_dir: PathBuf, wake: Wake) -> Self {
        Self {
            cache_dir: cache_dir.join("artwork"),
            inner: RefCell::new(Inner {
                steam_dir: None,
                network: false,
                resolved: HashMap::new(),
                inflight: HashSet::new(),
                queue: None,
                steam_flat_files: HashSet::new(),
                steam_app_dirs: HashSet::new(),
                steam_index_ready: false,
                cache_files: HashSet::new(),
                cache_index_ready: false,
                steam_index_mtime: None,
                cache_index_mtime: None,
            }),
            finished: Arc::new(Mutex::new(Vec::new())),
            wake,
        }
    }

    /// Point the store at the scanned Steam install and allow or forbid
    /// downloads. Changing either forgets earlier misses so they are retried.
    pub(crate) fn configure(&self, steam_dir: Option<PathBuf>, network: bool) {
        let mut inner = self.inner.borrow_mut();
        let steam_changed = inner.steam_dir != steam_dir;
        if steam_changed || inner.network != network {
            inner.steam_dir = steam_dir;
            inner.network = network;
            inner.resolved.retain(|_, path| path.is_some());
            if steam_changed {
                inner.steam_flat_files.clear();
                inner.steam_app_dirs.clear();
                inner.steam_index_ready = false;
                inner.steam_index_mtime = None;
            }
        }
    }

    pub(crate) fn header(&self, app_id: u32) -> Option<PathBuf> {
        self.get(app_id, ArtKind::Header)
    }

    pub(crate) fn portrait(&self, app_id: u32) -> Option<PathBuf> {
        self.get(app_id, ArtKind::Portrait)
    }

    pub(crate) fn hero(&self, app_id: u32) -> Option<PathBuf> {
        self.get(app_id, ArtKind::Hero)
    }

    pub(crate) fn logo(&self, app_id: u32) -> Option<PathBuf> {
        self.get(app_id, ArtKind::Logo)
    }

    /// Local path of `kind` art for `app_id`, if one is available now.
    /// Returns `None` while a download is pending or when no art exists.
    fn get(&self, app_id: u32, kind: ArtKind) -> Option<PathBuf> {
        self.drain_finished();
        let key = (app_id, kind);
        let mut inner = self.inner.borrow_mut();
        if let Some(found) = inner.resolved.get(&key) {
            return found.clone();
        }
        if inner.inflight.contains(&key) {
            return None;
        }

        inner.ensure_steam_index();
        if let Some(path) = local_steam_art(
            inner.steam_dir.as_deref(),
            &inner.steam_flat_files,
            &inner.steam_app_dirs,
            app_id,
            kind,
        ) {
            inner.resolved.insert(key, Some(path.clone()));
            return Some(path);
        }
        inner.ensure_cache_index(&self.cache_dir);
        let cached_name = cached_file_name(key);
        if inner.cache_files.contains(OsStr::new(&cached_name)) {
            let cached = self.cache_dir.join(cached_name);
            if cached.is_file() {
                inner.resolved.insert(key, Some(cached.clone()));
                return Some(cached);
            }
        }
        let miss_name = miss_file_name(key);
        let missed = inner.cache_files.contains(OsStr::new(&miss_name))
            && self.cache_dir.join(&miss_name).is_file();
        if missed || !inner.network {
            inner.resolved.insert(key, None);
            return None;
        }

        let queue = inner
            .queue
            .get_or_insert_with(|| {
                spawn_workers(
                    self.cache_dir.clone(),
                    Arc::clone(&self.finished),
                    Arc::clone(&self.wake),
                )
            })
            .clone();
        if queue.send(key).is_ok() {
            inner.inflight.insert(key);
        } else {
            inner.resolved.insert(key, None);
        }
        None
    }

    fn drain_finished(&self) {
        let done = std::mem::take(&mut *self.finished.lock().expect("artwork results"));
        if done.is_empty() {
            return;
        }
        let mut inner = self.inner.borrow_mut();
        inner.ensure_cache_index(&self.cache_dir);
        for (key, outcome) in done {
            inner.inflight.remove(&key);
            match outcome {
                DownloadOutcome::Artwork(path) => {
                    inner
                        .cache_files
                        .insert(OsString::from(cached_file_name(key)));
                    inner.resolved.insert(key, Some(path));
                }
                DownloadOutcome::Missing => {
                    inner
                        .cache_files
                        .insert(OsString::from(miss_file_name(key)));
                    inner.resolved.insert(key, None);
                }
                DownloadOutcome::Retryable => {
                    inner.resolved.insert(key, None);
                }
            }
        }
    }
}

fn cached_file_name((app_id, kind): Key) -> String {
    format!("{app_id}_{}", kind.file_name())
}

fn cached_path(cache_dir: &Path, key: Key) -> PathBuf {
    cache_dir.join(cached_file_name(key))
}

fn miss_file_name(key: Key) -> String {
    let name = cached_file_name(key);
    match name.rsplit_once('.') {
        Some((stem, _)) => format!("{stem}.none"),
        None => format!("{name}.none"),
    }
}

fn miss_marker(cache_dir: &Path, key: Key) -> PathBuf {
    cache_dir.join(miss_file_name(key))
}

/// Steam has used two layouts for the library cache: flat
/// `<appid>_<file>` names, and per-app folders that may nest the image one
/// level deeper under a content hash.
fn local_steam_art(
    steam_dir: Option<&Path>,
    flat_files: &HashSet<OsString>,
    app_dirs: &HashSet<u32>,
    app_id: u32,
    kind: ArtKind,
) -> Option<PathBuf> {
    let cache = steam_dir?.join("appcache").join("librarycache");
    let file = kind.file_name();
    let flat_name = format!("{app_id}_{file}");
    if flat_files.contains(OsStr::new(&flat_name)) {
        let flat = cache.join(&flat_name);
        if flat.is_file() {
            return Some(flat);
        }
    }
    if !app_dirs.contains(&app_id) {
        return None;
    }
    let folder = cache.join(app_id.to_string());
    let direct = folder.join(file);
    if direct.is_file() {
        return Some(direct);
    }
    std::fs::read_dir(&folder)
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| entry.path().join(file))
        .find(|candidate| candidate.is_file())
}

fn spawn_workers(cache_dir: PathBuf, finished: Finished, wake: Wake) -> Sender<Key> {
    let _ = std::fs::create_dir_all(&cache_dir);
    let (tx, rx) = mpsc::channel::<Key>();
    let rx = Arc::new(Mutex::new(rx));
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(20)))
        .http_status_as_error(false)
        .user_agent(format!("Vapourfly/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .into();
    for _ in 0..WORKERS {
        let rx: Arc<Mutex<Receiver<Key>>> = Arc::clone(&rx);
        let agent = agent.clone();
        let cache_dir = cache_dir.clone();
        let finished = Arc::clone(&finished);
        let wake = Arc::clone(&wake);
        std::thread::spawn(move || {
            loop {
                let next = rx.lock().expect("artwork queue").recv();
                let Ok(key) = next else { break };
                let outcome = download(&agent, &cache_dir, key);
                finished
                    .lock()
                    .expect("artwork results")
                    .push((key, outcome));
                wake();
            }
        });
    }
    tx
}

fn download(agent: &ureq::Agent, cache_dir: &Path, key: Key) -> DownloadOutcome {
    let _ = std::fs::create_dir_all(cache_dir);
    let target = cached_path(cache_dir, key);
    let Ok(mut response) = agent.get(&key.1.cdn_uri(key.0)).call() else {
        // Network failure: leave no marker so a later launch retries.
        return DownloadOutcome::Retryable;
    };
    if response.status() != 200 {
        return if std::fs::write(miss_marker(cache_dir, key), b"").is_ok() {
            DownloadOutcome::Missing
        } else {
            DownloadOutcome::Retryable
        };
    }
    let Ok(bytes) = response
        .body_mut()
        .with_config()
        .limit(MAX_IMAGE_BYTES)
        .read_to_vec()
    else {
        return DownloadOutcome::Retryable;
    };
    let partial = target.with_extension("part");
    if std::fs::write(&partial, bytes).is_err() {
        return DownloadOutcome::Retryable;
    }
    if std::fs::rename(&partial, &target).is_err() {
        return DownloadOutcome::Retryable;
    }
    DownloadOutcome::Artwork(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_art_supports_flat_and_nested_layouts() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("appcache/librarycache");
        std::fs::create_dir_all(cache.join("20/abc123")).unwrap();
        std::fs::write(cache.join("10_header.jpg"), b"x").unwrap();
        std::fs::write(cache.join("10_library_600x900.jpg"), b"x").unwrap();
        std::fs::write(cache.join("20/abc123/header.jpg"), b"x").unwrap();
        std::fs::write(cache.join("20/library_hero.jpg"), b"x").unwrap();

        let steam = Some(dir.path());
        let mut flat_files = HashSet::new();
        let mut app_dirs = HashSet::new();
        scan_steam_index(&cache, &mut flat_files, &mut app_dirs);
        assert_eq!(
            local_steam_art(steam, &flat_files, &app_dirs, 10, ArtKind::Header),
            Some(cache.join("10_header.jpg"))
        );
        assert_eq!(
            local_steam_art(steam, &flat_files, &app_dirs, 10, ArtKind::Portrait),
            Some(cache.join("10_library_600x900.jpg"))
        );
        assert_eq!(
            local_steam_art(steam, &flat_files, &app_dirs, 20, ArtKind::Header),
            Some(cache.join("20/abc123/header.jpg"))
        );
        assert_eq!(
            local_steam_art(steam, &flat_files, &app_dirs, 20, ArtKind::Hero),
            Some(cache.join("20/library_hero.jpg"))
        );
        assert_eq!(
            local_steam_art(steam, &flat_files, &app_dirs, 20, ArtKind::Logo),
            None
        );
        assert_eq!(
            local_steam_art(steam, &flat_files, &app_dirs, 30, ArtKind::Header),
            None
        );
    }

    #[test]
    fn store_resolves_indexed_steam_and_cache_files() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("appcache/librarycache");
        std::fs::create_dir_all(cache.join("20/abc123")).unwrap();
        std::fs::write(cache.join("10_header.jpg"), b"x").unwrap();
        std::fs::write(cache.join("20/abc123/header.jpg"), b"x").unwrap();
        let artwork_cache = dir.path().join("vf/artwork");
        std::fs::create_dir_all(&artwork_cache).unwrap();
        std::fs::write(artwork_cache.join("30_header.jpg"), b"x").unwrap();

        let store = ArtworkStore::new(dir.path().join("vf"), Arc::new(|| {}));
        store.configure(Some(dir.path().to_path_buf()), false);
        assert_eq!(store.header(10), Some(cache.join("10_header.jpg")));
        assert_eq!(store.header(20), Some(cache.join("20/abc123/header.jpg")));
        assert_eq!(store.header(30), Some(artwork_cache.join("30_header.jpg")));
        assert_eq!(store.logo(40), None);
        assert!(store.inner.borrow().queue.is_none());
    }

    #[test]
    fn cdn_uris_follow_steam_library_paths() {
        assert_eq!(
            ArtKind::Portrait.cdn_uri(730),
            "https://cdn.cloudflare.steamstatic.com/steam/apps/730/library_600x900.jpg"
        );
        assert_eq!(
            ArtKind::Logo.cdn_uri(730),
            "https://cdn.cloudflare.steamstatic.com/steam/apps/730/logo.png"
        );
    }

    #[test]
    fn miss_markers_are_per_kind() {
        let dir = Path::new("/cache");
        assert_eq!(
            miss_marker(dir, (7, ArtKind::Hero)),
            dir.join("7_library_hero.none")
        );
        assert_ne!(
            miss_marker(dir, (7, ArtKind::Hero)),
            miss_marker(dir, (7, ArtKind::Header))
        );
    }

    #[test]
    fn offline_store_never_queues_downloads() {
        let dir = tempfile::tempdir().unwrap();
        let store = ArtworkStore::new(dir.path().to_path_buf(), Arc::new(|| {}));
        store.configure(None, false);
        assert_eq!(store.header(42), None);
        assert_eq!(store.portrait(42), None);
        assert!(store.inner.borrow().queue.is_none());
        assert!(
            store.inner.borrow().inflight.is_empty(),
            "{:?}",
            store.inner.borrow().inflight
        );
    }

    #[test]
    #[ignore = "benchmark"]
    fn bench_artwork_store_and_playlist_avg_5000_games() {
        use std::hint::black_box;
        use std::time::Instant;

        fn bench_game(app_id: u32) -> vapourfly_core::models::Game {
            vapourfly_core::models::Game {
                app_id,
                name: format!("Bench Game {app_id}"),
                app_type: vapourfly_core::models::SteamAppType::Game,
                installed: false,
                install_dir: None,
                library_folder: None,
                playtime_minutes: None,
                playtime_2wks_minutes: None,
                playtime_disconnected_minutes: None,
                last_played_unix: None,
                steam_collections: Vec::new(),
                is_hidden: false,
                is_junk: false,
                hltb: Some(vapourfly_core::models::HltbData {
                    main_story_seconds: Some(3_600 + app_id % 600),
                    main_extra_seconds: None,
                    completionist_seconds: None,
                    source: vapourfly_core::models::HltbSource::ManualOverride,
                }),
                igdb: None,
                rawg: None,
                protondb: None,
                pcgw: None,
                steam_store: None,
            }
        }

        let temp = tempfile::tempdir().unwrap();
        let steam = temp.path().join("steam");
        let librarycache = steam.join("appcache/librarycache");
        std::fs::create_dir_all(&librarycache).unwrap();
        for app_id in 1..=5_000 {
            if app_id % 10 == 0 {
                std::fs::write(librarycache.join(format!("{app_id}_header.jpg")), b"x").unwrap();
                std::fs::write(
                    librarycache.join(format!("{app_id}_library_600x900.jpg")),
                    b"x",
                )
                .unwrap();
            }
            if app_id % 10 == 1 {
                let nested = librarycache.join(app_id.to_string()).join("abc123");
                std::fs::create_dir_all(&nested).unwrap();
                std::fs::write(nested.join("header.jpg"), b"x").unwrap();
            }
        }

        let store = ArtworkStore::new(temp.path().join("cache"), Arc::new(|| {}));
        store.configure(Some(steam), false);
        let artwork_start = Instant::now();
        let mut artwork_hits = 0usize;
        for app_id in 1..=5_000u32 {
            artwork_hits += usize::from(black_box(store.header(app_id)).is_some());
            artwork_hits += usize::from(black_box(store.portrait(app_id)).is_some());
            artwork_hits += usize::from(black_box(store.hero(app_id)).is_some());
            artwork_hits += usize::from(black_box(store.logo(app_id)).is_some());
        }
        let artwork_elapsed = artwork_start.elapsed();

        let games: Vec<_> = (1..=5_000u32).map(bench_game).collect();
        let app_ids: Vec<u32> = (1..=5_000u32).filter(|id| id % 2 == 0).rev().collect();
        let content = vapourfly_core::models::PlaylistContent::Manual { app_ids };
        let playlist_start = Instant::now();
        let mut avg_total = 0u64;
        for _ in 0..200 {
            avg_total += u64::from(
                black_box(crate::app::playlist_avg_hltb(
                    black_box(&content),
                    None,
                    black_box(&games),
                ))
                .unwrap_or(0),
            );
        }
        let playlist_elapsed = playlist_start.elapsed();

        println!("artwork_lookups=20000 hits={artwork_hits} elapsed={artwork_elapsed:?}");
        println!(
            "playlist_avg_iterations=200 games=5000 avg_total={avg_total} elapsed={playlist_elapsed:?}"
        );
        assert!(avg_total > 0);
    }
}
