//! Queue persistence: serialising the live queue to `queue.json` on exit and
//! resolving it back to `(playlist_idx, song_idx)` pairs on the next launch.
//! Also holds user settings persisted to `settings.json`.

use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::library::{Library, Track};
use crate::lyrics::{StoredLyrics, TrackLyrics};
use crate::player::TrackRef;
use crate::session::{
    history_path, library_path, lyrics_path, queue_path, settings_path, translations_path,
    write_private,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueueEntry {
    pub playlist_id: Option<String>,
    pub video_id: String,
    /// The whole track, for an entry from the search playlist — search, radio,
    /// an album page — which exists only for the session that filled it, so
    /// there is nothing to look the video id up in at the next start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track: Option<Track>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueueState {
    /// Ordered queue entries — each carries its own playlist ID so the queue
    /// can span multiple playlists.
    pub entries: Vec<QueueEntry>,
    /// Current position within `entries`.
    pub position: Option<usize>,
}

/// Every one of these goes through [`write_private`]: they are written on the
/// way out, when a `Ctrl+C` landing mid-write is at its most likely, and a
/// half-written file reads back as no file at all — the queue, the volume or a
/// paid-for translation silently gone. A rename is atomic, so the worst case
/// becomes the previous contents rather than none.
pub fn save_queue(state: &QueueState) -> Result<()> {
    write_private(&queue_path(), &serde_json::to_string_pretty(state)?)
}

pub fn load_queue() -> Option<QueueState> {
    let json = std::fs::read_to_string(queue_path()).ok()?;
    serde_json::from_str(&json).ok()
}

// ── settings ─────────────────────────────────────────────────────────────────

fn default_volume() -> u8 {
    80
}

const fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    /// Playback volume (0-100), restored on the next launch.
    #[serde(default = "default_volume")]
    pub volume: u8,
    /// Online, a downloaded song plays from its file rather than streaming.
    /// Offline it always does, whatever this says.
    #[serde(default = "default_true")]
    pub play_downloads: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            volume: default_volume(),
            play_downloads: true,
        }
    }
}

// ── library snapshot ─────────────────────────────────────────────────────────

/// The library as last seen online, for a start with no network: each of the
/// user's playlists and its tracks.
pub type LibrarySnapshot = Vec<(crate::library::Playlist, Vec<Track>)>;

/// The user's playlists as they stand, for [`save_library`]. One that didn't
/// load this session keeps what `previous` had for it, so a timeout doesn't
/// cost an offline start its songs.
#[must_use]
pub fn library_snapshot(library: &Library, previous: Option<LibrarySnapshot>) -> LibrarySnapshot {
    let mut before: std::collections::HashMap<String, Vec<Track>> = previous
        .unwrap_or_default()
        .into_iter()
        .map(|(p, songs)| (p.playlist_id, songs))
        .collect();
    library
        .entries()
        .iter()
        .filter(|e| {
            let id = e.playlist.playlist_id.as_str();
            id != Library::SEARCH_PLAYLIST_ID && id != crate::download::DOWNLOADS_PLAYLIST_ID
        })
        .filter_map(|e| {
            let songs = if e.loaded && !e.failed {
                e.songs.clone()
            } else {
                before.remove(&e.playlist.playlist_id)?
            };
            Some((e.playlist.clone(), songs))
        })
        .collect()
}

pub fn save_library(snapshot: &LibrarySnapshot) -> Result<()> {
    write_private(&library_path(), &serde_json::to_string(snapshot)?)
}

#[must_use]
pub fn load_library() -> Option<LibrarySnapshot> {
    serde_json::from_str(&std::fs::read_to_string(library_path()).ok()?).ok()
}

pub fn save_settings(settings: &Settings) -> Result<()> {
    write_private(&settings_path(), &serde_json::to_string_pretty(settings)?)
}

pub fn load_settings() -> Settings {
    std::fs::read_to_string(settings_path())
        .ok()
        .and_then(|json| serde_json::from_str(&json).ok())
        .unwrap_or_default()
}

// ── lyrics overrides ─────────────────────────────────────────────────────────

/// `lyrics.json`: which lrclib record each song uses, and the lyrics of the
/// downloaded ones.
///
/// `choices` are manual picks (`c`). `matched` and `records` are what a
/// download keeps so its song shows lyrics with no network — keyed by record
/// id, as `translations.json` is, so an AI translation bought for those words
/// shows offline too. Only downloads are kept: anything else can be asked for
/// again, and this file would otherwise grow with every song played.
///
/// Wrapped in a struct rather than serialised as a bare map so later fields
/// don't break the on-disk format — which is how the two later ones arrived.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LyricsOverrides {
    #[serde(default)]
    pub choices: std::collections::HashMap<String, u64>,
    /// A downloaded song's record: video id → record id.
    #[serde(default, skip_serializing_if = "std::collections::HashMap::is_empty")]
    pub matched: std::collections::HashMap<String, u64>,
    /// Record id (as a string, since JSON object keys are) → its lyrics.
    #[serde(default, skip_serializing_if = "std::collections::HashMap::is_empty")]
    pub records: std::collections::HashMap<String, StoredLyrics>,
}

