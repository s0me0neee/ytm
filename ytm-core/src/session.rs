//! Authentication and config-directory management.
//!
//! Auth is cookie-based, ytmusicapi "browser auth" style — a `browser.json`
//! header/cookie file, no OAuth. First run (or an expired session) drives an
//! interactive setup: either reading cookies straight out of a browser's own
//! profile via the `rookie` crate, or pasting a "Copy as cURL" export from
//! browser DevTools.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use inquire::{Select, Text};
use ytmusicapi::{BrowserAuth, YTMusicClient};

use crate::error::{Error, Result};

// ── well-known paths ────────────────────────────────────────────────────────

/// App config directory.
/// - macOS : `~/.config/yt-music-tui/`  (XDG-style, not ~/Library)
/// - Other : `{dirs::config_dir()}/yt-music-tui/`
pub fn app_config_dir() -> PathBuf {
    #[cfg(target_os = "macos")]
    let base = dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".config");

    #[cfg(not(target_os = "macos"))]
    let base = dirs::config_dir().unwrap_or_else(|| PathBuf::from("."));

    base.join("yt-music-tui")
}

/// Creates the config directory if it doesn't exist, then returns its path.
///
/// The directory is restricted to its owner on every startup, not only on the
/// one that created it: everything in it is either a credential
/// (`browser.json`) or a record of what the user listens to, and installs made
/// before this existed are sitting at whatever the umask gave them.
pub fn ensure_config_dir() -> Result<PathBuf> {
    let dir = app_config_dir();
    std::fs::create_dir_all(&dir)?;
    restrict(&dir, 0o700);
    // The one file inside worth naming: `browser.json` is a signed-in session,
    // and an install predating [`write_private`] still has it world-readable
    // until the next cookie refresh replaces it.
    restrict(&browser_json_path(), 0o600);
    Ok(dir)
}

/// Restricts `path` to its owner. Unix-only, and best-effort: a permission we
/// couldn't tighten is worth a log line, never a failure to start.
fn restrict(path: &Path, mode: u32) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if !path.exists() {
            return;
        }
        let perms = std::fs::Permissions::from_mode(mode);
        if let Err(e) = std::fs::set_permissions(path, perms) {
            log::warn!("[session] couldn't restrict {} ({e})", path.display());
        }
    }
    #[cfg(not(unix))]
    let _ = (path, mode);
}

/// Writes `contents` to `path` so that only this user can read it, and so that
/// an interrupted write can't leave a half-file behind.
///
/// Both halves matter for `browser.json`. It holds the cookies that *are* the
/// signed-in session — `fs::write` would leave them at 0644 under the usual
/// umask, readable by anyone with an account on the machine — and it is
/// rewritten in place every few hours by the background cookie refresh, where a
/// truncated file costs the user a full re-setup. Writing a private temporary
/// file and renaming it over the target is atomic, so a reader sees the old
/// contents or the new ones and never a prefix of either.
pub fn write_private(path: &Path, contents: &str) -> Result<()> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    // Unique per call: two threads saving the same file must not share a temporary.
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = path.with_file_name(format!(".{name}.{}.{seq}.tmp", std::process::id()));

    // `create_new` after removing a leftover (a crashed run with a reused pid):
    // it fails rather than follows if anything is at that path, and it is what
    // makes `mode` below describe the file we actually write to.
    std::fs::remove_file(&tmp).ok();
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }

    let write = || -> std::io::Result<()> {
        let mut file = opts.open(&tmp)?;
        file.write_all(contents.as_bytes())?;
        // Before the rename, so a power loss can't leave the new name pointing
        // at an empty file.
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp, path)
    };

    write().inspect_err(|_| {
        std::fs::remove_file(&tmp).ok();
    })?;
    Ok(())
}

