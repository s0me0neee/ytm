//! Downloads, offline play and the Premium-audio setup: the TUI's half of
//! `ytm_core::download` and `ytm_core::premium`.

use std::time::Instant;

use ytm_core::download::{DOWNLOADS_PLAYLIST_ID, DownloadMsg, Reason};
use ytm_core::lyrics::StoredLyrics;
use ytm_core::premium;
use ytm_core::{Source, Track, persistence};

use super::{App, NOTIFICATION_TTL, Panel};

/// What the background Premium check or install reports back.
pub(super) enum PremiumMsg {
    Checked(premium::Status),
    Step(String),
    Installed(Result<(), String>),
}

/// The `X` confirmation's subject: one song's download, or a group.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum DeleteTarget {
    Song(String),
    /// Downloads every synced playlist holding them has since dropped.
    Orphans,
    /// A playlist's downloads, and its sync.
    Playlist(usize),
}

impl App {
    /// A network action, offline: says why nothing happens, and answers `true`.
    pub(super) fn offline_refuses(&mut self, what: &str) -> bool {
        if self.offline {
            self.notify(format!("Offline — {what} needs a connection"));
        }
        self.offline
    }

    /// The duration column's marker for a row: download progress, or `↓` once it's on disk.
    pub(super) fn download_mark(&self, video_id: Option<&str>) -> Option<String> {
        let id = video_id?;
        if let Some((_, pct)) = self.downloading.get(id) {
            return Some(format!("{:>3.0}%", pct.clamp(0.0, 100.0)));
        }
        self.downloads.contains(id).then(|| "↓".to_string())
    }

    /// [`Self::download_mark`] for every track in a result list, worked out
    /// before the list is borrowed to be drawn.
    pub(super) fn item_marks(
        &self,
        items: &super::Items,
    ) -> std::collections::HashMap<String, String> {
        items
            .items
            .iter()
            .filter_map(|i| i.track()?.video_id.as_deref())
            .filter_map(|id| Some((id.to_string(), self.download_mark(Some(id))?)))
            .collect()
    }

    // ── asking for downloads ─────────────────────────────────────────────────

    /// Starts every one of `tracks` not already downloaded or on the way; the
    /// rest just gain `reason` as a reason to be kept.
    pub(super) fn download_tracks(&mut self, tracks: Vec<Track>, reason: &Reason) -> usize {
        let mut started = 0usize;
        let mut claimed = false;
        for track in tracks {
            let Some(id) = track.video_id.clone().filter(|id| !id.is_empty()) else {
                continue;
            };
            if self.downloads.claim(&id, reason) {
                claimed = true;
                continue;
            }
            if self.downloading.contains_key(&id) {
                continue;
            }
            let title = track.title.clone().unwrap_or_default();
            self.downloader
                .start(track, reason.clone(), self.lyrics_overrides.get(&id));
            self.downloading.insert(id, (title, 0.0));
            started = started.saturating_add(1);
        }
        if claimed {
            self.save_downloads();
        }
        started
    }

    /// `w`: the selected song; on the playlists panel, the whole playlist, once.
    pub(super) fn download_selected(&mut self) {
        if self.offline_refuses("downloading") {
            return;
        }
        if self.active_panel == Panel::Playlists
            && !self.lyrics_mode
            && self.focused_items().is_none()
        {
            let Some(pl) = self.list_state.selected() else {
                return;
            };
            let songs = self.library.songs(pl).to_vec();
            let name = self
                .library
                .playlist(pl)
                .map_or_default(|p| p.title.clone());
            let n = self.download_tracks(songs, &Reason::Manual);
            self.notify(match n {
                0 => format!("{name}: everything is already downloaded"),
                n => format!("Downloading {n} songs from {name}"),
            });
            return;
        }
        let Some(track) = self.selected_track() else {
            self.notify("No song selected");
            return;
        };
        let title = track.title.clone().unwrap_or_default();
        let n = self.download_tracks(vec![track], &Reason::Manual);
        self.notify(if n == 0 {
            format!("{title} is already downloaded")
        } else {
            format!("Downloading {title}")
        });
    }