impl LyricsOverrides {
    pub fn get(&self, video_id: &str) -> Option<u64> {
        self.choices.get(video_id).copied()
    }

    pub fn set(&mut self, video_id: &str, id: u64) {
        self.choices.insert(video_id.to_string(), id);
    }

    /// Reverts a track to automatic matching.
    pub fn clear(&mut self, video_id: &str) {
        self.choices.remove(video_id);
    }

    /// Keeps `lyrics` as `video_id`'s, for offline. A later `keep` for the same
    /// song — a different record chosen with `c` — replaces it.
    pub fn keep(&mut self, video_id: &str, lyrics: StoredLyrics) {
        if let Some(old) = self.matched.insert(video_id.to_string(), lyrics.id) {
            self.drop_unreferenced(old);
        }
        self.records.insert(lyrics.id.to_string(), lyrics);
    }

    /// The kept lyrics for `video_id`: its manual choice where that record was
    /// kept, the one it matched otherwise.
    #[must_use]
    pub fn stored(&self, video_id: &str) -> Option<TrackLyrics> {
        let record = |id: u64| self.records.get(&id.to_string());
        self.get(video_id)
            .and_then(record)
            .or_else(|| record(*self.matched.get(video_id)?))
            .map(StoredLyrics::to_track_lyrics)
    }

    /// Forgets a deleted download's lyrics, and the record if no other song uses it.
    pub fn forget(&mut self, video_id: &str) {
        if let Some(id) = self.matched.remove(video_id) {
            self.drop_unreferenced(id);
        }
    }

    fn drop_unreferenced(&mut self, id: u64) {
        if !self.matched.values().any(|&m| m == id) {
            self.records.remove(&id.to_string());
        }
    }
}

pub fn save_lyrics_overrides(overrides: &LyricsOverrides) -> Result<()> {
    write_private(&lyrics_path(), &serde_json::to_string_pretty(overrides)?)
}

pub fn load_lyrics_overrides() -> LyricsOverrides {
    std::fs::read_to_string(lyrics_path())
        .ok()
        .and_then(|json| serde_json::from_str(&json).ok())
        .unwrap_or_default()
}

// ── translations ─────────────────────────────────────────────────────────────

/// AI translations kept between sessions, so a song is paid for once.
///
/// Only the AI ones: the free endpoint costs nothing but a wait, and a
/// translation kept for ever is a translation that can never improve. `i` asks
/// for a fresh one each session; `I` reuses what it already bought.
///
/// Keyed by lrclib record id — a translation belongs to the words, so two
/// tracks on the same record share one and `c` gets its own.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Translations {
    /// Record id as a string, since JSON object keys are strings.
    #[serde(default)]
    entries: std::collections::HashMap<String, CachedTranslation>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CachedTranslation {
    /// What it was translated into; `lyrics.translate-to` can change between
    /// sessions, and last week's language is no use.
    pub language: String,
    /// The model that produced it, empty for the free endpoint.
    #[serde(default)]
    pub model: String,
    /// Unix seconds, for evicting the oldest once the file is at its cap.
    #[serde(default)]
    pub saved_at: u64,
    /// One entry per lyric line of the record.
    pub lines: Vec<String>,
}

/// Records kept on disk. A few kilobytes each; past this the oldest goes.
const MAX_SAVED_TRANSLATIONS: usize = 1000;

fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl Translations {
    /// What was bought for `record_id`, if it is in the language now
    /// configured.
    #[must_use]
    pub fn get(&self, record_id: u64, language: &str) -> Option<&[String]> {
        let entry = self.entries.get(&record_id.to_string())?;
        (entry.language == language).then_some(entry.lines.as_slice())
    }

    /// Saves one, replacing whatever this record had before.
    ///
    /// One entry per record, whichever model or provider produced it — which
    /// is what makes a redo a *replacement* and a changed `ai-model` a
    /// translation the app keeps rather than a second copy to pay for. The
    /// model is recorded for the log and for a reader of the file; it is not
    /// part of the key.
    pub fn set(&mut self, record_id: u64, language: &str, model: &str, lines: Vec<String>) {
        self.entries.insert(
            record_id.to_string(),
            CachedTranslation {
                language: language.to_string(),
                model: model.to_string(),
                saved_at: now_secs(),
                lines,
            },
        );
        self.evict();
    }

    /// Drops the oldest until the file is back under the cap.
    fn evict(&mut self) {
        while self.entries.len() > MAX_SAVED_TRANSLATIONS {
            let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(id, e)| (e.saved_at, (*id).clone()))
                .map(|(id, _)| id.clone())
            else {
                return;
            };
            self.entries.remove(&oldest);
        }
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

pub fn save_translations(translations: &Translations) -> Result<()> {
    write_private(
        &translations_path(),
        &serde_json::to_string_pretty(translations)?,
    )
}

pub fn load_translations() -> Translations {
    std::fs::read_to_string(translations_path())
        .ok()
        .and_then(|json| serde_json::from_str(&json).ok())
        .unwrap_or_default()
}

// ── recently played ──────────────────────────────────────────────────────────

/// Tracks kept in `history.json`. Enough to fill a home page several screens
/// deep; past this the oldest goes.
const MAX_HISTORY_TRACKS: usize = 100;

/// One track, as it was when it played.
///
/// The whole [`Track`] rather than a reference to one, because a `TrackRef` is
/// a *position* and means nothing across a restart — and because a track played
/// from search belongs to no playlist that will exist next time. Stored this
/// way the row can be drawn with no library at all, and played by resolving the
/// video id against whatever the library holds now.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlayedTrack {
    pub track: crate::library::Track,
    /// Where it was played from, when that was a real playlist. `None` for a
    /// search result, whose synthetic playlist does not outlive the session.
    pub playlist_id: Option<String>,
    /// Unix seconds. Ordering is by position in the list, which is kept
    /// most-recent-first; this is for showing *when*, and for a reader of the
    /// file.
    pub played_at: u64,
}

/// What has been played lately, most recent first.
///
/// Written by both frontends — the GUI's home page and the TUI's `H` view read
/// the same file — so it lives here with the other saved state: the rules
/// about atomic writes and private permissions belong to one place, and a song
/// played in either frontend is on the other's list next time it opens.
///
/// Tracks only. A `playlists` list lived here too and was dropped once the home
/// page stopped showing one — the file keeps whatever an older build wrote,
/// since serde ignores fields it no longer knows about.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct History {
    #[serde(default)]
    tracks: Vec<PlayedTrack>,
}

impl History {
    #[must_use]
    pub fn tracks(&self) -> &[PlayedTrack] {
        &self.tracks
    }

    /// Records a track as just played, moving it to the front if it is already
    /// known. Returns whether anything was recorded — a track with no video id
    /// cannot be identified later and so is not kept.
    ///
    /// Replayed rather than duplicated: a song played three times in an evening
    /// is one row, at the top, not three consecutive identical ones. That is
    /// what makes a cap of [`MAX_HISTORY_TRACKS`] describe a hundred *songs*
    /// rather than a hundred plays.
    pub fn note_track(&mut self, track: crate::library::Track, playlist_id: Option<String>) -> bool {
        let Some(video_id) = track.video_id.clone().filter(|v| !v.is_empty()) else {
            return false;
        };
        self.tracks
            .retain(|p| p.track.video_id.as_deref() != Some(video_id.as_str()));
        self.tracks.insert(
            0,
            PlayedTrack {
                track,
                playlist_id,
                played_at: now_secs(),
            },
        );
        self.tracks.truncate(MAX_HISTORY_TRACKS);
        true
    }
}

/// What [`History::note_track`] wants for the track at `playing`: the track
/// itself and the playlist it came from.
///
/// Shared by both frontends so they record a play the same way. The synthetic
/// search playlist exists for a single session and is nowhere to go back to,
/// so a track played from search — or from a radio, which files its tracks
/// there too — is recorded with no playlist at all.
#[must_use]
pub fn played_from(
    library: &crate::library::Library,
    playing: Option<crate::player::TrackRef>,
) -> Option<(crate::library::Track, Option<String>)> {
    let (pl, song) = playing?;
    let track = library.track(pl, song)?.clone();
    let playlist_id = (!library.is_search_playlist(pl))
        .then(|| library.playlist(pl))
        .flatten()
        .map(|p| p.playlist_id.clone());
    Some((track, playlist_id))
}

/// Where to play a history entry from.
///
/// The live library first: if the song is still where it was played from, it
/// is played *there*, so the queue and the rest of that playlist behave exactly
/// as from the library. Only when it cannot be found — the playlist is gone,
/// the track was removed, or it came from search and never had one — is the
/// stored copy filed under the search playlist. `None` for a track with no
/// video id, which nothing could play.
pub fn place_played(
    library: &mut crate::library::Library,
    entry: &PlayedTrack,
) -> Option<crate::player::TrackRef> {
    let video_id = entry.track.video_id.as_deref()?;
    let found = entry
        .playlist_id
        .as_deref()
        .and_then(|id| library.find_playlist_index(id))
        .and_then(|pl| library.find_song_index(pl, video_id).map(|song| (pl, song)));
    Some(found.unwrap_or_else(|| library.place_search_result(entry.track.clone())))
}