pub fn browser_json_path() -> PathBuf {
    app_config_dir().join("browser.json")
}
pub fn browser_file_path() -> PathBuf {
    app_config_dir().join(".yt-tui-browser")
}
pub fn queue_path() -> PathBuf {
    app_config_dir().join("queue.json")
}
pub fn settings_path() -> PathBuf {
    app_config_dir().join("settings.json")
}
pub fn lyrics_path() -> PathBuf {
    app_config_dir().join("lyrics.json")
}
pub fn translations_path() -> PathBuf {
    app_config_dir().join("translations.json")
}
pub fn history_path() -> PathBuf {
    app_config_dir().join("history.json")
}
pub fn downloads_path() -> PathBuf {
    app_config_dir().join("downloads.json")
}
pub fn library_path() -> PathBuf {
    app_config_dir().join("library.json")
}
pub fn config_toml_path() -> PathBuf {
    app_config_dir().join("config.toml")
}

/// Creates `config.toml` from the documented template if it doesn't exist.
///
/// Also replaces the bare one-line header older versions wrote, so the settings
/// that file was always meant to hold are actually discoverable. That is the
/// only content ever overwritten — a file the user has typed anything into is
/// left exactly as it is, settings we don't recognise included.
pub fn ensure_config_toml() -> Result<()> {
    let path = config_toml_path();
    match std::fs::read_to_string(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            write_private(&path, crate::config::TEMPLATE)?;
        }
        Ok(existing) if existing == crate::config::LEGACY_STUB => {
            log::info!("config: filling in the empty config.toml template");
            write_private(&path, crate::config::TEMPLATE)?;
        }
        _ => {}
    }
    Ok(())
}

// ── browser ──────────────────────────────────────────────────────────────────

/// A browser whose cookie store `rookie` knows how to read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Browser {
    Chrome,
    Firefox,
    Edge,
    Brave,
    Opera,
    Chromium,
    Vivaldi,
    Safari,
}

impl Browser {
    /// Every supported browser, in the order offered by the interactive setup prompt.
    pub const ALL: [Browser; 8] = [
        Self::Chrome,
        Self::Firefox,
        Self::Edge,
        Self::Brave,
        Self::Opera,
        Self::Chromium,
        Self::Vivaldi,
        Self::Safari,
    ];

    /// Display name, e.g. `"Chrome"`.
    pub fn label(self) -> &'static str {
        match self {
            Self::Chrome => "Chrome",
            Self::Firefox => "Firefox",
            Self::Edge => "Edge",
            Self::Brave => "Brave",
            Self::Opera => "Opera",
            Self::Chromium => "Chromium",
            Self::Vivaldi => "Vivaldi",
            Self::Safari => "Safari",
        }
    }

    /// Lowercase form used as the on-disk format of the `.yt-tui-browser`
    /// marker file and `config.toml`'s `auth.cookie-browser` value.
    pub const fn as_config_str(self) -> &'static str {
        match self {
            Self::Chrome => "chrome",
            Self::Firefox => "firefox",
            Self::Edge => "edge",
            Self::Brave => "brave",
            Self::Opera => "opera",
            Self::Chromium => "chromium",
            Self::Vivaldi => "vivaldi",
            Self::Safari => "safari",
        }
    }

    /// Parses the lowercase form written by [`Browser::as_config_str`]
    /// (case-insensitive).
    pub fn parse(s: &str) -> Option<Browser> {
        Self::ALL
            .into_iter()
            .find(|b| b.as_config_str().eq_ignore_ascii_case(s))
    }
}

impl std::fmt::Display for Browser {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.label())
    }
}

/// The browser whose profile cookies should be read from, if one is on record.
///
/// `config.toml` wins: it is the setting the user can see and change. The
/// `.yt-tui-browser` marker file is the fallback, which is what sessions set up
/// before the setting existed have.
pub fn configured_browser() -> Option<Browser> {
    let configured = crate::config::Config::load().auth.cookie_browser;
    if !configured.trim().is_empty() {
        return match Browser::parse(configured.trim()) {
            Some(b) => Some(b),
            None => {
                log::warn!("config: cookie-browser {configured:?} is not one we know — ignoring");
                None
            }
        };
    }
    std::fs::read_to_string(browser_file_path())
        .ok()
        .and_then(|raw| Browser::parse(raw.trim()))
}

