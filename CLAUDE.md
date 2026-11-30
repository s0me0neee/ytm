# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Commands

```bash
cargo build          # compile
cargo run            # run the TUI
cargo check          # fast type-check without linking
cargo test           # run tests (offline — network tests are #[ignore]d)
cargo test <name>    # run a single test by name

cargo test -p lrclib -- --ignored   # the live lrclib.net API tests
cargo test -p ytm-core translate -- --ignored   # the live translation tests
# the AI one takes ANTHROPIC_API_KEY or DEEPSEEK_API_KEY, whichever is set
# the OS media-controls round trip — whichever protocol this machine speaks
cargo test -p ytm-core media -- --ignored
# ↑ Linux: needs a session D-Bus. Windows: publishes a real SMTC session other
#   apps can see while it runs, so not two copies at once. macOS: none yet.

# Windows only — does a console process get SMTC at all? Publishes a fake track
# for 60 s and prints every button press. The proof the backend rests on.
cargo run -p ytm-core --example smtc_probe

# Can every track in the library be shown at full resolution, and how fast?
# Walks the real library, fetches each cover the way the app does, and reports
# the hit rate and the latency distribution split by art track vs video.
# Needs a live session; an empty playlist list means the cookies have expired.
cargo run -p ytm-core --example cover_audit        # whole library
cargo run -p ytm-core --example cover_audit 300    # first 300 tracks

# gui/ — the Tauri desktop frontend, in progress (see Architecture below).
# bun drives the frontend half; cargo alone builds gui/src-tauri but won't
# produce a running app without bun's build having populated frontendDist.
cd gui && bun install
cd gui && bun tauri dev     # dev build, opens a window
cd gui && bun tauri build   # release bundle
cd gui && bun run bindings    # regenerate src/bindings/*.ts from the Rust types (ts-rs)

# Releases are cut by `dist` (cargo-dist) from a pushed tag: `v1.0.0` builds both
# binaries for five targets and publishes one GitHub Release. Nothing is released
# by hand — pushing the tag is the whole action.
dist plan --tag=v1.0.0    # what that tag would announce, without building anything
dist build --artifacts=local --target=aarch64-apple-darwin   # one target, here
dist generate             # rewrite .github/workflows/release.yml from the config

# Frontend profiling. `tauri.dev.conf.json` is a dev-only overlay that widens
# the CSP just enough for React DevTools' standalone build, which is the only
# way to get a React profiler into a WKWebView — the browser extension cannot
# load there. Two things block this and neither announces itself:
#   * the shipped CSP names no `script-src`, so it inherits `default-src
#     'self'` and a <script src="http://localhost:8097"> is refused silently;
#   * devtools are gated on `debug_assertions`, so `tauri dev --release`
#     produces a webview Safari's inspector cannot see at all. Profile from a
#     debug build, or add tauri's `devtools` feature.
cd gui && bun devtools       # the profiler UI, listens on 8097
cd gui && bun dev:profile    # the app, with the backend script injected
# `YTM_PROFILE=1` is what injects <script src="localhost:8097"> ahead of the
# module script (the `reactDevtools` plugin in vite.config.ts) — React has to
# be hooked before it loads. Never in `index.html` itself: that would ship a
# dead request to a localhost port on every launch.
#
# `react-devtools` drags in Electron, and getting it to run took two fixes
# that both fail *silently*:
#   * bun runs no dependency's postinstall unless it is trusted. `package.json`'s
#     `trustedDependencies` is where electron is approved; without it the
#     wrapper installs and the binary does not. Setting that list replaces
#     bun's built-in one, so anything else needing a script has to be named too.
#   * electron's own `install.js` then extracts the zip to 252K instead of
#     208M and still prints "Done", leaving no `Electron Framework.framework`
#     and no `path.txt`. The cached zip in `~/Library/Caches/electron/` is
#     intact (88MB, `unzip -t` clean), so the repair is to unzip it by hand
#     into the package's `dist/` and write `path.txt` containing
#     `Electron.app/Contents/MacOS/Electron`.
```

While the app is running, `playerctl -p ytm status|metadata|play-pause` talks to it, and
`dbus-monitor "type='signal',path='/org/mpris/MediaPlayer2'"` shows what it emits. On Windows
the equivalent is `Windows.Media.Control.GlobalSystemMediaTransportControlsSessionManager`,
which is what the round-trip test above reads itself back through.

### Type-checking the macOS backend from elsewhere

`tools/macos-check` is a stand-in crate that `#[path]`-includes the real
`ytm-core/src/media/nowplaying.rs` and stubs the few `ytm-core` items it uses, so:

```bash
rustup target add aarch64-apple-darwin
cd tools/macos-check && cargo clippy --target aarch64-apple-darwin --all-targets
```

`src/media/` has to be a real directory with `mod.rs` in it, not an inline `mod media {}`.
The `#[path]` that includes the backend is resolved against `src/media/`, and its `..`
components are walked by the filesystem rather than normalised away — so with no such
directory on disk the include fails with `couldn't find file` and the crate checks *nothing*,
which is how this sat quietly broken between the commit that added it and the one that
noticed.
`cargo check` never links and every crate involved is pure Rust, so this needs no Xcode and
no SDK. Checking `ytm-core` itself for that target does not work — `aws-lc-sys` and
`libmpv2-sys` both build C. It is a compile check and nothing more: whether the Now Playing
centre actually answers is a question only a Mac can settle.

### Linking libmpv

libmpv is linked, not spawned, so the build needs the *library* — the mpv player on its own
is not enough. `ytm-core/build.rs` finds it in one of two ways:

- **`LIBMPV_DIR`**, if set: the directory holding the import library. Checked first, and on
  Windows it is the only option — there is no pkg-config, and the mpv player builds ship no
  import library at all. Unpack the **mpv-dev** package (`libmpv-2.dll`, `libmpv.dll.a`,
  `include/mpv/`) from [shinchiro/mpv-winbuild-cmake][mpv-win] and point `LIBMPV_DIR` at it;
  the same directory has to be on `PATH` at runtime so `libmpv-2.dll` can be loaded.
  A missing DLL shows up as a bare `STATUS_DLL_NOT_FOUND` exit, with no message.
- **pkg-config** otherwise, which is what picks up Homebrew's libmpv on macOS
  (`brew install mpv`) and the distro package on Linux (`libmpv-dev`). On macOS that needs
  one more directory: Homebrew's `mpv.pc` requires `libarchive`, which is keg-only, so
  `pkg-config mpv` fails with "Package 'libarchive' … not found" and the link then fails
  with `library 'mpv' not found` — while `cargo check`, which never links, passes. So when
  pkg-config fails on macOS, `build.rs` asks `brew --prefix mpv` for the library directory
  instead (`homebrew_libmpv`), and no shell setup is needed. A shell profile line exporting
  `PKG_CONFIG_PATH` was the old answer and failed in any terminal that hadn't loaded it.
  `brew link mpv` changes nothing; mpv is already linked.

[mpv-win]: https://github.com/shinchiro/mpv-winbuild-cmake/releases

On **MSVC** that directory needs an `mpv.lib`, which the mpv-dev package does not contain:
`rustc-link-lib=mpv` makes link.exe ask for `mpv.lib`, and the `libmpv.dll.a` in the archive
is a GNU import library it cannot read. One is built from the DLL's own export table —
`dumpbin /exports` into a `.def`, then `lib /def: /name:libmpv-2.dll` — which is what the
Windows half of `.github/build-setup.yml` does and what a local MSVC build has to do too.

### Releasing

`dist` (cargo-dist) owns it, configured in `dist-workspace.toml` and generating
`.github/workflows/release.yml` — which is autogenerated and should never be hand-edited;
change the config and run `dist generate`. A pushed tag matching `**[0-9]+.[0-9]+.[0-9]+*` is
the trigger, the version in it has to match the packages' own, and both `yt-music-tui` (the
`ytm` binary) and `ytm-gui` are announced together under it.

`.github/workflows/check.yml` is not dist's: it runs `cargo check` on Linux (x86_64 and
aarch64), Windows and macOS on every pull request and push to `master`. The first v1.3.0 run
failed on two things only a release would otherwise have compiled — a macOS-only
`ns_window()` call in `ytm-gui`, and a `libmpv2` patch release broken on aarch64 Linux.

Two things the release build needs that no package manager provides, so they live in
`.github/build-setup.yml` — a bare list of steps `dist` splices into the build job. It sits
beside the workflows rather than in them because GitHub parses anything under
`workflows/` as a workflow of its own, and a step list is not one.

- **libmpv on Windows**, per the section above: the mpv-dev archive is fetched at a *pinned*
  dated build (a release should say which libmpv it linked against) and the non-`v3` one,
  since `-v3` targets x86-64-v3 and would fault on older CPUs. The MSVC import library is
  generated there.
- **The GUI's frontend.** `tauri::generate_context!()` embeds `frontendDist` at *compile*
  time, and `beforeBuildCommand` is run by the tauri CLI — which dist is not, it builds with
  plain cargo. So `bun run build` has to have run before `dist build`, on every runner, or
  `ytm-gui` compiles against a `gui/dist` that does not exist. The CLI also turns on tauri's
  `custom-protocol` feature, without which tauri's build script makes a *dev* build whose
  window loads `devUrl` and stays blank — so `gui/src-tauri/Cargo.toml` asks dist for it
  (`[package.metadata.dist] features`), and a hand-run `cargo build -p ytm-gui` needs
  `--features custom-protocol` too. `--ignore-scripts` on the
  install is deliberate: `react-devtools` drags in electron, whose postinstall downloads
  ~100MB and fails silently (above), and nothing in `bun run build` touches it. Node is
  still set up beside bun: `vite` and `tsc` carry a `node` shebang, which `bun run` honours.

Everything else is `[dist.dependencies]`: `libmpv-dev` plus Tauri's WebKitGTK set on apt,
`mpv` on Homebrew. Every target has a native runner, so none of this is cross-compiled. Any
package name with a **dot** in it has to be quoted there — `libwebkit2gtk-4.1-dev = '*'` is a
TOML *dotted key*, and dist duly asked apt for a package called `libwebkit2gtk-4`, which is
an exit 100 in the middle of a release and says nothing about why.

The Windows zips carry `libmpv-2.dll` beside the binary, and getting it there is the one
place this setup fights the tool. Nothing on Windows would put libmpv on a user's machine,
and without it the binary exits with a bare `STATUS_DLL_NOT_FOUND` and no message. dist
cannot express "this file, that target": `include` is per-workspace, so the same 120MB DLL
would ride along in both macOS tarballs, both Linux tarballs and both npm packages — and a
path present only on the Windows runner is a hard error rather than a skip (`failed to copy
asset ... No such file or directory`, measured).

So the zip is repacked after `dist build` by a step **hand-added** to `release.yml`, and
`allow-dirty = ["ci"]` is what stops dist checking or regenerating the file over it. The
cost is real and worth stating: `release.yml` is no longer reproducible from the config, and
a later `dist generate` drops that step silently. The step is marked `HAND-ADDED` in
`release.yml` and the reasoning is in `dist-workspace.toml`'s closing comment, so what to put
back is recorded in both places.

Changing the zip invalidates **two** records of its hash, and 1.1.0 and 1.1.1 both shipped
with only one of them fixed. `<name>.zip.sha256` is the obvious one, written again in dist's own format
(`<sha256> *<name>`, LF, trailing blank line — checked byte for byte against a real dist
release). The other is `checksums.sha256` *inside* `dist-manifest.json`, which dist fills in
during `dist build` and the **global** job reads afterwards to build the aggregate
`sha256.sum` — it does not re-hash what was uploaded. Miss that one and `sha256.sum`
contradicts the artifact it names while the per-file checksum agrees with it, which is about
the worst state an integrity file can be in. Both are written now; the `sha256.sum` in 1.1.0 and
1.1.1 is wrong for their two Windows zips each, and 1.1.2 is the fix.

The manifest is patched by string-replacing the old hash with the new rather than by
rewriting JSON: a sha256 cannot collide with anything else in the file, and PowerShell's
`ConvertTo-Json` silently truncates past a depth this manifest exceeds.

## Credential Setup

Auth uses cookie-based auth via `browser.json` (ytmusicapi style — no OAuth).

On first run (`browser.json` absent), the app runs an interactive setup that shells out to
`yt-dlp --cookies-from-browser` to extract YouTube cookies from a local browser profile.
The browser that worked is written to `config.toml` as `auth.cookie-browser`, so a later
expiry renews itself by re-running yt-dlp rather than prompting — set `auth.auto-reauth =
false` to always be asked.

The `gui/` Tauri app (below) signs in the same way without the prompts:
`Session::setup_with_browser` reads the chosen browser's cookies, writes the same
`browser.json` and the same `auth.cookie-browser`, so the two frontends share one session and
nothing downstream of auth can tell which of them signed it in.

`Session::reauth` returns with a working session either way —
silently from the browser on record, or through the prompts — so every caller carries
straight on and nothing ever ends with "run the app again"; `Reauth` says which happened,
for the log and the wording. `main.rs` is a loop around one `start()`: an expired session
reaches the TUI as an account with no playlists, so `App::run` returns `Exit::Reauth`
*before* `ratatui::init` — the renewal happens, everything is built again in the same
process, and the TUI appears once, populated, with nothing pressed. `session::can_auto_reauth`
(a browser on record and the setting on) is what makes that self-starting: without it the
fallback is a set of prompts, which only a keypress should open. Only the first start may
renew on its own, so a library that really is empty is reported once, with `r` to ask again.
First-run setup goes the same way: the prompts finish and the TUI opens, rather than ending
with an instruction to start the app again. It counts as that one renewal, since cookies
seconds old are not a session worth fetching afresh.
Config lives in `~/.config/yt-music-tui/` (`browser.json`, `queue.json`, `settings.json`,
`lyrics.json`, `translations.json`, `history.json`, `downloads.json`, `library.json`,
`config.toml`, `app.log`, and `premium/` once Premium audio is set up). Everything but `config.toml`
is written by the app; `config.toml` is the hand-edited one, read once at startup by
`config.rs`. The directory is `0700` and the files in it `0600`, re-applied by
`ensure_config_dir` on every startup rather than only at creation — `browser.json` holds the
cookies that *are* the signed-in session, and the default umask would leave them readable by
every account on the machine. Everything the app writes goes through `session::write_private`,
which writes a private temporary and renames it over the target, so a `Ctrl+C` or a crash
mid-write leaves the previous contents rather than half a file.

