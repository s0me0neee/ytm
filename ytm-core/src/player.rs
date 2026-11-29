//! Queue and playback orchestration — the UI-agnostic controller extracted
//! from the TUI's event handlers. Owns an [`AudioEngine`] and the playback
//! queue; takes a [`Library`] reference wherever it needs to resolve a
//! `(playlist_idx, song_idx)` pair to an actual track.

use rand::seq::SliceRandom;

use crate::library::Library;
use crate::playback::{AudioEngine, AudioState, Cmd};

/// A track's position within a [`Library`]: `(playlist_idx, song_idx)`.
pub type TrackRef = (usize, usize);

/// How far into a track `previous` still means "the track before this one"
/// rather than "restart this one". See [`Player::restart_or_previous`].
const RESTART_WINDOW_SECS: f64 = 3.0;

/// How many tracks the synthetic search playlist may hold before
/// [`Player::prune_search_history`] empties it.
pub const MAX_SEARCH_TRACKS: usize = 128;

/// Whether a `previous` press should step back a track rather than restart the
/// one playing.
///
/// The test is where playback *is*, not how fast the button was pressed — which
/// is what makes a run of presses walk back through the queue. The first press
/// restarts and so leaves the position at zero, so every press after it steps
/// back, at whatever speed the user gets round to it.
///
/// `loading` counts as the start: between tracks there is no position yet, and
/// the audio thread can be a tick behind in reporting the new one.
fn should_step_back(elapsed: f64, loading: bool) -> bool {
    loading || elapsed < RESTART_WINDOW_SECS
}

/// `queue` with every entry put through `f`, dropping the ones it has no
/// answer for, and `pos` still pointing at the entry it pointed at.
///
/// Split out of [`Player::remap_refs`] for the same reason [`reorder_to`] is
/// split out — constructing a [`Player`] boots libmpv — and the position
/// arithmetic is the part worth testing: an entry dropped from *before* the
/// current one shifts it back, and the current one being dropped leaves the
/// position on whatever has moved up into its place.
fn remap_queue(
    queue: &[TrackRef],
    pos: Option<usize>,
    mut f: impl FnMut(TrackRef) -> Option<TrackRef>,
) -> (Vec<TrackRef>, Option<usize>) {
    let mut out = Vec::with_capacity(queue.len());
    let mut pos = pos;
    for (i, entry) in queue.iter().enumerate() {
        if let Some(mapped) = f(*entry) {
            out.push(mapped);
        } else if let Some(p) = pos.as_mut()
            && i < *p
        {
            *p -= 1;
        }
    }
    let pos = match pos {
        // An empty queue has no position, however far the old one had got.
        Some(_) if out.is_empty() => None,
        Some(p) => Some(p.min(out.len() - 1)),
        None => None,
    };
    (out, pos)
}

/// `current`, put back into the relative order `saved` had it in.
///
/// Split out from [`Player::restore_order`] because constructing a [`Player`]
/// boots libmpv, which a unit test has no business doing.
fn reorder_to(saved: &[TrackRef], mut current: Vec<TrackRef>) -> Vec<TrackRef> {
    let mut out = Vec::with_capacity(current.len());
    for entry in saved {
        if let Some(i) = current.iter().position(|e| e == entry) {
            out.push(current.remove(i));
        }
    }
    out.extend(current); // queued while shuffled — no old place to return to
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlayMode {
    Cycle,
    Single,
    Shuffle,
}

impl PlayMode {
    #[must_use]
    pub fn next(self) -> Self {
        match self {
            Self::Cycle => Self::Single,
            Self::Single => Self::Shuffle,
            Self::Shuffle => Self::Cycle,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Cycle => "↺ Cycle",
            Self::Single => "⊙ Single",
            Self::Shuffle => "⇌ Shuffle",
        }
    }
}

/// What happened as a result of [`Player::append_to_queue`].
pub enum AppendOutcome {
    /// Nothing was playing, so the appended track started immediately.
    StartedPlaying { track: TrackRef, queue_len: usize },
    /// Something was already playing; the track was appended at `queue_len`
    /// (its 1-based position, since it was pushed onto the end).
    Queued { queue_len: usize },
}

/// What happened as a result of [`Player::remove_from_queue`].
pub enum RemoveOutcome {
    /// The removed entry wasn't the one playing — no playback change.
    Unaffected,
    /// The removed entry was playing and the queue is now empty — stopped.
    Stopped,
    /// The removed entry was playing; playback switched to this track.
    Switched { track: TrackRef },
}

pub struct Player {
    audio: AudioEngine,
    queue: Vec<TrackRef>,
    /// The order the queue was in before Shuffle rearranged it, so leaving
    /// Shuffle can put it back. `None` whenever the queue is already in the
    /// order the user built.
    unshuffled: Option<Vec<TrackRef>>,
    queue_pos: Option<usize>,
    mode: PlayMode,
    playing: Option<TrackRef>,
    /// True once playback has actually been started (vs. a queue restored
    /// from disk, where `playing` is set but audio hasn't been asked to play
    /// yet — see [`Player::restore`]).
    playback_started: bool,
    volume: u8,
    muted: bool,
    pre_mute_vol: u8,
    /// Bumped on every change to the queue's contents or order. A UI that
    /// derives something from the queue — the filtered view, say — can tell
    /// whether its answer still holds without walking the queue to find out.
    revision: u64,
    /// Downloaded songs' files, by video id.
    local: std::collections::HashMap<String, std::path::PathBuf>,
    /// Online, play a downloaded song from its file rather than stream it.
    play_downloads: bool,
    /// No network this session: a download is the only way to play anything.
    offline: bool,
}

/// Where a song plays from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    File(std::path::PathBuf),
    /// Streamed, with the file to fall back on if the stream can't be had.
    Stream(Option<std::path::PathBuf>),
    /// Offline with nothing downloaded: not playable.
    Unavailable,
}