/// Whether [`Session::reauth`] would renew silently — a browser on record and
/// the setting left on. Asked *before* re-authenticating, by a caller deciding
/// whether it can do so on its own: an automatic renewal is a re-read of that
/// browser's own cookie store, while the interactive fallback is a
/// conversation, and only the first is something to start without being
/// asked to.
pub fn can_auto_reauth() -> bool {
    configured_browser().is_some() && crate::config::Config::load().auth.auto_reauth
}

/// What [`Session::reauth`] did, so a caller can tell a silent renewal from one
/// the user was walked through.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reauth {
    /// Renewed from the browser on record and no questions. The session is usable now.
    Automatic,
    /// The user was taken through setup. The session is usable now too.
    Interactive,
}

// ── session ──────────────────────────────────────────────────────────────────

/// A YouTube Music session backed by `browser.json`.
#[derive(Clone)]
pub struct Session {
    browser_json: PathBuf,
}

impl Session {
    /// Ensures the config directory and `config.toml` stub exist, then returns
    /// a handle to the (possibly not-yet-created) session.
    pub fn new() -> Result<Self> {
        ensure_config_dir()?;
        ensure_config_toml()?;
        Ok(Self {
            browser_json: browser_json_path(),
        })
    }

    pub fn browser_json_path(&self) -> &Path {
        &self.browser_json
    }

    pub fn is_set_up(&self) -> bool {
        self.browser_json.exists()
    }

    /// Builds an authenticated client from the cached `browser.json`.
    pub fn build_client(&self) -> Result<YTMusicClient> {
        let auth = BrowserAuth::from_file(&self.browser_json)?;
        Ok(YTMusicClient::builder().with_browser_auth(auth).build()?)
    }

    /// Runs the interactive (terminal) setup flow: choose Auto (read cookies
    /// straight out of a browser's own profile) or Manual (paste a cURL
    /// command), then writes `browser.json`. Blocks on stdin/stdout — call
    /// from a plain terminal context, not from inside a raw-mode TUI screen.
    ///
    /// For a non-interactive caller (no TTY — e.g. a daemon), use
    /// [`Session::setup_with_browser`] or [`Session::setup_with_curl`] instead.
    pub fn run_setup(&self) -> Result<()> {
        let options = vec![
            "Auto   — read cookies from a browser you're signed in to  (recommended)",
            "Manual — paste a cURL command from browser DevTools",
        ];

        let choice = Select::new("Authentication method:", options)
            .with_help_message("reads cookies directly from your browser profile, no export needed")
            .prompt()?;

        std::fs::remove_file(browser_file_path()).ok();

        if choice.starts_with("Auto") {
            self.setup_via_browser()
        } else {
            self.setup_via_headers()
        }
    }

    /// Headless equivalent of the "Auto" setup path: extracts cookies from
    /// `browser`'s own profile and writes `browser.json` + the browser marker
    /// file. No prompts — safe to call without a TTY.
    pub fn setup_with_browser(&self, browser: Browser) -> Result<()> {
        let cookie_header = extract_cookies(browser)?;
        let headers = build_default_headers(cookie_header);
        write_private(&self.browser_json, &serde_json::to_string_pretty(&headers)?)?;
        write_private(&browser_file_path(), browser.as_config_str())?;
        // Only once the extraction has actually worked — a browser that can't
        // produce cookies is not worth re-running silently forever.
        crate::config::remember_cookie_browser(browser.as_config_str());
        Ok(())
    }

    /// Headless equivalent of the "Manual" setup path: parses a pasted cURL
    /// command and writes `browser.json`. No prompts — safe to call without a TTY.
    pub fn setup_with_curl(&self, curl: &str) -> Result<()> {
        let headers = parse_curl(curl.trim())?;
        write_private(&self.browser_json, &serde_json::to_string_pretty(&headers)?)?;
        std::fs::remove_file(browser_file_path()).ok();
        Ok(())
    }

    /// Drops the current session (`browser.json` + the browser marker file)
    /// without re-authenticating. Pair with [`Session::setup_with_browser`] or
    /// [`Session::setup_with_curl`] for a headless re-auth.
    pub fn clear(&self) -> Result<()> {
        std::fs::remove_file(&self.browser_json).ok();
        std::fs::remove_file(browser_file_path()).ok();
        Ok(())
    }