    /// `W`: keep the highlighted playlist synced, or stop; in a result list,
    /// download the whole run the row is in — an album, a page's top songs.
    pub(super) fn download_list(&mut self) {
        if self.offline_refuses("downloading") {
            return;
        }
        if let Some(items) = self.focused_items() {
            let Some((tracks, _)) = items.section_tracks() else {
                self.notify("Open it with ↵ to download its songs");
                return;
            };
            let n = self.download_tracks(tracks, &Reason::Manual);
            self.notify(match n {
                0 => "Everything here is already downloaded".to_string(),
                n => format!("Downloading {n} songs"),
            });
            return;
        }
        let Some(pl) = self.list_state.selected() else {
            return;
        };
        let Some(playlist) = self.library.playlist(pl).cloned() else {
            return;
        };
        if self.library.is_search_playlist(pl) || playlist.playlist_id == DOWNLOADS_PLAYLIST_ID {
            self.notify("Only your own playlists can be kept synced");
            return;
        }
        if self.downloads.is_synced(&playlist.playlist_id) {
            self.downloads.set_synced(&playlist.playlist_id, false);
            self.save_downloads();
            self.notify(format!(
                "{} is no longer kept synced — its downloads stay",
                playlist.title
            ));
            return;
        }
        self.downloads.set_synced(&playlist.playlist_id, true);
        self.save_downloads();
        let n = self.sync_playlist(pl);
        self.notify(format!(
            "Keeping {} synced{}",
            playlist.title,
            if n == 0 {
                String::new()
            } else {
                format!(" — downloading {n} songs")
            }
        ));
    }

    /// Brings a synced playlist's downloads in line with its tracks as now
    /// loaded: fetches what is new, and notes what it no longer holds.
    /// Answers how many downloads it started.
    pub(super) fn sync_playlist(&mut self, pl: usize) -> usize {
        if self.offline || !self.library.is_loaded(pl) || self.library.has_failed(pl) {
            return 0;
        }
        let Some(id) = self.library.playlist(pl).map(|p| p.playlist_id.clone()) else {
            return 0;
        };
        if !self.downloads.is_synced(&id) {
            return 0;
        }
        let plan = self.downloads.sync(&id, self.library.songs(pl));
        let fresh: Vec<String> = plan
            .orphans
            .into_iter()
            .filter(|o| !self.orphans.contains(o))
            .collect();
        if !fresh.is_empty() {
            self.notify(format!(
                "{} downloads left their synced playlist — X on the playlists panel deletes them",
                fresh.len()
            ));
            self.orphans.extend(fresh);
        }
        self.save_downloads();
        self.download_tracks(plan.wanted, &Reason::Playlist(id))
    }

    // ── deleting ─────────────────────────────────────────────────────────────

    /// `X`, pressed twice: the selected song's download; on the playlists
    /// panel, the downloads synced playlists dropped, or else the highlighted
    /// playlist's downloads and its sync.
    pub(super) fn delete_download(&mut self) {
        let target = if self.active_panel == Panel::Playlists
            && !self.lyrics_mode
            && self.focused_items().is_none()
        {
            if self.orphans.is_empty() {
                let Some(pl) = self.list_state.selected() else {
                    return;
                };
                DeleteTarget::Playlist(pl)
            } else {
                DeleteTarget::Orphans
            }
        } else {
            let Some(id) = self.selected_track().and_then(|t| t.video_id) else {
                self.notify("No song selected");
                return;
            };
            if !self.downloads.contains(&id) {
                self.notify("That song isn't downloaded");
                return;
            }
            DeleteTarget::Song(id)
        };
        let confirmed = self
            .pending_delete
            .take()
            .is_some_and(|(t, when)| t == target && when.elapsed() < NOTIFICATION_TTL);
        if !confirmed {
            let what = match &target {
                DeleteTarget::Song(id) => self
                    .downloads
                    .items
                    .get(id)
                    .and_then(|d| d.track.title.clone())
                    .unwrap_or_else(|| "this song".to_string()),
                DeleteTarget::Orphans => format!(
                    "{} downloads no playlist holds any more",
                    self.orphans.len()
                ),
                DeleteTarget::Playlist(pl) => format!(
                    "the downloads of {}",
                    self.library
                        .playlist(*pl)
                        .map_or("this playlist", |p| p.title.as_str())
                ),
            };
            self.pending_delete = Some((target, Instant::now()));
            self.notify(format!("Press X again to delete {what}"));
            return;
        }
        let ids: Vec<String> = match &target {
            DeleteTarget::Song(id) => vec![id.clone()],
            DeleteTarget::Orphans => std::mem::take(&mut self.orphans),
            DeleteTarget::Playlist(pl) => {
                if let Some(id) = self.library.playlist(*pl).map(|p| p.playlist_id.clone()) {
                    self.downloads.set_synced(&id, false);
                }
                self.library
                    .songs(*pl)
                    .iter()
                    .filter_map(|t| t.video_id.clone())
                    .filter(|id| self.downloads.contains(id))
                    .collect()
            }
        };
        for id in &ids {
            self.downloads.remove(id);
            self.player.set_download(id, None);
            self.lyrics_overrides.forget(id);
            self.orphans.retain(|o| o != id);
        }
        self.lyrics_dirty = true;
        self.save_downloads();
        self.notify(match ids.len() {
            1 => "Download deleted".to_string(),
            n => format!("{n} downloads deleted"),
        });
    }