/// The choice [`Player`] makes for each song, apart so it can be tested without mpv.
#[must_use]
pub fn source(file: Option<&std::path::Path>, play_downloads: bool, offline: bool) -> Source {
    match file {
        Some(f) if offline || play_downloads => Source::File(f.to_path_buf()),
        Some(f) => Source::Stream(Some(f.to_path_buf())),
        None if offline => Source::Unavailable,
        None => Source::Stream(None),
    }
}

impl Player {
    /// `rt` is the app's runtime, borrowed by [`AudioEngine`]'s resolve
    /// threads. `cfg` is the frontend's [`crate::config::Audio`], which is
    /// read once at startup and describes the output stage — so both
    /// frontends get the same signal path from the same file rather than each
    /// configuring mpv for itself.
    pub fn new(rt: tokio::runtime::Handle, cfg: crate::config::Audio) -> Self {
        let audio = AudioEngine::new(rt, cfg);
        audio.send(Cmd::Volume(80));
        Self {
            audio,
            queue: Vec::new(),
            unshuffled: None,
            queue_pos: None,
            mode: PlayMode::Cycle,
            playing: None,
            playback_started: false,
            volume: 80,
            muted: false,
            pre_mute_vol: 80,
            revision: 0,
            local: std::collections::HashMap::new(),
            play_downloads: true,
            offline: false,
        }
    }

    // ── downloads ────────────────────────────────────────────────────────────

    /// Every downloaded song's file, replacing what was known.
    pub fn set_downloads(
        &mut self,
        files: std::collections::HashMap<String, crate::download::Local>,
    ) {
        self.local.clear();
        for (id, local) in files {
            self.set_download(&id, Some(local));
        }
    }

    /// One song downloaded, or (`None`) its download deleted.
    pub fn set_download(&mut self, video_id: &str, file: Option<crate::download::Local>) {
        match file {
            // The loudness goes to the engine, the one place it is read.
            Some(f) => {
                if let Some(lufs) = f.loudness {
                    self.audio.remember_loudness(video_id, lufs);
                }
                self.local.insert(video_id.to_string(), f.path);
            }
            None => {
                self.local.remove(video_id);
            }
        }
    }

    pub const fn set_play_downloads(&mut self, on: bool) {
        self.play_downloads = on;
    }

    #[must_use]
    pub const fn play_downloads(&self) -> bool {
        self.play_downloads
    }

    pub const fn set_offline(&mut self, offline: bool) {
        self.offline = offline;
    }

    #[must_use]
    pub const fn is_offline(&self) -> bool {
        self.offline
    }

    /// Where `video_id` would play from now.
    #[must_use]
    pub fn source_of(&self, video_id: &str) -> Source {
        let file = self
            .local
            .get(video_id)
            .map(std::path::PathBuf::as_path)
            .filter(|f| f.is_file());
        source(file, self.play_downloads, self.offline)
    }

    // ── accessors ────────────────────────────────────────────────────────────

    pub fn audio_state(&self) -> AudioState {
        self.audio.state()
    }

    /// Signalled when playback changes in a way worth redrawing for. See
    /// [`AudioEngine::changed`] for what that does and does not include.
    #[must_use]
    pub fn changed(&self) -> std::sync::Arc<tokio::sync::Notify> {
        self.audio.changed()
    }

    pub fn queue(&self) -> &[TrackRef] {
        &self.queue
    }

    pub fn queue_position(&self) -> Option<usize> {
        self.queue_pos
    }

    /// Changes whenever [`Player::queue`] would return something different.
    pub fn queue_revision(&self) -> u64 {
        self.revision
    }

    pub fn playing(&self) -> Option<TrackRef> {
        self.playing
    }

    pub fn playback_started(&self) -> bool {
        self.playback_started
    }

    pub fn mode(&self) -> PlayMode {
        self.mode
    }

    pub fn volume(&self) -> u8 {
        self.volume
    }

    pub fn is_muted(&self) -> bool {
        self.muted
    }

    /// The volume to persist across runs: while muted this is the pre-mute
    /// level, so quitting muted doesn't save a level of 0.
    pub fn effective_volume(&self) -> u8 {
        if self.muted {
            self.pre_mute_vol
        } else {
            self.volume
        }
    }

    // ── playback ─────────────────────────────────────────────────────────────

    /// Warm the CDN URL cache for `video_id` ahead of an expected `play`/`resume`.
    pub fn prefetch(&self, video_id: &str) {
        // A file needs no URL, and offline there is nothing to resolve one with.
        if !video_id.is_empty() && matches!(self.source_of(video_id), Source::Stream(_)) {
            self.audio.send(Cmd::Prefetch(video_id.to_string()));
        }
    }

    /// Called when the user explicitly selects a song. Always rebuilds the
    /// queue for `pl_idx` in the current mode, then plays `song_idx`.
    pub fn play(&mut self, library: &Library, pl_idx: usize, song_idx: usize) {
        self.build_queue(library, pl_idx, song_idx);
        self.do_play(library, pl_idx, song_idx);
    }

    /// Toggles pause/resume, unless audio is still loading. Returns `true` if
    /// a command was actually sent.
    pub fn toggle_pause(&self) -> bool {
        let ast = self.audio.state();
        if ast.loading {
            return false;
        }
        self.audio
            .send(if ast.paused { Cmd::Resume } else { Cmd::Pause });
        true
    }