    /// Refreshes the `cookie` field in `browser.json` from the browser on record.
    /// No-op when setup was done with the manual cURL method, and skipped
    /// while cookies are still fresh (checked via `browser.json`'s mtime).
    pub fn refresh_cookies(&self) -> Result<()> {
        let Some(browser) = configured_browser() else {
            log::info!("[session] no browser on record — skipping cookie refresh (manual setup)");
            return Ok(());
        };
        if !self.cookies_stale() {
            return Ok(());
        }

        log::info!("[session] refreshing cookies from {browser}");
        let cookie_header = extract_cookies(browser)?;
        self.apply_refreshed_cookie(&cookie_header)?;
        log::info!("[session] cookies refreshed");
        Ok(())
    }

    /// How old `browser.json` may get before a refresh is worth running.
    const REFRESH_AFTER: Duration = Duration::from_secs(6 * 3600);

    /// Whether the cached cookie is old enough to bother refreshing.
    fn cookies_stale(&self) -> bool {
        let Ok(meta) = std::fs::metadata(&self.browser_json) else {
            return true;
        };
        let Ok(modified) = meta.modified() else {
            return true;
        };
        let Ok(age) = modified.elapsed() else {
            return true;
        };
        if age < Self::REFRESH_AFTER {
            log::info!(
                "[session] cookies {}m old — skipping refresh",
                age.as_secs() / 60
            );
            return false;
        }
        true
    }

    /// Writes a freshly-obtained cookie header into `browser.json`'s `cookie` field.
    fn apply_refreshed_cookie(&self, cookie_header: &str) -> Result<()> {
        let json_str = std::fs::read_to_string(&self.browser_json)?;
        let mut json: serde_json::Value = serde_json::from_str(&json_str)?;
        // `json["cookie"] =` panics on anything but an object, and this file is on disk.
        json.as_object_mut()
            .ok_or_else(|| Error::Other("browser.json is not a JSON object".into()))?
            .insert("cookie".into(), cookie_header.into());
        write_private(&self.browser_json, &serde_json::to_string_pretty(&json)?)?;
        Ok(())
    }

    /// Renews the session: silently from the browser on record where
    /// [`can_auto_reauth`] says so, otherwise by [`clear`](Session::clear)ing
    /// the current session and re-running interactive setup. Either way it
    /// returns with a usable session or an error, so the caller can carry
    /// straight on.
    pub fn reauth(&self) -> Result<Reauth> {
        // A session almost always expires for the dull reason — the cookies
        // rotated — and the fix is the same browser read that set it up.
        // Asking which method to use, then which browser, to arrive back
        // where we started is a conversation with no content.
        if let Some(browser) = configured_browser().filter(|_| can_auto_reauth()) {
            eprintln!("\nSession expired — renewing from {browser}…");
            match self.setup_with_browser(browser) {
                Ok(()) => {
                    log::info!("[session] renewed automatically from {browser}");
                    eprintln!("Renewed.\n");
                    return Ok(Reauth::Automatic);
                }
                Err(e) => {
                    // The browser may be closed, locked, or signed out. Fall
                    // through and ask rather than leaving the user stuck.
                    log::warn!("[session] automatic re-auth from {browser} failed: {e}");
                    eprintln!("Automatic renewal failed ({e}).\n");
                }
            }
        }

        self.clear()?;
        self.run_setup()?;
        eprintln!("\nSetup complete.\n");
        Ok(Reauth::Interactive)
    }

    // ── interactive setup methods ───────────────────────────────────────────

    fn setup_via_browser(&self) -> Result<()> {
        let browser = Select::new(
            "Browser you are signed in to YouTube Music with:",
            Browser::ALL.to_vec(),
        )
        .with_help_message("remembered as auth.cookie-browser, so renewals need no prompt")
        .prompt()?;
        self.setup_with_browser(browser)
    }