    // ── progress ─────────────────────────────────────────────────────────────

    pub(super) fn drain_downloads(&mut self) {
        let mut landed = false;
        while let Ok(msg) = self.download_rx.try_recv() {
            match msg {
                DownloadMsg::Progress { video_id, percent } => {
                    if let Some(entry) = self.downloading.get_mut(&video_id) {
                        entry.1 = percent;
                    }
                }
                DownloadMsg::Done {
                    video_id,
                    download,
                    lyrics,
                    reason,
                } => {
                    self.downloading.remove(&video_id);
                    self.player
                        .set_download(&video_id, Some(download.path.clone()));
                    if let Some(lyrics) = lyrics {
                        self.lyrics_overrides.keep(&video_id, lyrics);
                        self.lyrics_dirty = true;
                    }
                    let title = download.track.title.clone().unwrap_or_default();
                    self.downloads.insert(video_id, *download, &reason);
                    self.download_batch.0 = self.download_batch.0.saturating_add(1);
                    landed = true;
                    if self.downloading.is_empty() {
                        self.finish_batch(&title);
                    }
                }
                DownloadMsg::Failed {
                    video_id,
                    title,
                    error,
                } => {
                    self.downloading.remove(&video_id);
                    self.download_batch.1 = self.download_batch.1.saturating_add(1);
                    if self.downloading.is_empty() {
                        self.finish_batch(&title);
                    } else {
                        self.notify(format!("Couldn't download {title}: {error}"));
                    }
                }
            }
        }
        if landed {
            self.save_downloads();
            // Written as each lands rather than at exit, so a crash keeps the lyrics too.
            if let Err(e) = persistence::save_lyrics_overrides(&self.lyrics_overrides) {
                log::warn!("failed to save lyrics: {e}");
            }
        }
    }

    /// The last of a run of downloads has ended: one line for the lot.
    fn finish_batch(&mut self, last: &str) {
        let (done, failed) = std::mem::take(&mut self.download_batch);
        self.notify(match (done, failed) {
            (1, 0) => format!("Downloaded {last}"),
            (0, 1) => format!("Couldn't download {last} — see app.log"),
            (d, 0) => format!("Downloaded {d} songs"),
            (d, f) => format!("Downloaded {d} songs; {f} failed — see app.log"),
        });
    }

    /// A downloaded song's lyrics just shown online are what it shows offline too.
    pub(super) fn keep_lyrics_if_downloaded(
        &mut self,
        video_id: &str,
        lyrics: &ytm_core::TrackLyrics,
    ) {
        if self.offline || !self.downloads.contains(video_id) {
            return;
        }
        self.lyrics_overrides
            .keep(video_id, StoredLyrics::from(lyrics));
        self.lyrics_dirty = true;
    }

    // ── playing from disk ────────────────────────────────────────────────────

    /// `O`: play downloaded songs from disk, or stream them anyway.
    pub(super) fn toggle_play_downloads(&mut self) {
        if self.offline {
            self.notify("Offline — downloads are all there is to play");
            return;
        }
        let on = !self.player.play_downloads();
        self.player.set_play_downloads(on);
        let mut settings = persistence::load_settings();
        settings.play_downloads = on;
        if let Err(e) = persistence::save_settings(&settings) {
            log::warn!("failed to save settings: {e}");
        }
        self.notify(if on {
            "Downloaded songs play from disk"
        } else {
            "Streaming everything — downloads only if the stream fails"
        });
    }