    /// Pauses or resumes explicitly. Unlike [`Player::toggle_pause`] this is
    /// idempotent, which is what MPRIS's separate `Pause`/`Play` calls need —
    /// pressing pause twice must not resume. Returns `true` if a command was
    /// actually sent.
    pub fn set_paused(&self, paused: bool) -> bool {
        let ast = self.audio.state();
        if ast.loading || ast.paused == paused {
            return false;
        }
        self.audio
            .send(if paused { Cmd::Pause } else { Cmd::Resume });
        true
    }

    /// Play/pause on one key: resumes, pauses, or — for a queue restored from
    /// disk that hasn't been started yet — begins playback.
    pub fn play_pause(&mut self, library: &Library) {
        if self.playing.is_none() {
            return;
        }
        if self.playback_started {
            self.toggle_pause();
        } else {
            self.start_current(library);
        }
    }

    /// Resumes, or starts a restored queue. Never pauses — see
    /// [`Player::set_paused`] for why that matters.
    pub fn resume(&mut self, library: &Library) {
        if self.playing.is_none() {
            return;
        }
        if self.playback_started {
            self.set_paused(false);
        } else {
            self.start_current(library);
        }
    }

    /// Stops playback but keeps the queue and its position, so a later
    /// [`Player::resume`] picks the same track up from the start. That is what
    /// MPRIS `Stop` means, as opposed to the queue-emptying stop in
    /// [`Player::remove_from_queue`].
    pub fn stop(&mut self) {
        self.audio.send(Cmd::Stop);
        self.playback_started = false;
    }

    pub fn seek(&self, delta_secs: f64) {
        self.audio.send(Cmd::Seek(delta_secs));
    }

    /// Seeks to an absolute position. MPRIS's `SetPosition` is absolute, and
    /// rounding it into a relative hop would cost up to half a second.
    pub fn seek_to(&self, secs: f64) {
        self.audio.send(Cmd::SeekAbs(secs.max(0.0)));
    }

    /// The output stage, changed while running: limiter, normalising, Premium streaming.
    pub fn set_audio(&self, cfg: crate::config::Audio) {
        self.audio.send(Cmd::Audio(cfg));
    }

    /// The signed-in client each song's loudness is asked for through.
    pub fn set_client(&self, client: std::sync::Arc<ytmusicapi::YTMusicClient>) {
        self.audio.set_client(client);
    }

    /// Sets the volume (0-100) and clears mute.
    pub fn set_volume(&mut self, volume: u8) {
        self.muted = false;
        self.volume = volume.min(100);
        self.audio.send(Cmd::Volume(self.volume));
    }

    /// Adjusts the volume by `delta` (clamped to 0-100) and clears mute.
    pub fn adjust_volume(&mut self, delta: i8) {
        let next = if delta >= 0 {
            self.volume.saturating_add(delta.unsigned_abs())
        } else {
            self.volume.saturating_sub(delta.unsigned_abs())
        };
        self.set_volume(next.min(100));
    }

    pub fn toggle_mute(&mut self) {
        if self.muted {
            self.muted = false;
            self.volume = self.pre_mute_vol;
        } else {
            self.pre_mute_vol = self.volume;
            self.muted = true;
            self.volume = 0;
        }
        self.audio.send(Cmd::Volume(self.volume));
    }

    /// Empties the synthetic search playlist once it has grown past
    /// [`MAX_SEARCH_TRACKS`], and only while nothing points into it. Answers
    /// whether it actually cleared, since a caller with derived state keyed on
    /// that playlist has to drop it.
    ///
    /// Every track played from search is filed there and nothing ever takes
    /// one out again, so a long session searching around accumulates all of
    /// them. Dropping any *one* is not possible: a [`TrackRef`] is a position,
    /// so removing a track renumbers the ones after it and the queue quietly
    /// changes meaning. Emptying the lot when no reference points there at all
    /// has no such problem, and that state comes round often — playing
    /// anything from the library is enough.
    ///
    /// Lives here rather than in either frontend because it is policy over a
    /// `Library` and a `Player` and nothing else, and there are two frontends
    /// now. It was the TUI's alone, which is why the GUI grew the search
    /// playlist for the life of the process — in the frontend more likely to
    /// be left open all day.
    pub fn prune_search_history(&self, library: &mut Library) -> bool {
        let Some(pl) = library.find_playlist_index(Library::SEARCH_PLAYLIST_ID) else {
            return false;
        };
        if library.songs(pl).len() <= MAX_SEARCH_TRACKS {
            return false;
        }
        let referenced = self.playing.is_some_and(|(p, _)| p == pl)
            || self.queue.iter().any(|&(p, _)| p == pl)
            // The order Shuffle is holding is a set of positions too, and it
            // outlives the queue's current contents.
            || self
                .unshuffled
                .as_ref()
                .is_some_and(|u| u.iter().any(|&(p, _)| p == pl));
        if referenced {
            return false;
        }
        library.clear_search_playlist();
        true
    }

    pub fn cycle_mode(&mut self) {
        self.set_mode(self.mode.next());
    }

    /// Switches directly to `mode`, reordering the live queue to match. MPRIS
    /// addresses the same three states as an orthogonal `LoopStatus` plus
    /// `Shuffle`, so it needs to name one rather than step through them.
    pub fn set_mode(&mut self, mode: PlayMode) {
        if mode == self.mode {
            return;
        }
        let old = std::mem::replace(&mut self.mode, mode);
        self.sync_queue_to_mode(old);
    }

