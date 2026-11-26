//! Downloads for offline play: yt-dlp writes the file, this keeps the index.
//!
//! Each download is the audio YouTube serves, never re-encoded — the Premium
//! 256 kbps AAC (format 141) where the session can get it, the ~130 kbps Opus
//! (251) otherwise — tagged and given a square cover by ffmpeg where it is
//! installed, with its lyrics beside it as an `.lrc` for other players. The
//! lyrics also go back to the frontend in [`DownloadMsg::Done`], to keep in
//! `lyrics.json` so they show with no network.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, OnceLock};

use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::library::{Library, Playlist, Track};
use crate::lyrics::{LyricsQuery, LyricsService, StoredLyrics};
use crate::session::{app_config_dir, browser_json_path, downloads_path, write_private};

/// yt-dlp runs at once. Two keeps a playlist moving without looking like a scraper.
const PARALLEL: usize = 2;

/// The synthetic playlist an offline start lists every download in.
pub const DOWNLOADS_PLAYLIST_ID: &str = "__downloads__";

/// One downloaded song. Its lyrics live in `lyrics.json` with every other
/// lyrics record, keyed the same way as `translations.json` — see
/// [`crate::persistence::LyricsOverrides::keep`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Download {
    pub track: Track,
    pub path: PathBuf,
    /// What yt-dlp chose — `141 mp4a.40.2 256k` — so the quality is on record.
    pub format: String,
    /// Asked for by itself, so no playlist leaving it makes it an orphan.
    #[serde(default)]
    pub manual: bool,
    /// The synced playlists holding it, by id.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub playlists: BTreeSet<String>,
    /// Its integrated loudness in LUFS, measured when it was downloaded, so
    /// normalising works offline. `None` for one made before this existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loudness: Option<f64>,
}

/// What the player needs to know of a download.
#[derive(Debug, Clone, PartialEq)]
pub struct Local {
    pub path: PathBuf,
    pub loudness: Option<f64>,
}

impl Download {
    #[must_use]
    pub fn local(&self) -> Local {
        Local {
            path: self.path.clone(),
            loudness: self.loudness,
        }
    }
}

/// Why a song is being downloaded, which decides when it stops being wanted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reason {
    Manual,
    Playlist(String),
}

/// What a synced playlist's current tracks ask for.
#[derive(Debug, Default)]
pub struct SyncPlan {
    /// In the playlist and not downloaded yet.
    pub wanted: Vec<Track>,
    /// Downloaded only for playlists that no longer hold them: offered for deletion.
    pub orphans: Vec<String>,
}

/// `downloads.json`: every download, and which playlists are kept synced.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Downloads {
    #[serde(default)]
    pub items: BTreeMap<String, Download>,
    #[serde(default)]
    pub synced: BTreeSet<String>,
}