    fn setup_via_headers(&self) -> Result<()> {
        let curl = Text::new("Paste cURL command:")
            .with_help_message(
                "music.youtube.com → DevTools (F12) → Network → any request \
                 → right-click → Copy as cURL (bash)",
            )
            .prompt()?;
        self.setup_with_curl(&curl)
    }
}

// ── browser cookie extraction ───────────────────────────────────────────────

/// Reads YouTube's cookies straight out of `browser`'s own on-disk profile —
/// no subprocess, no yt-dlp. `rookie` speaks each browser's cookie-store
/// format (and, per its own docs, Chrome's App-Bound Encryption) directly.
#[hotpath::measure]
fn extract_cookies(browser: Browser) -> Result<String> {
    let domains = Some(vec!["youtube.com".to_string()]);

    let cookies = match browser {
        Browser::Chrome => rookie::chrome(domains),
        Browser::Firefox => rookie::firefox(domains),
        Browser::Edge => rookie::edge(domains),
        Browser::Brave => rookie::brave(domains),
        Browser::Opera => rookie::opera(domains),
        Browser::Chromium => rookie::chromium(domains),
        Browser::Vivaldi => rookie::vivaldi(domains),
        #[cfg(target_os = "macos")]
        Browser::Safari => rookie::safari(domains),
        #[cfg(not(target_os = "macos"))]
        Browser::Safari => {
            return Err(Error::BrowserNotSignedIn {
                browser,
                diagnosis: "Safari cookies can only be read on macOS".to_string(),
            });
        }
    }
    .map_err(|e| Error::BrowserNotSignedIn {
        browser,
        // rookie's own error chain already carries the actionable part (e.g.
        // Safari's Full Disk Access instructions) — passed through verbatim
        // rather than re-guessed, since it's the only evidence available.
        diagnosis: format!("{e:?}"),
    })?;

    let header = cookies_to_header(&cookies);
    if header.is_empty() {
        return Err(Error::NoCookiesFound { browser });
    }
    Ok(header)
}

/// Whether a cookie's domain is YouTube's, rather than merely ending in it.
///
/// A plain `ends_with("youtube.com")` also accepts `notyoutube.com` — a domain
/// anyone can register — and every cookie that passes this test is put in the
/// header sent to Google. The leading dot is how a browser spells "and its
/// subdomains".
fn is_youtube_domain(domain: &str) -> bool {
    let domain = domain.trim_start_matches('.');
    domain == "youtube.com" || domain.ends_with(".youtube.com")
}

/// Turns rookie's cookie list into the `name=value; ...` header ytmusicapi
/// expects, filtered to YouTube's own domains.
///
/// rookie's own `domains` filter (passed above to narrow which rows it even
/// reads) is `ends_with`-based and not trustworthy on its own — the same
/// lookalike gap [`is_youtube_domain`] exists to close — so this is the one
/// check that actually decides what reaches the header.
fn cookies_to_header(cookies: &[rookie::enums::Cookie]) -> String {
    cookies
        .iter()
        // Skip per-tab session-token cookies (ST-*): browser profiles
        // accumulate dozens of them and the resulting header blows past
        // Google's request-size limit (HTTP 413). ytmusicapi does not need them.
        .filter(|c| is_youtube_domain(&c.domain) && !c.name.starts_with("ST-"))
        .map(|c| format!("{}={}", c.name, c.value))
        .collect::<Vec<_>>()
        .join("; ")
}

fn build_default_headers(cookie: String) -> HashMap<String, String> {
    let mut h = HashMap::new();
    h.insert("cookie".into(), cookie);
    h.insert("x-goog-authuser".into(), "0".into());
    h.insert("x-origin".into(), "https://music.youtube.com".into());
    h.insert(
        "user-agent".into(),
        "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 \
         (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36"
            .into(),
    );
    h.insert("accept".into(), "*/*".into());
    h.insert("accept-language".into(), "en-US,en;q=0.9".into());
    h.insert("content-type".into(), "application/json".into());
    h
}

// ── cURL header parsing ───────────────────────────────────────────────────────