    /// Step through the queue by `delta` positions and play.
    pub fn advance(&mut self, library: &Library, delta: i64) {
        let n = self.queue.len();
        if n == 0 {
            return;
        }
        let pos = self
            .queue_pos
            .and_then(|p| stepped(p, delta, n))
            .unwrap_or(0);
        let Some(&(pl, song)) = self.queue.get(pos) else {
            return;
        };
        self.queue_pos = Some(pos);
        log::info!("advance_queue: delta={delta} pos={pos} pl={pl} song={song}");
        self.do_play(library, pl, song);
    }

    /// Jump directly to an absolute queue position and play it (e.g. Enter on
    /// an already-highlighted row in the queue panel — no wraparound math).
    pub fn jump_to(&mut self, library: &Library, q_pos: usize) {
        let Some(&(pl, song)) = self.queue.get(q_pos) else {
            return;
        };
        self.queue_pos = Some(q_pos);
        self.do_play(library, pl, song);
    }

    pub fn next(&mut self, library: &Library) {
        self.advance(library, 1);
    }

    pub fn prev(&mut self, library: &Library) {
        self.advance(library, -1);
    }

    /// What a previous-track button does in most players: a press part-way
    /// through a track restarts it, and a press at the start steps back a
    /// track.
    ///
    /// Since the restart leaves playback at zero, a run of presses walks back
    /// through the queue one track at a time — first press to the top of this
    /// one, then one track per press after that — with no timing to get right.
    ///
    /// Returns `true` if playback moved to a different track.
    pub fn restart_or_previous(&mut self, library: &Library) -> bool {
        // Nothing has been handed to mpv yet — a queue restored from disk has
        // no "beginning of this track" to return to, so the press should move.
        if !self.playback_started {
            self.prev(library);
            return true;
        }

        let ast = self.audio.state();
        if should_step_back(ast.elapsed, ast.loading) {
            self.prev(library);
            true
        } else {
            self.seek_to(0.0);
            false
        }
    }

    /// Call once per tick. Advances (or replays, in `Single` mode) when the
    /// current track finished naturally. Returns `true` if playback changed.
    pub fn handle_song_end(&mut self, library: &Library) -> bool {
        if !self.audio.take_song_ended() {
            return false;
        }
        match self.mode {
            PlayMode::Single => {
                if let Some((pl, song)) = self.playing {
                    self.do_play(library, pl, song);
                }
            }
            PlayMode::Cycle | PlayMode::Shuffle => self.advance(library, 1),
        }
        true
    }

    // ── queue editing ────────────────────────────────────────────────────────

    /// Appends `(pl_idx, song_idx)` to the end of the queue. Works across
    /// playlists — only [`Player::play`] rebuilds/replaces the queue.
    pub fn append_to_queue(
        &mut self,
        library: &Library,
        pl_idx: usize,
        song_idx: usize,
    ) -> AppendOutcome {
        self.queue.push((pl_idx, song_idx));
        self.revision += 1;
        let queue_len = self.queue.len();
        log::info!("append_to_queue: pl={pl_idx} song={song_idx} queue_len={queue_len}");

        if self.playing.is_none() {
            self.queue_pos = Some(queue_len - 1);
            self.do_play(library, pl_idx, song_idx);
            AppendOutcome::StartedPlaying {
                track: (pl_idx, song_idx),
                queue_len,
            }
        } else {
            AppendOutcome::Queued { queue_len }
        }
    }

    /// Inserts `(pl_idx, song_idx)` directly after whatever is playing, so it
    /// is the next thing heard rather than the last — "Play Next" against
    /// [`Player::append_to_queue`]'s "Play Last".
    ///
    /// Inserting *before* `queue_pos` would shift the playing entry's own
    /// index out from under it, so the insertion point is always one past it;
    /// with nothing playing there is no "next" to be ahead of and this is an
    /// append.
    pub fn insert_next(
        &mut self,
        library: &Library,
        pl_idx: usize,
        song_idx: usize,
    ) -> AppendOutcome {
        let Some(pos) = self.queue_pos else {
            return self.append_to_queue(library, pl_idx, song_idx);
        };
        let at = (pos + 1).min(self.queue.len());
        self.queue.insert(at, (pl_idx, song_idx));
        self.revision += 1;
        let queue_len = self.queue.len();
        log::info!("insert_next: pl={pl_idx} song={song_idx} at={at} queue_len={queue_len}");

        if self.playing.is_none() {
            self.queue_pos = Some(at);
            self.do_play(library, pl_idx, song_idx);
            AppendOutcome::StartedPlaying {
                track: (pl_idx, song_idx),
                queue_len,
            }
        } else {
            AppendOutcome::Queued { queue_len }
        }
    }

    /// Replaces the queue with one track and plays it — the start of a radio,
    /// whose pages arrive afterwards through [`Player::append_many`]. A seed
    /// already playing carries on rather than starting over.
    pub fn play_seed(&mut self, library: &Library, pl_idx: usize, song_idx: usize) {
        self.queue = vec![(pl_idx, song_idx)];
        self.queue_pos = Some(0);
        self.unshuffled = matches!(self.mode, PlayMode::Shuffle).then(|| self.queue.clone());
        self.revision += 1;
        log::info!("play_seed: pl={pl_idx} song={song_idx}");
        if self.playing == Some((pl_idx, song_idx)) && self.playback_started {
            return;
        }
        self.do_play(library, pl_idx, song_idx);
    }

