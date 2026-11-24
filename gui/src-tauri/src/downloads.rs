//! Downloads, offline play and Premium-audio setup: the GUI's half of
//! `ytm_core::download` and `ytm_core::premium`, the same rules the TUI follows.

// tauri::command's macro expansion emits an unreachable!() on async fns, which the workspace lints deny by default.
#![allow(clippy::unreachable)]
#![allow(clippy::needless_pass_by_value)] // tauri::command requires State by value

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use serde::Serialize;
use tauri::{AppHandle, Emitter, State};
use ytm_core::download::{DownloadMsg, Downloader, Downloads, Reason};
use ytm_core::{Track, persistence, premium};

use crate::actions::Target;
use crate::state::{AppState, off_main};

/// Everything downloads need between commands. Each lock is a leaf: none is
/// held while taking the library or the player.
pub struct DownloadState {
    pub index: Mutex<Downloads>,
    pub downloader: Downloader,
    /// In flight: video id → percent.
    pub progress: Mutex<HashMap<String, f32>>,
    /// Finished and failed since nothing was last downloading, for one summary.
    batch: Mutex<(usize, usize, String)>,
    /// Downloads whose synced playlists dropped them, offered for deletion.
    pub orphans: Mutex<Vec<String>>,
    /// Started with no network: only downloads play, and nothing is fetched.
    pub offline: AtomicBool,
}

impl DownloadState {
    #[must_use]
    pub fn new(downloader: Downloader) -> Self {
        Self {
            index: Mutex::new(Downloads::load()),
            downloader,
            progress: Mutex::new(HashMap::new()),
            batch: Mutex::new((0, 0, String::new())),
            orphans: Mutex::new(Vec::new()),
            offline: AtomicBool::new(false),
        }
    }

    pub fn is_offline(&self) -> bool {
        self.offline.load(Ordering::Relaxed)
    }
}

/// The downloader, and the channel its progress and results arrive on — for
/// [`spawn_listener`] once the state exists.
#[must_use]
pub fn downloader(
    rt: &tokio::runtime::Handle,
    config: &ytm_core::Config,
) -> (Downloader, std::sync::mpsc::Receiver<DownloadMsg>) {
    let (tx, rx) = std::sync::mpsc::channel();
    let downloader = Downloader::new(
        rt.clone(),
        &config.download,
        std::sync::Arc::new(ytm_core::LyricsService::new()),
        tx,
    );
    (downloader, rx)
}

/// What the page needs to mark rows and playlists.
#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct DownloadsView {
    downloaded: Vec<String>,
    progress: HashMap<String, f32>,
    synced: Vec<String>,
    orphans: usize,
    play_downloads: bool,
    offline: bool,
}

fn view(state: &AppState) -> DownloadsView {
    let d = &state.downloads;
    let (downloaded, synced) = d.index.lock().ok().map_or_default(|i| {
        (
            i.items.keys().cloned().collect(),
            i.synced.iter().cloned().collect(),
        )
    });
    DownloadsView {
        downloaded,
        synced,
        progress: d.progress.lock().ok().map_or_default(|p| p.clone()),
        orphans: d.orphans.lock().ok().map_or(0, |o| o.len()),
        play_downloads: state.player.lock().is_ok_and(|p| p.play_downloads()),
        offline: d.is_offline(),
    }
}

/// Tells the page the downloads moved on, with the whole picture.
pub fn changed(app: &AppHandle, state: &AppState) {
    let _ = app.emit("downloads-changed", view(state));
}

fn save(index: &Downloads) {
    if let Err(e) = index.save() {
        log::warn!("failed to save downloads: {e}");
    }
}

fn refuse_offline(state: &AppState) -> Result<(), String> {
    if state.downloads.is_offline() {
        Err("Offline — downloading needs a connection".to_string())
    } else {
        Ok(())
    }
}

/// Starts every one of `tracks` not already downloaded or on the way; the
/// rest just gain `reason`. Answers how many it started.
fn start(state: &AppState, tracks: Vec<Track>, reason: &Reason) -> usize {
    let d = &state.downloads;
    let overrides = state.lyrics_overrides.lock().ok().map_or_default(|o| o.clone());
    let (Ok(mut index), Ok(mut progress)) = (d.index.lock(), d.progress.lock()) else {
        return 0;
    };
    let mut started = 0usize;
    let mut claimed = false;
    for track in tracks {
        let Some(id) = track.video_id.clone().filter(|id| !id.is_empty()) else { continue };
        if index.claim(&id, reason) {
            claimed = true;
            continue;
        }
        if progress.contains_key(&id) {
            continue;
        }
        d.downloader.start(track, reason.clone(), overrides.get(&id));
        progress.insert(id, 0.0);
        started = started.saturating_add(1);
    }
    if claimed {
        save(&index);
    }
    started
}