## Architecture

A Cargo workspace with four members. `ytm-core` is UI-agnostic so the engine can be driven
by something other than the ratatui frontend — `gui/src-tauri` is the second proof of that.

```
lrclib/          lyrics.net API client + LRC format parser (no app knowledge)
ytm-core/        session/auth, library, search, playback, queue, lyrics policy, persistence
tui/             the ratatui frontend — single `ytm` binary
gui/src-tauri/   the Tauri desktop frontend, in progress — see `gui/` below
tools/           not a member and not shipped — see `macos-check` above
```

### `lrclib/`

- **`api.rs`** — `LrcLib` client over `reqwest` (async). `get`, `get_by_id`, `search`,
  `search_by_meta`. Timeouts are set on the client so a hung server can't stall the UI.
- **`lrc.rs`** — `parse_lrc` turns raw `[mm:ss.xx]line` text into sorted `LyricLine`s;
  `active_index` answers "which line is playing at time *t*" via binary search;
  `next_boundary` drives the redraw schedule. Handles multi-timestamp lines, metadata tags,
  and `[offset:]`.

### `ytm-core/`

- **`session.rs`** — `Session`: cookie extraction via yt-dlp, `browser.json` I/O, config paths.
- **`library.rs`** — `Library`, `Track`, `Playlist`. `LibraryFetcher` streams each
  playlist's tracks back over an `mpsc` channel as they arrive, and is kept afterwards so
  `fetch` can ask again for one that failed. `get_songs` returns `Option`: a fetch that gave
  up after three attempts is `None`, which leaves the playlist *unloaded* and flagged rather
  than loaded-and-empty. The distinction is load-bearing in two places — the panel says
  "couldn't load this playlist" and offers `r` instead of showing an empty list, and
  `try_restore` keeps waiting instead of deciding the saved queue's tracks are gone.
- **`playback.rs`** — `AudioEngine` owns an in-process **libmpv** instance (`libmpv2`) on its
  own thread, plus an `Arc<Mutex<AudioState>>` snapshot. `AudioState::elapsed` is the live
  playback position, fed by an mpv `time-pos` property observer. `audio-client-name` is set
  to `ytm` so PipeWire/PulseAudio lists the app under its own name in the system mixer
  rather than as "mpv".

  The `af` chain is one filter, `alimiter`, holding the signal under full scale. Nothing
  upstream does: the CDN hands back the master as it was cut, and **four of five tracks
  measured off it decode to peaks above 0 dBFS**, the loudest at +2.0 dBTP. mpv has no
  headroom to absorb that, so those peaks are flattened by whatever converts to the sound
  card's format — clipping in the one place nothing can be done about it afterwards. Through
  mpv's own pipeline the filter took a +1.8 dBTP track to −0.2, at a cost of 0.5 LU, so it is
  inaudible except where it replaces clipping. `level=no` is the load-bearing half: the
  option defaults to *true*, which makes `alimiter` an auto-gain stage that lifts quiet
  material **up** to the ceiling — the opposite of what is wanted, and silent about it. Off,
  it only ever attenuates, so a track that never reaches the ceiling is untouched. The
  limiter works in the sample domain and true peaks live between samples, but the gap is
  small here (+1.7 dBFS sample against +1.8 dBTP measured) and the default −1 dB allowance
  covers it. Configured by `audio.limiter` / `audio.headroom-db`, passed from each frontend's
  `Config` through `Player::new` — so the two frontends share one signal path rather than
  each configuring mpv for itself.

  **Loudness is normalised by gain alone**, ahead of the limiter. Songs measured from
  −6.8 to −16.4 LUFS, a 7.8 LU spread, and that is the more audible defect. `af_chain`
  puts a `volume=…dB:precision=float` before `alimiter`. A gain is a plain multiply in mpv's
  float pipeline, so it reshapes nothing, unlike limiting. A loud master turned down to
  `audio.loudness-target` (−14 LUFS) also comes off the ceiling, so the limiter rarely has
  anything left to do. `Audio::gain_db` never turns a song *up*. A boost would push peaks
  into the limiter, and YouTube gives no peak figure to say how far one could go.
  The figure comes from `loudness.rs`. Online it is YouTube's own measurement: a signed-in
  `player` request carries `trackAbsoluteLoudnessLkfs`, which yt-dlp never reads. An
  anonymous request is `UNPLAYABLE` with no `audioConfig`. For a download it is ffmpeg's EBU
  R128 integrated loudness, measured when the file is made and kept in `downloads.json`, so
  normalising works offline. The two agree: −6.98 from YouTube, −7.0 from ffmpeg on the same
  song. `spawn_loudness` asks on every `Play` and `PlayFile` whose figure isn't in
  `Shared::loudness`, and on a `Prefetch` that gets past `MAX_PREFETCH` (the TUI prefetches per
  cursor move, and a held `j` would otherwise be a request per row), so a queued song's figure is
  there before it starts. Nothing is asked with `audio.normalize` off. Player passes a download's
  stored figure to the engine and keeps only the path itself. The chain is
  set before `loadfile`, and re-set if an answer lands for the song already playing.
  `set_af` skips a chain that hasn't changed, since each set rebuilds mpv's filters.

  **Premium streaming**: with `audio.premium` on, the provider installed and a session, a
  resolve runs signed in (`SignIn`: the cookie jar plus the provider's *server* arguments)
  and asks for `774/141/251`, which is Opus at ~260 kbps for most songs. Only the server is
  used here: the script mode's ~9s per resolve is too long to keep someone waiting on a song.
  Through the server it measured ~4s, *faster* than anonymous: Premium URLs have no warm-up
  window, while anonymous ones are ~2.5s plus ~3s of it. The first signed-in failure clears
  `Shared::premium` for the session, as downloads do, and so does having no session or no
  server to sign in with; `Cmd::Audio` from the settings page
  sets it again. Each resolve reports its format (`--print "%(acodec)s %(abr)s"`), which
  `AudioState::quality` carries to the player bar ("Opus 266k").

  `pending_resolve` is the song a yt-dlp resolve is running for, and
  it is cleared only where that resolve is answered — never on an mpv event, which belongs
  to whatever mpv currently has open rather than to what the user just pressed. Clearing it
  on the `duration` property change meant a track started while the previous one was still
  settling resolved, cached its URL and was never loaded: audio carried on with the old song
  under the new song's title.
  `AudioState::track` names the video the rest of the snapshot describes, and
  `begin_track` — called by `do_play` on the *caller's* thread, before the `Play` command is
  even queued — is what makes it true immediately. `Cmd::Play` is a message to another
  thread that wakes every 20 ms, while the event loop reads the state back within
  microseconds, so for that window every figure in it belonged to the track playing a moment
  ago. `total` is the one that did damage: a plausible length for the wrong song, and lyrics
  are ranked mostly on which record's length is closest. See `measured_duration` in `app.rs`.

  A downloaded song never touches yt-dlp: `Cmd::PlayFile` hands mpv the path. A streamed one
  can carry its file as a fallback (`Cmd::Play`'s second field), loaded instead of mpv's
  ytdl_hook when the resolve fails — which is what the network dropping mid-session looks
  like. `player::source` is the choice between them, apart from the player so it tests
  without mpv: a file plays from disk when `play_downloads` is on or the session is offline,
  streams with the file as fallback otherwise, and offline with no file is `Unavailable`.
  `Player::prefetch` skips anything that won't stream.

  A resolved URL is checked before mpv gets it (`serves_whole`), and two kinds of 403 are told
  apart there. A **fresh** URL refuses every request for about 3s after yt-dlp returns it
  (2.5–3.1s, measured on four songs), so a refused small chunk means *wait and ask again*:
  only the chunk is polled while it warms up, and the whole file is asked once it serves.
  Asked at once, every resolve looked dead, and a track took ~17s or never played. A URL that
  serves a chunk but refuses the whole file is YouTube's chunk-only experiment, which no
  wait fixes, so that one is resolved again. A cache miss stops mpv while it resolves;
  otherwise the previous song played on under the new one's title. A prefetched URL is past
  its warm-up by the time it is played, which is what keeps `n` instant.
- **`player.rs`** — `Player`: queue, play modes, volume/mute, song-end advance. Leaving
  Shuffle restores the order the queue had before it (`unshuffled` + `reorder_to`), rather
  than sorting: a queue built by hand with `a` has an order the user chose, and across
  playlists the `(playlist, song)` pairs say nothing about it. Entries added while shuffled
  keep their place at the end, removed ones stay removed. `remap_refs` is the other side of
  a `TrackRef` being a position: when a playlist is fetched again and comes back in a
  different order, the caller says where each track went and this applies it to the queue,
  to `unshuffled` and to what is playing — `remap_queue` holding the position on the same
  entry as things are dropped around it.
- **`lyrics.rs`** — policy over `lrclib`. `LyricsService::best_for` layers `/get` (exact, has
  duration, returns one) over `/search` (returns many, ignores duration), preferring synced
  over plain; `rank` does duration-proximity scoring client-side. `spawn_best`/`spawn_choices`
  do the fetching in background tokio tasks.
- **`translate.rs`** — two backends behind one `translate_lines`, chosen by `Backend` and,
  through it, by which key was pressed. `i` is always the **free path**, described below and
  unchanged from before the AI backend existed; `I` — offered only where
  `lyrics.ai-translation` set it up — routes to **`translate/llm.rs`**,
  which sends the whole song to the Messages API in one request with no pre-processing: a
  model that sees every line reads a sentence spanning several of them by itself. Alignment
  is enforced rather than hoped for, and `place` checks it twice: the reply is constrained
  to one `{index, source, text}` per line sent, so a dropped, repeated or out-of-range line
  is an error rather than a silent shift; and each entry's `source` — the model's verbatim
  copy of the line it is translating — is compared against what actually went out, which
  catches the case the index set can't, a reply of the right length and numbering whose text
  has slipped a line. Writing the line out before translating it also keeps the model on
  *that* line, so the drift the echo detects happens less to begin with. What neither check
  can see is *meaning* moving between correctly-numbered lines, which is what a model does
  when it reads two stanzas as one passage — so `numbered` keeps the song's blank lines as
  bare separators, and the prompt says a sentence never crosses one. The prompt also asks
  for each line's own words on its own line even where the target language would order them
  differently: told instead to make the lines read as natural prose, the model collapses an
  enjambed sentence onto one line and leaves its neighbour empty or padded with invention
  (3 runs in 6, measured; 0 in 8 after). The prompt names
  the target language rather than coding it: asked for `zh`, Haiku answers in *English*
  three times out of three, hence `language_name`. Blank and repeated lines are never sent,
  so a chorus is translated once and its repeats agree by construction. Measured over three
  runs of a 40-line song, Haiku 4.5 costs 0.67¢ (the `usage` line in `app.log` says what
  each one actually cost); against a hand-translated record it beat the free path on 53% of
  lines and lost on 2%. Any failure — rate limit, spent balance, bad model id, either
  alignment check — logs and falls through to the free path, so the feature never
  disappears, only its quality changes.
  DeepSeek can't be held to the schema, and `deepseek-v4-flash` makes two slips in
  otherwise correct replies: a stray quote after an index (`"index":9","source"`) and an
  entry closed twice (`…"},"},{"index"…`). Between them they broke 5 replies in 8 on a
  45-line song, which looked like the AI path barely working. `repair` puts both right, and
  only on a reply that failed to parse, since neither can occur in one that parsed.

  The free path is policy over the `rust-translate` crate, which wraps Google's public
  `translate_a/single`. Two of the crate's flaws are handled here and both are silent if
  they aren't: it interpolates text straight into the URL (a lyric containing `&`, `#` or
  `%` comes back mangled — hence `percent_encode`), and it returns only the *first segment*
  of the reply, dropping everything past the first full stop. So a reply is used only when
  it can be *proved* complete — one line back per line sent. `translate_distinct` probes
  with the first batch: whole ⇒ the rest of the song goes the same way (Japanese comes back
  in one segment, so a song is a couple of requests); short ⇒ re-fetched a sentence at a
  time via `sentence_pieces`, which the endpoint cannot segment further. A probe that
  *fails*, rather than coming back short, ends the song there: the endpoint rate-limits
  with an HTTP 429 page, and treating that as "short" sent about forty more requests into
  the limit. The crate parses that page as JSON without checking the status, so
  `translate_group` reports a JSON error at 1:1 as a rate limit. Blank and repeated
  lines are never sent, so a chorus costs one request. Returns one entry per input line,
  empty where nothing could be translated.
- **`media/`** — the OS's own media controls: the keyboard's media keys, *and* the panel the
  desktop shows for whatever is playing. Every platform has the feature and no two spell it
  the same way, so `mod.rs` holds the vocabulary — `MediaCmd`, `NowPlaying`, `TrackInfo`,
  `PlayState` — and one backend per target holds the protocol, selected by `#[cfg_attr(…,
  path = …)]` on a single `mod backend`. All three expose the same three methods (`new`,
  `update`, `try_recv`), so `app.rs` carries no `cfg` and gains no branch per platform; a
  command a protocol cannot express simply never arrives. `new` returning `None` — no
  session bus over ssh, no media stack on a stripped Windows install, not the main thread on
  macOS — is logged and never fatal.

  What every backend shares beyond the types is `SEEK_JUMP_SECS` and `is_seek`: a position
  change bigger than one 200 ms tick can explain, on the same track, is the user having
  seeked rather than the clock advancing. Position is deliberately *not* published every
  tick anywhere — MPRIS because the spec says so, the other two because each update is a
  cross-process call — so this is what says when to break that silence.

  Two things exist because *two* frontends now drive this. `Host` — `Console` or `Windowed`,
  passed to `new` — is read only by macOS, and is the whole difference there: the Now Playing
  centre ignores a process the system does not consider an application, so a terminal makes
  itself one with an **accessory** activation policy, which is precisely what a real windowed
  app must not adopt (it would take away the Dock icon and the menu bar to buy a registration
  Tauri already has). The same flag decides the run loop: `Console` turns it by hand in
  `update`, `Windowed` leaves it alone because the toolkit is already turning it and a nested
  turn would deliver our own queued work re-entrantly. Linux and Windows take the flag and
  ignore it, so no caller has to know which platforms care.
  And `queued()` is a `Notify` every backend signals through `queue()` the moment it puts a
  command in the channel. The TUI never needed it — it drains once a tick — but the GUI's
  loop waits on notifications and sleeps five seconds at a time when nothing is playing, so a
  media key would have sat unread for as long as that. Sending through `queue()` rather than
  the `Sender` is what stops the wake being forgotten at one of the dozen places a protocol
  turns an event into a `MediaCmd`.

  `TrackInfo::art_url` is the cover, and each backend wants it differently: MPRIS and SMTC
  hand the URL over and let the desktop fetch it, while macOS has to fetch the bytes itself
  because `MPMediaItemArtwork` wants an image. That is why `cover::fetch` is split, with
  `fetch_bytes` — the bounded, `MAX_BYTES`-checked body read — exposed for it.

  - **`media/mpris.rs`** (Linux) — MPRIS2 over the session D-Bus, via `mpris-server`. GNOME's
    media-keys plugin, KDE's mpris2 engine and `playerctl` all grab `XF86Audio*` globally and
    forward to whoever owns an `org.mpris.MediaPlayer2.*` bus name, so the TUI grabs no keys
    itself — it could not under Wayland anyway. Same shape as `playback.rs`: an
    `Arc<Mutex<NowPlaying>>` the D-Bus tasks read, plus an `mpsc` of `MediaCmd` the event
    loop drains, since `Player` is not shared. `update` is called every tick but only emits
    `PropertiesChanged` on an actual change; `Position` is never among them, deliberately —
    the spec keeps it out and has clients poll it, with `Seeked` as the only push. MPRIS
    splits looping and shuffle where `PlayMode` fuses them, so `LoopStatus::None` is answered
    as `Playlist`: this player always wraps.
  - **`media/smtc.rs`** (Windows) — the System Media Transport Controls: the panel behind the
    volume flyout, the lock screen, and every Bluetooth headset's play button. The documented
    Win32 route, `ISystemMediaTransportControlsInterop::GetForWindow`, wants an HWND and a
    thread pumping messages for it — which is why `souvlaki` demands one and is no use to a
    console app. The route taken instead is the other one Microsoft documents, for apps that
    drive the SMTC by hand: create a `Windows.Media.Playback.MediaPlayer`, take the controls
    it owns, and set `CommandManager.IsEnabled = false` so it stops trying to be the thing
    those controls drive. The player is never given a source and never opens an audio device —
    mpv still owns every sample; it is only the handle the controls hang off.
    `examples/smtc_probe.rs` is the standalone proof that this works from a process with no
    window at all, and was written before the backend was.
    Shape mirrors `playback.rs`: a dedicated MTA thread owns the WinRT objects and the UI
    thread never makes a COM call, since each one is a call into another process. The diff
    stays on the UI thread as plain Rust and only the differences cross the channel.
    The timeline is the exception to change-driven updates — it moves every tick by
    definition — so it goes on its own schedule: track change, seek, or every 5 s, which is
    what Microsoft's guidance asks for. Two things the API will not tell you: `MinSeekTime`
    and `MaxSeekTime` must be set or `PlaybackPositionChangeRequested` is never raised at
    all, and `ShuffleEnabled`/`AutoRepeatMode` each need a value once before their
    change-requested events fire. There is no volume in SMTC, deliberately — Windows puts it
    in the system mixer, against the audio session mpv opens as `ytm`.
  - **`media/nowplaying.rs`** (macOS) — `MPNowPlayingInfoCenter` to publish and
    `MPRemoteCommandCenter` to listen: Control Centre, the menu bar's Now Playing widget, a
    paired Watch. Neither answers a process the system does not think is an application, so
    `new` makes this one — `NSApplication::sharedApplication` with an **accessory**
    activation policy, which is a real app with no Dock icon and no window. That is all
    AppKit is used for. The interesting part is the run loop: command handlers are delivered
    through the *main thread's*, and the usual answer is to give Cocoa the main thread and
    move the TUI onto another (which is what `cliamp` does). Not needed here, because the
    event loop already returns to the main thread every tick — `update` drains the main run
    loop with a zero timeout before it returns, so a media key costs at most one tick of
    latency and `App::run` does not move. A `MainThreadMarker` is held in the handle purely
    to make it un-`Send`, so that rule cannot be broken by accident.
    **Verified on a Mac**: the pumped run loop is enough for the handlers to fire, so the
    `cliamp` shape was never needed. `tools/macos-check` still type-checks it from elsewhere.
  - **`media/stub.rs`** — the BSDs and anything else that builds. A log line and nothing.
- **`search.rs`** — YouTube Music search, built on `YTMusicClient::send_request` since
  `ytmusicapi 0.4.2` has no search of its own: same cookies, same context, no second HTTP
  stack. Parsing walks the response for result rows rather than pathing into it — YouTube
  renames renderers without notice, and the shelf became `musicCardShelfRenderer` between one
  probe and the next. Within a row the walk is unambiguous: over ~340 rows measured, none
  carried two different `videoId`s or `musicVideoType`s, so "the first hit inside this row" is
  always the row's own (`examples/search_verify.rs` is the check).
  Songs *and* videos are fetched, deliberately, as two filtered requests rather than one
  unfiltered one — an unfiltered search mixes in artists, playlists, podcasts and profiles,
  15 of 32 rows on a measured query having no video id at all. `musicVideoType` reduces to
  `ResultKind`: `ATV` is an *art track*, the label's catalogue audio wrapped in the album
  cover, which is what the UI calls a Song and what carries a real album and release
  duration; `OMV`/`UGC`/`OFFICIAL_SOURCE_MUSIC` are videos. Both are offered because plenty
  of music exists on YouTube *only* as a video, and playback is unaffected either way — mpv
  is given `bestaudio` and never fetches a video stream. `place_search_result` files a hit
  into a synthetic `__search__` playlist so the queue, player, lyrics and prefetch can all
  address it as the `(playlist, song)` pair they already expect. Nothing ever took one out
  again, so `App::prune_search_history` empties it once it passes `MAX_SEARCH_TRACKS` — but
  only while no queue entry and nothing playing points there. Dropping any *one* of them is
  not possible: a `TrackRef` is a position, so removing a track renumbers the rest and the
  queue quietly changes meaning. `clear_search_playlist` empties the tracks and keeps the
  playlist, for the same reason.
  Each result also carries the artists and album its byline *links* (`artists` with channel
  ids, `album_id`), read from the runs' `browseEndpoint`s by `links`, which `radio.rs` shares;
  `to_track` keeps them, so a played result can still go to its album or artist.
  Both frontends use `search_page` (`search`, songs-then-videos in one list, is left for the
  probes and the live test), which adds **albums and artists** as two more filtered requests
  and sends all four at once with `tokio::join!` — ~0.56s warm for the lot, where songs and
  videos alone had gone one after the other. `SearchPage::top` is the "top results" rule,
  decided here once for both frontends: the first artist when the query names it, an album
  whose whole title the query contains (four letters at least, or every query with an "a" in
  it names an album called "A"), compared with case, spacing and punctuation stripped so
  "weeknd" finds "The Weeknd". The GUI's `topResults` only adds songs to fill its six tiles.
  The filter blobs differ only in one protobuf field (1 songs,
  2 videos, 3 albums, 4 artists), which is how `ALBUMS_FILTER`/`ARTISTS_FILTER` were made from
  the songs one, then checked live. Their rows have no video id; `browse::list_card` reads
  them into the same `Card` the artist page's carousels use. One section failing costs only
  that section; all four failing is an error. `suggestions` is the search box's dropdown,
  from the `music/get_search_suggestions` endpoint: completions, then artist/album rows, then
  songs. A suggested song's byline is `Song • artist • plays` with the album in a *third*
  column, so `parse`'s reading of the second column would have named the artist "Song" —
  hence `suggested_song`. `Library::search` is the local half: every word of the query in a
  track's title, artists or album, one row per video id (Liked Music and a playlist often hold
  the same song), title matches first.
  The library edits — add, like, unlike, remove, create — are `Edit`s, which `spawn_edit` runs
  in the background for the TUI and answers as `SearchMsg::Edited`, carrying the library
  index of the playlist to fetch again (or, for a created one, its new id). The GUI calls the
  same `like`/`unlike`/`remove_from_playlist`/`create_playlist` from its own commands instead.