    /// Replaces the queue with `refs` and plays the one at `start` — an album
    /// or a list of results played from one of its rows. Shuffles as
    /// [`Player::play`] does.
    pub fn play_list(&mut self, library: &Library, refs: Vec<TrackRef>, start: usize) {
        let Some(&first) = refs.get(start) else {
            return;
        };
        self.queue = refs;
        self.revision += 1;
        self.unshuffled = None;
        if matches!(self.mode, PlayMode::Shuffle) {
            self.unshuffled = Some(self.queue.clone());
            self.queue.shuffle(&mut rand::rng());
        }
        self.queue_pos = self.queue.iter().position(|&r| r == first);
        log::info!("play_list: n={} start={start}", self.queue.len());
        self.do_play(library, first.0, first.1);
    }

    /// Appends a batch, as one revision — a radio page is twenty-odd entries
    /// and each revision is a queue redraw in both frontends. Starts playing
    /// the first of them when nothing is playing, as a single append does.
    pub fn append_many(&mut self, library: &Library, refs: &[TrackRef]) {
        let Some(&first) = refs.first() else { return };
        let start = self.queue.len();
        self.queue.extend_from_slice(refs);
        self.revision += 1;
        log::info!(
            "append_many: {} entries, queue_len={}",
            refs.len(),
            self.queue.len()
        );
        if self.playing.is_none() {
            self.queue_pos = Some(start);
            self.do_play(library, first.0, first.1);
        }
    }

    /// How many queue entries are left after the one playing. What a radio
    /// reads to decide it is running low — see `radio::needs_refill`.
    ///
    /// Counts to the end of the queue, not round it: `Cycle` wraps, but a
    /// station that has reached its end should grow rather than start over.
    #[must_use]
    pub fn remaining(&self) -> usize {
        remaining_after(self.queue.len(), self.queue_pos)
    }

    /// The entries after the one playing, at most `n` of them, in play order.
    /// The "up next" line in both frontends' player bars.
    #[must_use]
    pub fn upcoming(&self, n: usize) -> &[TrackRef] {
        let (from, to) = upcoming_range(self.queue.len(), self.queue_pos, n);
        self.queue.get(from..to).unwrap_or_default()
    }

    /// Empties the queue and stops playback. The queue is the only thing that
    /// says what to play next, so clearing it and carrying on playing would
    /// leave the player with a track it could not advance from.
    pub fn clear_queue(&mut self) {
        self.stop();
        // Kept, it was a track with no queue entry: `a` queued without
        // starting it, and Space played the cleared track back.
        self.playing = None;
        self.queue.clear();
        self.queue_pos = None;
        self.unshuffled = None;
        self.revision += 1;
        log::info!("clear_queue: queue emptied");
    }

    /// Removes the entry at `q_pos` and fixes up `queue_pos`. If the removed
    /// entry was currently playing, immediately switches to whatever
    /// `queue_pos` now points at (or stops if the queue became empty).
    pub fn remove_from_queue(&mut self, library: &Library, q_pos: usize) -> RemoveOutcome {
        if q_pos >= self.queue.len() {
            return RemoveOutcome::Unaffected;
        }

        let was_playing = self.queue_pos == Some(q_pos);

        self.queue.remove(q_pos);
        self.revision += 1;
        log::info!(
            "remove_from_queue: removed q_pos={q_pos} remaining={}",
            self.queue.len()
        );

        // `checked_sub` rather than `- 1`, which also folds in what used to be
        // a separate arm for emptying the last entry: with the queue empty
        // `p >= len` is true for every `p`, and `0.checked_sub(1)` is the
        // `None` that arm returned. The invariants say a `queue_pos` past the
        // end cannot happen otherwise -- but "the invariant holds" is the
        // reasoning that turns an underflow into a wrapping index rather than
        // a compile error, and `None` is the right answer either way.
        self.queue_pos = match self.queue_pos {
            None => None,
            Some(p) if p >= self.queue.len() => self.queue.len().checked_sub(1),
            Some(p) if p > q_pos => p.checked_sub(1),
            Some(p) => Some(p),
        };

        if !was_playing {
            return RemoveOutcome::Unaffected;
        }

        match self.queue_pos {
            None => {
                self.audio.send(Cmd::Stop);
                self.playing = None;
                log::info!("remove_from_queue: queue empty — stopped playback");
                RemoveOutcome::Stopped
            }
            Some(pos) => {
                let Some(&(pl, song)) = self.queue.get(pos) else {
                    return RemoveOutcome::Unaffected;
                };
                log::info!("remove_from_queue: switching to pl={pl} song={song}");
                self.do_play(library, pl, song);
                RemoveOutcome::Switched { track: (pl, song) }
            }
        }
    }