/// Brings a synced playlist's downloads in line with its tracks as just
/// fetched. Called from the song-batch loop, so a synced playlist syncs every
/// time it is fetched.
pub fn sync_playlist(app: &AppHandle, state: &AppState, pl: usize) {
    if state.downloads.is_offline() {
        return;
    }
    let (id, songs) = {
        let Ok(lib) = state.library.lock() else { return };
        if !lib.is_loaded(pl) || lib.has_failed(pl) {
            return;
        }
        let Some(p) = lib.playlist(pl) else { return };
        (p.playlist_id.clone(), lib.songs(pl).to_vec())
    };
    let plan = {
        let Ok(mut index) = state.downloads.index.lock() else { return };
        if !index.is_synced(&id) {
            return;
        }
        let plan = index.sync(&id, &songs);
        save(&index);
        plan
    };
    if let Ok(mut orphans) = state.downloads.orphans.lock() {
        for o in plan.orphans {
            if !orphans.contains(&o) {
                orphans.push(o);
            }
        }
    }
    start(state, plan.wanted, &Reason::Playlist(id));
    changed(app, state);
}

/// Drains the downloader's messages for as long as the app runs.
pub fn spawn_listener(app: AppHandle, state: AppState, rx: std::sync::mpsc::Receiver<DownloadMsg>) {
    std::thread::spawn(move || {
        while let Ok(msg) = rx.recv() {
            handle(&app, &state, msg);
        }
    });
}

fn handle(app: &AppHandle, state: &AppState, msg: DownloadMsg) {
    let d = &state.downloads;
    let (finished, title) = match msg {
        DownloadMsg::Progress { video_id, percent } => {
            if let Ok(mut p) = d.progress.lock()
                && let Some(entry) = p.get_mut(&video_id)
            {
                *entry = percent;
            }
            changed(app, state);
            return;
        }
        DownloadMsg::Done {
            video_id,
            download,
            lyrics,
            reason,
        } => {
            if let Ok(mut player) = state.player.lock() {
                player.set_download(&video_id, Some(download.path.clone()));
            }
            if let Some(lyrics) = lyrics
                && let Ok(mut overrides) = state.lyrics_overrides.lock()
            {
                overrides.keep(&video_id, lyrics);
                if let Err(e) = persistence::save_lyrics_overrides(&overrides) {
                    log::warn!("failed to save lyrics: {e}");
                }
            }
            let title = download.track.title.clone().unwrap_or_default();
            if let Ok(mut index) = d.index.lock() {
                index.insert(video_id.clone(), *download, &reason);
                save(&index);
            }
            if let Ok(mut p) = d.progress.lock() {
                p.remove(&video_id);
            }
            (true, title)
        }
        DownloadMsg::Failed { video_id, title, error } => {
            log::warn!("download: {title} failed: {error}");
            if let Ok(mut p) = d.progress.lock() {
                p.remove(&video_id);
            }
            (false, title)
        }
    };
    let idle = d.progress.lock().is_ok_and(|p| p.is_empty());
    let summary = d.batch.lock().ok().and_then(|mut b| {
        if finished {
            b.0 = b.0.saturating_add(1);
        } else {
            b.1 = b.1.saturating_add(1);
        }
        b.2 = title;
        idle.then(|| std::mem::take(&mut *b))
    });
    changed(app, state);
    if let Some((done, failed, last)) = summary {
        let text = match (done, failed) {
            (1, 0) => format!("Downloaded {last}"),
            (0, 1) => format!("Couldn't download {last}"),
            (d, 0) => format!("Downloaded {d} songs"),
            (d, f) => format!("Downloaded {d} songs; {f} failed"),
        };
        let _ = app.emit("downloads-finished", (text, failed > 0));
    }
}

/// The track a menu's target names.
fn track_of(state: &AppState, target: Target) -> Result<Track, String> {
    match target {
        Target::Track { track } => Ok(track),
        Target::Library { playlist, song } => state
            .library
            .lock()
            .map_err(|e| e.to_string())?
            .track(playlist, song)
            .cloned()
            .ok_or_else(|| "that track is no longer in the playlist".to_string()),
        Target::History { index } => state
            .history
            .lock()
            .map_err(|e| e.to_string())?
            .tracks()
            .get(index)
            .map(|e| e.track.clone())
            .ok_or_else(|| "no such history entry".to_string()),
    }
}

// ── commands ─────────────────────────────────────────────────────────────────

#[tauri::command]
pub fn downloads_state(state: State<'_, AppState>) -> DownloadsView {
    view(&state)
}

#[tauri::command]
pub fn download_target(app: AppHandle, state: State<'_, AppState>, target: Target) -> Result<usize, String> {
    refuse_offline(&state)?;
    let track = track_of(&state, target)?;
    let n = start(&state, vec![track], &Reason::Manual);
    changed(&app, &state);
    Ok(n)
}

