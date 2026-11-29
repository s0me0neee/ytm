//! `config.toml` — the settings a user edits by hand.
//!
//! Read once at startup. Everything here has a working default, and a file
//! that is missing, unreadable or malformed falls back to those defaults with a
//! warning in the log: a typo in a config file must never stop the music.

use serde::{Deserialize, Deserializer, Serialize};

use crate::session::config_toml_path;

/// The furthest [`Lyrics::offset`] may be pushed, in seconds.
///
/// Sync corrections are fractions of a second; anything past half a minute is a
/// typo (a millisecond value, most likely) rather than an intention, and would
/// leave the panel showing lyrics from a different part of the song entirely.
pub const MAX_LYRICS_OFFSET: f64 = 30.0;

/// How far below full scale [`Audio::headroom_db`] may be asked to sit.
///
/// The floor is libavfilter's, not a taste judgement: `alimiter`'s `limit`
/// bottoms out at 0.0625, which is −24 dBFS, and a value past it is rejected
/// by the filter rather than clamped by it — leaving mpv with no filter at
/// all, which is the one outcome this setting exists to prevent.
pub const MIN_HEADROOM_DB: f64 = -24.0;

/// The range [`Audio::loudness_target`] may be set in, in LUFS: quieter than
/// broadcast's −24 is mostly noise floor, louder than −6 leaves nothing to normalise.
pub const LOUDNESS_TARGET_RANGE: (f64, f64) = (-24.0, -6.0);

/// Written on a fresh install, and in place of the bare header that older
/// versions left behind. Every setting is commented out at its default, so the
/// file doubles as the documentation for what can be set.
pub const TEMPLATE: &str = "\
# yt-music-tui configuration

[lyrics]
# Shift every lyric line, in seconds, against the timings the lrclib record
# carries. Negative switches lines *early*, positive switches them *late*.
# Applies to every song. Fractions are the useful range — try -0.3 if lines
# consistently arrive a moment after they are sung.
#offset = 0.0
# Show a translation under each lyric, in this language: \"zh\", \"fr\", \"en\".
# Press `i` in the lyrics panel to turn it on and off. Empty means the key
# does nothing, which is the default — translation is never fetched unasked.
#translate-to = \"\"

# Offer an AI model as a second translator, on `I` (shift-i). `i` stays the free
# one whatever this is set to. The whole song goes in one request, so a sentence
# spanning several lyric lines is read as a sentence — the free endpoint splits
# on newlines and cannot. Costs under a cent per song, charged to your own API
# key; nothing is sent to any API until you press `I`.
#ai-translation = false
# Which model, when the above is on.
#ai-model = \"claude-haiku-4-5\"
# Environment variable holding the API key. The key itself is never read from
# this file, so config.toml stays safe to copy around.
#
# Its name also picks the provider: name a DeepSeek variable and requests go to
# DeepSeek's Anthropic-compatible endpoint instead. Two lines is the whole
# switch —
#   ai-model = \"deepseek-chat\"
#   ai-key-env = \"DEEPSEEK_API_KEY\"
# and changing only the key line is enough: a Claude model left behind a
# DeepSeek key becomes that provider's default.
#ai-key-env = \"ANTHROPIC_API_KEY\"

[ui]
# Show cover art in the search panel, using the kitty graphics protocol. Only
# ever attempted on a terminal known to speak it — kitty, Ghostty, WezTerm —
# so the default is safe everywhere; set false to turn it off on one that does.
#covers = true

[auth]
# Renew an expired session by re-running yt-dlp against the browser below,
# instead of asking which method to use. Set false to always be asked.
#auto-reauth = true
# The browser yt-dlp reads cookies from. Filled in for you the first time you
# set up with one; edit it if you switch browsers.
#cookie-browser = \"firefox\"

[audio]
# Hold loud masters under full scale instead of letting them clip, this far
# below it. Quiet songs pass through untouched.
#limiter = true
#headroom-db = -1.0
# Stream Premium's 256 kbps formats when signed in and the token provider is
# set up (`S` in the terminal app, Set up in the window). Anonymous otherwise.
#premium = true
# Turn loud songs down to the same loudness, by gain alone, using the figure
# YouTube measured for each one (or ffmpeg's, for a download). Never turns a
# song up, so nothing is pushed into the limiter.
#normalize = true
# The loudness songs are brought down to, in LUFS. -14 is what most streaming
# services use; -10 keeps more of a loud master's level.
#loudness-target = -14.0
";

/// The one-line file older versions wrote. Recognised so it can be replaced
/// with [`TEMPLATE`]; anything else is the user's and is never touched.
pub(crate) const LEGACY_STUB: &str = "# yt-music-tui configuration\n";

/// Accepts `-1` as well as `-1.0`.
///
/// TOML types those differently and serde would reject the integer, dropping
/// the user's whole config back to defaults over a missing `.0`.
fn seconds<'de, D: Deserializer<'de>>(de: D) -> std::result::Result<f64, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Either {
        Float(f64),
        Int(i64),
    }
    Ok(match Either::deserialize(de)? {
        Either::Float(f) => f,
        Either::Int(i) => i as f64,
    })
}