    /// Rewrites every reference this player holds through `f`, dropping the
    /// queue entries it answers `None` for.
    ///
    /// A [`TrackRef`] is a *position*, not an identity, so anything that
    /// re-orders a playlist under it silently changes what the queue means.
    /// That happens for real: adding a track to Liked Music puts it at the
    /// *top*, so refetching that playlist moves every song down one, and a
    /// queue nobody touched would come back playing the track before the one
    /// it was on. Following a track across the change needs video ids, which
    /// belong to the library rather than here — so the caller answers "where
    /// did this one go" and this applies the answer to the queue, to the order
    /// Shuffle is holding for later, and to what is playing.
    ///
    /// `f` should be total for the playing reference; a caller that cannot
    /// find that track anywhere can always file it under the search playlist.
    /// Answering `None` for it leaves audio running with nothing on screen
    /// claiming to be playing, which is why it is logged.
    pub fn remap_refs(&mut self, mut f: impl FnMut(TrackRef) -> Option<TrackRef>) {
        let dropped = self.queue.len();
        let (queue, pos) = remap_queue(&self.queue, self.queue_pos, &mut f);
        let dropped = dropped - queue.len();
        self.queue = queue;
        self.queue_pos = pos;
        self.revision += 1;

        if let Some(saved) = self.unshuffled.take() {
            self.unshuffled = Some(saved.into_iter().filter_map(&mut f).collect());
        }
        if let Some(current) = self.playing {
            self.playing = f(current);
            if self.playing.is_none() {
                log::warn!("remap_refs: the playing track is no longer anywhere in the library");
            }
        }
        if dropped > 0 {
            log::info!("remap_refs: {dropped} queue entries no longer exist");
        }
    }

    // ── persistence glue ─────────────────────────────────────────────────────

    /// Restores a previously-saved queue without starting audio: sets the
    /// queue and current position, and warms the CDN cache for the current
    /// track. Call [`Player::start_current`] (e.g. on the user's first
    /// play/pause keypress) to actually begin playback.
    ///
    /// Declines, answering `false`, once the user has queued or played
    /// anything: the saved queue resolves only as its playlists load, and
    /// replacing what is playing by then left mpv on one song and the
    /// interface on another.
    pub fn restore(
        &mut self,
        library: &Library,
        queue: Vec<TrackRef>,
        position: Option<usize>,
    ) -> bool {
        if !self.queue.is_empty() || self.playing.is_some() {
            log::info!("restore: declined, a queue was started before it resolved");
            return false;
        }
        self.queue = queue;
        self.revision += 1;
        // Saved as it was last seen, shuffled or not — that order is the one to
        // keep, and there is no earlier one to return to.
        self.unshuffled = None;
        self.queue_pos = position;
        self.playback_started = false;

        let Some(&track) = position.and_then(|pos| self.queue.get(pos)) else {
            return true;
        };
        self.playing = Some(track);
        if let Some(video_id) = library
            .track(track.0, track.1)
            .and_then(|t| t.video_id.as_deref())
        {
            self.prefetch(video_id);
        }
        log::info!("restore: len={} pos={:?}", self.queue.len(), self.queue_pos);
        true
    }

    /// Starts playback of the currently-selected track. Used after
    /// [`Player::restore`], when [`Player::playback_started`] is still false.
    pub fn start_current(&mut self, library: &Library) {
        if let Some((pl, song)) = self.playing {
            self.do_play(library, pl, song);
        }
    }

    // ── internal ─────────────────────────────────────────────────────────────

    /// Build (or rebuild) the playback queue for `pl_idx`. In Shuffle mode
    /// the order is randomised; `start_song` marks the current position
    /// regardless of order.
    fn build_queue(&mut self, library: &Library, pl_idx: usize, start_song: usize) {
        let n = library.songs(pl_idx).len();
        self.queue = (0..n).map(|i| (pl_idx, i)).collect();
        self.revision += 1;
        // Whatever order the last queue was in has just been thrown away with
        // it; this playlist's own is the one to come back to.
        self.unshuffled = None;
        if matches!(self.mode, PlayMode::Shuffle) {
            self.unshuffled = Some(self.queue.clone());
            self.queue.shuffle(&mut rand::rng());
        }
        self.queue_pos = self
            .queue
            .iter()
            .position(|&(p, s)| p == pl_idx && s == start_song);
        log::info!(
            "build_queue: pl={pl_idx} n={n} mode={} pos={:?}",
            self.mode.label(),
            self.queue_pos
        );
    }

    /// Send the audio command and update playing state — does not touch the queue.
    fn do_play(&mut self, library: &Library, pl_idx: usize, song_idx: usize) {
        let Some(track) = library.track(pl_idx, song_idx) else {
            log::warn!("do_play: no track at pl={pl_idx} song={song_idx}");
            return;
        };
        let video_id = track.video_id.clone();
        log::info!("do_play: pl={pl_idx} song={song_idx} videoId={video_id:?}");
        match video_id {
            Some(id) if !id.is_empty() => {
                log::info!(
                    "playing: {} — https://music.youtube.com/watch?v={id}",
                    track.title.as_deref().unwrap_or("(untitled)")
                );
                // Before the command, not with it: the caller reads the audio
                // state again within microseconds and the audio thread will
                // not have woken. See [`AudioEngine::begin_track`].
                self.audio.begin_track(&id);
                match self.source_of(&id) {
                    Source::File(f) => self.audio.send(Cmd::PlayFile(id, f)),
                    Source::Stream(fallback) => self.audio.send(Cmd::Play(id, fallback)),
                    // Reached by skipping onto a song that isn't downloaded;
                    // the frontends list none offline, so this is a safety net.
                    Source::Unavailable => {
                        log::warn!("do_play: offline and {id} isn't downloaded — not played");
                        self.audio
                            .set_error("Not downloaded — unavailable offline".to_string());
                    }
                }
                self.audio.send(Cmd::Volume(self.volume));
            }
            _ => log::warn!("do_play: videoId missing — no Play sent"),
        }
        self.playing = Some((pl_idx, song_idx));
        self.playback_started = true;
        self.prefetch_upcoming(library);
    }