/// A whole list at once — an album.
#[tauri::command]
pub fn download_tracks(app: AppHandle, state: State<'_, AppState>, tracks: Vec<Track>) -> Result<usize, String> {
    refuse_offline(&state)?;
    let n = start(&state, tracks, &Reason::Manual);
    changed(&app, &state);
    Ok(n)
}

/// A playlist, once: later changes to it are not followed.
#[tauri::command]
pub fn download_playlist(app: AppHandle, state: State<'_, AppState>, index: usize) -> Result<usize, String> {
    refuse_offline(&state)?;
    let songs = state.library.lock().map_err(|e| e.to_string())?.songs(index).to_vec();
    let n = start(&state, songs, &Reason::Manual);
    changed(&app, &state);
    Ok(n)
}

/// Keeps a playlist synced — everything in it downloaded now and as it
/// changes — or stops. Stopping keeps what is already downloaded.
#[tauri::command]
pub fn set_playlist_synced(app: AppHandle, state: State<'_, AppState>, index: usize, on: bool) -> Result<(), String> {
    refuse_offline(&state)?;
    let id = state
        .library
        .lock()
        .map_err(|e| e.to_string())?
        .playlist(index)
        .map(|p| p.playlist_id.clone())
        .ok_or("no such playlist")?;
    {
        let mut index = state.downloads.index.lock().map_err(|e| e.to_string())?;
        index.set_synced(&id, on);
        save(&index);
    }
    if on {
        sync_playlist(&app, &state, index);
    }
    changed(&app, &state);
    Ok(())
}

fn delete(app: &AppHandle, state: &AppState, ids: &[String]) {
    {
        let Ok(mut index) = state.downloads.index.lock() else { return };
        for id in ids {
            index.remove(id);
        }
        save(&index);
    }
    if let Ok(mut player) = state.player.lock() {
        for id in ids {
            player.set_download(id, None);
        }
    }
    if let Ok(mut overrides) = state.lyrics_overrides.lock() {
        for id in ids {
            overrides.forget(id);
        }
        if let Err(e) = persistence::save_lyrics_overrides(&overrides) {
            log::warn!("failed to save lyrics: {e}");
        }
    }
    if let Ok(mut orphans) = state.downloads.orphans.lock() {
        orphans.retain(|o| !ids.contains(o));
    }
    changed(app, state);
}

#[tauri::command]
pub fn delete_download(app: AppHandle, state: State<'_, AppState>, video_id: String) {
    delete(&app, &state, &[video_id]);
}

/// A playlist's downloads, and its sync with them.
#[tauri::command]
pub fn delete_playlist_downloads(app: AppHandle, state: State<'_, AppState>, index: usize) -> Result<usize, String> {
    let (id, songs) = {
        let lib = state.library.lock().map_err(|e| e.to_string())?;
        let id = lib.playlist(index).map(|p| p.playlist_id.clone()).ok_or("no such playlist")?;
        (id, lib.songs(index).to_vec())
    };
    let ids: Vec<String> = {
        let mut index = state.downloads.index.lock().map_err(|e| e.to_string())?;
        index.set_synced(&id, false);
        songs
            .iter()
            .filter_map(|t| t.video_id.clone())
            .filter(|v| index.contains(v))
            .collect()
    };
    delete(&app, &state, &ids);
    Ok(ids.len())
}

/// The downloads synced playlists have since dropped.
#[tauri::command]
pub fn delete_orphans(app: AppHandle, state: State<'_, AppState>) -> Result<usize, String> {
    let ids = std::mem::take(&mut *state.downloads.orphans.lock().map_err(|e| e.to_string())?);
    delete(&app, &state, &ids);
    Ok(ids.len())
}

/// Online, play downloaded songs from disk (`true`) or stream them anyway.
#[tauri::command]
pub fn set_play_downloads(app: AppHandle, state: State<'_, AppState>, on: bool) -> Result<(), String> {
    state.player.lock().map_err(|e| e.to_string())?.set_play_downloads(on);
    let mut settings = persistence::load_settings();
    settings.play_downloads = on;
    persistence::save_settings(&settings).map_err(|e| e.to_string())?;
    changed(&app, &state);
    Ok(())
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PremiumView {
    ready: bool,
    /// Installing the provider is all that's missing.
    can_install: bool,
    missing: Vec<String>,
}

#[tauri::command]
pub async fn premium_status(state: State<'_, AppState>) -> Result<PremiumView, String> {
    off_main(&state, |_| {
        let s = premium::Status::check();
        Ok(PremiumView {
            ready: s.ready(),
            can_install: s.yt_dlp_new_enough() && s.runtime.is_some() && !s.installed,
            missing: s.missing(),
        })
    })
    .await
}

/// Installs the token provider. Only ever called from the page's explicit
/// "Set up" button: it fetches the plugin and runs npm or deno install.
#[tauri::command]
pub async fn premium_install(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    refuse_offline(&state)?;
    off_main(&state, move |_| {
        premium::install(|step| {
            let _ = app.emit("premium-step", step.to_string());
        })
    })
    .await
}