pub fn save_history(history: &History) -> Result<()> {
    write_private(&history_path(), &serde_json::to_string_pretty(history)?)
}

pub fn load_history() -> History {
    std::fs::read_to_string(history_path())
        .ok()
        .and_then(|json| serde_json::from_str(&json).ok())
        .unwrap_or_default()
}

/// Where `position` points once only the entries at `kept` (original indices,
/// ascending) are left, out of `len` survivors.
///
/// The same rule `player::remap_queue` follows, and for the same
/// reason: a position is a place in the queue, so every entry dropped from
/// *before* it takes it back one, and the entry it pointed at being dropped
/// leaves it on whatever moved up into that place. Carrying the number across
/// unchanged is what made a queue with one unresolvable entry — a track played
/// from search, whose playlist is synthetic and never comes back — resume on
/// the wrong song.
fn follow_position(position: Option<usize>, kept: &[usize], len: usize) -> Option<usize> {
    let p = position?;
    if len == 0 {
        return None;
    }
    Some(kept.iter().take_while(|&&i| i < p).count().min(len - 1))
}

/// What to write to `queue.json` on the way out, or `None` to leave the file
/// alone.
///
/// An *empty* queue is written as an empty queue rather than skipped: both
/// frontends can clear one now, and skipping it would bring back at the next
/// launch what the user had just cleared. A queue that is not empty but
/// resolves to nothing — a quit while the library was still loading — leaves
/// the file alone, since that is not a deliberate clear.
#[must_use]
pub fn queue_to_save(
    library: &crate::library::Library,
    queue: &[crate::player::TrackRef],
    position: Option<usize>,
) -> Option<QueueState> {
    if queue.is_empty() {
        return Some(QueueState {
            entries: Vec::new(),
            position: None,
        });
    }
    build_queue_state(library, queue, position)
}

/// Serialises a live queue into a [`QueueState`] ready for [`save_queue`].
/// Returns `None` if the queue is empty or none of its entries resolve to a
/// (non-empty) video ID.
pub fn build_queue_state(
    library: &Library,
    queue: &[TrackRef],
    position: Option<usize>,
) -> Option<QueueState> {
    if queue.is_empty() {
        return None;
    }
    let mut kept: Vec<usize> = Vec::with_capacity(queue.len());
    let entries: Vec<QueueEntry> = queue
        .iter()
        .enumerate()
        .filter_map(|(i, &(pl_idx, song_idx))| {
            let track = library.track(pl_idx, song_idx)?;
            let video_id = track.video_id.clone()?;
            if video_id.is_empty() {
                return None;
            }
            let playlist_id = library.playlist(pl_idx).map(|p| p.playlist_id.clone());
            kept.push(i);
            Some(QueueEntry {
                playlist_id,
                video_id,
                track: library.is_search_playlist(pl_idx).then(|| track.clone()),
            })
        })
        .collect();
    if entries.is_empty() {
        return None;
    }
    let position = follow_position(position, &kept, entries.len());
    Some(QueueState { entries, position })
}

/// Outcome of attempting to resolve a saved [`QueueState`] against the
/// (progressively-loading) library.
pub enum RestoreOutcome {
    /// One or more referenced playlists haven't finished loading yet — call
    /// again once more songs have arrived.
    Pending,
    /// The saved queue couldn't be restored — a referenced playlist no
    /// longer exists, or none of its entries matched current library
    /// contents. Stop retrying.
    Abandoned,
    /// Resolved successfully.
    Ready {
        queue: Vec<TrackRef>,
        position: Option<usize>,
    },
}