impl Downloads {
    #[must_use]
    pub fn load() -> Self {
        std::fs::read_to_string(downloads_path())
            .ok()
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> Result<()> {
        write_private(&downloads_path(), &serde_json::to_string_pretty(self)?)
    }

    /// Whether `video_id` is downloaded, by the index alone — cheap enough to
    /// ask for every row of every frame.
    #[must_use]
    pub fn contains(&self, video_id: &str) -> bool {
        self.items.contains_key(video_id)
    }

    /// The file for `video_id`, if the index has one and it is still on disk.
    #[must_use]
    pub fn file(&self, video_id: &str) -> Option<&Path> {
        let path = self.items.get(video_id)?.path.as_path();
        path.is_file().then_some(path)
    }

    /// Every download whose file is still there, for the player to look up.
    #[must_use]
    pub fn files(&self) -> HashMap<String, Local> {
        self.items
            .iter()
            .filter(|(_, d)| d.path.is_file())
            .map(|(id, d)| (id.clone(), d.local()))
            .collect()
    }

    /// Files a finished download, keeping what an earlier one of the same song
    /// already said about why it is wanted.
    pub fn insert(&mut self, video_id: String, mut download: Download, reason: &Reason) {
        if let Some(old) = self.items.remove(&video_id) {
            download.manual |= old.manual;
            download.playlists.extend(old.playlists);
        }
        match reason {
            Reason::Manual => download.manual = true,
            Reason::Playlist(id) => {
                download.playlists.insert(id.clone());
            }
        }
        self.items.insert(video_id, download);
    }

    /// Records another reason to keep a song already downloaded. `false` when
    /// it isn't downloaded, and so has to be fetched.
    pub fn claim(&mut self, video_id: &str, reason: &Reason) -> bool {
        let Some(d) = self.items.get_mut(video_id) else {
            return false;
        };
        match reason {
            Reason::Manual => d.manual = true,
            Reason::Playlist(id) => {
                d.playlists.insert(id.clone());
            }
        }
        true
    }

    /// Drops a download and deletes its files, and the folders they leave empty.
    pub fn remove(&mut self, video_id: &str) -> Option<Download> {
        let gone = self.items.remove(video_id)?;
        for path in std::iter::once(gone.path.clone()).chain(lyrics_path(&gone.path)) {
            if let Err(e) = std::fs::remove_file(&path)
                && e.kind() != std::io::ErrorKind::NotFound
            {
                log::warn!("download: couldn't delete {}: {e}", path.display());
            }
        }
        Some(gone)
    }

    /// A downloaded song's lyrics, from its `.lrc` in `lyrics/` — what the
    /// app shows offline. `None` when it has none, or isn't downloaded.
    #[must_use]
    pub fn lyrics(&self, video_id: &str) -> Option<crate::lyrics::TrackLyrics> {
        let path = lyrics_path(&self.items.get(video_id)?.path)?;
        let text = std::fs::read_to_string(path).ok()?;
        StoredLyrics::from_lrc(&text).map(|l| l.to_track_lyrics())
    }

    /// Rewrites a downloaded song's `.lrc` with the lyrics just shown for it,
    /// so offline shows what was last seen online — a `c` choice included.
    /// Does nothing for a song that isn't downloaded.
    pub fn write_lyrics(&self, video_id: &str, lyrics: &crate::lyrics::TrackLyrics) {
        let Some(download) = self.items.get(video_id) else {
            return;
        };
        if let Err(e) = write_lrc(&download.path, &StoredLyrics::from(lyrics)) {
            log::warn!("download: couldn't write the lyrics for {video_id}: {e}");
        }
    }

    pub fn set_synced(&mut self, playlist_id: &str, on: bool) {
        if on {
            self.synced.insert(playlist_id.to_string());
        } else {
            self.synced.remove(playlist_id);
            // Its songs stay; they are just no longer held by it.
            for d in self.items.values_mut() {
                d.playlists.remove(playlist_id);
            }
        }
    }

    #[must_use]
    pub fn is_synced(&self, playlist_id: &str) -> bool {
        self.synced.contains(playlist_id)
    }

    /// Brings the index up to date with a synced playlist's tracks as just
    /// fetched, and says what to download and what has been left behind.
    pub fn sync(&mut self, playlist_id: &str, songs: &[Track]) -> SyncPlan {
        let ids: HashSet<&str> = songs.iter().filter_map(|t| t.video_id.as_deref()).collect();
        let mut plan = SyncPlan::default();
        let mut asked = HashSet::new();
        for track in songs {
            let Some(id) = track.video_id.as_deref() else {
                continue;
            };
            match self.items.get_mut(id) {
                Some(d) => {
                    d.playlists.insert(playlist_id.to_string());
                }
                None if asked.insert(id) => plan.wanted.push(track.clone()),
                None => {}
            }
        }
        for (id, d) in &mut self.items {
            if !ids.contains(id.as_str())
                && d.playlists.remove(playlist_id)
                && !d.manual
                && d.playlists.is_empty()
            {
                plan.orphans.push(id.clone());
            }
        }
        plan
    }
}

// ── where a download goes ────────────────────────────────────────────────────

/// A path component from a title: nothing a filesystem refuses, no trailing
/// dot or space (which Windows drops), and not so long it hits a path limit.
fn clean(name: &str) -> String {
    let mapped: String = name
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .take(120)
        .collect();
    let trimmed = mapped.trim().trim_end_matches(['.', ' ']);
    if trimmed.is_empty() || trimmed == "." || trimmed == ".." {
        "_".to_string()
    } else {
        trimmed.to_string()
    }
}

/// `dir/Artist - Title [id]`, with no extension — yt-dlp adds the one it ends
/// up writing. Every song in the one folder: the artist is in the name so it
/// can be found there, and the id keeps two songs of the same name apart.
#[must_use]
pub fn target_stem(dir: &Path, track: &Track) -> Option<PathBuf> {
    let id = track.video_id.as_deref().filter(|id| !id.is_empty())?;
    let artist = track
        .artists
        .first()
        .map_or("Unknown Artist", |a| a.name.as_str());
    let title = track.title.as_deref().unwrap_or(id);
    Some(dir.join(format!(
        "{} - {} [{}]",
        clean(artist),
        clean(title),
        clean(id)
    )))
}

/// The folder a download's lyrics go in, beside the songs.
pub const LYRICS_DIR: &str = "lyrics";

/// Where the lyrics for the song at `audio` live: `lyrics/` beside it, under
/// the same name as an `.lrc`.
#[must_use]
pub fn lyrics_path(audio: &Path) -> Option<PathBuf> {
    // Appended, not `with_extension`: that would read "Mr. Brightside"'s dot as
    // the start of an extension and write `Mr.lrc`.
    let mut name = audio.file_stem()?.to_os_string();
    name.push(".lrc");
    Some(audio.parent()?.join(LYRICS_DIR).join(name))
}

/// Writes `lyrics` as the `.lrc` for the song at `audio`.
fn write_lrc(audio: &Path, lyrics: &StoredLyrics) -> std::io::Result<()> {
    let path = lyrics_path(audio).ok_or_else(|| std::io::Error::other("no file name"))?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, lyrics.to_lrc())
}