    /// Prefetch the next song in the queue so it starts instantly when needed.
    fn prefetch_upcoming(&self, library: &Library) {
        let n = self.queue.len();
        if n == 0 {
            return;
        }
        let Some(p) = self.queue_pos else { return };
        let next_pos = (p + 1) % n;
        let Some(&(pl, next_song)) = self.queue.get(next_pos) else {
            return;
        };
        if let Some(id) = library
            .track(pl, next_song)
            .and_then(|t| t.video_id.as_deref())
        {
            self.prefetch(id);
        }
    }

    /// Called after `self.mode` is updated. Reorders the live queue so that
    /// Shuffle gives a random order and Cycle/Single give back the order the
    /// queue had before it. `queue_pos` is re-pinned to the currently playing
    /// song so playback state stays consistent.
    fn sync_queue_to_mode(&mut self, old_mode: PlayMode) {
        self.revision += 1;
        match (old_mode, self.mode) {
            (_, PlayMode::Shuffle) => {
                self.unshuffled = Some(self.queue.clone());
                self.queue.shuffle(&mut rand::rng());
            }
            (PlayMode::Shuffle, _) => self.restore_order(),
            _ => {} // Single <-> Cycle switch doesn't need a reorder
        }
        if let Some((song_pl, song)) = self.playing {
            self.queue_pos = self
                .queue
                .iter()
                .position(|&(p, s)| p == song_pl && s == song);
        }
    }

    /// Puts the queue back the way it was before Shuffle.
    ///
    /// Sorting instead — which is what this used to do — quietly rewrote a
    /// queue built by hand with `a` into playlist-and-track-index order, so
    /// pressing `t` round the cycle destroyed an order the user had chosen
    /// deliberately. It also cannot be right across playlists, where the index
    /// pairs say nothing about the order anything was added in.
    ///
    /// The queue can be *edited* while shuffled, so the saved order is a
    /// guide rather than a replacement: entries still present come back in
    /// their old relative order, and anything appended since follows in the
    /// order it was appended. Positions are matched one for one, so a track
    /// queued twice keeps both of its places.
    fn restore_order(&mut self) {
        let Some(saved) = self.unshuffled.take() else {
            return;
        };
        self.queue = reorder_to(&saved, std::mem::take(&mut self.queue));
    }
}

/// `pos` moved `delta` places round a queue of `len`, wrapping at both ends.
fn stepped(pos: usize, delta: i64, len: usize) -> Option<usize> {
    let len = i64::try_from(len).ok().filter(|&l| l > 0)?;
    let moved = i64::try_from(pos).ok()?.checked_add(delta)?;
    usize::try_from(moved.rem_euclid(len)).ok()
}

/// Entries after `pos` in a queue of `len`; all of them when nothing plays.
fn remaining_after(len: usize, pos: Option<usize>) -> usize {
    pos.map_or(len, |p| len.saturating_sub(p.saturating_add(1)))
}