/// `offset`, as a type [`field`] can read.
#[derive(Deserialize)]
struct Seconds(#[serde(deserialize_with = "seconds")] pub f64);

#[derive(Debug, Clone, Default)]
pub struct Config {
    pub lyrics: Lyrics,
    pub ui: Ui,
    pub auth: Auth,
    pub audio: Audio,
    pub download: Download,
}

/// Where downloads go, and whether to try the signed-in formats first.
#[derive(Debug, Clone)]
pub struct Download {
    /// `~` is expanded. Defaults to a folder in the OS's own music directory.
    pub dir: std::path::PathBuf,
    /// Ask yt-dlp for the Premium 256 kbps AAC with the session's cookies
    /// before the anonymous Opus. Falls back by itself when that gets nothing.
    pub premium: bool,
}

impl Default for Download {
    fn default() -> Self {
        Self {
            dir: default_download_dir(),
            premium: true,
        }
    }
}

/// `YT Music` in the music folder: `~/Music` on macOS and Windows, the XDG
/// music directory on Linux, `~/Music` wherever the OS names none.
#[must_use]
pub fn default_download_dir() -> std::path::PathBuf {
    dirs::audio_dir()
        .or_else(|| dirs::home_dir().map(|h| h.join("Music")))
        .unwrap_or_else(|| std::path::PathBuf::from("Music"))
        .join("YT Music")
}

/// `~/x` and `~` as the home directory, since `dir` is hand-written.
fn expand_home(path: &str) -> std::path::PathBuf {
    let home = dirs::home_dir();
    match (path.strip_prefix('~'), home) {
        (Some(rest), Some(home)) if rest.is_empty() || rest.starts_with(['/', '\\']) => {
            home.join(rest.trim_start_matches(['/', '\\']))
        }
        _ => std::path::PathBuf::from(path),
    }
}

/// What the engine does to the signal between the decoder and the sound card.
///
/// `Copy`, because it is handed to [`crate::Player::new`] and travels from
/// there to the audio thread, which outlives the `Config` the frontend read
/// it out of.
#[derive(Debug, Clone, Copy)]
pub struct Audio {
    /// Hold the signal below full scale so a loud master cannot clip the
    /// output.
    ///
    /// On by default, because what it prevents is not a matter of taste.
    /// Measured over five tracks resolved from YouTube's own CDN, four
    /// decoded to peaks *above* 0 dBFS — up to +2.0 dBTP — which the sound
    /// card can only render by flattening them. This is not the codec's
    /// doing: modern masters are cut that hot deliberately, on the
    /// assumption the player has headroom, and mpv is given none. The cost
    /// on the measured material was 0.5 LU of loudness, so it earns its
    /// place by never being audible except where it replaces clipping.
    pub limiter: bool,
    /// Where the ceiling sits, in dB below full scale. Negative.
    ///
    /// −1 dBFS is the usual mastering allowance, and enough here: through
    /// mpv's own pipeline it measured −0.2 dBTP on a track that arrived at
    /// +1.8, so the inter-sample peaks the sample-domain limiter cannot see
    /// still land under the line. Deeper trades loudness for margin.
    pub headroom_db: f64,
    /// Stream Premium's 256 kbps formats when signed in and the token
    /// provider is installed.
    pub premium: bool,
    /// Bring each song to [`Audio::loudness_target`] by gain alone.
    pub normalize: bool,
    /// In LUFS. Songs louder than this are turned down to it; none are turned up.
    pub loudness_target: f64,
}

impl Default for Audio {
    fn default() -> Self {
        Self {
            limiter: true,
            headroom_db: -1.0,
            premium: true,
            normalize: true,
            loudness_target: -14.0,
        }
    }
}

impl Audio {
    /// The ceiling as libavfilter's `alimiter` wants it: a linear amplitude
    /// rather than dB. `None` when the limiter is off, which is what the
    /// engine reads as "add no filter at all".
    #[must_use]
    pub fn limit_amplitude(&self) -> Option<f64> {
        self.limiter.then(|| 10.0_f64.powf(self.headroom_db / 20.0))
    }

    /// The gain for a song measured at `lufs`, in dB: down to the target and
    /// never up, since a boost would push a song's peaks into the limiter and
    /// YouTube gives no peak figure to say how far one could safely go.
    /// `None` when there is nothing to do.
    #[must_use]
    pub fn gain_db(&self, lufs: Option<f64>) -> Option<f64> {
        let lufs = lufs.filter(|l| l.is_finite())?;
        let gain = self.loudness_target - lufs;
        // A tenth of a dB is below what anyone can hear, and not worth a filter.
        (self.normalize && gain < -0.1).then_some(gain)
    }
}

#[derive(Debug, Clone)]
pub struct Ui {
    /// Show cover art in the search panel where the terminal can draw it.
    ///
    /// On by default because it is *asked for* rather than assumed: the
    /// frontend only tries where it recognises the terminal, so a terminal that
    /// would print the escape sequences as text never gets them. This setting
    /// is for turning it off on one that could.
    pub covers: bool,
}

impl Default for Ui {
    fn default() -> Self {
        Self { covers: true }
    }
}

#[derive(Debug, Clone)]
pub struct Auth {
    /// Renew an expired session with yt-dlp instead of asking. Only ever does
    /// anything once [`Auth::cookie_browser`] is known, which is why it can
    /// default on: until a browser has been chosen there is nothing to run.
    pub auto_reauth: bool,
    /// The browser yt-dlp reads cookies from, lowercase — `"firefox"`. Written
    /// here the first time setup completes with one, so the next expiry needs
    /// no conversation. Empty when setup was done by pasting a cURL command,
    /// which yt-dlp can't repeat.
    pub cookie_browser: String,
}

impl Default for Auth {
    fn default() -> Self {
        Self {
            auto_reauth: true,
            cookie_browser: String::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Lyrics {
    /// Seconds to shift every lyric line by. Negative is early, positive late.
    pub offset: f64,
    /// Language code to translate lyrics into — `"zh"`, `"fr"`, `"en"`. Empty
    /// disables translation entirely, which is the default: nothing is ever
    /// sent to a translation service unless a language is named here.
    ///
    /// Normalised by [`Config::validated`] to the spelling the endpoint uses,
    /// and cleared if it isn't a language the endpoint knows.
    pub translate_to: String,
    /// Translate with Claude instead of the free endpoint. `false` — the
    /// default — is the original behaviour in every respect: the `rust-translate`
    /// path, no API key, nothing billed, nothing sent to any API.
    ///
    /// Turned off again by [`Config::validated`] when no API key can be found,
    /// so a half-finished setup falls back rather than failing on every song.
    pub ai_translation: bool,
    /// Model to translate with. Only consulted when [`Self::ai_translation`]
    /// is on.
    pub ai_model: String,
    /// Environment variable holding the API key. Named here rather than
    /// holding the key itself, so `config.toml` stays safe to share and the
    /// secret lives wherever the user already keeps secrets.
    ///
    /// Its *name* also picks the provider — `DEEPSEEK_API_KEY` goes to
    /// DeepSeek's Anthropic-compatible endpoint. A key belongs to one API, so
    /// there is nothing else to set.
    pub ai_key_env: String,
}

impl Default for Lyrics {
    fn default() -> Self {
        Self {
            offset: 0.0,
            translate_to: String::new(),
            // Off, so the default install behaves exactly as it did before this
            // backend existed. The model and key-variable names default to
            // something usable, so turning the flag on is the only edit needed.
            ai_translation: false,
            ai_model: "claude-haiku-4-5".to_string(),
            ai_key_env: "ANTHROPIC_API_KEY".to_string(),
        }
    }
}

impl Lyrics {
    /// The API key, read from the environment variable [`Self::ai_key_env`]
    /// names. `None` when unset or blank.
    #[must_use]
    pub fn ai_key(&self) -> Option<String> {
        key_in_env(&self.ai_key_env)
    }

    /// Whether the AI backend is usable: asked for, a model named, and its key
    /// found. `I` is offered only when this is true.
    #[must_use]
    pub fn ai_available(&self) -> bool {
        self.ai_translation && !self.ai_model.is_empty() && self.ai_key().is_some()
    }

    /// Whose API the key is for, read off the variable's name.
    #[must_use]
    pub fn ai_provider(&self) -> crate::translate::Provider {
        crate::translate::Provider::for_key_env(&self.ai_key_env)
    }

    /// The translator to use. `use_ai` is the user's choice — `i` against `I` —
    /// and falls back to the free endpoint when the AI side isn't configured.
    #[must_use]
    pub fn backend(&self, use_ai: bool) -> crate::translate::Backend {
        crate::translate::Backend {
            to: self.translate_to.clone(),
            ai: self
                .ai_key()
                .filter(|_| use_ai && self.ai_available())
                .map(|api_key| crate::translate::Ai {
                    model: self.ai_model.clone(),
                    api_key,
                    provider: self.ai_provider(),
                }),
        }
    }
}

/// One setting, or its default with a word in the log about why.
///
/// `config.toml` is hand-edited, so `offset = "0.5"` and `ai-translation =
/// "true"` are the kind of thing that turns up in it.
fn field<T: serde::de::DeserializeOwned>(
    section: Option<&toml::Table>,
    key: &str,
    default: T,
) -> T {
    let Some(value) = section.and_then(|s| s.get(key)) else {
        return default;
    };
    T::deserialize(value.clone()).unwrap_or_else(|e| {
        log::warn!("config: {key} = {value:?} won't do ({e}) — using the default");
        default
    })
}

/// Anything in the file this app doesn't read, named as the user wrote it.
///
/// Silence here would be worse than it sounds: `translate_to` for
/// `translate-to` parses perfectly well and simply does nothing, leaving the
/// user looking at a setting that appears not to work.
fn unknown(table: &toml::Table) -> Vec<String> {
    let known = Settings::default().entries();
    let mut out = Vec::new();
    for (name, value) in table {
        let section = value
            .as_table()
            .filter(|_| known.iter().any(|(s, _, _)| s == name));
        let Some(section) = section else {
            out.push(name.clone());
            continue;
        };
        out.extend(
            section
                .keys()
                .filter(|key| !known.iter().any(|(s, k, _)| s == name && k == key))
                .map(|key| format!("{name}.{key}")),
        );
    }
    out
}

/// `config.toml`'s text, `None` when there is no file yet.
fn read_raw() -> Result<Option<String>, String> {
    let path = config_toml_path();
    match std::fs::read_to_string(&path) {
        Ok(raw) => Ok(Some(raw)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("can't read {} ({e})", path.display())),
    }
}

impl Config {
    /// Reads `config.toml`, falling back to defaults on any problem.
    pub fn load() -> Self {
        let raw = match read_raw() {
            Ok(Some(raw)) => raw,
            Ok(None) => return Self::default(),
            Err(e) => {
                log::warn!("config: {e} — using defaults");
                return Self::default();
            }
        };

        // Only a syntax error costs the whole file; a value that is the wrong
        // *type* costs its own key and nothing else, so a stray quote around a
        // number can't take the browser setting down with it.
        match raw.parse::<toml::Table>() {
            Ok(table) => {
                for name in unknown(&table) {
                    log::warn!("config: {name} is not a setting this app reads — ignoring it");
                }
                Self::from_table(&table).validated()
            }
            Err(e) => {
                log::warn!("config: config.toml is not valid TOML ({e}) — using defaults");
                Self::default()
            }
        }
    }

    fn from_table(table: &toml::Table) -> Self {
        Settings::from_table(table).config()
    }

    /// Replaces out-of-range values with usable ones, saying so in the log.
    fn validated(mut self) -> Self {
        let offset = self.lyrics.offset;
        if !offset.is_finite() {
            log::warn!("config: lyrics.offset is not a number — ignoring it");
            self.lyrics.offset = 0.0;
        } else if offset.abs() > MAX_LYRICS_OFFSET {
            let clamped = offset.clamp(-MAX_LYRICS_OFFSET, MAX_LYRICS_OFFSET);
            log::warn!("config: lyrics.offset {offset}s is out of range — clamping to {clamped}s");
            self.lyrics.offset = clamped;
        }

        if self.lyrics.offset != 0.0 {
            log::info!("config: lyrics.offset {}s", self.lyrics.offset);
        }

        // A positive headroom is the sign error this setting invites — asking
        // for room *above* full scale, which is the clipping it exists to
        // stop. Taken as the magnitude the user meant rather than refused,
        // since there is only one thing `headroom-db = 1` can mean.
        let db = self.audio.headroom_db;
        let mut fixed = if db.is_finite() {
            db
        } else {
            log::warn!("config: audio.headroom-db is not a number — using the default");
            Self::default().audio.headroom_db
        };
        if fixed > 0.0 {
            log::warn!(
                "config: audio.headroom-db {db} is above full scale — reading it as {}",
                -fixed
            );
            fixed = -fixed;
        }
        // After the flip, never as a branch beside it: `headroom-db = 40` is
        // both wrongly signed *and* far out of range, and a chain that took
        // only the first of those left −40 dB standing — 0.01 linear, under
        // `alimiter`'s floor, so the filter is rejected and there is no
        // limiter at all.
        if fixed < MIN_HEADROOM_DB {
            log::warn!(
                "config: audio.headroom-db {fixed} is out of range — clamping to {MIN_HEADROOM_DB}"
            );
            fixed = MIN_HEADROOM_DB;
        }
        self.audio.headroom_db = fixed;

        let (lo, hi) = LOUDNESS_TARGET_RANGE;
        let target = self.audio.loudness_target;
        if !target.is_finite() {
            log::warn!("config: audio.loudness-target is not a number — using the default");
            self.audio.loudness_target = Self::default().audio.loudness_target;
        } else if !(lo..=hi).contains(&target) {
            let clamped = target.clamp(lo, hi);
            log::warn!(
                "config: audio.loudness-target {target} is out of range — clamping to {clamped}"
            );
            self.audio.loudness_target = clamped;
        }

        if self.audio.limiter {
            log::info!(
                "config: audio limiter on at {} dBFS",
                self.audio.headroom_db
            );
        } else {
            log::info!("config: audio limiter off — a loud master can clip the output");
        }

        // Checked here rather than at the point of use, because an unknown
        // code is not an error the endpoint reports: it answers `tl=zzz` with
        // the text unchanged, which looks like a translation that silently
        // never works. Better to say so once, at startup, and stay off.
        let want = self.lyrics.translate_to.trim().to_string();
        self.lyrics.translate_to = match crate::translate::normalise_language(&want) {
            Some(code) => {
                log::info!("config: lyrics.translate-to {code:?}");
                code.to_string()
            }
            None => {
                if !want.is_empty() {
                    log::warn!(
                        "config: lyrics.translate-to {want:?} is not a language code — \
                         translation is off"
                    );
                }
                String::new()
            }
        };

        // A model with no key behind it would fail on the first lyric and keep
        // failing, so it is turned off here instead — the free endpoint still
        // works, and the log says why the better one isn't being used.
        self.lyrics.ai_model = self.lyrics.ai_model.trim().to_string();
        self.lyrics.ai_key_env = self.lyrics.ai_key_env.trim().to_string();

        // The key's variable names the provider, so a model from the *other*
        // provider can only be left over from before the key was changed — and
        // sending it would 404 on every song. Substituting the provider's own
        // default is what the user meant by swapping the key; a name neither
        // family claims is left alone, since it may well be a snapshot id.
        let provider = self.lyrics.ai_provider();
        if let Some(named) = crate::translate::Provider::of_model(&self.lyrics.ai_model)
            && named != provider
        {
            log::warn!(
                "config: lyrics.ai-model {:?} is not a {} model, and ${} is — using {:?}",
                self.lyrics.ai_model,
                provider.label(),
                self.lyrics.ai_key_env,
                provider.default_model()
            );
            self.lyrics.ai_model = provider.default_model().to_string();
        }

        if self.lyrics.ai_translation {
            if self.lyrics.ai_model.is_empty() {
                log::warn!("config: lyrics.ai-translation is on but ai-model is empty — off");
                self.lyrics.ai_translation = false;
            } else if self.lyrics.ai_key().is_some() {
                log::info!(
                    "config: lyrics.ai-translation on, {} {:?} (key from ${})",
                    provider.label(),
                    self.lyrics.ai_model,
                    self.lyrics.ai_key_env
                );
            } else {
                log::warn!(
                    "config: lyrics.ai-translation is on but ${} is empty or unset — \
                     falling back to the free translator",
                    self.lyrics.ai_key_env
                );
                self.lyrics.ai_translation = false;
            }
        }

        self
    }
}

/// `config.toml` as written: what a settings page shows and edits.
///
/// Not validated, unlike [`Config`] — a page has to show what the user chose
/// (an AI flag that is on with no key behind it), not what the app made of it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct Settings {
    pub lyrics_offset: f64,
    pub translate_to: String,
    pub ai_translation: bool,
    pub ai_model: String,
    pub ai_key_env: String,
    pub covers: bool,
    pub auto_reauth: bool,
    pub cookie_browser: String,
    pub limiter: bool,
    pub headroom_db: f64,
    pub premium_streaming: bool,
    pub normalize: bool,
    pub loudness_target: f64,
    /// Blank is the default folder.
    pub download_dir: String,
    pub premium: bool,
}

impl Default for Settings {
    fn default() -> Self {
        let d = Config::default();
        Self {
            lyrics_offset: d.lyrics.offset,
            translate_to: d.lyrics.translate_to,
            ai_translation: d.lyrics.ai_translation,
            ai_model: d.lyrics.ai_model,
            ai_key_env: d.lyrics.ai_key_env,
            covers: d.ui.covers,
            auto_reauth: d.auth.auto_reauth,
            cookie_browser: d.auth.cookie_browser,
            limiter: d.audio.limiter,
            headroom_db: d.audio.headroom_db,
            premium_streaming: d.audio.premium,
            normalize: d.audio.normalize,
            loudness_target: d.audio.loudness_target,
            download_dir: String::new(),
            premium: d.download.premium,
        }
    }
}

impl Settings {
    /// The file as it stands. An error only for a file that exists and can't be
    /// read as TOML, since writing over one would lose whatever the user meant.
    pub fn read() -> Result<Self, String> {
        read_raw()?.map_or_else(|| Ok(Self::default()), |raw| Self::parse(&raw))
    }

    fn parse(raw: &str) -> Result<Self, String> {
        raw.parse::<toml::Table>()
            .map(|table| Self::from_table(&table))
            .map_err(|e| format!("config.toml is not valid TOML ({e})"))
    }

    /// Each setting on its own, so one unusable value doesn't discard the rest of the file.
    fn from_table(table: &toml::Table) -> Self {
        let section = |name: &str| table.get(name).and_then(toml::Value::as_table);
        let (lyrics, ui, auth) = (section("lyrics"), section("ui"), section("auth"));
        let (audio, download) = (section("audio"), section("download"));
        let d = Self::default();
        Self {
            lyrics_offset: field(lyrics, "offset", Seconds(d.lyrics_offset)).0,
            translate_to: field(lyrics, "translate-to", d.translate_to),
            ai_translation: field(lyrics, "ai-translation", d.ai_translation),
            ai_model: field(lyrics, "ai-model", d.ai_model),
            ai_key_env: field(lyrics, "ai-key-env", d.ai_key_env),
            covers: field(ui, "covers", d.covers),
            auto_reauth: field(auth, "auto-reauth", d.auto_reauth),
            cookie_browser: field(auth, "cookie-browser", d.cookie_browser),
            limiter: field(audio, "limiter", d.limiter),
            // Through `Seconds` for the same reason `lyrics.offset` is:
            // `headroom-db = -1` is the spelling a person writes, and serde
            // would reject the integer over the missing `.0`.
            headroom_db: field(audio, "headroom-db", Seconds(d.headroom_db)).0,
            premium_streaming: field(audio, "premium", d.premium_streaming),
            normalize: field(audio, "normalize", d.normalize),
            loudness_target: field(audio, "loudness-target", Seconds(d.loudness_target)).0,
            download_dir: field(download, "dir", d.download_dir),
            premium: field(download, "premium", d.premium),
        }
    }

    /// What the app runs on, before [`Config::validated`].
    fn config(self) -> Config {
        let dir = self.download_dir.trim();
        Config {
            lyrics: Lyrics {
                offset: self.lyrics_offset,
                translate_to: self.translate_to,
                ai_translation: self.ai_translation,
                ai_model: self.ai_model,
                ai_key_env: self.ai_key_env,
            },
            ui: Ui {
                covers: self.covers,
            },
            auth: Auth {
                auto_reauth: self.auto_reauth,
                cookie_browser: self.cookie_browser,
            },
            audio: Audio {
                limiter: self.limiter,
                headroom_db: self.headroom_db,
                premium: self.premium_streaming,
                normalize: self.normalize,
                loudness_target: self.loudness_target,
            },
            download: Download {
                dir: if dir.is_empty() {
                    default_download_dir()
                } else {
                    expand_home(dir)
                },
                premium: self.premium,
            },
        }
    }

    /// Writes the settings that differ from the file, leaving the rest of it —
    /// comments, order, keys at their defaults — as the user left it.
    pub fn write(&self) -> Result<(), String> {
        let path = config_toml_path();
        let raw = read_raw()?.unwrap_or_else(|| TEMPLATE.to_string());
        let Some(updated) = self.edit(&raw)? else {
            return Ok(());
        };
        crate::session::write_private(&path, &updated)
            .map_err(|e| format!("can't write {} ({e})", path.display()))?;
        log::info!("config: settings saved to {}", path.display());
        Ok(())
    }

    /// Every setting with the section and key it is written under: the one list
    /// `edit` writes from and [`unknown`] checks the file against.
    fn entries(&self) -> [(&'static str, &'static str, toml_edit::Value); 15] {
        [
            ("lyrics", "offset", self.lyrics_offset.into()),
            ("lyrics", "translate-to", self.translate_to.as_str().into()),
            ("lyrics", "ai-translation", self.ai_translation.into()),
            ("lyrics", "ai-model", self.ai_model.as_str().into()),
            ("lyrics", "ai-key-env", self.ai_key_env.as_str().into()),
            ("ui", "covers", self.covers.into()),
            ("auth", "auto-reauth", self.auto_reauth.into()),
            (
                "auth",
                "cookie-browser",
                self.cookie_browser.as_str().into(),
            ),
            ("audio", "limiter", self.limiter.into()),
            ("audio", "headroom-db", self.headroom_db.into()),
            ("audio", "premium", self.premium_streaming.into()),
            ("audio", "normalize", self.normalize.into()),
            ("audio", "loudness-target", self.loudness_target.into()),
            ("download", "dir", self.download_dir.as_str().into()),
            ("download", "premium", self.premium.into()),
        ]
    }

    /// `raw` with this applied, or `None` when nothing differs.
    fn edit(&self, raw: &str) -> Result<Option<String>, String> {
        let was = Self::parse(raw)?;
        if *self == was {
            return Ok(None);
        }
        let mut doc = raw
            .parse::<toml_edit::DocumentMut>()
            .map_err(|e| format!("config.toml is not valid TOML ({e})"))?;
        for ((section, key, value), (_, _, old)) in self.entries().into_iter().zip(was.entries()) {
            // As TOML text: a float is either the one in the file or a new one.
            if value.to_string() != old.to_string() {
                put(&mut doc, section, key, value);
            }
        }
        Ok(Some(doc.to_string()))
    }
}

/// Sets `[section] key`, keeping the comment that sat beside the old value.
fn put(doc: &mut toml_edit::DocumentMut, section: &str, key: &str, mut value: toml_edit::Value) {
    if !doc.get(section).is_some_and(toml_edit::Item::is_table_like) {
        doc.insert(section, toml_edit::table());
    }
    let Some(table) = doc
        .get_mut(section)
        .and_then(toml_edit::Item::as_table_like_mut)
    else {
        return;
    };
    // Assigned in place: `insert` would replace the key too, and a comment above it with it.
    match table.get_mut(key) {
        Some(slot) => {
            if let Some(old) = slot.as_value() {
                *value.decor_mut() = old.decor().clone();
            }
            *slot = toml_edit::Item::Value(value);
        }
        None => {
            table.insert(key, toml_edit::Item::Value(value));
        }
    }
}

/// Records the browser yt-dlp just extracted cookies from, so the next expiry
/// can be handled without asking.
///
/// Rewrites `config.toml` in place, preserving its comments, key order and
/// formatting — it is a file the user edits, and setup succeeding is no reason
/// to reformat it. A no-op when the value is already right, and a logged
/// warning rather than an error when the file can't be parsed: failing to
/// record a preference must not fail the authentication that just worked.
pub fn remember_cookie_browser(browser: &str) {
    let saved = Settings::read().and_then(|mut settings| {
        settings.cookie_browser = browser.to_string();
        settings.write()
    });
    match saved {
        Ok(()) => log::info!("config: remembered cookie-browser = {browser:?}"),
        Err(e) => log::warn!("config: can't record the browser ({e})"),
    }
}

/// The key the variable `name` holds, if it is set and not blank, in *this* process's environment.
#[must_use]
pub fn key_in_env(name: &str) -> Option<String> {
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    std::env::var(name).ok().filter(|k| !k.trim().is_empty())
}

impl Lyrics {
    /// The playback position the lyric timings should be looked up against.
    ///
    /// A record's timestamps describe when each line is sung; the offset says
    /// how far from that the *display* should sit. Shifting the clock we hand
    /// the lookup, rather than the timestamps themselves, keeps cached records
    /// untouched and costs nothing per line.
    ///
    /// A negative offset runs the lookup ahead of playback, so lines arrive
    /// early; a positive one holds it back.
    pub fn lyric_time(&self, elapsed: f64) -> f64 {
        elapsed - self.offset
    }

    /// How the offset reads in the UI, or `None` when there is nothing to say.
    pub fn offset_label(&self) -> Option<String> {
        (self.offset != 0.0).then(|| format!("{:+.1}s", self.offset))
    }
}

#[cfg(test)]
#[allow(clippy::float_cmp)] // the expected values are exact: literals, clamp bounds, zeroed state
mod tests {
    use super::*;

    /// The shipping path, minus the file read: parse, warn, read each key,
    /// validate.
    fn parse(src: &str) -> Config {
        let table = src.parse::<toml::Table>().expect("valid toml");
        Config::from_table(&table).validated()
    }

    // ── settings page ─────────────────────────────────────────────────────

    #[test]
    fn the_template_reads_as_the_defaults() {
        assert_eq!(Settings::parse(TEMPLATE), Ok(Settings::default()));
    }

    #[test]
    fn saving_unchanged_settings_writes_nothing() {
        let raw = "[lyrics]\noffset = 0.5\n";
        let settings = Settings::parse(raw).expect("valid");
        assert_eq!(settings.edit(raw), Ok(None));
    }

    #[test]
    fn saving_changes_only_what_changed_and_keeps_the_comments() {
        let raw = "\
# my settings
[lyrics]
offset = 0.5 # my headphones lag
translate-to = \"zh\"

[audio]
# keep it safe
limiter = true
";
        let mut settings = Settings::parse(raw).expect("valid");
        settings.lyrics_offset = -0.25;
        settings.limiter = false;
        let out = settings.edit(raw).expect("valid").expect("changed");
        assert_eq!(
            out,
            "\
# my settings
[lyrics]
offset = -0.25 # my headphones lag
translate-to = \"zh\"

[audio]
# keep it safe
limiter = false
"
        );
        assert_eq!(Settings::parse(&out), Ok(settings));
    }

    #[test]
    fn saving_a_setting_with_no_section_adds_one() {
        let settings = Settings {
            download_dir: "~/Songs".to_string(),
            ..Settings::default()
        };
        let out = settings.edit("").expect("valid").expect("changed");
        assert_eq!(Settings::parse(&out), Ok(settings));
        assert!(out.contains("[download]"), "{out}");
    }

    #[test]
    fn a_file_that_is_not_toml_is_not_written_over() {
        assert!(Settings::default().edit("[lyrics\noffset = ").is_err());
    }

    #[test]
    fn settings_read_as_the_app_reads_them() {
        let raw = "[download]\ndir = \"  \"\npremium = false\n[audio]\nheadroom-db = -3\n";
        let settings = Settings::parse(raw).expect("valid");
        assert_eq!(settings.headroom_db, -3.0);
        let config = settings.config();
        assert_eq!(
            config.download.dir,
            default_download_dir(),
            "blank is the default folder"
        );
        assert!(!config.download.premium);
    }

    #[test]
    fn loud_songs_come_down_to_the_target_and_quiet_ones_are_left_alone() {
        let audio = Audio::default();
        assert_eq!(audio.gain_db(Some(-7.0)), Some(-7.0));
        assert_eq!(audio.gain_db(Some(-16.4)), None, "never turned up");
        assert_eq!(audio.gain_db(Some(-14.05)), None, "too small to hear");
        assert_eq!(audio.gain_db(None), None);
        assert_eq!(audio.gain_db(Some(f64::NAN)), None);
        let off = Audio {
            normalize: false,
            ..Audio::default()
        };
        assert_eq!(off.gain_db(Some(-7.0)), None);
    }

    #[test]
    fn a_loudness_target_out_of_range_is_clamped() {
        assert_eq!(
            parse("[audio]\nloudness-target = -60")
                .audio
                .loudness_target,
            -24.0
        );
        assert_eq!(
            parse("[audio]\nloudness-target = 0").audio.loudness_target,
            -6.0
        );
        assert_eq!(
            parse("[audio]\nloudness-target = -11")
                .audio
                .loudness_target,
            -11.0
        );
    }

    // ── ai translation ────────────────────────────────────────────────────

    #[test]
    fn ai_translation_is_off_unless_asked_for() {
        // The whole point of the flag: an install nobody has configured behaves
        // exactly as it did before the backend existed, and bills nothing.
        assert!(!parse("").lyrics.ai_translation);
        assert!(!parse("[lyrics]\n").lyrics.ai_translation);
        assert!(!Config::default().lyrics.ai_translation);
        assert!(!parse(TEMPLATE).lyrics.ai_translation);
    }

    #[test]
    fn the_flag_alone_is_enough_to_turn_it_on() {
        // Model and key-variable names default to something usable, so nobody
        // has to name a model to get started.
        let lyrics = parse("[lyrics]\nai-translation = true\n").lyrics;
        assert_eq!(lyrics.ai_model, "claude-haiku-4-5");
        assert_eq!(lyrics.ai_key_env, "ANTHROPIC_API_KEY");
    }

    #[test]
    fn the_flag_off_means_the_free_backend_whatever_else_is_set() {
        // Independent of the environment: with the flag off, no key is even
        // looked for, so a key lying around in the shell can't switch backends.
        let lyrics =
            parse("[lyrics]\nai-translation = false\nai-model = \"claude-opus-5\"\n").lyrics;
        assert!(lyrics.backend(true).ai.is_none());
    }

    #[test]
    fn an_empty_model_turns_the_flag_back_off() {
        let lyrics = parse("[lyrics]\nai-translation = true\nai-model = \"\"\n").lyrics;
        assert!(!lyrics.ai_translation);
        assert!(lyrics.backend(true).ai.is_none());
    }

    #[test]
    fn a_key_variable_that_names_nothing_yields_no_key() {
        let lyrics =
            parse("[lyrics]\nai-translation = true\nai-key-env = \"YTM_NO_SUCH_VAR_XYZ\"\n").lyrics;
        assert!(lyrics.ai_key().is_none());
        assert!(lyrics.backend(true).ai.is_none());
    }

    // ── providers ─────────────────────────────────────────────────────────

    #[test]
    fn the_key_variable_is_the_whole_provider_switch() {
        let lyrics = parse(
            "[lyrics]\nai-translation = true\nai-model = \"deepseek-chat\"\n\
             ai-key-env = \"DEEPSEEK_API_KEY\"\n",
        )
        .lyrics;
        assert_eq!(lyrics.ai_provider(), crate::translate::Provider::DeepSeek);
        assert_eq!(lyrics.ai_model, "deepseek-chat");
        // Untouched, so the default install still goes to Anthropic.
        assert_eq!(
            parse("").lyrics.ai_provider(),
            crate::translate::Provider::Anthropic
        );
    }

    #[test]
    fn changing_only_the_key_leaves_no_model_from_the_wrong_provider() {
        // What the user actually does: swap the variable name and leave the
        // model line alone. Sending `claude-haiku-4-5` to DeepSeek would fail
        // on every song.
        let lyrics = parse("[lyrics]\nai-key-env = \"DEEPSEEK_API_KEY\"\n").lyrics;
        assert_eq!(lyrics.ai_model, "deepseek-chat");

        // And back the other way.
        let lyrics = parse("[lyrics]\nai-model = \"deepseek-chat\"\n").lyrics;
        assert_eq!(lyrics.ai_model, "claude-haiku-4-5");
    }

    #[test]
    fn a_model_neither_family_claims_is_left_as_written() {
        // A snapshot id or a gateway's own naming is the user's business.
        let lyrics = parse(
            "[lyrics]\nai-model = \"my-proxy/whatever\"\nai-key-env = \"DEEPSEEK_API_KEY\"\n",
        )
        .lyrics;
        assert_eq!(lyrics.ai_model, "my-proxy/whatever");
    }

    #[test]
    fn an_empty_config_means_no_shift() {
        assert_eq!(parse("").lyrics.offset, 0.0);
        assert_eq!(parse("[lyrics]\n").lyrics.offset, 0.0);
        assert_eq!(Config::default().lyrics.offset, 0.0);
    }

    #[test]
    fn the_template_parses_and_is_all_defaults() {
        // Every setting in it is commented out, so it must read as untouched.
        let from_template = parse(TEMPLATE);
        assert_eq!(from_template.lyrics.offset, Config::default().lyrics.offset);
    }

    #[test]
    fn a_whole_number_of_seconds_is_accepted() {
        // TOML types `-1` as an integer; without help serde rejects it and the
        // whole file silently reverts to defaults.
        assert_eq!(parse("[lyrics]\noffset = -1\n").lyrics.offset, -1.0);
        assert_eq!(parse("[lyrics]\noffset = 2\n").lyrics.offset, 2.0);
        assert_eq!(parse("[lyrics]\noffset = -0.3\n").lyrics.offset, -0.3);
    }

    #[test]
    fn negative_is_early_and_positive_is_late() {
        let at = |offset| {
            Lyrics {
                offset,
                ..Default::default()
            }
            .lyric_time(10.0)
        };
        // Early: the lookup runs ahead of the clock, so the line due at 10.5s
        // is already active at 10s.
        assert_eq!(at(-0.5), 10.5);
        // Late: the lookup lags, so the line due at 10s is still to come.
        assert_eq!(at(0.5), 9.5);
        assert_eq!(at(0.0), 10.0);
    }

    #[test]
    fn absurd_offsets_are_clamped_rather_than_obeyed() {
        // A user typing milliseconds would otherwise land in another verse.
        assert_eq!(parse("[lyrics]\noffset = -300\n").lyrics.offset, -30.0);
        assert_eq!(parse("[lyrics]\noffset = 1000.0\n").lyrics.offset, 30.0);
        assert_eq!(parse("[lyrics]\noffset = nan\n").lyrics.offset, 0.0);
        assert_eq!(parse("[lyrics]\noffset = inf\n").lyrics.offset, 0.0);
    }

    // ── audio ─────────────────────────────────────────────────────────────

    #[test]
    fn the_limiter_is_on_by_default_at_one_db() {
        let d = parse("").audio;
        assert!(d.limiter);
        assert_eq!(d.headroom_db, -1.0);
        // 10^(-1/20). What libavfilter is handed, and the reason the default
        // has to stay inside `alimiter`'s own 0.0625..=1 range.
        let limit = d.limit_amplitude().expect("on by default");
        assert!((limit - 0.891_251).abs() < 1e-6, "{limit}");
    }

    #[test]
    fn turning_the_limiter_off_removes_the_filter_rather_than_flattening_it() {
        // Not "a ceiling at 0 dBFS" -- `None` is what the engine reads as
        // "set no `af` at all", so the signal path is byte-identical to what
        // it was before this setting existed.
        assert!(
            parse("[audio]\nlimiter = false\n")
                .audio
                .limit_amplitude()
                .is_none()
        );
    }

    #[test]
    fn headroom_is_read_as_a_depth_however_it_is_signed() {
        // `headroom-db = 3` means three dB of headroom, not a ceiling three
        // dB above full scale -- there is nothing else it could mean, and
        // obeying it literally would cause the clipping it exists to stop.
        assert_eq!(parse("[audio]\nheadroom-db = 3\n").audio.headroom_db, -3.0);
        assert_eq!(parse("[audio]\nheadroom-db = -3\n").audio.headroom_db, -3.0);
        // Integer as well as float, via `Seconds` -- `-2` is how a person
        // writes it and serde would otherwise reject it.
        assert_eq!(
            parse("[audio]\nheadroom-db = -2.5\n").audio.headroom_db,
            -2.5
        );
    }

    #[test]
    fn headroom_stays_inside_what_the_filter_will_accept() {
        // Past `alimiter`'s floor the filter is *rejected*, which would leave
        // mpv with no limiter at all -- the one outcome worse than a badly
        // chosen one.
        assert_eq!(
            parse("[audio]\nheadroom-db = -90\n").audio.headroom_db,
            -24.0
        );
        // Not clamped: a value that is not a number names no depth at all, so
        // the default is a better answer than the floor.
        assert_eq!(
            parse("[audio]\nheadroom-db = nan\n").audio.headroom_db,
            -1.0
        );
        assert_eq!(
            parse("[audio]\nheadroom-db = -inf\n").audio.headroom_db,
            -1.0
        );
        assert_eq!(
            parse("[audio]\nheadroom-db = inf\n").audio.headroom_db,
            -1.0
        );
        for src in [
            "",
            "[audio]\nheadroom-db = -90\n",
            "[audio]\nheadroom-db = 40\n",
            "[audio]\nheadroom-db = nan\n",
        ] {
            let limit = parse(src).audio.limit_amplitude().expect("on");
            assert!((0.0625..=1.0).contains(&limit), "{src:?} gave {limit}");
        }
    }

    // ── translation ───────────────────────────────────────────────────────

    #[test]
    fn translation_is_off_until_a_language_is_named() {
        assert_eq!(parse("").lyrics.translate_to, "");
        assert_eq!(parse("[lyrics]\noffset = 0.0\n").lyrics.translate_to, "");
        assert_eq!(Config::default().lyrics.translate_to, "");
        // The template names none, so a fresh install fetches nothing.
        assert_eq!(parse(TEMPLATE).lyrics.translate_to, "");
    }

    #[test]
    fn a_language_is_read_in_kebab_case_and_normalised() {
        assert_eq!(
            parse("[lyrics]\ntranslate-to = \"zh\"\n")
                .lyrics
                .translate_to,
            "zh"
        );
        assert_eq!(
            parse("[lyrics]\ntranslate-to = \" FR \"\n")
                .lyrics
                .translate_to,
            "fr"
        );
        // The one code with capitals in it.
        assert_eq!(
            parse("[lyrics]\ntranslate-to = \"zh-tw\"\n")
                .lyrics
                .translate_to,
            "zh-TW"
        );
    }

    #[test]
    fn a_language_nobody_translates_into_turns_the_feature_off() {
        // Left set, this would look like a translation that never arrives:
        // the endpoint answers an unknown code with the input unchanged.
        assert_eq!(
            parse("[lyrics]\ntranslate-to = \"chinese\"\n")
                .lyrics
                .translate_to,
            ""
        );
        assert_eq!(
            parse("[lyrics]\ntranslate-to = \"\"\n").lyrics.translate_to,
            ""
        );
        assert_eq!(
            parse("[lyrics]\ntranslate-to = \"  \"\n")
                .lyrics
                .translate_to,
            ""
        );
    }

    #[test]
    fn a_bad_language_does_not_cost_the_offset() {
        let c = parse("[lyrics]\noffset = -0.4\ntranslate-to = \"nope\"\n");
        assert_eq!(c.lyrics.offset, -0.4);
        assert_eq!(c.lyrics.translate_to, "");
    }

    #[test]
    fn unknown_keys_do_not_discard_the_rest() {
        // Forward compatibility: a setting from a newer version, or a stray
        // key, must not cost the user the settings that are valid.
        let c = parse("[lyrics]\noffset = -0.4\nsomething_else = true\n");
        assert_eq!(c.lyrics.offset, -0.4);
    }

    // ── ui ────────────────────────────────────────────────────────────────

    #[test]
    fn covers_are_on_unless_turned_off() {
        assert!(Config::default().ui.covers);
        assert!(parse("").ui.covers);
        assert!(parse(TEMPLATE).ui.covers, "the template is all defaults");
        assert!(!parse("[ui]\ncovers = false\n").ui.covers);
        // A value of the wrong type costs the setting, not the file.
        let c = parse("[ui]\ncovers = \"no\"\n[lyrics]\noffset = -0.4\n");
        assert!(c.ui.covers);
        assert_eq!(c.lyrics.offset, -0.4);
    }

    // ── auth ──────────────────────────────────────────────────────────────

    #[test]
    fn auth_defaults_to_asking_nothing_it_cannot_answer() {
        let c = Config::default();
        // On by default, but inert until a browser is on record — there is
        // nothing to run yt-dlp against until then.
        assert!(c.auth.auto_reauth);
        assert_eq!(c.auth.cookie_browser, "");
        assert_eq!(parse("").auth.cookie_browser, "");
        assert!(parse("").auth.auto_reauth);
    }

    #[test]
    fn auth_settings_are_read_in_kebab_case() {
        // The names as they appear in the file, which is what the user types.
        let c = parse("[auth]\nauto-reauth = false\ncookie-browser = \"firefox\"\n");
        assert!(!c.auth.auto_reauth);
        assert_eq!(c.auth.cookie_browser, "firefox");
    }

    #[test]
    fn a_broken_auth_section_does_not_cost_the_lyrics_settings() {
        // Whole-file fallback would silently undo an offset the user tuned.
        let c = parse("[lyrics]\noffset = -0.4\n\n[auth]\nsomething-new = 1\n");
        assert_eq!(c.lyrics.offset, -0.4);
        assert!(c.auth.auto_reauth);
    }

    /// `remember_cookie_browser` against an arbitrary document, so the
    /// format-preserving behaviour can be checked without touching the real
    /// config file.
    fn record_browser(src: &str, browser: &str) -> String {
        let mut doc = src.parse::<toml_edit::DocumentMut>().expect("valid toml");
        if !doc.get("auth").is_some_and(|a| a.is_table()) {
            doc["auth"] = toml_edit::Item::Table(toml_edit::Table::new());
        }
        doc["auth"]["cookie-browser"] = toml_edit::value(browser);
        doc.to_string()
    }

    #[test]
    fn recording_the_browser_keeps_the_file_as_the_user_left_it() {
        let src = "\
# my notes
[lyrics]
# tuned by ear
offset = -0.35

[auth]
auto-reauth = true
";
        let out = record_browser(src, "firefox");
        assert!(out.contains("# my notes"), "comments survive: {out}");
        assert!(out.contains("# tuned by ear"));
        assert!(out.contains("offset = -0.35"), "values survive: {out}");
        assert!(out.contains("auto-reauth = true"));
        assert!(out.contains("cookie-browser = \"firefox\""));
        // And it still reads back as the same settings.
        let c = parse(&out);
        assert_eq!(c.lyrics.offset, -0.35);
        assert_eq!(c.auth.cookie_browser, "firefox");
    }

    #[test]
    fn recording_the_browser_creates_the_section_when_absent() {
        let out = record_browser("[lyrics]\noffset = 0.5\n", "chrome");
        let c = parse(&out);
        assert_eq!(c.auth.cookie_browser, "chrome");
        assert_eq!(c.lyrics.offset, 0.5);

        // Including into the shipped template, which has it commented out.
        let c = parse(&record_browser(TEMPLATE, "brave"));
        assert_eq!(c.auth.cookie_browser, "brave");
        assert!(c.auth.auto_reauth);
    }

    #[test]
    fn recording_the_browser_replaces_an_earlier_one() {
        let out = record_browser("[auth]\ncookie-browser = \"chrome\"\n", "firefox");
        assert_eq!(parse(&out).auth.cookie_browser, "firefox");
        assert_eq!(
            out.matches("cookie-browser").count(),
            1,
            "not duplicated: {out}"
        );
    }

    #[test]
    fn the_label_only_appears_when_there_is_a_shift() {
        assert_eq!(
            Lyrics {
                offset: 0.0,
                ..Default::default()
            }
            .offset_label(),
            None
        );
        assert_eq!(
            Lyrics {
                offset: -0.3,
                ..Default::default()
            }
            .offset_label()
            .as_deref(),
            Some("-0.3s")
        );
        assert_eq!(
            Lyrics {
                offset: 1.25,
                ..Default::default()
            }
            .offset_label()
            .as_deref(),
            Some("+1.2s")
        );
    }

    // ── a hand-edited file, edited by hand ────────────────────────────────

    #[test]
    fn a_value_of_the_wrong_type_costs_its_own_key_and_nothing_else() {
        // The realistic slip is a stray quote round a number. Losing the whole
        // file over it would take `cookie-browser` down too, and the next
        // expiry would ask to set up again for no reason.
        let c = parse(
            "[lyrics]\noffset = \"0.5\"\ntranslate-to = \"zh\"\n\
             [auth]\ncookie-browser = \"firefox\"\n",
        );
        assert_eq!(c.lyrics.offset, 0.0);
        assert_eq!(c.lyrics.translate_to, "zh");
        assert_eq!(c.auth.cookie_browser, "firefox");
    }

    #[test]
    fn every_setting_falls_back_on_its_own() {
        for src in [
            "[lyrics]\noffset = true\n",
            "[lyrics]\noffset = \"x\"\n",
            "[lyrics]\ntranslate-to = 5\n",
            "[lyrics]\ntranslate-to = [\"zh\"]\n",
            "[lyrics]\nai-translation = \"true\"\n",
            "[lyrics]\nai-model = 42\n",
            "[lyrics]\nai-key-env = false\n",
            "[auth]\nauto-reauth = \"no\"\n",
            "[auth]\ncookie-browser = 5\n",
        ] {
            let c = parse(src);
            let d = Config::default();
            assert_eq!(c.lyrics.offset, d.lyrics.offset, "{src:?}");
            assert_eq!(c.lyrics.translate_to, d.lyrics.translate_to, "{src:?}");
            assert_eq!(c.lyrics.ai_translation, d.lyrics.ai_translation, "{src:?}");
            assert_eq!(c.lyrics.ai_model, d.lyrics.ai_model, "{src:?}");
            assert_eq!(c.lyrics.ai_key_env, d.lyrics.ai_key_env, "{src:?}");
            assert_eq!(c.auth.auto_reauth, d.auth.auto_reauth, "{src:?}");
            assert_eq!(c.auth.cookie_browser, d.auth.cookie_browser, "{src:?}");
        }
    }

    #[test]
    fn a_misspelled_setting_is_named_rather_than_ignored_in_silence() {
        // `translate_to` parses fine and does nothing whatsoever, which is the
        // worst way for a setting to fail.
        let table = "[lyrics]\ntranslate_to = \"zh\"\nofset = 1.0\n"
            .parse::<toml::Table>()
            .unwrap();
        assert_eq!(unknown(&table), ["lyrics.ofset", "lyrics.translate_to"]);

        let table = "[lyric]\ntranslate-to = \"zh\"\n"
            .parse::<toml::Table>()
            .unwrap();
        assert_eq!(unknown(&table), ["lyric"]);

        // A setting written outside any section is a section as far as TOML is
        // concerned, and is just as invisible.
        let table = "offset = 1.0\n".parse::<toml::Table>().unwrap();
        assert_eq!(unknown(&table), ["offset"]);
    }

    #[test]
    fn the_template_and_an_empty_file_raise_nothing() {
        for src in [TEMPLATE, "", "   \n\t\n", "[lyrics]\n[auth]\n"] {
            let table = src.parse::<toml::Table>().expect("valid toml");
            assert!(unknown(&table).is_empty(), "{src:?}");
        }
    }

    #[test]
    fn a_file_that_is_not_toml_at_all_is_left_to_the_caller() {
        // Nothing per-key can be recovered from these — `load` falls back to
        // defaults whole and says so with the line number.
        for src in [
            "this is not toml",
            "[lyrics]\noffset = 1.0\noffset = 2.0\n",
            "[lyrics]\n[lyrics]\n",
            "[lyrics]\noffset = 1e400\n",
        ] {
            assert!(src.parse::<toml::Table>().is_err(), "{src:?}");
        }
    }

    #[test]
    fn a_bom_or_windows_line_endings_are_still_a_config_file() {
        assert_eq!(parse("\u{feff}[lyrics]\noffset = 1.0\n").lyrics.offset, 1.0);
        assert_eq!(parse("[lyrics]\r\noffset = 1.0\r\n").lyrics.offset, 1.0);
    }

    #[test]
    fn whitespace_round_a_setting_is_not_the_setting() {
        unsafe { std::env::set_var("YTM_SPACED_KEY", "sk-test") };
        let c = parse(
            "[lyrics]\nai-translation = true\nai-model = \"  claude-haiku-4-5  \"\n\
             ai-key-env = \"  YTM_SPACED_KEY  \"\ntranslate-to = \"  ZH  \"\n",
        );
        assert_eq!(c.lyrics.ai_model, "claude-haiku-4-5");
        assert_eq!(c.lyrics.ai_key_env, "YTM_SPACED_KEY");
        assert_eq!(c.lyrics.translate_to, "zh");
        assert!(c.lyrics.ai_available());
    }

    // ── download ──────────────────────────────────────────────────────────

    #[test]
    fn downloads_default_to_a_folder_in_the_music_directory() {
        let c = parse("");
        assert_eq!(c.download.dir.file_name().unwrap(), "YT Music");
        assert!(c.download.premium);
    }

    #[test]
    fn a_download_dir_starting_with_a_tilde_is_under_home() {
        let home = dirs::home_dir().unwrap();
        let c = parse("[download]\ndir = \"~/Songs/ytm\"\n");
        assert_eq!(c.download.dir, home.join("Songs/ytm"));
        let c = parse("[download]\ndir = \"/srv/music\"\n");
        assert_eq!(c.download.dir, std::path::PathBuf::from("/srv/music"));
        // Blank is the default, not the current directory.
        assert_eq!(
            parse("[download]\ndir = \"  \"\n").download.dir,
            parse("").download.dir
        );
    }

    #[test]
    fn download_keys_are_known() {
        let table = "[download]\ndir = \"x\"\npremium = false\n"
            .parse::<toml::Table>()
            .unwrap();
        assert_eq!(unknown(&table), Vec::<String>::new());
    }
}