/// A `Cookie:` header as the Netscape cookies file yt-dlp reads.
#[must_use]
pub fn cookies_txt(header: &str) -> String {
    let mut out = String::from("# Netscape HTTP Cookie File\n");
    for part in header.split(';') {
        let Some((name, value)) = part.trim().split_once('=') else {
            continue;
        };
        if name.is_empty() {
            continue;
        }
        out.push_str(&format!(
            ".youtube.com\tTRUE\t/\tTRUE\t0\t{name}\t{value}\n"
        ));
    }
    out
}

/// The signed-in session as a cookie file for one yt-dlp run: 0600 in the
/// config directory, which is 0700, and deleted when dropped. `None` signed out.
pub(crate) fn session_cookie_jar() -> Option<tempfile::NamedTempFile> {
    let header = session_cookie()?;
    let mut file = tempfile::Builder::new()
        .prefix("ytdlp-cookies-")
        .suffix(".txt")
        .tempfile_in(app_config_dir())
        .inspect_err(|e| log::warn!("cookie file: {e}"))
        .ok()?;
    file.write_all(cookies_txt(&header).as_bytes()).ok()?;
    Some(file)
}

/// The signed-in session's cookie header, from `browser.json`.
fn session_cookie() -> Option<String> {
    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(browser_json_path()).ok()?).ok()?;
    json.get("cookie")?
        .as_str()
        .map(str::to_string)
        .filter(|c| !c.is_empty())
}

fn has_ffmpeg() -> bool {
    static FOUND: OnceLock<bool> = OnceLock::new();
    *FOUND.get_or_init(|| {
        let found = Command::new("ffmpeg")
            .arg("-version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if !found {
            log::warn!("download: no ffmpeg — files are saved as served, without tags or cover");
        }
        found
    })
}

// ── running yt-dlp ───────────────────────────────────────────────────────────

/// Premium's 256k AAC, then the best Opus, then whatever is best.
const PREMIUM_FORMATS: &str = "141/251/bestaudio[acodec=opus]/bestaudio";
/// Opus is the better codec at the bitrates YouTube serves without signing in.
const ANONYMOUS_FORMATS: &str = "251/bestaudio[acodec=opus]/140/bestaudio";

/// Crops a 16:9 video thumbnail to the square a music player expects, at full quality.
const SQUARE_COVER: &str = "ThumbnailsConvertor+ffmpeg_o:-c:v mjpeg -qmin 1 -qscale:v 1 \
    -vf crop=\"'if(gt(ih,iw),iw,ih)':'if(gt(iw,ih),ih,iw)'\"";

/// What one yt-dlp run wrote, or why it didn't.
struct Fetched {
    path: PathBuf,
    format: String,
}