/// The in-bounds slice range of at most `n` entries after `pos`.
fn upcoming_range(len: usize, pos: Option<usize>, n: usize) -> (usize, usize) {
    let from = pos.map_or(0, |p| p.saturating_add(1)).min(len);
    (from, from.saturating_add(n).min(len))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_download_plays_from_disk_unless_streaming_was_chosen() {
        let f = std::path::Path::new("/m/a.opus");
        assert_eq!(source(Some(f), true, false), Source::File(f.to_path_buf()));
        // Streaming by choice keeps the file to fall back on.
        assert_eq!(
            source(Some(f), false, false),
            Source::Stream(Some(f.to_path_buf()))
        );
        assert_eq!(source(None, true, false), Source::Stream(None));
    }

    #[test]
    fn offline_only_a_download_plays_whatever_was_chosen() {
        let f = std::path::Path::new("/m/a.opus");
        assert_eq!(source(Some(f), false, true), Source::File(f.to_path_buf()));
        assert_eq!(source(None, true, true), Source::Unavailable);
    }

    #[test]
    fn remaining_counts_what_is_left_after_the_playing_entry() {
        assert_eq!(remaining_after(10, Some(7)), 2);
        assert_eq!(remaining_after(10, Some(9)), 0);
        assert_eq!(remaining_after(10, None), 10);
        // A position left past the end by a removal is not an underflow.
        assert_eq!(remaining_after(3, Some(8)), 0);
    }

    #[test]
    fn upcoming_stays_in_bounds_at_either_end() {
        assert_eq!(upcoming_range(10, Some(2), 3), (3, 6));
        assert_eq!(upcoming_range(10, Some(8), 3), (9, 10));
        assert_eq!(upcoming_range(10, Some(9), 3), (10, 10));
        assert_eq!(upcoming_range(10, None, 3), (0, 3));
        assert_eq!(upcoming_range(0, None, 3), (0, 0));
    }

    #[test]
    fn stepping_wraps_round_both_ends() {
        assert_eq!(stepped(9, 1, 10), Some(0));
        assert_eq!(stepped(0, -1, 10), Some(9));
        assert_eq!(stepped(3, -14, 10), Some(9));
        assert_eq!(stepped(0, 1, 0), None);
    }

    /// Only the decision is tested here: building a [`Player`] would boot
    /// libmpv, which is not something a unit test should need.
    #[test]
    fn a_press_part_way_through_restarts_the_track() {
        assert!(!should_step_back(61.5, false));
        // The boundary belongs to the restart, so the window reads as the
        // half-open [0, 3s) the constant describes.
        assert!(!should_step_back(RESTART_WINDOW_SECS, false));
    }

    #[test]
    fn a_press_at_the_start_steps_back_a_track() {
        assert!(should_step_back(0.0, false));
        assert!(should_step_back(RESTART_WINDOW_SECS - 0.001, false));
    }

    /// The point of the whole thing: the restart leaves playback at zero, so
    /// the press after it steps back — and so does the one after that, however
    /// long the user takes over it.
    #[test]
    fn every_press_after_the_restart_steps_back_again() {
        assert!(!should_step_back(48.0, false)); // press 1 — restarts
        assert!(should_step_back(0.0, false)); // press 2 — back a track
        assert!(should_step_back(0.0, false)); // press 3 — back another
    }

    /// A track change leaves the audio thread a tick behind in reporting the
    /// new position, so without this a fast press would read the *old* track's
    /// elapsed and restart instead of stepping back.
    #[test]
    fn a_track_still_loading_counts_as_the_start() {
        assert!(should_step_back(203.0, true));
    }

    #[test]
    fn play_mode_cycles_through_all_three_and_back() {
        assert_eq!(PlayMode::Cycle.next(), PlayMode::Single);
        assert_eq!(PlayMode::Single.next(), PlayMode::Shuffle);
        assert_eq!(PlayMode::Shuffle.next(), PlayMode::Cycle);
    }

    // ── leaving shuffle ───────────────────────────────────────────────────

    #[test]
    fn a_hand_built_queue_comes_back_in_the_order_it_was_built() {
        // What sorting got wrong: these were appended with `a`, deliberately,
        // and across playlists — so no ordering of the index pairs is the
        // user's ordering. Here the sorted answer would be (0,1) first.
        let built = vec![(2, 7), (0, 1), (1, 4)];
        let shuffled = vec![(1, 4), (2, 7), (0, 1)];
        assert_eq!(reorder_to(&built, shuffled), built);
    }

    #[test]
    fn a_track_queued_while_shuffled_goes_to_the_end() {
        // It has no old place to return to, and dropping it would lose a track
        // the user just queued.
        let built = vec![(0, 1), (0, 2)];
        let shuffled = vec![(0, 2), (0, 1), (3, 9)];
        assert_eq!(reorder_to(&built, shuffled), [(0, 1), (0, 2), (3, 9)]);
    }

    #[test]
    fn a_track_removed_while_shuffled_stays_removed() {
        let built = vec![(0, 1), (0, 2), (0, 3)];
        let shuffled = vec![(0, 3), (0, 1)];
        assert_eq!(reorder_to(&built, shuffled), [(0, 1), (0, 3)]);
    }

    #[test]
    fn a_track_queued_twice_keeps_both_of_its_places() {
        // Matched one position for one, so the duplicate isn't collapsed and
        // the second copy isn't left dangling on the end.
        let built = vec![(0, 1), (0, 2), (0, 1)];
        let shuffled = vec![(0, 1), (0, 1), (0, 2)];
        assert_eq!(reorder_to(&built, shuffled), built);
    }

    #[test]
    fn a_queue_that_never_shuffled_is_left_exactly_as_it_is() {
        let built = vec![(2, 7), (0, 1)];
        assert_eq!(reorder_to(&built, built.clone()), built);
        assert_eq!(reorder_to(&[], vec![]), []);
    }

    // ── following a queue across a playlist that came back reordered ──────

    /// Liked Music, refetched after a like: the new track is at the top and
    /// everything the queue points at has moved down one.
    fn shifted_by_one(entry: TrackRef) -> Option<TrackRef> {
        Some((entry.0, entry.1 + 1))
    }

    #[test]
    fn a_shifted_playlist_keeps_the_queue_on_the_same_songs() {
        let queue = vec![(0, 0), (0, 1), (0, 2)];
        let (out, pos) = remap_queue(&queue, Some(1), shifted_by_one);
        assert_eq!(out, [(0, 1), (0, 2), (0, 3)]);
        // Still the second entry, which is still the same song.
        assert_eq!(pos, Some(1));
    }

    #[test]
    fn an_entry_dropped_before_the_current_one_takes_the_position_with_it() {
        let queue = vec![(0, 0), (0, 1), (0, 2)];
        let (out, pos) = remap_queue(&queue, Some(2), |e| (e.1 != 0).then_some(e));
        assert_eq!(out, [(0, 1), (0, 2)]);
        assert_eq!(
            pos,
            Some(1),
            "the current entry moved up one, not the cursor"
        );
    }

    #[test]
    fn dropping_the_current_entry_leaves_the_position_on_what_replaces_it() {
        let queue = vec![(0, 0), (0, 1), (0, 2)];
        let (out, pos) = remap_queue(&queue, Some(1), |e| (e.1 != 1).then_some(e));
        assert_eq!(out, [(0, 0), (0, 2)]);
        assert_eq!(pos, Some(1));
        // And off the end, it lands on the last entry rather than past it.
        let (out, pos) = remap_queue(&queue, Some(2), |e| (e.1 == 0).then_some(e));
        assert_eq!(out, [(0, 0)]);
        assert_eq!(pos, Some(0));
    }

    #[test]
    fn a_queue_that_loses_everything_has_no_position_left() {
        let (out, pos) = remap_queue(&[(0, 0), (0, 1)], Some(1), |_| None);
        assert_eq!(out, []);
        assert_eq!(pos, None);
    }

    #[test]
    fn other_playlists_are_not_touched_by_one_playlists_refetch() {
        let queue = vec![(1, 4), (0, 0), (2, 9)];
        let (out, pos) = remap_queue(&queue, Some(0), |e| {
            if e.0 == 0 { shifted_by_one(e) } else { Some(e) }
        });
        assert_eq!(out, [(1, 4), (0, 1), (2, 9)]);
        assert_eq!(pos, Some(0));
    }
}