/// Attempts to resolve `saved` against `library`. Call this again (with the
/// same `saved`) each time a new song batch is applied to `library`, until
/// it stops returning `Pending`.
///
/// Mutable because an entry that carries its own track is filed back under
/// the search playlist — but only once the outcome is `Ready`, so waiting
/// files nothing.
pub fn try_restore(library: &mut Library, saved: &QueueState) -> RestoreOutcome {
    for entry in &saved.entries {
        // Needs no playlist to arrive: it is filed from the copy it carries.
        if entry.track.is_some() {
            continue;
        }
        let Some(pl_id) = entry.playlist_id.as_deref() else {
            continue;
        };
        // A playlist that isn't there is one entry's problem, not the queue's.
        // Abandoning the lot was survivable while every entry came from the
        // library; it stopped being so once a queue could also hold tracks
        // played from search, whose synthetic playlist never resolves — one
        // such entry would have thrown away a queue built over weeks.
        let Some(pl_idx) = library.find_playlist_index(pl_id) else {
            continue;
        };
        if !library.is_loaded(pl_idx) {
            return RestoreOutcome::Pending;
        }
    }

    let mut kept: Vec<usize> = Vec::with_capacity(saved.entries.len());
    let mut queue: Vec<TrackRef> = Vec::with_capacity(saved.entries.len());
    for (i, entry) in saved.entries.iter().enumerate() {
        let found = entry
            .playlist_id
            .as_deref()
            .and_then(|id| library.find_playlist_index(id))
            .and_then(|pl| Some((pl, library.find_song_index(pl, &entry.video_id)?)));
        let at = match (found, &entry.track) {
            (Some(at), _) => at,
            (None, Some(track)) => library.place_search_result(track.clone()),
            (None, None) => continue,
        };
        kept.push(i);
        queue.push(at);
    }

    if queue.is_empty() {
        return RestoreOutcome::Abandoned;
    }

    // Followed across the entries that didn't resolve rather than clamped: a
    // saved position is an index into the queue as saved, and dropping the
    // entries before it moves the song it names up by exactly as many.
    let position = follow_position(saved.position, &kept, queue.len()).or(Some(0));
    RestoreOutcome::Ready { queue, position }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::{Playlist, Track};

    // ── restoring a saved queue ──────────────────────────────────────────────

    fn library() -> Library {
        Library::new(vec![Playlist {
            playlist_id: "PL1".to_string(),
            title: "Mine".to_string(),
            count: Some(1),
        }])
    }

    fn track(video_id: &str) -> Track {
        Track {
            video_id: Some(video_id.to_string()),
            title: Some("Song".to_string()),
            artists: Vec::new(),
            album: None,
            duration: None,
            duration_seconds: Some(100),
            thumbnail: None,
            set_video_id: None,
        }
    }

    fn saved() -> QueueState {
        QueueState {
            entries: vec![QueueEntry {
                playlist_id: Some("PL1".to_string()),
                video_id: "aaa".to_string(),
                track: None,
            }],
            position: Some(0),
        }
    }

    #[test]
    fn a_queue_waits_for_the_playlist_it_names() {
        let mut lib = library();
        assert!(matches!(
            try_restore(&mut lib,&saved()),
            RestoreOutcome::Pending
        ));
    }

    #[test]
    fn a_playlist_that_failed_to_load_does_not_discard_the_queue() {
        // The failure this pairs with: marking a failed fetch "loaded" made
        // the saved video look permanently absent, so a queue the user had
        // built over weeks was dropped because one request timed out. Pending
        // keeps it, and `r` re-fetching is what finally resolves it.
        let mut lib = library();
        lib.apply_song_batch(0, None);
        assert!(matches!(
            try_restore(&mut lib,&saved()),
            RestoreOutcome::Pending
        ));

        lib.apply_song_batch(0, Some(vec![track("aaa")]));
        let RestoreOutcome::Ready { queue, position } = try_restore(&mut lib,&saved()) else {
            panic!("the retry should have restored it");
        };
        assert_eq!(queue, [(0, 0)]);
        assert_eq!(position, Some(0));
    }

    #[test]
    fn a_playlist_that_is_loaded_and_really_empty_abandons_the_queue() {
        // No amount of waiting brings the track back — the user deleted it.
        let mut lib = library();
        lib.apply_song_batch(0, Some(Vec::new()));
        assert!(matches!(
            try_restore(&mut lib,&saved()),
            RestoreOutcome::Abandoned
        ));
    }

    #[test]
    fn a_queue_naming_a_playlist_that_is_gone_is_abandoned() {
        let mut lib = Library::new(Vec::new());
        assert!(matches!(
            try_restore(&mut lib,&saved()),
            RestoreOutcome::Abandoned
        ));
    }

    #[test]
    fn one_unresolvable_entry_does_not_cost_the_rest_of_the_queue() {
        // The entry from a search: its playlist is synthetic and exists only
        // for the session it was played in. Dropping the whole queue over it
        // would lose everything the user had lined up.
        let mut lib = library();
        lib.apply_song_batch(0, Some(vec![track("aaa"), track("bbb")]));
        let saved = QueueState {
            entries: vec![
                QueueEntry {
                    playlist_id: Some("__search__".to_string()),
                    video_id: "zzz".to_string(),
                    track: None,
                },
                QueueEntry {
                    playlist_id: Some("PL1".to_string()),
                    video_id: "bbb".to_string(),
                    track: None,
                },
            ],
            position: Some(1),
        };
        let RestoreOutcome::Ready { queue, position } = try_restore(&mut lib,&saved) else {
            panic!("the resolvable entry should have survived");
        };
        assert_eq!(queue, [(0, 1)], "only the track that still exists");
        // Entry 1 was the one playing, and the entry before it dropped out —
        // so it is now entry 0, and that is what resumes.
        assert_eq!(position, Some(0));
    }

    #[test]
    fn the_position_follows_the_song_it_named_rather_than_its_number() {
        // Three saved entries, playing the third; the first is a search track
        // whose synthetic playlist is gone. Clamping the number instead of
        // following it resumed on `aaa` — the wrong song, every launch.
        let mut lib = library();
        lib.apply_song_batch(0, Some(vec![track("aaa"), track("bbb")]));
        let saved = QueueState {
            entries: vec![
                QueueEntry {
                    playlist_id: Some("__search__".to_string()),
                    video_id: "zzz".to_string(),
                    track: None,
                },
                QueueEntry {
                    playlist_id: Some("PL1".to_string()),
                    video_id: "aaa".to_string(),
                    track: None,
                },
                QueueEntry {
                    playlist_id: Some("PL1".to_string()),
                    video_id: "bbb".to_string(),
                    track: None,
                },
            ],
            position: Some(2),
        };
        let RestoreOutcome::Ready { queue, position } = try_restore(&mut lib,&saved) else {
            panic!("the resolvable entries should have survived");
        };
        assert_eq!(queue, [(0, 0), (0, 1)]);
        assert_eq!(position, Some(1), "still `bbb`");
    }

    #[test]
    fn a_queue_from_search_or_radio_comes_back_at_the_next_start() {
        // This session: one library track, then two filed under search (a
        // radio station, say), playing the second of those.
        let mut before = library();
        before.apply_song_batch(0, Some(vec![track("aaa")]));
        let radio = before.place_off_library(vec![track("r1"), track("r2")]);
        let queue = [(0, 0), radio[0], radio[1]];
        let state = build_queue_state(&before, &queue, Some(2)).expect("something to save");
        assert!(state.entries[0].track.is_none(), "a library entry is looked up, not copied");
        assert!(state.entries[1].track.is_some());
        let json = serde_json::to_string(&state).unwrap();

        // Next start: the search playlist doesn't exist until something files into it.
        let mut after = library();
        after.apply_song_batch(0, Some(vec![track("aaa")]));
        let saved: QueueState = serde_json::from_str(&json).unwrap();
        let RestoreOutcome::Ready { queue, position } = try_restore(&mut after, &saved) else {
            panic!("the whole queue should come back");
        };
        let ids: Vec<_> = queue
            .iter()
            .filter_map(|&(pl, song)| after.track(pl, song)?.video_id.clone())
            .collect();
        assert_eq!(ids, ["aaa", "r1", "r2"]);
        assert_eq!(position, Some(2), "still `r2`");
    }

    #[test]
    fn a_queue_of_search_tracks_alone_files_nothing_while_it_waits() {
        // Nothing to wait for, so it is ready at once — but a library entry
        // beside it still waits, and waiting must not file the search ones twice.
        let mut lib = library();
        let saved = QueueState {
            entries: vec![
                QueueEntry {
                    playlist_id: Some("PL1".to_string()),
                    video_id: "aaa".to_string(),
                    track: None,
                },
                QueueEntry {
                    playlist_id: Some(Library::SEARCH_PLAYLIST_ID.to_string()),
                    video_id: "r1".to_string(),
                    track: Some(track("r1")),
                },
            ],
            position: Some(1),
        };
        assert!(matches!(try_restore(&mut lib, &saved), RestoreOutcome::Pending));
        assert_eq!(lib.find_playlist_index(Library::SEARCH_PLAYLIST_ID), None);
        lib.apply_song_batch(0, Some(vec![track("aaa")]));
        let RestoreOutcome::Ready { queue, .. } = try_restore(&mut lib, &saved) else {
            panic!("ready once the playlist arrived");
        };
        assert_eq!(queue.len(), 2);
    }

    // ── lyrics kept for offline ──────────────────────────────────────────────

    fn lyrics(id: u64) -> TrackLyrics {
        use crate::lyrics::{LyricLine, LyricsKind};
        TrackLyrics {
            id,
            track_name: "T".into(),
            artist_name: "A".into(),
            album_name: "B".into(),
            duration: Some(200.0),
            timing_mismatch: false,
            relevance: 3,
            kind: LyricsKind::Synced(vec![
                LyricLine {
                    at: 1.5,
                    text: "one".into(),
                },
                LyricLine {
                    at: 61.25,
                    text: "two".into(),
                },
            ]),
        }
    }

    #[test]
    fn stored_lyrics_survive_the_file_and_write_an_lrc() {
        let stored = StoredLyrics::from(&lyrics(7));
        let back = stored.to_track_lyrics();
        assert_eq!(back.id, 7);
        assert_eq!(back.synced_lines().map(<[_]>::len), Some(2));
        let mut kept = LyricsOverrides::default();
        kept.keep("vid", stored.clone());
        let json = serde_json::to_string(&kept).unwrap();
        let again: LyricsOverrides = serde_json::from_str(&json).unwrap();
        assert_eq!(again.stored("vid").map(|l| l.line_count()), Some(2));
        let lrc = stored.to_lrc().unwrap();
        assert!(lrc.contains("[00:01.50]one\n"), "{lrc}");
        assert!(lrc.contains("[01:01.25]two\n"), "{lrc}");
        let instrumental = StoredLyrics {
            instrumental: true,
            synced: Vec::new(),
            ..stored
        };
        assert_eq!(instrumental.to_lrc(), None);
    }

    #[test]
    fn a_lyrics_file_from_before_downloads_still_loads() {
        let old: LyricsOverrides = serde_json::from_str(r#"{"choices":{"vid":5}}"#).unwrap();
        assert_eq!(old.get("vid"), Some(5));
        assert!(old.stored("vid").is_none());
    }

    #[test]
    fn a_manual_choice_wins_when_its_words_were_kept() {
        let mut kept = LyricsOverrides::default();
        kept.keep("vid", StoredLyrics::from(&lyrics(1)));
        kept.set("vid", 2);
        // Record 2's words were never kept, so offline the matched one shows.
        assert_eq!(kept.stored("vid").map(|l| l.id), Some(1));
        kept.keep("vid", StoredLyrics::from(&lyrics(2)));
        assert_eq!(kept.stored("vid").map(|l| l.id), Some(2));
        assert!(!kept.records.contains_key("1"), "the replaced record is dropped");
    }

    #[test]
    fn a_record_shared_by_two_songs_outlives_one_of_them() {
        let mut kept = LyricsOverrides::default();
        kept.keep("a", StoredLyrics::from(&lyrics(9)));
        kept.keep("b", StoredLyrics::from(&lyrics(9)));
        kept.forget("a");
        assert_eq!(kept.stored("b").map(|l| l.id), Some(9));
        kept.forget("b");
        assert!(kept.records.is_empty());
    }

    #[test]
    fn the_snapshot_keeps_a_playlist_that_failed_to_load_this_time() {
        let pl = |id: &str| Playlist {
            playlist_id: id.to_string(),
            title: id.to_string(),
            count: None,
        };
        let mut lib = Library::new(vec![pl("PL1"), pl("PL2")]);
        lib.apply_song_batch(0, Some(vec![track("new")]));
        lib.apply_song_batch(1, None);
        lib.place_search_result(track("searched"));
        let before = vec![(pl("PL2"), vec![track("kept")]), (pl("PL1"), vec![track("old")])];
        let snap = library_snapshot(&lib, Some(before));
        let ids: Vec<(String, Vec<String>)> = snap
            .iter()
            .map(|(p, songs)| {
                (
                    p.playlist_id.clone(),
                    songs.iter().filter_map(|t| t.video_id.clone()).collect(),
                )
            })
            .collect();
        // PL1 loaded, so it is what it is now; PL2 failed and keeps last time's;
        // the search playlist isn't the user's and is left out.
        assert_eq!(
            ids,
            [
                ("PL1".to_string(), vec!["new".to_string()]),
                ("PL2".to_string(), vec!["kept".to_string()])
            ]
        );
    }

    #[test]
    fn a_saved_queue_records_the_position_of_what_is_playing() {
        // The other half of the same rule: a queue entry with no video id
        // can't be written out, and the position has to move with the rest.
        let mut lib = library();
        lib.apply_song_batch(
            0,
            Some(vec![
                Track {
                    video_id: None,
                    ..track("gone")
                },
                track("aaa"),
                track("bbb"),
            ]),
        );
        let state =
            build_queue_state(&lib, &[(0, 0), (0, 1), (0, 2)], Some(2)).expect("something to save");
        assert_eq!(state.entries.len(), 2);
        assert_eq!(state.position, Some(1), "still `bbb`");
    }

    #[test]
    fn a_position_on_a_dropped_entry_lands_on_what_replaced_it() {
        assert_eq!(follow_position(Some(1), &[0, 2], 2), Some(1));
        assert_eq!(follow_position(Some(0), &[1, 2], 2), Some(0));
        // Past the end of what is left, it lands on the last entry.
        assert_eq!(follow_position(Some(5), &[0, 1], 2), Some(1));
        assert_eq!(follow_position(Some(1), &[], 0), None);
        assert_eq!(follow_position(None, &[0], 1), None);
    }

    // ── recently played ──────────────────────────────────────────────────────

    #[test]
    fn the_most_recently_played_is_first() {
        let mut history = History::default();
        assert!(history.note_track(track("aaa"), Some("PL1".into())));
        assert!(history.note_track(track("bbb"), Some("PL1".into())));
        let ids: Vec<_> = history
            .tracks()
            .iter()
            .map(|p| p.track.video_id.clone().unwrap())
            .collect();
        assert_eq!(ids, ["bbb", "aaa"]);
    }

    #[test]
    fn replaying_a_song_moves_it_rather_than_repeating_it() {
        // Otherwise an evening of one album on repeat fills the whole page
        // with the same three rows, and the cap stops meaning "a hundred
        // songs".
        let mut history = History::default();
        history.note_track(track("aaa"), None);
        history.note_track(track("bbb"), None);
        history.note_track(track("aaa"), None);
        assert_eq!(history.tracks().len(), 2);
        assert_eq!(history.tracks()[0].track.video_id.as_deref(), Some("aaa"));
    }

    #[test]
    fn a_track_with_no_video_id_is_not_kept() {
        // Nothing could play it back, and nothing could tell it from the next
        // one like it.
        let mut history = History::default();
        assert!(!history.note_track(
            Track {
                video_id: None,
                ..track("gone")
            },
            None
        ));
        assert!(history.tracks().is_empty());
    }

    #[test]
    fn the_list_stops_growing_at_the_cap() {
        let mut history = History::default();
        for i in 0..MAX_HISTORY_TRACKS + 10 {
            history.note_track(track(&format!("v{i}")), None);
        }
        assert_eq!(history.tracks().len(), MAX_HISTORY_TRACKS);
        // The newest survived and the oldest went.
        assert_eq!(
            history.tracks()[0].track.video_id.as_deref(),
            Some(format!("v{}", MAX_HISTORY_TRACKS + 9).as_str())
        );
        assert!(
            history
                .tracks()
                .iter()
                .all(|p| p.track.video_id.as_deref() != Some("v0"))
        );
    }

    #[test]
    fn a_history_survives_a_round_trip() {
        let mut history = History::default();
        history.note_track(track("aaa"), Some("PL1".into()));
        let json = serde_json::to_string_pretty(&history).expect("serialised");
        let back: History = serde_json::from_str(&json).expect("parsed");
        assert_eq!(back.tracks()[0].track.video_id.as_deref(), Some("aaa"));
        assert_eq!(back.tracks()[0].playlist_id.as_deref(), Some("PL1"));
    }

    // ── translations ─────────────────────────────────────────────────────────

    fn lines() -> Vec<String> {
        vec!["\u{4e00}".to_string(), "\u{4e8c}".to_string()]
    }

    #[test]
    fn what_was_bought_comes_back() {
        let mut saved = Translations::default();
        saved.set(7, "zh", "claude-haiku-4-5", lines());
        assert_eq!(saved.get(7, "zh").unwrap(), lines());
        assert!(saved.get(8, "zh").is_none());
    }

    #[test]
    fn a_translation_comes_back_in_the_language_it_was_stored_under() {
        let mut saved = Translations::default();
        saved.set(7, "zh", "claude-haiku-4-5", lines());
        // `lyrics.translate-to` changed between sessions.
        assert!(saved.get(7, "fr").is_none());
    }

    #[test]
    fn a_record_holds_one_translation_whichever_model_made_it() {
        // What `r` does: the redo's answer replaces what was there, so the
        // next session loads the new one. And a model swapped in `config.toml`
        // overwrites rather than accumulating a copy per model.
        let mut saved = Translations::default();
        saved.set(7, "zh", "deepseek-chat", lines());
        saved.set(8, "zh", "deepseek-chat", lines());

        let redone = vec!["\u{4e09}".to_string(), "\u{56db}".to_string()];
        saved.set(7, "zh", "claude-haiku-4-5", redone.clone());
        assert_eq!(saved.len(), 2, "one entry per record, not per model");
        assert_eq!(saved.get(7, "zh").unwrap(), redone);
        assert_eq!(saved.get(8, "zh").unwrap(), lines());
    }

    #[test]
    fn a_model_the_config_no_longer_names_is_still_a_hit() {
        // A translation belongs to the words, so switching provider does not
        // re-bill a library that has already been translated.
        let mut saved = Translations::default();
        saved.set(7, "zh", "deepseek-chat", lines());
        assert_eq!(saved.get(7, "zh").unwrap(), lines());
    }

    #[test]
    fn the_file_stops_growing_at_the_cap() {
        let mut saved = Translations::default();
        for id in 0..MAX_SAVED_TRANSLATIONS as u64 + 10 {
            // Set directly rather than through `set`, which stamps the clock.
            saved.entries.insert(
                id.to_string(),
                CachedTranslation {
                    language: "zh".to_string(),
                    model: "claude-haiku-4-5".to_string(),
                    saved_at: id,
                    lines: lines(),
                },
            );
            saved.evict();
        }
        assert_eq!(saved.len(), MAX_SAVED_TRANSLATIONS);
        assert!(saved.get(0, "zh").is_none());
        assert!(saved.get(MAX_SAVED_TRANSLATIONS as u64 + 9, "zh").is_some());
    }

    #[test]
    fn a_translations_file_survives_a_round_trip() {
        let mut saved = Translations::default();
        saved.set(7, "zh", "claude-haiku-4-5", lines());
        let json = serde_json::to_string_pretty(&saved).expect("serialised");
        let back: Translations = serde_json::from_str(&json).expect("parsed");
        assert_eq!(back.get(7, "zh").unwrap(), lines());
    }
}