/// One yt-dlp run. `jar` is the session to sign in as ([`session_cookie_jar`]), or none.
fn yt_dlp(
    video_id: &str,
    stem: &Path,
    jar: Option<&Path>,
    mut progress: impl FnMut(f32),
) -> std::result::Result<Fetched, String> {
    // yt-dlp's output template reads `%(...)`, so a literal % in a title has to be doubled.
    let template = format!("{}.%(ext)s", stem.to_string_lossy().replace('%', "%%"));
    let mut cmd = crate::ytdlp::command();
    cmd.args([
        "--no-playlist",
        "--quiet",
        "--progress",
        "--newline",
        "--no-simulate",
        "--progress-template",
        "download:ytm-progress %(progress._percent_str)s",
        "--print",
        "after_move:ytm-file %(filepath)s",
        "--print",
        "after_move:ytm-format %(format_id)s %(acodec)s %(abr)sk",
        "-f",
        if jar.is_some() {
            PREMIUM_FORMATS
        } else {
            ANONYMOUS_FORMATS
        },
        "-o",
        &template,
    ]);
    if has_ffmpeg() {
        // `-x` with `best` keeps the codec and only changes the container: no re-encode.
        cmd.args([
            "-x",
            "--audio-format",
            "best",
            "--embed-metadata",
            "--embed-thumbnail",
            "--convert-thumbnails",
            "jpg",
            "--ppa",
            SQUARE_COVER,
        ]);
    }
    if let Some(jar) = &jar {
        cmd.arg("--cookies").arg(jar);
        // Signed in is the only case that needs a PO token, so the provider is
        // only pointed at here. Nothing installed, nothing added — see `premium`.
        cmd.args(crate::premium::yt_dlp_args());
    }
    cmd.arg(format!("https://music.youtube.com/watch?v={video_id}"));

    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("couldn't run yt-dlp: {e}"))?;
    // Read on its own thread, so a chatty stderr can't fill its pipe and stall stdout.
    let stderr = child.stderr.take().map(|mut err| {
        std::thread::spawn(move || {
            let mut text = String::new();
            let _ = err.read_to_string(&mut text);
            text
        })
    });
    let (mut path, mut format) = (None, String::new());
    if let Some(out) = child.stdout.take() {
        for line in BufReader::new(out)
            .lines()
            .map_while(std::result::Result::ok)
        {
            if let Some(pct) = line.strip_prefix("ytm-progress ") {
                if let Ok(p) = pct.trim().trim_end_matches('%').parse::<f32>() {
                    progress(p);
                }
            } else if let Some(file) = line.strip_prefix("ytm-file ") {
                path = Some(PathBuf::from(file.trim()));
            } else if let Some(f) = line.strip_prefix("ytm-format ") {
                format = f.trim().to_string();
            }
        }
    }
    let status = child.wait().map_err(|e| format!("yt-dlp: {e}"))?;
    let errors = stderr.and_then(|h| h.join().ok()).unwrap_or_default();
    match path.filter(|p| p.is_file()) {
        Some(path) if status.success() => Ok(Fetched { path, format }),
        _ => Err(errors
            .lines()
            .rev()
            .find(|l| l.contains("ERROR"))
            .or_else(|| errors.lines().last())
            .unwrap_or("yt-dlp wrote no file")
            .trim()
            .to_string()),
    }
}

/// A download's progress, or its end.
pub enum DownloadMsg {
    Progress {
        video_id: String,
        percent: f32,
    },
    /// The file is written, and its lyrics with it in `lyrics/` where lrclib had any.
    Done {
        video_id: String,
        download: Box<Download>,
        reason: Reason,
    },
    Failed {
        video_id: String,
        title: String,
        error: String,
    },
}

/// Runs downloads in the background, [`PARALLEL`] at a time.
#[derive(Clone)]
pub struct Downloader {
    handle: tokio::runtime::Handle,
    /// Shared, so a settings change reaches every clone at once.
    dir: Arc<std::sync::Mutex<PathBuf>>,
    /// Still worth trying signed in: cleared for the session the first time it
    /// gets nothing, so every later song doesn't pay for the same failure.
    premium: Arc<AtomicBool>,
    slots: Arc<tokio::sync::Semaphore>,
    lyrics: Arc<LyricsService>,
    tx: Sender<DownloadMsg>,
}