- **`browse.rs`** — album and artist pages, which `ytmusicapi 0.5` lacks: one `browse`
  request each, walked for renderers. An album is its `musicResponsiveHeaderRenderer` (title,
  `Album · 2013`, the strapline's artist) and its shelf's rows, each a full `Track` with the
  album's cover. An artist is its header, the "Top songs" shelf — whose "more" link is a
  playlist `artist` then fetches, since the shelf holds five rows without durations — and its
  carousels reduced to album and artist `Card`s; playlist and video carousels are dropped,
  there being no page to open them on. That playlist's album column is a *play count*
  ("2.4B plays") with no browse id, so `artist` drops any album without one. Fixture tests
  cover both shapes; the live one is `#[ignore]`d. `spawn_page` is the TUI's background
  fetch, answering a `PageMsg` named by the browse id it was asked for.
- **`radio.rs`** — a station: `R` in the TUI, "Start Radio" and `R` in the GUI. No
  `get_watch_playlist` exists in `ytmusicapi 0.5`, so this is `search.rs`'s move again: the
  web client's own `next` endpoint through `send_request`, asking for the seed's
  auto-generated mix (`RDAMVM<videoId>`, `params: "wAEB"`). `parse` walks for queue *slots*
  rather than pathing to them, since a continuation page nests them under a different root.
  Most slots (37 of 49, measured) are a `playlistPanelVideoWrapperRenderer` holding the music
  video and, as its `counterpart`, the art track of the same song — two video ids for one
  entry, which is the web client's song/video toggle. Queuing every renderer played nearly
  every song twice, so one version is taken per slot, the song where there is one (a real
  album, and the release length lyrics are ranked on), and the other goes in
  `Page::alternates` so the station skips it on later pages. A slot is dropped when *either*
  version is already had, which is what keeps the seed out when the mix serves it as the
  other version. It also skips unplayable rows, repeats, and anything in the caller's `skip`, and
  returns the continuation token for the next page, which goes back in the *body*
  (`send_request` builds the query string itself). `spawn_fetch`/`RadioMsg` is the same
  background shape as search.
  `Station` is the state both frontends hold, and the rules over it live here so neither has
  its own copy. Starting one is `Player::play_seed` — the queue becomes the seed alone, and
  a seed already playing carries on — and from then on each frontend calls `begin_refill`
  once per tick (the TUI's event loop, the GUI's ticker). That asks for a page only when the
  station is **live** — the playing track is one it queued, which is how playing anything
  else ends it without a hook on every path that starts a song — no page is in flight, and
  `Player::remaining` is under `REFILL_BELOW`. So the first page is no special case: a fresh
  station has nothing after the seed. `accept_page` keeps only tracks the station hasn't
  queued, and a page with none ends it, since paging further would only page through
  repeats. A failure waits `RETRY_AFTER` and the third in a row ends the station. A page
  that lands is filed by `Library::place_off_library` and queued by `Player::append_many`,
  and an answer for a station since replaced is dropped by its seed. Radio tracks live in
  the search playlist, and come back at the next start the way any search track does (see
  `persistence.rs`) — the songs, not the station: what was queued plays, and no more is
  fetched after it. Offline fixture tests cover the parse and the rules; the live one, which
  fetches a second page too, is `#[ignore]`d.
- **`cover.rs`** — fetches a thumbnail and decodes it to RGB. `at_size` rewrites the CDN's
  own resize parameters (`=w120-h120-l90-rj`) to ask for a bigger copy than the 120px a
  search row advertises, and the size asked for is the *terminal's*: `spawn_fetch` takes the
  largest square any panel could draw the cover in, requests twice that (`fetch_px`, floored
  at 480 and capped at 1080 — measured, the CDN serves any size up to 1400 exactly and
  anything beyond as 1400), and returns it scaled to fit that square. So what is held in
  memory is what can be shown, and the 2× is there because the resampling box-averages: 2×2
  source pixels per output pixel is what makes an edge land smoothly rather than being point
  sampled.
  A cover keeps its **own shape** the whole way — `draw_px` bounds it, it does not describe
  it. Album art is served square (measured, 480×480) and a video's thumbnail is 16:9, and
  what each is drawn in is the panel's business: `kitty::fit_cells` builds a box to match.
  Getting a video's *resolution* right needs one more step, since `at_size` can do nothing
  for it — the row advertises `i.ytimg.com/…/hqdefault.jpg?sqp=…`, a signed crop with no
  size to rewrite, which arrives 400×225. `hd_ladder` answers with every larger *named* frame
  instead, biggest first, falling back to the advertised URL when they all 404.
  A ladder rather than the single `maxresdefault` guess it started as, because
  `examples/cover_audit` showed what the single guess cost: over 300 tracks of the real
  library, 7 videos have no HD frame and every one of them dropped straight back to 400×225
  when `sddefault` (640×480) was sitting there — 6 of the 7 now come back at 640.
  `hq720.jpg` is deliberately *not* a rung despite existing: it is the same 1280×720 as
  `maxresdefault` under the same HD-upload condition, and it answered 0 of those 6 times
  while adding a third request to the slow path, taking the video p99 from 1.1s to 2.2s.

  That example is also the answer to "should covers be cached on disk", which is no: a cache
  cannot make a picture better, only faster to get again. Measured, the 157 art tracks came
  back at full size **157 times out of 157** — the size rewrite is not a guess, the CDN
  serves whatever is asked for up to 1400 — with zero network failures across 600 fetches and
  a median of 148ms warm, 403ms cold, ~1.4s worst. The 4.9% that fall short are videos with
  no higher-resolution frame in existence, which is the source's ceiling and not something
  storage can lift. So the retry ladder is the whole solution and the disk stays empty.

  Which URL is a *guess* and which is a *promise* is what decides whether a failure is
  re-asked. `fetch_insisting` retries the advertised URL (and any size rewrite of it) twice,
  300ms then 900ms, because the CDN serves those at any size up to 1400 and a failure
  therefore means something went wrong on the way — a reset, a 5xx, a body truncated under
  load — rather than that the picture isn't there. `hd_variant`'s `maxresdefault.jpg` gets
  one attempt only, since 404 is its ordinary answer and re-asking would just delay the
  fallback that was always coming. The GUI applies the same split in `gui/src-tauri/src/cover.rs`
  (see `gui/` below): a 429, a 5xx or a dropped connection is re-asked, a 404 goes straight back
  to the webview so `Thumbnail` steps down to its next candidate.

  `Cover::filling` is the last step before
  the terminal, giving the image the box's exact shape so the terminal's own fill has
  nothing left to stretch; it never enlarges, since the far end can do that itself and a
  clean enlargement of the right shape is all that is wanted.
  How big what comes back may be is not the CDN's to decide: the body is read in chunks
  against `MAX_BYTES` rather than with `bytes()`, and `decode` reads the JPEG *header* first
  so a claimed size past `MAX_DECODE_PX` is refused before `width × height × 3` is allocated
  for it. One `reqwest::Client` is shared by every fetch — covers arrive in runs, all to the
  same host, and a client apiece was a TLS handshake apiece. `fetch` is `decode` over
  `fetch_bytes`, split apart because the macOS media backend needs the raw JPEG and should
  get it through the same client and the same ceiling as the terminal's own covers.
- **`download.rs`** — downloads for offline play. yt-dlp writes each song **as served, never
  re-encoded** (`-x --audio-format best` only changes the container), tagged and given a
  square cover by ffmpeg where it is installed, into `[download] dir` (default `YT Music` in
  the OS's music folder), **all in that one folder**, as `Artist - Title [id].ext`
  (`target_stem`) — flat so the whole collection is browsable in place, the id keeping two
  songs of one name apart, and `clean` keeping the name legal on every filesystem. Format order is
  `141/251/…` signed in (Premium's 256 kbps AAC, which also plays in Apple's players where
  Premium's Opus 774 would not) and `251/…` anonymously. Signed in means a `--cookies` file
  written from `browser.json` (`cookies_txt`, a 0600 temp in the config dir, gone when the run
  ends); the first signed-in failure clears `premium` for the session, so a broken setup costs
  one attempt, not one per song. Two run at once (`PARALLEL`), progress parsed off yt-dlp's
  own `--progress-template`. Lyrics are fetched after the file and written to
  `lyrics/<same name>.lrc` (`lyrics_path`, `LYRICS_DIR`) — the **one** copy, which other
  players can read and the app reads back offline (`Downloads::lyrics`). The name is the
  audio's stem plus `.lrc`, never `with_extension`, which would cut a title like
  `Mr. Brightside` at its dot. `StoredLyrics::to_lrc` writes `[ti:]`/`[ar:]`/`[al:]`, a
  `[lrclib:<id>]` tag (what keys an AI translation in `translations.json`, so offline shows
  that too), `[length:]`, then timed lines, untimed plain lines, or `[instrumental:yes]`;
  `from_lrc` refuses a file without the `lrclib` tag, so an `.lrc` the app did not write is
  never mistaken for one. `downloads.json` holds no lyrics of its own.
  `Downloads` is the index: each song's file and format, and *why* it is kept — `manual`, or
  the synced playlists holding it. `sync` brings it in line with a synced playlist's tracks
  as just fetched: what to download, and **orphans**, songs kept only for playlists that have
  since dropped them, which are offered for deletion rather than deleted. `contains` is the
  index alone (cheap enough per row per frame); `file` also checks the disk. `remove` deletes
  the file and its `.lrc`, leaving both folders in place. `write_lyrics` replaces a downloaded
  song's `.lrc` when another record is shown for it online (a `c` choice, say), so offline
  shows what was last seen. `offline_library` is what an offline
  start shows: the `library.json` snapshot cut down to downloaded tracks, playlists left empty
  dropped, and a synthetic `Downloads` playlist (`__downloads__`) holding every download, since
  songs from search or an album page belong to no playlist of the user's.
- **`premium.rs`** — what Premium's 256 kbps needs and yt-dlp can't do alone. Signed in,
  YouTube serves those formats only with a **PO token**; bgutil's provider makes them — a
  yt-dlp plugin plus a token script run by node or deno. `install` puts both in `premium/` in
  the config dir, **pinned and checked**: the plugin zip against its sha256, the script cloned
  at the release's commit and built with the user's own runtime (`npm ci` + `tsc`, or `deno
  install`). Each yt-dlp run is then pointed at them (`yt_dlp_args`: `--plugin-dirs`,
  `server_home`), so the user's own yt-dlp setup is never touched. `npm ci` runs third-party
  install scripts, which is why `install` only ever runs on a deliberate act — a second `S`
  in the TUI, the sidebar's **Set up** button in the GUI. `Status::check` names what's missing: yt-dlp older than `MIN_YT_DLP` (2026.11.23,
  the first whose challenge solver handles YouTube's November 2026 player — before it, signed
  in finds no audio at all), no deno or node, or the provider not installed. Measured working:
  format 141, AAC at 256 kbps, square cover and tags, about 7s a song.
  The provider also runs as a **server** (`server_args`), started on first use on bgutil's
  port 4416 and stopped by `stop_server` when either frontend quits. It keeps its runtime
  and token minter warm, so a signed-in resolve takes ~4s rather than the ~9s of a fresh
  deno per run. `ping` checks for bgutil's own `/ping` reply, not just an open port, so a
  server left behind by a crash is reused and anything else on the port is left alone.
  Streaming uses only the server; downloads fall back to the script. A server that fails to
  start sets `SERVER_FAILED`, so later runs don't each wait `SERVER_START` again; `stop_server`
  (which `install` calls) clears it. The TUI stops the server on every exit path, errors included.
- **`ytdlp.rs`** — which yt-dlp runs: the **newest** on `PATH`, not the first. Homebrew lagged
  at 2026.10.26 while 2026.11.23 fixed the solver, and `~/.local/bin` (uv, pipx) sorts after
  `/opt/homebrew/bin`, so `PATH` order alone left the app on a release that couldn't play.
  Playback, mpv's ytdl_hook, downloads and `premium::Status` all ask it.
- **`persistence.rs`** — all through `write_private` (above), since these are written on the
  way out, when an interrupted write is most likely. `queue.json`, `settings.json` (volume), `lyrics.json` (manual lyric
  choices, keyed by video ID), `translations.json` (**AI** translations, keyed by lrclib
  record id, so one is paid for once). A queue's saved *position* is an index into the
  queue, so both halves of the round trip move it with the entries rather than carrying the
  number across: `build_queue_state` drops an entry with no video id and `try_restore` drops
  one whose playlist is gone, and `follow_position` applies the same rule
  `Player::remap_refs` does, or the queue comes back playing a song it wasn't on.
  An entry from the search playlist — search, radio, an album or artist page — carries its
  whole `Track` (`QueueEntry::track`), since that playlist exists only for the session that
  filled it and a video id alone has nothing to be looked up in next time. `try_restore`
  files those back with `place_search_result`, which is why it takes the library mutably;
  it does so only once the outcome is `Ready`, so a queue still waiting on a playlist files
  nothing. An older `queue.json` has no `track` and its search entries still drop, as before.

  `lyrics.json` is the manual choices and nothing else: a downloaded song's words live in its
  `.lrc` under the download folder (see `download.rs`), not here. A `lyrics.json` from the
  short-lived build that kept `matched`/`records` in it still loads, the extra fields ignored.
  `library.json` is the snapshot an offline start reads, written on exit by an online session
  (`library_snapshot`); a playlist that failed to load this time keeps last time's copy rather
  than vanishing from it. `settings.json` gained `play_downloads`, the online choice between a
  download and the stream.

  `translations.json` holds **one translation per lrclib record**, and the rules around it
  are all consequences of that. *Only the AI ones are in it*: the free endpoint costs
  nothing but a wait, so `i` asks again each session and its translation can improve, while
  `I` reuses what it bought — and nothing is written when the answering model is *empty*, an
  `I` request the free endpoint ended up serving being not what `I` bought. *One per record,
  whichever model made it*: the model is recorded for the log, never keyed on, so swapping
  `ai-model` or providers costs nothing and cannot accumulate a copy per model. The language
  is keyed on, since last week's `translate-to` is no use. *A redo replaces rather than
  clears*: `App::retranslate` forces a fresh request past the cache and lets the answer
  overwrite the entry when it lands, so a redo that hits a rate limit leaves the paid
  translation where it was instead of throwing it away and putting nothing in its place.
  Under the free translator `r` does the same thing minus the disk, since there is nothing
  of `i`'s down there to replace. Capped at `MAX_SAVED_TRANSLATIONS`, oldest written evicted
  first.

  `history.json` is what has been played lately — the GUI's home page and the TUI's `H` view,
  one file between them, so a song played in either shows in both. `played_from` (what to
  record for the entry playing), `place_played` (where to play an entry from) and
  `queue_to_save` (an emptied queue is written as empty) are the shared rules, so neither
  frontend has its own copy of them. It stores
  whole `Track`s rather than references to them, because a `TrackRef` is a position and means
  nothing across a restart, and a song played from search belongs to no playlist that will
  exist next time — so a row draws with no library loaded at all, which is what a home page
  shown while playlists are still arriving needs. Capped at
  `MAX_HISTORY_TRACKS` (100). A replay **moves** its row to the
  front rather than adding a second one, which is what makes the track cap describe a hundred
  songs rather than a hundred plays — an evening of one album on repeat would otherwise fill
  the page with the same three rows. A track with no video id is not kept, since nothing could
  play it back or tell it from the next one like it.
- **`config.rs`** — `config.toml`, the hand-edited settings, read once at startup. Every
  value has a working default and a missing or malformed file falls back to those with a
  log warning, so a typo can never stop playback. Because it *is* hand-edited, the reading
  is deliberately forgiving in three ways. Only a **syntax** error costs the whole file: the
  document is parsed to a `toml::Table` and each setting read out of it by `field`, so
  `offset = "0.5"` costs `offset` and leaves `cookie-browser` alone — losing that would ask
  the user to set up again at the next expiry, over a stray quote. Anything the app doesn't
  read is **named in the log** by `unknown`, because `translate_to` for `translate-to`
  parses perfectly and does nothing, which is the worst way for a setting to fail. And
  values are trimmed and range-checked in `validated`: `nan`, `inf` and 300s offsets become
  0 or ±`MAX_LYRICS_OFFSET`. What can't be recovered — a duplicate key, an unclosed string,
  `1e400` — falls back whole, with the line and column in the warning.
  `lyrics.offset` shifts every lyric line
  against the record's timings (negative = early, positive = late); it is applied by
  shifting the clock handed to `active_index`/`next_boundary`, never the cached records.
  `lyrics.ai-translation` does not *switch* translators, it *offers* one: `i` is the free
  endpoint whatever the flag says, and `true` adds `I` alongside it. So nothing is billed or
  sent to an API without a deliberate keypress, and the default install behaves exactly as it
  did before that backend existed. `lyrics.ai-model` and `lyrics.ai-key-env` default to
  something usable (`"claude-haiku-4-5"`, `"ANTHROPIC_API_KEY"`), so flipping the flag is the
  only edit needed. The key variable is *named* rather than the key being stored, so
  `config.toml` stays safe to copy around. That name is also the whole provider switch:
  `Provider::for_key_env` reads `DEEPSEEK_API_KEY` as DeepSeek and anything else as
  Anthropic, since a key belongs to one API and there is nothing else to configure. A model
  from the *other* family — `claude-haiku-4-5` still sitting there after the key line was
  swapped — is replaced by that provider's default rather than sent somewhere it would 404;
  a name neither family claims (a snapshot id, a gateway's own naming) is left alone.
  `ai_available` is the runtime test — flag on,
  model named, key found — and gates whether `I` does anything or explains itself; `validated`
  turns the flag back off when the model is blank or no key is found.
  `lyrics.translate-to` is the language `i` translates into (`"zh"`, `"fr"`, …); it is
  checked against the endpoint's own list at startup and cleared if unknown, because an
  unknown code is answered with the input unchanged rather than an error. Empty (the
  default) means nothing is ever sent to a translation service.
  `ui.covers` turns cover art off on a terminal that could draw it; it is never *attempted*
  on one the frontend doesn't recognise, so the default is safe everywhere.
  `auth.auto-reauth` / `auth.cookie-browser` drive silent re-authentication.
  `audio.limiter` / `audio.headroom-db` are the output stage, described under `playback.rs`;
  `Audio::limit_amplitude` is the whole interface, `None` meaning *add no filter*, so off is
  byte-identical to the signal path before the setting existed. `headroom-db` is read as a
  depth however it is signed — `40` is 40 dB of headroom, not a ceiling 40 dB above full
  scale — and the sign flip is clamped *after* it rather than beside it, since `40` is both
  wrongly signed and out of range and a chain that fixed only the first left −40 dB standing,
  which `alimiter` rejects outright and so leaves no limiter at all.
  `audio.premium`, `audio.normalize` and `audio.loudness-target` (clamped to
  `LOUDNESS_TARGET_RANGE`, −24 to −6) are the rest of the audio section, described under
  `playback.rs`.
  `download.dir` (`~` expanded; blank means the default) and `download.premium` (try the
  signed-in formats first) configure `download.rs`.
  `remember_cookie_browser` is `Settings::read`, one field changed, `Settings::write`, so the
  user's comments and formatting survive — this is the one file the app both reads and writes,
  and it has one writer.
  `Settings` is the file *as written*, for the GUI's settings page: unvalidated, since a page
  has to show what was chosen (AI on with no key behind it) rather than what the app made of
  it. `Config::from_table` reads through it, so there is one mapping from keys to values.
  `Settings::entries` is the one list of (section, key, value): `edit` writes from it and
  `unknown` checks the file against it, so a new setting is added to the struct, `Default`,
  `from_table`, `config()` and that list, and nowhere else.
  `Settings::write` sets only the keys that differ from the file, through `toml_edit`, and
  keeps the comment beside a replaced value (`put` copies the old value's decor), so a save
  from the page leaves the file as hand-editable as it was. A file that isn't valid TOML is
  an error rather than a save, since writing over it would lose whatever the user meant.

### `tui/`

- **`main.rs`** — logging, ctrlc handler, session setup, builds the tokio runtime, kicks off
  the background library fetch, then hands off to `App::run()`.
- **`app.rs`** — all TUI state and rendering.
  - **Chrome**: no bordered panels. Each panel is a `section()` — an uppercase
    header, an optional right-aligned status, and a rule — separated by
    whitespace. Only *overlays* (the `?` keymap, the lyrics picker) keep a
    border, because they float above other content.
  - **Colour**: every style is a named constant in the `theme` module, and every
    value is an **ANSI named colour** (never `Rgb`/`Indexed`) so the user's own
    terminal palette drives the look. One role per colour — Cyan is focus and
    keys, Green is playing, Yellow warns, Red errors, Magenta is translated
    text, Gray/DarkGray are content metadata and chrome respectively.
  - **Focus** is carried by the section header's colour and by the selection
    style (`SELECTED` vs `SELECTED_BLUR`), since there is no border to tint.
  - **Filter**: `/` opens inline filter mode; `Enter` confirms (keeps filter), `Esc` clears.
  - **Queue**: `a` appends, `d` removes, `o` toggles queue/songs view, `p`/`n` skip.
  - **The cursor** moves through `select_next_bounded` / `select_prev_bounded` rather than
    ratatui's own, which count rows without knowing how many there are: holding `j` at the
    bottom of a list used to walk off the end and take as many `k` presses to come back.
    They also pull a selection left past the end — by a refetch that shortened the list —
    back into it, and select nothing at all in an empty one.
  - **Prefetch**: j/k in Songs warms the CDN URL for the selected + next song. The resolved
    URLs are held by `playback.rs`'s `UrlCache`, bounded at 64 entries and an hour: YouTube's
    own expiry is a few hours, and handing mpv a stale URL costs a failed load and a
    re-resolve — the work the cache exists to save.
  - **Filtering**: `filtered_songs` / `filtered_queue_positions` are memoised, keyed by
    (playlist, query, length) and (queue revision, query). Both are asked for once per frame
    *and* once per keystroke, and recomputing means lowercasing every title and artist in the
    list — at lyric-mode frame rates that is thousands of allocations a second for an answer
    that hasn't changed. `Player::queue_revision` is what makes the queue's key exact, since
    shuffling reorders it without changing its length.
  - **Lyrics**: `y` replaces the right column with a synced-lyrics panel that auto-centres the
    active line; `c` opens a modal to pick a different lrclib record; `r` retries a failed
    fetch. Results are cached per video ID and never re-fetched, so toggling is free —
    `MAX_LYRICS` of them, oldest first, since nothing else ever took one out and a session
    left running all day held every track it had played.
    A lookup is ranked against the length **mpv measured for that track** — `ensure_lyrics`
    waits up to `DURATION_WAIT` for it and falls back to YouTube's rounded figure after
    that. `measured_duration` is what makes "for that track" true: the snapshot's `total`
    holds the *previous* song's length until mpv reports the new one, and using it picked a
    different record, or the same one demoted to plain because the gap looked like a timing
    mismatch. Since the cache entry is terminal, one wrong lookup was the answer for the
    rest of the session.
    The picker collapses records carrying identical lyrics — two thirds of what lrclib
    returns for a popular track — and its left column marks `IN USE` (what the panel is
    showing) and `AUTO` (the record automatic matching resolved to). The record on screen
    is guaranteed a row, since it is often the `/get` hit the search ladder never sees.
  - **Translation**: `i` weaves a translation in under each lyric, in the language
    `lyrics.translate-to` names, from the free endpoint. `I` does the same through the AI model,
    and appears in the hint bar only where `ai_available()` — so the paid path is never a
    keypress away by accident. They are one `TranslateMode` between them: each key turns its
    own translator off again and switching is one press, with the badge marking `ai` when
    that is what is showing. Translated rows are Magenta and italic and carry the same
    `lyric` index as their original (`lyric_rows`), so a pair highlights, wraps and centres
    as the one line it is; the active line's own highlight deliberately stays on the words
    alone. A line whose translation is blank, or identical to the original, gets no row at
    all. Cached per **lrclib record id and translator**, not per video — a translation
    belongs to the words, so `c` gets one of its own and two tracks on the same record share
    one. `MAX_TRANSLATIONS` of them for the session, so replaying a song costs nothing
    either way; only the AI ones outlive it, in `translations.json`. Pressing the same key
    twice is the retry after a failure; `r` fetches another, whichever translator made the
    one on screen, and the answer replaces what was saved when it arrives.
  - **Search**: `s` opens it — a query line, then results in sections: Top results
    (`SearchPage::top`), In your library, Songs, Artists, Albums, Videos. Each row is
    marked `♪ song`, `▶ video`, `● artist`, `◎ album` or `✓ saved`, because they are genuinely
    different things and the choice should be deliberate. "In your library" is
    `Library::search`, asked when the answer lands so playlists that loaded meanwhile count;
    those rows carry their library position (`Item::Track::owned`) and play from their own
    playlist, as that row would, falling back to a loose copy if a refetch has moved them.
    `↵` on a track plays it with the rest of its
    section queued behind (`place_off_library` + `Player::play_list`, as the GUI's
    `play_tracks`); on an artist or album it opens that page. `a`/`A` queue a track,
    `Tab`/`Shift+Tab` jump a section, `/` returns to the query line.
  - **Suggestions** while typing, as the GUI's dropdown has: `search::suggestions` once
    typing pauses for `SUGGEST_AFTER` (150ms, the GUI's debounce), asked from the event
    loop's tick (`ask_suggestions`) since the pause is the trigger and no key marks it.
    Answers are cached per trimmed input, so backspacing shows a known list at once, and one
    for an input since retyped is filed but not shown. They take the panel over the last
    results — completions, then artists and albums, then songs — with **nothing
    highlighted**, so `↵` searches what was typed unless `↓` chose a row. Only the arrows
    move, since every letter has to type; `↑` off the first row returns to the field. A
    chosen row acts as its kind does elsewhere: a completion (`Item::Query`) runs, a card
    opens its page, a song plays its section. `Esc` closes the list first and the search
    second, as the GUI's field does. While typing, the hint bar names only `↵`, `↑`/`↓`
    and `Esc`, since `?` and space are characters there.
  - **Result lists** (`Items`) are what search, suggestions and the pages share: `Item` is a
    heading, a track, a card or a completion, and the cursor steps *over* headings (`step`, `jump_section`), so a
    selected row is never a label. `section_tracks` is the run of tracks around the cursor —
    an album, a page's top songs, search's songs — which is what `↵` queues.
    `render_item_list` draws one, with the detail column beside it where covers can be
    drawn; headings are separated by a row's `top_margin` rather than blank items, so
    selection indices stay one-to-one with rows.
  - **Album and artist pages**: `g`/`G` open the selected song's album or first linked
    artist from any list (the same `selected_track` rule as `P` and `R`), and `↵` opens a
    card. `pages` is a stack over the right column, above search, so `Esc` goes back through
    them to whatever they were opened from; `o`, `H`, `y` and `s` close them all, since each
    asks for a different column. `page_has_focus` mirrors `search_has_focus`. An album's
    detail column is the album itself (its cover held once under its browse id, rather than
    once per track) and its rows drop the album name they would all repeat.
  - **Add to playlist**: `P` opens a modal listing the user's own playlists, for whatever
    song is selected — a search result, a row in songs, queue or history, or the playing
    track in lyrics mode or from the playlists panel (`selected_song`, the same rule `R`
    follows). `AddPicker` takes the song when it opens, so it belongs to no panel and moving
    the selection underneath changes nothing. It used to be `a` in search alone. Its first
    row, "New playlist…", asks for a name and creates a private playlist with the song in
    it; the new playlist is appended to the library (`push_playlist`) and fetched.
    Liked Music is special-cased: its id is literally `LM` and it is the like button rather
    than a playlist items can be added to. `L` likes the playing song, or unlikes it when it
    is already in the session's copy of Liked Music.
  - **Removing from a playlist**: `d` on a playlist's row, pressed twice within the toast's
    two seconds (`pending_remove`), since it is a server-side change with no undo. It needs
    the row's `set_video_id`; in Liked Music it is an unlike instead. The refetch afterwards
    is the same `follow_tracks` path an add takes.
    An add that lands **refetches that playlist** (`refresh_playlist`), so the new track is
    playable in the session that added it rather than at the next start. The refetch is what
    makes `TrackRef`'s "position, not identity" nature dangerous — a like lands at the *top*
    of Liked Music, moving every song down one — so `moved_indices` matches the old tracks to
    the new by video id and `Player::remap_refs` carries the queue, the order Shuffle is
    holding and the playing track across. `None` for every track means nothing moved, which
    is what appending to an ordinary playlist does, and then nothing is touched at all. A
    track that has left the playlist entirely (an edit made in a browser) drops out of the
    queue; if it is the one *playing*, it is filed under the search playlist instead, since
    it is still audibly a track and its lyrics and title have to keep resolving.
    The highlighted result's details are the one place the panel wraps rather than truncates
    (`wrap_words`): the list beside it already shows a cut-down title, so a column whose only
    job is to say more about that row has to actually say more. It breaks between words, and
    falls back to `wrap_n_lines`'s cell-exact split for a run without any — which is also the
    CJK path. Each field is capped (3 lines, then 2, then 2) so a long title can't push the
    kind and length off a short panel.
    `search_has_focus` is the one predicate deciding whether the panel owns the keyboard, and
    the key dispatch, the hint bar and the header colour all read it, so they cannot disagree.
    Typing a query takes every key regardless of focus (as the `P` modal does, ahead of it) — `h` mid-word must
    type an `h` — but once there are results to move through, `h`/`l` are the ordinary panel
    keys and focus returns to the playlists, exactly as in lyrics mode. Running a query moves
    focus to the results, or a search started from the playlists panel would land there.
  - **Downloads** live in `app/downloads.rs`, a second `impl App` in a child module, so they
    reach `App`'s fields without `app.rs` growing further. `w` downloads the selected song (the
    same `selected_track` rule as `P` and `R`), or on the playlists panel the whole playlist
    once; `W` keeps a playlist synced, or in a result list downloads the row's section — a
    whole album; `X` pressed twice deletes the selected download, or on the playlists panel
    the orphans a sync left (else that playlist's downloads); `O` switches between playing
    downloads from disk and streaming them; `S` checks Premium audio and, when the provider is
    all that's missing, installs it on a second press — the one consent it asks for, since it
    runs npm or deno install. A synced playlist is synced again every time it is fetched
    (`sync_playlist`, from `drain_song_channel`). Downloaded rows read `↓ 3:45` and rows in
    flight their percentage, in the duration column; a synced playlist's name gets a `↓`; the
    player bar says how many are left and `disk` when the song playing is a file. Search and
    page rows can't call into `App` from `render_item_list`, a free fn holding the list
    mutably, so `item_marks` works their marks out first. A lyrics record shown online for a
    downloaded song is written to its `.lrc` (`keep_lyrics_if_downloaded`, from
    `remember_lyrics`, which every result passes through), so offline shows what was last seen
    online.
    **Offline** is decided in `main.rs`: `get_playlists` failing with anything but an expired
    session, *and* something downloaded, starts the app on `offline_library` instead of
    quitting. The playlists header says `offline`; search, radio, pages, likes, adds, removes,
    the lyrics picker and refetches each say they need a connection (`offline_refuses`);
    lyrics come from the download's `.lrc` (`offline_lyrics`). Two things are **not written** offline,
    since each would lose data: `library.json` (the loaded library is only its downloaded
    part) and `queue.json` (a restored queue offline is only its downloaded entries — saving it
    turned a 196-song queue into one song, caught in testing). Simulate it with
    `HTTPS_PROXY=http://127.0.0.1:9 ytm`, which leaves mpv playing files untouched.
  - **Now playing card**: in lyrics mode the *playlists* column is given over to the playing
    track — cover centred, then title (Green, since green is what this app means by playing),
    artist, album, a short rule and the length. You are reading rather than browsing at that
    point, and it is the one column wide enough for a square picture without taking room from
    the words. `render_now_playing_card` reserves the cover's square whether or not the image
    has arrived, so nothing moves under the text when it does, and shows a `♪` in the meantime.
    Where no image can be drawn at all the block is centred vertically instead of clinging to
    the top of an empty column.
  - **Cover art** (`kitty.rs`) draws the highlighted result's cover with the kitty graphics
    protocol, and the now-playing card's. `cover_target` — a `(video id, rect)` claimed
    during the frame and acted on after it — is how a panel asks for one; `render` clears it
    first, so a cover can never outlive the panel that wanted it. Track thumbnails ride along
    with the playlist fetch (`Track::thumbnail`), so showing one costs no request of its own.
    It works *around* ratatui rather than through it: the frame is drawn with that
    rectangle left empty, then the image is placed over it afterwards, because the terminal
    composites images above the cell grid. That persistence is what the module is mostly
    about — an image left behind hangs over whatever comes next, so `Canvas` tracks exactly
    what is on screen and where, redraws only when one of those changes (resending a megabyte
    per frame is how a TUI starts to flicker), and deletes on every exit path including
    `Drop`. Support is detected from the environment rather than by querying the terminal:
    crossterm owns stdin in raw mode, and a query a terminal ignores would hang startup — so
    kitty, Ghostty and WezTerm get covers and everything else silently gets none, which is
    the right direction to be wrong in when the failure mode is base64 sprayed across the
    screen. `q=2` on every escape suppresses the terminal's reply, which crossterm would
    otherwise read as keypresses. How many pixels to send is the other half of how a cover
    looks: the terminal is told its target in *cells* and scales the image to fit, so an
    image sent smaller than the rectangle physically holds is scaled **up**, which is what a
    soft cover on a HiDPI display is. `cell_size` therefore asks what a cell really measures
    — `TIOCGWINSZ` via crossterm, an ioctl rather than a query written to the terminal, so
    unlike the support handshake above it cannot hang — and falls back to 10×20 on a zero, an
    implausible size, or no tty. `App::cover_draw_px` turns that into the pixels the
    now-playing card's `MAX_COVER_COLS`-wide box comes to, which is what gets fetched.
    The *shape* of that box is the same measurement used the other way round, and
    `fit_cells` is where both panels get theirs. Two things it settles at once. A cell is
    not square and is not reliably twice as tall as it is wide either, so `n` columns by
    `n / 2` rows — which is what both panels reserved — is a square only by luck: on a 9×20
    cell it is 216 across by 240 down, and since the terminal scales the image to fill
    exactly the cells it was given, the cover comes out 11% too tall. And a cover is not
    always square to begin with, so the box is built from the *picture's* proportions rather
    than an assumed one — `App::cover_aspect` reads them off the cover once it has arrived,
    and answers square until then, which is what album art is and what the reserved block
    should look like while it loads. Whole cells rarely divide out exactly, so the largest
    box within `ASPECT_TOLERANCE` (3%, about nine pixels on a 300-pixel cover) wins rather
    than the exact one — area is visible where the last few pixels of shape are not.
  - **Fitting** (`fit_meta`) is the one rule for a title with metadata after it: the title
    has first claim on the width, each following field takes what is left, and anything cut
    is marked `…`. Used by the songs list, the queue, the search results and the player bar,
    because a `Table` otherwise clips at the column edge — mid-word, and mid-*character* on a
    CJK title, with nothing to show that anything was lost. The width each list can offer is
    computed from its own columns (`track_text_width` and friends) rather than guessed, so
    the ellipsis lands exactly where the clip used to.
  - **Wrapping** (`wrap_n_lines`) measures display *cells*, not `char`s: a CJK lyric is two
    cells per character and would otherwise run to twice the panel width and be clipped.

### `gui/`

The Tauri desktop frontend — `gui/src-tauri` is the fourth workspace member, `gui/src` a
Vite + React app. Answers the question the `ytm-core`/`tui` split set up for: `state.rs`'s
`AppState` holds the same `Session`, `Library` and `Player` the TUI does.

`auth.rs`'s `sign_in` is `Session::setup_with_browser` behind the sign-in screen's browser
picker (see Credential Setup above), then the same `library::bootstrap` an already-signed-in
start runs.

The frontend is laid out by what it is: `App.tsx` holds state, navigation and the menu
builders; `views/` is one file per page (`HomeView`, `PlaylistPage`, `SearchPage`,
`AlbumView`, `ArtistView`, `NowPlayingView` with `LyricsPanel`/`LyricsPicker`);
`components/` the shared pieces (`TrackList`, `PlayerBar`, `Transport`, `PlaylistNav`,
`QueuePanel`, `SearchBox`, `Shelf`, `SongGrid`, `CardActions`, `Menu`, `Modal`, `Tip`, …); `types.ts` re-exports the backend's types from `bindings/`, which `ts-rs` generates from the Rust (`bun run bindings`, also run by `cargo test`) and nobody edits — so a field renamed in Rust is a `tsc` error rather than an `undefined` at runtime; only frontend-only types (`Route`) are written there by hand; `api.ts`'s
`call` is `invoke` with a toast on failure, which is how every error reaches the user — there is
no error box. `context.ts` is two contexts: `ActionsContext` (`navigate`, `toggleLike`, the
menu builders — never changes) and `StateContext` (playlists, the liked set, the playing track,
the route — changes on real events, never on the 250ms tick). They are split so that a link or
a heart, which only needs an action, is not re-rendered by a like or a track change.
`App`'s middle column is a memoised `Content` for the same reason.

**Everything animates, and feedback arrives fast and leaves slowly.** An earlier build had no
hover transitions at all, because a symmetric 120ms fade read as the highlight lagging the
pointer. The rule now is asymmetric, from `App.css`'s motion tokens: a hover takes
`--hover-in` (70ms) to arrive and `--hover-out` (220ms) to leave. That rule lives in `@layer base`
for every button, link, label, input and row, so a component's own `transition` (the lyric
lines, the rail) still wins. A row's or card's hidden controls use the fast duration while their
*ancestor* is hovered, or they would appear a beat behind it. Moving through a menu or the
search suggestions is instant (`transition-duration: 0ms` on the highlighted item), and only
the item left behind fades. Press is a spring in `scale` (`.btn`, `.btn-icon`, `.round-control`,
`.card-action`, …). `motion`'s curves come from `easing.ts`, the numbers behind `--ease-out`
and `--ease-panel`, and the queue panel animates to `var(--queue-w)` itself. A list's stagger
stops at the 30th row, past which rows are off screen and a long playlist would start an
animation per row. `NavHighlight` is memoised, since a `layoutId` element measures itself on
every render and the sidebar renders once per download percent.
Keyframes animate `translate`/`scale` rather than `transform`, since Tailwind 4's translate
utilities are the `translate` property and an animation with fill would override one.
Pages enter from the side they are navigated towards (`Content`, keyed by route, with `dir`
from the nav stack) and never exit, since an exit would hold the old page while the column
scrolls to the top under it. A page's sections, a list's rows and a shelf's cards rise in a
stagger (`.stagger`, and `.route-view` for sections). Every child carries the same animation
*name* and only the delay varies with `nth-child`, so a row renumbered by a removal never
replays it. The sidebar's current item is one `motion` element (`NavHighlight`, a `layoutId`)
that slides between items. The queue panel opens by *width* on the rail's own curve, so the
column and the island give way together. Radix menus, tooltips and dialogs animate on
`data-state="closed"` as well as open, and Radix holds them mounted until that ends.
Play/pause, mode, mute and the heart turn in when their icon changes (`.icon-swap`,
`.heart-pop`, keyed by state), and the player bar's title and cover rise in on a track change.
`prefers-reduced-motion` collapses all of it: a media query for CSS, and
`MotionConfig reducedMotion="user"` for `motion`.
A click is kept cheap the same way: `TrackRow` is
memoised on plain values (`play`, `liked`, `number`) behind handlers that read the list's
latest state through a ref, and selection is a `data-selected` attribute moved on the DOM, so
clicking a row in a 190-row playlist re-renders nothing. Measured click-to-frame went from a
63ms median to 16ms (two frames, the measurement's floor). Hover prefetch waits 250ms on a row
before asking, since sweeping the pointer down a list was an IPC call per row on the main
thread.

Navigation is a route stack (`Route`: home, playlist, search, album, artist) with back and
forward in the header and `⌘[`/`⌘]`. Album and artist pages come from `ytm_core::browse`
(the web client's `browse` endpoint, walked the way `search.rs` walks its response); an
artist's "Top songs" follows the shelf's own "more" playlist for durations and the rest of
the list. Search, album and artist answers are cached per session in their views, so going
back is instant. The header's search field follows the route, so Back through two searches
shows the query whose results are on screen.

**Search** is laid out after Apple Music's. `SearchBox` is the header field and its dropdown:
recent searches when it's empty (`recent.ts`, the webview's own `localStorage` — a per-device
convenience nothing else reads, so not a file in the config directory), and while typing,
`search_suggestions` debounced 150ms and cached per input, so backspacing asks for nothing
twice. ↑/↓ move through it, wrapping through the field itself; Enter takes the highlighted
line or searches what was typed; the first Esc closes the list and only the second leaves
the field. The list is the field's *sibling*, not its child: a `backdrop-filter` ancestor
makes itself the backdrop root, and a nested blur would see only the field. `SearchPage`
shows Top Results (the artist the query names, an album it names, then the best songs —
`topResults`, compared with case and punctuation stripped), In Your Library
(`search_library`, local and instant, so it is asked again as playlists finish loading and
plays from the playlist rather than as a loose track), Artists, Albums, then Songs and Videos
as `SongGrid`s.

Sideways rows go through `Shelf`: arrows on the row's edges, shown while the shelf is
hovered, paging by whole items — the one cut off at the edge becomes the first in view —
since a hidden scrollbar is no way across without a horizontal wheel. `SongGrid` is Apple's
compact song grid, four rows deep and paged sideways, its columns sized to tile the row
exactly at each container width so a page never ends mid-column; the artist page's Top songs
and the search sections use it. `CardActions` lays play and "…" over a card's artwork as a
*sibling* of the card's button (a button can't hold another), with the menu on the card's
wrapper so the "…"'s synthetic `contextmenu` bubbles to it.

**The right-click menu** is one Radix `ContextMenu` for the whole window (`MenuProvider`). A
row's `onContextMenu` calls `menu.show(e, items)`, which fills the menu in the same event the
Radix trigger opens it in; a right-click that no row claimed is suppressed, and text fields
call `nativeMenu` to keep the platform's cut/copy/paste. "…" buttons dispatch a synthetic
`contextmenu` at themselves (`openMenuFrom`), so there is one menu, not two. The row the menu
belongs to is marked `data-menu-open` directly on the DOM (no re-render) and drawn filled in
the accent, as Apple's is. Every action goes through `actions.rs`, which takes a `Target` — a
library row by position, a loose `Track` (search, album, artist), or a history index — and
files a loose one under the search playlist before acting, so Play / Play Next / Play Last /
Start Radio are one command each whatever the row came from. Lists played as a whole (an
album, a result list) go through `play_tracks`, which is `Player::play_list` over the filed
refs. Liking is a toggle now: `set_liked` likes or unlikes and refetches Liked Music, whose
video ids (`liked_ids`) are the frontend's liked set; the heart updates optimistically and
rolls back on failure. "Remove from Playlist" needs the row's `set_video_id`, which
`Track` now carries from the playlist fetch (`#[serde(default)]`, so older `queue.json` and
`history.json` load). "Copy Link" and "Open in YouTube Music" are our own commands over the
clipboard and opener plugins, and build `music.youtube.com` URLs from an id the backend
validates — the page cannot open anything else through them.

Track lists (`TrackList`) follow Apple's conventions: a click selects, a double-click or Enter
plays, and hovering the number shows a play button. Columns are chosen by **container
queries** on the list's own width (`@2xl:`, `@4xl:`), not the window's, since the queue panel
takes room without the window changing size.

`persist.rs` is the queue and the volume, through the same `ytm_core::persistence` functions
`tui/src/app.rs` calls — so `queue.json` and `settings.json` are *one* saved state and not two:
quit the TUI mid-album, open the GUI, and the queue is where it was left. (`lyrics.json` and
`translations.json` were already shared this way, in `lyrics.rs` and `translate.rs`.) Restoring
is driven from the song-batch loop, since a saved entry names a playlist and there is nothing
to resolve it to until that playlist has arrived; saving is `RunEvent::Exit`, which is why
`run()` builds and runs rather than calling `Builder::run` — the same place the TUI's own
save block sits, at the end of `App::run`. One rule is the GUI's alone: an *empty* queue is
written out as an empty queue rather than skipped, because this frontend has a "clear queue"
button and the TUI has no way to empty a queue at all — skipped, the next launch would restore
what the user had just cleared. `None` from a queue that is *not* empty still leaves the file
alone, since that is a quit during loading rather than a deliberate clear.
A restored queue is the reason two things read `playback_started` rather than mpv: it has a
track selected that mpv has never been handed, so `paused` is folded with it (or the bar draws
a Pause button and bouncing equaliser bars over silence), and `total` falls back to YouTube's
duration the way the OS panel already did. The frontend's own half is `playingKey` — the
metadata fetch keyed on the queue entry *and* the video mpv has open, because either can move
without the other; on `track` alone the player bar read "Nothing playing" over a queue that had
just been restored.

`cover.rs` is why the webview never fetches artwork itself. Every cover URL is handed to
`convertFileSrc(url, "cover")` and served by a `cover://` scheme from `ytm_core::cover::fetch_raw`
— the TUI's client — at most `MAX_IN_FLIGHT` (6) at a time, with a small in-memory cache. Left to
itself WebKitGTK fired a request per row the moment a playlist opened (`loading="lazy"` measured as
deferring nothing), ~170 at once, and Google's image CDN answered with **429** for minutes after
while curl from the same machine was served; the TUI never tripped it because it fetches one at a
time. Only `https` URLs on the artwork hosts are fetched, so the scheme is not a proxy the page can
point anywhere. A 404 from `i.ytimg.com` carries a valid 120×90 grey JPEG body that an `img` would
happily decode — passing the status through as a real 404 is what lets the size ladder step down.

Under a rate limit the scheme does three things, because an `img` sees any failure as "this
picture doesn't exist" and steps down to the small copy for good. **Two lanes**
(`ROW_PERMITS`/`LARGE_PERMITS`, split by `is_large` on the URL's size), so the cover being
looked at never queues behind a playlist's row thumbnails. **One shared `Gate`**: a 429 —
`FetchError::RateLimited`, carrying `Retry-After` when the CDN sends one — pauses *every*
fetch, doubling per 429 in a row up to 30s, and while recovering requests go one at a time
until one succeeds, so the queue doesn't stampede back into the limit. **More patience for
large covers** (6 attempts against 3), since the webview shows the small copy underneath
while one waits. The cache is bounded by bytes (48MB), not entries. On the frontend,
`Thumbnail` withholds `src` until the row is near the screen (one shared
`IntersectionObserver`, since `loading="lazy"` defers nothing in WebKitGTK) — a 170-track
playlist opens with ~24 requests, not 170 — `hdLadder` stops at the smallest frame that covers
the size asked for, and the blurred backdrops use the advertised URL (`backdropUrl`), which
always exists and is already cached.

Commands that wait on the network — search and its suggestions, like, add-to-playlist, the three
lyrics commands and translation — are `async` and run their body through `state::off_main` (`spawn_blocking`). A sync
`#[tauri::command]` runs on the main thread, which on Linux also delivers every input event to the
webview, so a lyrics lookup there froze the whole window for the ~2s lrclib took on every track
change. `spawn_blocking` rather than `.await` for the reason `library::bootstrap` gives. A command
module with async commands needs the `#![allow(clippy::unreachable)]` `auth.rs` has, since
`tauri::command`'s async expansion emits one.

`media.rs` drives `ytm_core::media` with `Host::Windowed`. Two differences from the TUI and no
`cfg` for either. There is no tick to drain on, so commands arrive by `media::queued()` and
`spawn_listener` waits on it; and the handle is `!Send` on macOS and belongs to the main thread,
so it lives in a `thread_local!` reached through `run_on_main_thread`, which is an ordinary
dispatch everywhere. Publishing keeps its own diff (`beyond_position`) rather than leaving it
to the backend's, because each call would otherwise cost a main-thread wakeup — the elapsed-time
refresh is capped at one per five seconds *and only while playing*, since paused the position is
frozen and already correct. `player::push` and the ticker both call it, so the desktop panel and
the window learn about a track change from the same event rather than one polling behind the
other.

`history.rs` is the home page's backend, and the interesting part is *where* a play is
recorded. Half a dozen paths start a song — `play`, `jump_to`, `next`, `prev`, a media key, a
search result, the queue advancing at the end of a track — and hooking each is how one gets
missed. All of them end with mpv holding a different video, and `AudioState::track` says so
the moment `begin_track` writes it, so `observe` watches that one field from the same two
places `playback-state` is emitted from and covers every path by construction, including ones
added later. `last_noted` is what makes it once per *song* rather than once per tick, since
the ticker passes through here four times a second with the same id. The file is written per
song rather than at exit — three minutes apart, and a history a crash can erase is one nobody
trusts — on a blocking task, so neither the ticker nor a command waits on it.
A history row is played as `Target::History`, which prefers the *live* library over the
stored copy: if the song is still where it was played from it is played there, so the queue
and the rest of that playlist behave exactly as from the library, and only a playlist that is
gone (or a search track that never had one) falls back to `place_search_result`. The
frontend's home page is `HomeView`, the route the app starts on; its sidebar entry is
highlighted like a playlist's, by the same sliding `NavHighlight`. A companion list of recently played *playlists* was built and then removed — the
`playlists` field went with it, and an older `history.json` still carrying one loads fine,
since serde ignores what it no longer knows about.

The window answers the TUI's letters wherever the action exists in both — `n`/`p`, `m`, `t`,
`s` (focus search), `/` (focus filter), `o` (queue), `H` (home), `y` (now playing), `L` (like
or unlike), `R` (radio from the playing song), `P` (the "Add to Playlist" dialog for the
playing song, with "New Playlist…" in it), and in now playing `c`/`i`/`I` — with `?` opening
`KeymapOverlay`. They go through `keyActions`, a ref rebuilt every render and read by the one
`keydown` listener, so each action sees current state without the listener being re-bound on
the playback tick. The listener stands aside while a dialog or menu is open, since those own
the keyboard. Esc closes, in order, now playing, the queue panel, then goes back a page; in a
text field it blurs it, so the letters work again without the mouse. `get_queue` is only asked
for while the queue panel is open; the single next track (`get_up_next`) is fetched on the
same triggers regardless, for the now-playing view's "Up next" line.

`NowPlayingView` is Apple Music's split: two *halves* of the window, artwork and transport as
one block centred in the left, the lyric sheet centred in the right. Half rather than "as wide
as each needs" is the whole point — it fixes where the columns sit whatever the cover's shape
or the length of a line, so nothing slides sideways between one track and the next; with the
lyric column hidden there is nothing to split against and the block takes the full width. The
transport lives under the artwork rather than across the foot of the window, since spanning
the page put it under the lyric column too, where it was a row of controls for a sheet of
words. The cover's box takes its `aspect-ratio` from the *picture* — square until it decodes,
then whatever `Thumbnail`'s `onAspect` reports — which is `App::cover_aspect`'s rule in the
TUI and matters for the same reason: album art is square and a video's thumbnail is 16:9, and
at this size `object-cover`ing one into the other shows a strip out of the middle of the
artwork rather than the artwork. `maxHeight` on the same box keeps a square cover from pushing
the transport off a short window, and because a ratio is set, clamping the height narrows the
width to match rather than distorting it.

The lyric sheet runs on its own clock (`useActiveLyric`): `elapsed` arrives only every 250ms, so
lines lit late and a clicked line waited for the next tick. Between ticks the position is
extrapolated from wall time and a render is scheduled for the next line's timestamp, not every
frame; a click moves the highlight at once and ignores pre-seek ticks for a second. The seek bars
send one `seek_to` on release (`Slider`'s `onCommit`) — a seek per pointer-move had mpv play a
sliver from each position, which sounded like the wrong speed. The window-sized background blur
carries `will-change-transform`: without its own layer WebKitGTK re-ran the blur on every seek-bar
tick, 170ms frames during playback.

The window's own title bar is hidden on the two platforms that have been looked at, and
each gets there differently. macOS keeps its decorations and hides the bar with
`titleBarStyle: "Overlay"`, which is what leaves the traffic lights floating over the
app's own header (`IS_MAC` and the `pl-20` beside it in `App.tsx` are the space reserved
for them; the header is 54px tall so its contents centre on the lights' y = 27). The lights
are put there by `traffic_lights.rs`, not by `trafficLightPosition`: wry re-applies that only
on a redraw, AppKit's layout passes put the buttons back at the default spot without one
(wry #1747), and a release build showed them 8pt above the header's midline. So the app sets
the frames itself, at setup, page load, and every resize, focus, theme or scale change. Linux has no equivalent — GTK either draws a title bar or it doesn't — so
`tauri.linux.conf.json` sets `decorations: false`, and the header carrying
`data-tauri-drag-region` becomes the only way to move the window. Resizing still works:
tao hit-tests a 5px border on an undecorated GTK window and starts the drag itself. What
is gone with the bar is the close/minimise/maximise buttons, since nothing in the app
draws its own. Windows is untouched and still has the system bar. `decorations: false`
cannot go in `tauri.conf.json` alongside the macOS keys, because on macOS it means a
*borderless* window with no traffic lights either — and platform configs are merged as
RFC 7396, which replaces the whole `app.windows` array rather than merging into it, so
the Linux file has to repeat the window's size and title. Keep the two in step.

**`App.css` component classes live in `@layer components`.** Declared bare after
`@import "tailwindcss"` they were later in source order than the utilities at the same
specificity, so they silently beat any utility on the same element — `.slider-root`'s
`position: relative` once overrode `absolute` on the seek line and drew it across the top of
the bar. Inside the layer a utility always wins, which is what markup expects. Keep new
classes in it. The design tokens are in `@theme`: colours, and a type scale (`text-label`
11px, `text-meta` 12, `text-body` 13, `text-heading` 15, `text-title` 24, `text-display` 30,
`text-lyric`/`text-lyric-sub`) that every size in the app is one of — no `text-[13px]`.

`downloads.rs` is the TUI's `app/downloads.rs` over again, as commands: the same
`ytm_core::download` rules, so a song downloaded in one frontend is downloaded in the other
(one `downloads.json`, one folder of `.lrc`s). `DownloadState` sits in `AppState` — the index,
progress, orphans and the `offline` flag, each a leaf lock never held while taking the library
or the player. `spawn_listener` drains the downloader for the life of the app and emits
`downloads-changed` with the whole `DownloadsView` (the page holds it as sets in
`StateContext`, so a row's marker is one `has`), plus one `downloads-finished` toast per run
of downloads rather than one per song. `sync_playlist` runs from the song-batch loop, so a
synced playlist syncs every time it is fetched. The page's side: "Download" / "Remove
Download" on a song's menu, "Download", "Keep Synced" and "Remove Downloads" on a playlist's,
"Download" on an album's; `TrackRow` takes a plain `download` prop (`"done"`, a percent, or
`null`) so its memo holds; `w` downloads the playing song; and the sidebar's Downloads section
holds the play-from-disk switch, Premium audio's status with its **Set up** button (the GUI's
consent for `premium::install`, as `S`-twice is the TUI's), and the orphans' removal.
**Offline** is `library::start_offline`: a failed `get_playlists` with something downloaded
loads `offline_library`, keeps the client so network commands fail with "Offline — this needs
a connection" from `actions::client`/`search::client`/`radio::start` rather than with a
transport error, and the sidebar says so. `persist::save` writes neither `queue.json` nor
`library.json` offline, for the reason the TUI doesn't; online it writes the library snapshot.
`get_lyrics` answers from the download's `.lrc` offline and rewrites it online when another
record is shown, as does `choose_lyrics`. `setup` is out of `run` now, since the command list alone took `run`
past clippy's hundred lines.

**Settings** (`settings.rs`, `views/SettingsPage.tsx`, `⌘,` or the sidebar's foot) is
`config.toml` as a page. Every change is saved as it is made: switches and menus at once,
text and numbers on Enter or blur, and Esc puts the field back. `save_settings` writes, reloads
`Config`, and applies it to the running app wherever it can. The limiter goes through
`Player::set_audio` → `Cmd::Audio`, which swaps mpv's `af` mid-song. The command is async and
runs through `off_main`, since a save is a read, an fsync'd write and a reload. The download folder
and Premium go through `Downloader::configure`, which also re-arms a Premium the session had
given up on. Everything that reads `AppState::config()` (translation, the AI flag) changes at
once, and `config-changed` has the window fetch `get_config` again for the lyric offset. Only
`ui.covers`, the terminal app's, waits for a restart, and the page says so. `aiKeyFound` is
checked against *this process's* environment, because a windowed app opened from the Dock
does not inherit a shell's exports — the usual reason `I` quietly falls back to the free
translator.

`init_logging` opens `app.log` in the config directory, truncating, at the level and in the
format `tui/src/main.rs` uses. Without it every `log::` line in `ytm-core` is discarded, and a
GUI has no console to have printed them to instead — which is most of what the app knows about
its own auth, playback and media backends.

Its own crate (`ytm-gui`) rather than folded into `tui`, since the two frontends share
nothing but `ytm-core` and Tauri's build artifacts have no reason to touch the ratatui
binary. `bun` drives the frontend half; `cargo` alone builds `gui/src-tauri` but won't
produce a running app without a `bun` build behind it (`tauri.conf.json`'s `frontendDist`).

### Event loop cadence

`event::poll` normally blocks 200 ms, but `App::poll_timeout` shortens it to wake just after
the next lyric boundary while synced lyrics are following playback (clamped to 33–200 ms).
Lyrics mode off ⇒ unchanged 200 ms, so there is no idle cost.

### Keybindings

| Key | Action |
|-----|--------|
| `j` / `k` | Navigate down / up (scroll lyrics in lyrics mode) |
| `PgUp` / `PgDn` | (in lyrics mode) Scroll lyrics five lines |
| `h` / `l` | Switch panels (Playlists ↔ Songs) |
| `Enter` | Open playlist, album or artist / play song / play from queue |
| `/` | Enter filter mode (songs or queue panel) |
| `Esc` | Back a page → re-centre lyrics → close lyrics → clear filter → back to playlists → quit |
| `Space` | Pause / resume |
| `p` / `n` | Previous / next in queue — `p` past 3 s into a track restarts it, at the start it goes back one. Since the restart leaves playback at zero, a run of presses walks back a track at a time, untimed (`Player::restart_or_previous`, shared with the OS's own previous-track key) |
| `←` / `→` | Seek −5s / +5s |
| `↑` / `↓` | Volume +5 / −5 |
| `m` | Mute / unmute |
| `t` | Cycle play mode (Cycle → Single → Shuffle) |
| `a` | Append selected song to queue |
| `A` | Play the selected song next (also from `H`) |
| `d` | Remove selected queue entry; on a playlist's row, pressed twice, remove it from the playlist |
| `D` | (in the queue) Clear the queue |
| `o` | Toggle queue / songs view |
| `H` | Recently played — `history.json`, shared with the GUI's home page |
| `L` | Like the playing song, or unlike it if it is already liked |
| `R` | Radio: replace the queue with a station seeded from the highlighted song (or the playing one in lyrics mode or the playlists panel), topped up as it plays |
| `P` | Add the selected song (or the playing one in lyrics mode or the playlists panel) to one of your playlists, or to a new one |
| `g` / `G` | Open the selected song's album / artist page (`Esc` goes back) |
| `Tab` / `Shift+Tab` | (in search results or an artist page) Next / previous section |
| `w` | Download the selected song; on the playlists panel, the whole playlist once |
| `W` | Keep the highlighted playlist synced (or stop); in search or a page, download the whole section — an album |
| `X` | Delete the selected song's download (twice); on the playlists panel, downloads a synced playlist dropped, else that playlist's |
| `O` | Play downloaded songs from disk, or stream them (remembered) |
| `S` | Premium audio: say what's missing; a second press installs the token provider |
| `s` | Search YouTube Music (suggestions while typing, `↑`/`↓` to pick one; `↵` play or open, `a` queue, `P` add to a playlist, `/` edit query) |
| `y` | Toggle lyrics panel |
| `c` | (in lyrics mode) Choose a different lrclib record |
| `i` | (in lyrics mode) Toggle the translation under each line, from the free endpoint |
| `I` | (in lyrics mode) The same, translated by the AI model instead — only where `lyrics.ai-translation` set it up |
| `r` | (in lyrics mode) Redo the translation on screen, or retry a failed lyrics fetch when there are no words yet. On a playlist whose fetch failed, fetches it again |
| `?` | Full keymap overlay (any key closes it) |
| `q` / `Ctrl+C` | Quit |

Each context's hint list names *every* key that works in it, and `fit_hints` drops
whole hints from the end until what is left fits the terminal — so order is
priority order, and a wider terminal is simply a longer bar. `?` sits no later than sixth
in every list rather than last, because it is the way to the bindings below it and
must survive 80 columns; `the_way_to_the_full_keymap_survives_a_narrow_terminal`
is the test that says so. `App::KEYMAP` is the `?` overlay, and
`the_keymap_and_the_hint_bar_agree` fails if it grows a binding no hint bar names.
`Self::TAIL` (seek, volume, mute, mode, panel, quit) is appended to `browse_hints` and
`lyrics_hints`. `search_hints` and `page_hints` build their own lists by hand instead and
don't carry all of it — mode has no key while a result list has focus, and `↑`/`↓` are
repurposed to move the selection rather than volume.

Note: raw mode clears `ISIG`, so `Ctrl+C` never becomes a signal — `app.rs` matches it as a
key event. The `ctrlc` handler in `main.rs` only covers SIGTERM/SIGHUP.

### Data flow

```
main.rs
  └─ Session::build_client()
  └─ library::get_playlists()  ──► App::new(library, saved_queue, songs_rx, rt_handle)
  └─ library::LibraryFetcher::new()   └─ App::run()
       (tokio tasks → mpsc)                └─ event_loop
                                                ├─ drain_song_channel / drain_lyrics
                                                │  / drain_translations / drain_media
                                                ├─ render
                                                ├─ update_media → media/* → the OS
                                                └─ Player → AudioEngine → libmpv
```

## Dependency notes

Cargo resolves versions more loosely than expected in edition 2024. When adding or updating
dependencies, pin exact versions in `Cargo.toml` and run `cargo tree` to confirm the resolved
version before writing code against a specific API.

**reqwest is on 0.13 in this workspace's own crates, and 0.12 arrives anyway.** Both
`ytmusicapi 0.5` and `rust-translate 0.1.3` require `0.12`, so there is no version of this
where one stack serves everything: `cargo tree -d` lists `reqwest v0.12.28` beside
`v0.13.4`, and `cargo tree -i aws-lc-sys` — which used to report *not found* — now traces
back through `hyper-rustls` to our own two crates, because 0.13's `default-tls` is rustls
with `aws-lc-rs` rather than 0.12's native-tls. That is a C build (cc + cmake) on every
platform the app is built for, Windows included.
Going back to `0.12` in `lrclib/Cargo.toml` and `ytm-core/Cargo.toml` is the one-line way to
restore both, and costs nothing at the call sites — `get`/`query`/`json`/`bytes`/`chunk` are
the same on either. Note 0.13 moved `RequestBuilder::query` behind a **`query` feature**,
where 0.12 has it unconditionally, so a bump in either direction has to touch the features
list as well as the version.

**crossterm is vendored** (`vendor/crossterm`, via `[patch.crates-io]`), because 0.29.0 —
also upstream master as of 2026-09 — spins at 100% CPU once its terminal is closed: the tty
read loop in `src/event/source/unix/mio.rs` retries EOF/EIO forever and never returns to
`event::poll`'s caller, so the shutdown flag is never seen. The patch returns an error
instead. Don't "bump" it away until upstream fixes that loop; the test is to run `ytm` and
close its terminal window, then check it's gone. `App::run` uses `ratatui::try_restore` for
the same scenario — `restore` `eprintln!`s its failure, which panics on a dead tty.

**`mpris-server 0.10`** is a Linux-only target dependency, so Windows and macOS builds never
see zbus at all. Its `tokio` feature matters more than it looks: zbus picks a reactor by
asking `Handle::try_current()` *while the connection is being built*, so `Server::new` has to
be called from inside the runtime (`MediaControls::new` uses `Handle::block_on` for exactly
this) or it silently starts a second, async-io driver thread. `async-io` is compiled either
way — mpris-server depends on zbus with default features, and features unify — which costs
build time only. zbus 5 shares nothing with either reqwest stack.

**The other two media backends are target dependencies for the same reason**, so no build
ever sees more than one of them.

`windows 0.62` (Windows) is namespace-featured, and the list is short because the SMTC here
hangs off a `MediaPlayer` rather than an HWND: `Foundation`, `Media`, `Media_Playback`,
`Storage_Streams`, and `Win32_System_Com` for `CoInitializeEx` alone. `Media_Control` — the
*reading* half, how a client enumerates what every app on the machine is publishing — is a
**dev**-dependency, since only the round-trip test wants it and it has no business in the
shipped binary. No C builds and no second async runtime: WinRT calls are synchronous COM on
a thread of ours.

`objc2 0.6` + `block2` + `objc2-foundation` / `objc2-app-kit` / `objc2-core-foundation` /
`objc2-media-player` 0.3 (macOS). These crates are feature-gated *per class*, so each list is
exactly what `media/nowplaying.rs` names and a missing one shows up as an unresolved import
rather than a link error. Two are non-obvious: `objc2-app-kit` and `objc2-core-foundation`
have to be turned on **on `objc2-media-player`** for `MPMediaItemArtwork`'s
`initWithBoundsSize:requestHandler:` to exist at all, since its signature mentions `NSImage`
and `CGSize`. Keep the block in step with `tools/macos-check/Cargo.toml` — a version or
feature that only exists in one of them proves nothing.

`rust-translate 0.1.3` is the free path's transport, and the source of `supported_languages`
that `normalise_language` checks `lyrics.translate-to` against. It brings no HTTP stack of its
own — its `reqwest 0.12.4` resolves to the 0.12 `ytmusicapi` pulls in, which is also why
0.12 is in the graph whatever this workspace's own crates ask for. It does ask for tokio's
`full` feature set, which unifies across the workspace; that costs build time, nothing at
runtime. See `ytm-core/src/translate.rs` for what it gets wrong and how that is handled.
`ytm-core` names tokio's `macros` itself all the same, for `search_page`'s `join!`: the
unification is an accident of this crate's dependencies, and the split into separate repos
would end it.

The AI path in `translate/llm.rs` calls the Anthropic Messages API over the workspace's own
`reqwest` — no SDK, since there is no official Rust one, and no new HTTP stack. DeepSeek
serves the same request shape at its own host,
so `Provider` carries the four things that differ: the URL, `Authorization: Bearer` against
Anthropic's `x-api-key`, the `max_tokens` ceiling (8192 there, 32000 here), and whether
`output_config` can constrain the reply. It can't on DeepSeek, so the schema goes in the
prompt and `json_object` digs the JSON out of any fence or preamble around it — the two
alignment checks are what make that safe, since a reply that arrives mangled is rejected and
the free path answers instead. Measured at 0.04¢ a song on `deepseek-chat`.

Every request sends `thinking: {"type": "disabled"}`, which both providers accept. It is not
an optimisation: `deepseek-v4-flash` thinks by default, thinking is charged against
`max_tokens`, and it spent all 8192 of them reasoning — no text block at all, `stop_reason:
max_tokens`, 80 seconds to fail, then a silent fall through to the free path. Disabled, the
same request is 3.7s and 541 tokens. Nothing on this path needs deliberation; alignment is a
rule, not a judgement.

`jpeg-decoder 0.3.2` decodes cover art, with `default-features = false` to drop rayon — a
120px thumbnail decodes in well under a millisecond and does not want a thread pool, still
less a second one beside tokio's. It is the only image dependency because it is the only
format that arrives: YouTube's image CDN serves `…-rj`, where `rj` *is* "return JPEG". Base64
for the kitty protocol is hand-written in `tui/src/kitty.rs` for the same reason
`translate::percent_encode` is — a dozen lines of table lookup against a dependency to audit
and pin.

**`tauri 2`** (`gui/src-tauri` only) is what pulls GTK into `Cargo.lock` on Linux — `atk`,
`cairo-rs` and the rest arrive because Tauri's Linux backend is WebKitGTK, not because
`ytm-core`/`tui` gained a dependency on them. It shares the workspace's `tokio`
(`features = ["time", "sync"]`), same reasoning as the `reqwest` version note above.
`tauri-plugin-opener` and `tauri-plugin-clipboard-manager` are used from Rust only, through
`actions.rs`'s own commands; no capability grants the page their JS commands, so the page
can open and copy only what those commands validate.

**`ts-rs 12`** writes `gui/src/bindings/`. It is a *dev*-dependency of `ytm-gui` and an
optional one of `ytm-core` (feature `ts`, turned on only by `ytm-gui`'s dev-dependency), so
neither shipped binary carries it. `bindings.rs`'s `export_bindings` test lists the root types
and exports them with everything they reference; a new type the page receives goes in that
list and gets `#[cfg_attr(test, derive(ts_rs::TS))]` (`feature = "ts"` in `ytm-core`).
`ytmusicapi`'s `Artist`/`Album` are another crate's, so `library::ts` mirrors them and the
fields holding them say `ts(as = …)`. Large integers export as `number`, not `bigint`, since
JSON arrives as numbers.

The frontend's libraries: Radix (`react-context-menu`, `react-dialog`, `react-tooltip`,
`react-slider`) for the parts with real keyboard and focus behaviour to get right — menus with
submenus and typeahead, modal focus traps — and `sonner` for toasts. All are styled from
`App.css`; none brings a theme of its own.

**Workspace clippy lints** (`[workspace.lints.clippy]`, `clippy.toml`) went in ahead of a
planned split into separate `ytm-core`/`ytm-tui`/`lrclib` repos, so each would start life
already held to the bar: `nursery`/`pedantic` denied wholesale, plus `unwrap_used`,
`expect_used`, `panic`, `indexing_slicing`, `arithmetic_side_effects` and others
individually. `clippy.toml` allows those back in test code only.

None of the three actually was, for a while. A member inherits that table only by saying
`[lints] workspace = true`, and only `gui/src-tauri` ever did — so a `#[deny]`-level
`indexing_slicing` sat next to `self.queue[pos]` in `player.rs` while a clean
`cargo clippy --workspace` reported it. Opting the three in surfaced ~650 findings, and
underneath them a clippy ICE (`large_futures`, on this workspace's async fns) that had been
aborting the run and hiding the rest. What could hide a panic is fixed; the remainder is a
counted `#![allow]` list at the top of each crate, which is a backlog rather than a
dismissal — everything not named there is denied, so the gate is real for new code. `flake.nix` is the matching dev shell —
`mpv-unwrapped` (the wrapped `mpv` package's runtime wrapper is no use to a build), yt-dlp,
ffmpeg, and per-OS libs for what `media/mpris.rs` (Linux) and `media/nowplaying.rs`
(Darwin) each need.

Key deps: `ratatui 0.30`, `ytmusicapi 0.5`, `libmpv2 6`, `reqwest 0.13` (and `0.12`, pulled
in by `ytmusicapi` and `rust-translate`), `thiserror 2`, `toml 1` / `toml_edit 0.25`,
`mpris-server 0.10` (Linux only), `windows 0.62` (Windows only),
`objc2 0.6` + `objc2-* 0.3` + `block2 0.6` (macOS only), `tauri 2` (`gui/src-tauri` only),
`rust-translate 0.1.3`, `ctrlc 3` (termination feature), `simplelog 0.12`, `rand 0.10`,
`dirs 6`, `throbber-widgets-tui 0.11`.