fn parse_curl(text: &str) -> Result<HashMap<String, String>> {
    let mut headers = HashMap::new();

    for value in extract_single_quoted(text, "-H") {
        if let Some((name, val)) = value.split_once(": ") {
            headers.insert(name.to_lowercase(), val.to_string());
        }
    }

    if let Some(cookie) = extract_single_quoted(text, "-b").into_iter().next() {
        headers.insert("cookie".to_string(), cookie);
    }

    if headers.is_empty() {
        return Err(Error::CurlEmpty);
    }

    let missing: Vec<&'static str> = ["cookie", "x-goog-authuser"]
        .into_iter()
        .filter(|&k| !headers.contains_key(k))
        .collect();
    if !missing.is_empty() {
        return Err(Error::CurlMissingHeaders(missing));
    }

    Ok(headers)
}

fn extract_single_quoted(text: &str, flag: &str) -> Vec<String> {
    let needle = format!("{flag} '");
    let mut results = Vec::new();
    let mut rest = text;
    while let Some((_, after)) = rest.split_once(needle.as_str()) {
        let Some((quoted, tail)) = after.split_once('\'') else {
            break;
        };
        results.push(quoted.to_string());
        rest = tail;
    }
    results
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cookie(name: &str, value: &str, domain: &str) -> rookie::enums::Cookie {
        rookie::enums::Cookie {
            domain: domain.to_string(),
            path: "/".to_string(),
            secure: true,
            expires: None,
            name: name.to_string(),
            value: value.to_string(),
            http_only: true,
            same_site: 0,
        }
    }

    #[test]
    fn only_youtubes_own_cookies_are_forwarded() {
        assert!(is_youtube_domain("youtube.com"));
        assert!(is_youtube_domain(".youtube.com"));
        assert!(is_youtube_domain("music.youtube.com"));
        assert!(is_youtube_domain(".music.youtube.com"));
        // Anyone can register this one, and a suffix match would send Google
        // whatever it had set.
        assert!(!is_youtube_domain("notyoutube.com"));
        assert!(!is_youtube_domain("evil-youtube.com"));
        assert!(!is_youtube_domain("youtube.com.attacker.net"));
        assert!(!is_youtube_domain(""));
    }

    #[test]
    fn a_lookalike_domains_cookies_never_reach_the_header() {
        let cookies = [
            cookie("SAPISID", "real", ".youtube.com"),
            cookie("STOLEN", "nope", "notyoutube.com"),
            cookie("ST-tab1", "dropped", ".youtube.com"),
        ];
        assert_eq!(cookies_to_header(&cookies), "SAPISID=real");
    }

    #[test]
    fn multiple_cookies_join_in_order() {
        let cookies = [
            cookie("SAPISID", "a", ".youtube.com"),
            cookie("HSID", "b", ".youtube.com"),
        ];
        assert_eq!(cookies_to_header(&cookies), "SAPISID=a; HSID=b");
    }

    #[test]
    fn no_matching_cookies_is_an_empty_header() {
        let cookies = [cookie("SOMETHING", "else", "example.com")];
        assert_eq!(cookies_to_header(&cookies), "");
    }

    #[test]
    #[ignore = "reads this machine's real Chrome cookies"]
    fn chrome_cookies_can_actually_be_read() {
        let header = extract_cookies(Browser::Chrome).expect("read chrome cookies");
        assert_ne!(header, "");
        assert!(header.contains("SAPISID") || header.contains("HSID"));
    }

    #[test]
    fn a_private_write_replaces_the_file_whole() {
        let dir = std::env::temp_dir().join(format!("ytm-write-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("browser.json");

        write_private(&path, "first").expect("written");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "first");
        // Rewriting in place is what the cookie refresh does every few hours.
        write_private(&path, "second").expect("rewritten");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "second");
        // The temporary is not left behind for the next run to trip over.
        let strays: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.file_name().to_string_lossy().into_owned()))
            .filter(|name| name.ends_with(".tmp"))
            .collect();
        assert!(strays.is_empty(), "left {strays:?} behind");

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            // The cookies *are* the session — nobody else gets to read them.
            assert_eq!(mode & 0o077, 0, "mode {mode:o} is readable by others");
        }

        std::fs::remove_dir_all(&dir).ok();
    }
}