impl Downloader {
    #[must_use]
    pub fn new(
        handle: tokio::runtime::Handle,
        cfg: &crate::config::Download,
        lyrics: Arc<LyricsService>,
        tx: Sender<DownloadMsg>,
    ) -> Self {
        Self {
            handle,
            dir: Arc::new(std::sync::Mutex::new(cfg.dir.clone())),
            premium: Arc::new(AtomicBool::new(cfg.premium)),
            slots: Arc::new(tokio::sync::Semaphore::new(PARALLEL)),
            lyrics,
            tx,
        }
    }

    #[must_use]
    pub fn dir(&self) -> PathBuf {
        self.dir
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }

    /// Takes a settings change: the folder for the next download, and Premium
    /// tried again even if this session had given up on it.
    pub fn configure(&self, cfg: &crate::config::Download) {
        self.dir
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone_from(&cfg.dir);
        self.premium.store(cfg.premium, Ordering::Relaxed);
    }

    /// Queues `track`. The caller keeps one request per song in flight.
    /// `lyrics_override` is the record the user chose for it, if any.
    pub fn start(&self, track: Track, reason: Reason, lyrics_override: Option<u64>) {
        let this = self.clone();
        self.handle.spawn(async move {
            let Ok(_slot) = this.slots.clone().acquire_owned().await else {
                return;
            };
            let video_id = track.video_id.clone().unwrap_or_default();
            let title = track.title.clone().unwrap_or_default();
            let fetched = {
                let this = this.clone();
                let track = track.clone();
                tokio::task::spawn_blocking(move || this.fetch(&track))
                    .await
                    .unwrap_or_else(|e| Err(e.to_string()))
            };
            let fetched = match fetched {
                Ok(f) => f,
                Err(error) => {
                    log::warn!("download: {video_id} failed: {error}");
                    let _ = this.tx.send(DownloadMsg::Failed {
                        video_id,
                        title,
                        error,
                    });
                    return;
                }
            };
            let measured = fetched.path.clone();
            // Network and CPU, so side by side; the slot stays held to bound ffmpeg runs too.
            let ((), loudness) = tokio::join!(
                this.lyrics_for(&track, lyrics_override, &fetched.path),
                tokio::task::spawn_blocking(move || crate::loudness::measure(&measured))
            );
            let loudness = loudness.ok().flatten();
            log::info!(
                "download: {video_id} → {} ({}, {})",
                fetched.path.display(),
                fetched.format,
                loudness.map_or_else(
                    || "loudness unmeasured".to_string(),
                    |l| format!("{l:.1} LUFS")
                )
            );
            let download = Download {
                track,
                path: fetched.path,
                format: fetched.format,
                manual: false,
                playlists: BTreeSet::new(),
                loudness,
            };
            let _ = this.tx.send(DownloadMsg::Done {
                video_id,
                download: Box::new(download),
                reason,
            });
        });
    }

    /// Signed in first while that still works, then anonymously.
    fn fetch(&self, track: &Track) -> std::result::Result<Fetched, String> {
        let video_id = track
            .video_id
            .as_deref()
            .ok_or("the track has no video id")?;
        let stem = target_stem(&self.dir(), track).ok_or("the track has no video id")?;
        if let Some(parent) = stem.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        let tx = self.tx.clone();
        let mut last = -1.0_f32;
        let mut report = move |p: f32| {
            // Whole percents only: yt-dlp reports many times a second.
            if p.floor() > last {
                last = p.floor();
                let _ = tx.send(DownloadMsg::Progress {
                    video_id: video_id.to_string(),
                    percent: p,
                });
            }
        };
        if self.premium.load(Ordering::Relaxed)
            && let Some(jar) = session_cookie_jar()
        {
            match yt_dlp(video_id, &stem, Some(jar.path()), &mut report) {
                Ok(f) => return Ok(f),
                Err(e) => {
                    log::warn!(
                        "download: signed-in formats unavailable ({e}) — anonymous for the rest of this session"
                    );
                    self.premium.store(false, Ordering::Relaxed);
                }
            }
        }
        yt_dlp(video_id, &stem, None, report)
    }