    /// Whether the song playing is coming off the disk, for the player bar.
    pub(super) fn playing_from_disk(&self) -> bool {
        self.current_video_id()
            .is_some_and(|id| matches!(self.player.source_of(&id), Source::File(_)))
    }

    pub(super) fn save_downloads(&self) {
        if let Err(e) = self.downloads.save() {
            log::warn!("failed to save downloads: {e}");
        }
    }

    /// The library as it stands, for an offline start. Not written offline,
    /// when what is loaded is only the downloaded part of it.
    pub(super) fn save_library_snapshot(&self) {
        if self.offline {
            return;
        }
        let snapshot = persistence::library_snapshot(&self.library, persistence::load_library());
        if let Err(e) = persistence::save_library(&snapshot) {
            log::warn!("failed to save the library for offline: {e}");
        }
    }

    // ── Premium audio ────────────────────────────────────────────────────────

    /// `S`: says what Premium audio still needs. When the provider is all
    /// that's missing, a second press within the toast's lifetime installs it
    /// — the one consent this asks for, since it runs npm or deno install.
    pub(super) fn premium_key(&mut self) {
        if self.premium_rx.is_some() {
            self.notify("Premium audio: still working…");
            return;
        }
        let confirmed = self
            .premium_confirm
            .take()
            .is_some_and(|when| when.elapsed() < NOTIFICATION_TTL);
        let (tx, rx) = std::sync::mpsc::channel();
        self.premium_rx = Some(rx);
        if confirmed {
            if self.offline_refuses("installing") {
                self.premium_rx = None;
                return;
            }
            self.notify("Premium audio: installing…");
            std::thread::spawn(move || {
                let step = tx.clone();
                let result = premium::install(|s| {
                    let _ = step.send(PremiumMsg::Step(s.to_string()));
                });
                let _ = tx.send(PremiumMsg::Installed(result));
            });
        } else {
            self.notify("Premium audio: checking…");
            std::thread::spawn(move || {
                let _ = tx.send(PremiumMsg::Checked(premium::Status::check()));
            });
        }
    }

    pub(super) fn drain_premium(&mut self) {
        let Some(rx) = self.premium_rx.as_ref() else {
            return;
        };
        let mut done = false;
        let mut notices = Vec::new();
        while let Ok(msg) = rx.try_recv() {
            match msg {
                PremiumMsg::Step(s) => notices.push(format!("Premium audio: {s}")),
                PremiumMsg::Checked(status) => {
                    done = true;
                    let missing = status.missing();
                    if status.ready() {
                        notices.push(
                            "Premium audio is ready — downloads get 256 kbps AAC".to_string(),
                        );
                    } else if status.yt_dlp_new_enough()
                        && status.runtime.is_some()
                        && !status.installed
                    {
                        self.premium_confirm = Some(Instant::now());
                        notices.push(
                            "Premium audio: press S again to install the token provider (bgutil 2.0.2, via npm or deno)"
                                .to_string(),
                        );
                    } else {
                        notices.push(format!("Premium audio needs: {}", missing.join("; ")));
                    }
                }
                PremiumMsg::Installed(result) => {
                    done = true;
                    notices.push(match result {
                        Ok(()) => {
                            "Premium audio is set up — downloads get 256 kbps AAC".to_string()
                        }
                        Err(e) => {
                            log::warn!("premium: install failed: {e}");
                            format!("Premium audio couldn't be set up: {e}")
                        }
                    });
                }
            }
        }
        if let Some(last) = notices.pop() {
            self.notify(last);
        }
        if done {
            self.premium_rx = None;
        }
    }

    // ── offline lyrics ───────────────────────────────────────────────────────

    /// Offline, a song's lyrics are whatever `lyrics.json` kept for it.
    /// Answers `true` when that settled the question.
    pub(super) fn offline_lyrics(&mut self, video_id: &str) -> bool {
        if !self.offline {
            return false;
        }
        let entry = match self.lyrics_overrides.stored(video_id) {
            Some(found) => super::LyricsEntry::Ready(Box::new(found)),
            None => super::LyricsEntry::Missing,
        };
        self.remember_lyrics(video_id.to_string(), entry);
        true
    }
}