    /// Writes the song's lyrics into `lyrics/`, where lrclib has any.
    async fn lyrics_for(&self, track: &Track, override_id: Option<u64>, audio: &Path) {
        let Some(query) = LyricsQuery::from_track(track) else {
            return;
        };
        let found = match self.lyrics.best_for(&query, override_id).await {
            Ok(Some(found)) => found,
            Ok(None) => return,
            Err(e) => {
                log::warn!("download: lyrics lookup failed: {e}");
                return;
            }
        };
        if let Err(e) = write_lrc(audio, &StoredLyrics::from(&found)) {
            log::warn!(
                "download: couldn't write the lyrics for {}: {e}",
                audio.display()
            );
        }
    }
}

// ── offline ──────────────────────────────────────────────────────────────────

/// The library as last seen online, cut down to what is downloaded, with every
/// download listed under one more playlist at the end — songs from search or
/// an album page belong to no playlist of the user's.
#[must_use]
pub fn offline_library(snapshot: Vec<(Playlist, Vec<Track>)>, downloads: &Downloads) -> Library {
    let kept: Vec<(Playlist, Vec<Track>)> = snapshot
        .into_iter()
        .map(|(p, songs)| {
            let songs: Vec<Track> = songs
                .into_iter()
                .filter(|t| {
                    t.video_id
                        .as_deref()
                        .is_some_and(|id| downloads.file(id).is_some())
                })
                .collect();
            (p, songs)
        })
        .filter(|(_, songs)| !songs.is_empty())
        .collect();
    let mut all: Vec<Track> = downloads
        .items
        .iter()
        .filter(|(id, _)| downloads.file(id).is_some())
        .map(|(_, d)| d.track.clone())
        .collect();
    all.sort_by_cached_key(|t| {
        (
            t.artist_names().to_lowercase(),
            t.title.clone().unwrap_or_default().to_lowercase(),
        )
    });

    let mut playlists: Vec<Playlist> = kept.iter().map(|(p, _)| p.clone()).collect();
    playlists.push(Playlist {
        playlist_id: DOWNLOADS_PLAYLIST_ID.to_string(),
        title: "Downloads".to_string(),
        count: u32::try_from(all.len()).ok(),
    });
    let mut library = Library::new(playlists);
    for (i, (_, songs)) in kept.into_iter().enumerate() {
        library.apply_song_batch(i, Some(songs));
    }
    library.apply_song_batch(library.len().saturating_sub(1), Some(all));
    library
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(id: &str, title: &str, artist: &str, album: Option<&str>) -> Track {
        Track {
            video_id: Some(id.to_string()),
            title: Some(title.to_string()),
            artists: vec![crate::library::Artist {
                name: artist.to_string(),
                id: None,
            }],
            album: album.map(|a| crate::library::Album {
                name: a.to_string(),
                id: None,
            }),
            duration: None,
            duration_seconds: Some(200),
            thumbnail: None,
            set_video_id: None,
        }
    }

    fn download(t: &Track, path: PathBuf) -> Download {
        Download {
            track: t.clone(),
            path,
            format: "251 opus 136k".to_string(),
            manual: false,
            playlists: BTreeSet::new(),
            loudness: None,
        }
    }

    #[test]
    fn every_song_goes_in_the_one_folder_named_for_its_artist_and_title() {
        let t = track("abc", "Song: Part 2?", "AC/DC", Some("Live ..."));
        let stem = target_stem(Path::new("/m"), &t).unwrap();
        assert_eq!(stem, Path::new("/m/AC_DC - Song_ Part 2_ [abc]"));
    }

    #[test]
    fn lyrics_go_in_their_own_folder_under_the_songs_name() {
        let audio = Path::new("/m/The Killers - Mr. Brightside [x1].m4a");
        // The dot in the title is not the extension.
        assert_eq!(
            lyrics_path(audio).unwrap(),
            Path::new("/m/lyrics/The Killers - Mr. Brightside [x1].lrc")
        );
    }

    #[test]
    fn deleting_a_download_takes_its_lyrics_with_it_and_keeps_the_folders() {
        let dir = tempfile::tempdir().unwrap();
        let audio = dir.path().join("A - T [a].m4a");
        std::fs::write(&audio, b"x").unwrap();
        let lyrics = crate::lyrics::TrackLyrics {
            id: 9,
            track_name: "T".into(),
            artist_name: "A".into(),
            album_name: String::new(),
            duration: None,
            timing_mismatch: false,
            relevance: 0,
            kind: crate::lyrics::LyricsKind::Plain(vec!["la".into()]),
        };
        let mut d = Downloads::default();
        d.insert(
            "a".into(),
            download(&track("a", "T", "A", None), audio.clone()),
            &Reason::Manual,
        );
        d.write_lyrics("a", &lyrics);
        assert_eq!(
            d.lyrics("a").map(|l| l.id),
            Some(9),
            "the app reads back what it wrote"
        );
        let lrc = lyrics_path(&audio).unwrap();
        assert!(lrc.is_file());
        d.remove("a");
        assert!(!audio.exists() && !lrc.exists());
        assert!(
            dir.path().join(LYRICS_DIR).is_dir(),
            "other songs' lyrics live there too"
        );
    }

    #[test]
    fn nothing_a_filesystem_refuses_reaches_a_path() {
        assert_eq!(clean("  "), "_");
        assert_eq!(clean(".."), "_");
        assert_eq!(clean("a\u{7}b"), "a_b");
        assert_eq!(clean(&"x".repeat(300)).len(), 120);
    }

    #[test]
    fn a_cookie_header_becomes_a_netscape_file() {
        let txt = cookies_txt("SID=abc; HSID=d=e ;junk; =x");
        let lines: Vec<&str> = txt.lines().collect();
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[1], ".youtube.com\tTRUE\t/\tTRUE\t0\tSID\tabc");
        // Only the first `=` splits: a value may contain one.
        assert_eq!(lines[2], ".youtube.com\tTRUE\t/\tTRUE\t0\tHSID\td=e");
    }

    #[test]
    fn a_synced_playlist_asks_for_what_it_lacks_and_lets_go_of_what_it_lost() {
        let mut d = Downloads::default();
        let (a, b, c) = (
            track("a", "A", "X", None),
            track("b", "B", "X", None),
            track("c", "C", "X", None),
        );
        d.insert(
            "a".into(),
            download(&a, "/m/a".into()),
            &Reason::Playlist("PL".into()),
        );
        d.insert("b".into(), download(&b, "/m/b".into()), &Reason::Manual);
        d.items.get_mut("b").unwrap().playlists.insert("PL".into());

        // The playlist now holds only c.
        let plan = d.sync("PL", &[c.clone(), c]);
        let wanted: Vec<_> = plan
            .wanted
            .iter()
            .filter_map(|t| t.video_id.clone())
            .collect();
        assert_eq!(wanted, ["c"], "asked for once");
        // a was only there for the playlist; b was asked for by itself.
        assert_eq!(plan.orphans, ["a"]);
        assert!(d.items["b"].playlists.is_empty());
    }

    #[test]
    fn a_second_reason_to_keep_a_song_adds_to_the_first() {
        let mut d = Downloads::default();
        let a = track("a", "A", "X", None);
        d.insert(
            "a".into(),
            download(&a, "/m/a".into()),
            &Reason::Playlist("P1".into()),
        );
        d.insert("a".into(), download(&a, "/m/a".into()), &Reason::Manual);
        assert!(d.items["a"].manual);
        assert!(d.items["a"].playlists.contains("P1"));
    }

    #[test]
    fn offline_lists_only_what_is_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("a.opus");
        std::fs::write(&file, b"x").unwrap();
        let mut d = Downloads::default();
        let (a, b) = (track("a", "A", "X", None), track("b", "B", "X", None));
        d.insert("a".into(), download(&a, file), &Reason::Manual);
        // Indexed, but its file has gone.
        d.insert(
            "b".into(),
            download(&b, dir.path().join("b.opus")),
            &Reason::Manual,
        );
        let pl = |id: &str| Playlist {
            playlist_id: id.into(),
            title: id.into(),
            count: None,
        };
        let lib = offline_library(
            vec![(pl("P1"), vec![a, b.clone()]), (pl("P2"), vec![b])],
            &d,
        );
        // P2 had nothing downloaded and is gone; Downloads comes last.
        assert_eq!(lib.len(), 2);
        assert_eq!(lib.songs(0).len(), 1);
        assert_eq!(
            lib.playlist(1).map(|p| p.playlist_id.as_str()),
            Some(DOWNLOADS_PLAYLIST_ID)
        );
        assert_eq!(lib.songs(1).len(), 1);
    }
}
