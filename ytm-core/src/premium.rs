//! Premium audio: what yt-dlp needs to be handed YouTube Music Premium's 256 kbps
//! formats, installed by the app into its own folder on the user's say-so.
//!
//! Signed in, YouTube serves those formats only with a PO token, which yt-dlp
//! cannot make. bgutil's provider makes them: a yt-dlp plugin, plus a token
//! script the plugin runs with node or deno. Both go in `premium/` in the
//! config directory, pinned and checked, and each yt-dlp run is pointed at them
//! (`--plugin-dirs`, `server_home`) — so the user's own yt-dlp setup is never
//! touched. Proven end to end on 2026-11-24: format 141, AAC at 256 kbps.
//!
//! What the user still needs: node or deno, and yt-dlp 2026.11.23 or later,
//! the first release whose challenge solver handles YouTube's current player.

use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use crate::session::app_config_dir;

/// bgutil-ytdlp-pot-provider, pinned: the release, its plugin's hash, and the
/// commit its token script is built from.
const BGUTIL_VERSION: &str = "2.0.2";
const PLUGIN_SHA256: &str = "a26b980bf6d8e8400d8f21445daa4d8381bf6183d20f0be309391f86b31e27ef";
const SCRIPT_COMMIT: &str = "26475e9d3665b972c4aeb83b4dbaafcf64b88438";
const REPO: &str = "https://github.com/Brainicism/bgutil-ytdlp-pot-provider.git";

/// The first yt-dlp whose challenge solver works with YouTube's player as of
/// November 2026 — before it, signed in finds no audio at all.
pub const MIN_YT_DLP: &str = "2026.11.23";

fn root() -> PathBuf {
    app_config_dir().join("premium")
}

fn plugins_dir() -> PathBuf {
    root().join("plugins")
}

fn plugin_zip() -> PathBuf {
    plugins_dir().join("bgutil-ytdlp-pot-provider.zip")
}

fn source_dir() -> PathBuf {
    root().join("bgutil")
}

fn server_dir() -> PathBuf {
    source_dir().join("server")
}

/// The extra yt-dlp arguments that let a signed-in run use the provider: the
/// server when it can be had, else the script — or none when it isn't installed.
#[must_use]
pub fn yt_dlp_args() -> Vec<String> {
    if !installed() {
        return Vec::new();
    }
    server_args().unwrap_or_else(|| {
        provider_args(format!(
            "youtubepot-bgutilscript:server_home={}",
            server_dir().to_string_lossy()
        ))
    })
}

/// The plugin, and `extractor` saying how it reaches the token minter.
fn provider_args(extractor: String) -> Vec<String> {
    let plugins = plugins_dir().to_string_lossy().into_owned();
    vec![
        "--plugin-dirs".to_string(),
        plugins,
        "--extractor-args".to_string(),
        extractor,
    ]
}

/// Where the provider listens when the app runs it as a server: bgutil's own default.
const SERVER_PORT: u16 = 4416;
/// How long a fresh server gets to answer before the script is used instead.
const SERVER_START: Duration = Duration::from_secs(20);

/// The server this process started, so it can be stopped on the way out.
static SERVER: Mutex<Option<Child>> = Mutex::new(None);
/// Set when a start failed, so later runs don't each wait [`SERVER_START`] again.
static SERVER_FAILED: AtomicBool = AtomicBool::new(false);

/// yt-dlp's arguments for the provider running as a server, starting it if it
/// isn't. A server keeps its runtime and token minter warm between runs: a
/// signed-in resolve measured ~4s through it against ~9s through the script,
/// which starts a fresh deno or node every time. `None` when it can't be had.
///
/// Blocking, up to [`SERVER_START`] the first time; call it from a worker.
#[must_use]
pub fn server_args() -> Option<Vec<String>> {
    let args = || {
        provider_args(format!(
            "youtubepot-bgutilhttp:base_url=http://127.0.0.1:{SERVER_PORT}"
        ))
    };
    if !installed() || SERVER_FAILED.load(Ordering::Relaxed) {
        return None;
    }
    if ping() {
        return Some(args());
    }
    // Held while it starts, so a second caller waits for this one's server.
    let mut slot = SERVER.lock().unwrap_or_else(PoisonError::into_inner);
    if ping() {
        return Some(args());
    }
    let running = slot
        .as_mut()
        .is_some_and(|c| matches!(c.try_wait(), Ok(None)));
    if !running {
        let Some(child) = spawn_server() else {
            SERVER_FAILED.store(true, Ordering::Relaxed);
            return None;
        };
        *slot = Some(child);
    }
    let deadline = Instant::now() + SERVER_START;
    while !ping() {
        if Instant::now() >= deadline {
            log::warn!("premium: the token server didn't answer — using the script");
            SERVER_FAILED.store(true, Ordering::Relaxed);
            return None;
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    log::info!("premium: token server up on port {SERVER_PORT}");
    Some(args())
}

/// Stops the server this process started. One left behind by a crash is found
/// by [`ping`] at the next start and used rather than started again.
pub fn stop_server() {
    SERVER_FAILED.store(false, Ordering::Relaxed);
    if let Some(mut child) = SERVER.lock().unwrap_or_else(PoisonError::into_inner).take() {
        let _ = child.kill();
        let _ = child.wait();
        log::info!("premium: token server stopped");
    }
}

fn spawn_server() -> Option<Child> {
    let server = server_dir();
    let port = SERVER_PORT.to_string();
    // Built with npm it is JavaScript under `build/`; installed with deno it runs from source.
    let mut cmd = if server.join("build/main.js").is_file() && which::which("node").is_ok() {
        let mut cmd = Command::new("node");
        cmd.args(["build/main.js", "--port", &port]);
        cmd
    } else if which::which("deno").is_ok() {
        let mut cmd = Command::new("deno");
        cmd.args(["run", "-A", "src/main.ts", "--port", &port]);
        cmd
    } else {
        log::warn!("premium: no runtime to start the token server with");
        return None;
    };
    let log = std::fs::File::create(root().join("server.log")).ok();
    cmd.current_dir(&server)
        .stdin(Stdio::null())
        .stdout(
            log.as_ref()
                .and_then(|f| f.try_clone().ok())
                .map_or_else(Stdio::null, Stdio::from),
        )
        .stderr(log.map_or_else(Stdio::null, Stdio::from));
    match cmd.spawn() {
        Ok(child) => {
            log::info!("premium: starting the token server (pid {})", child.id());
            Some(child)
        }
        Err(e) => {
            log::warn!("premium: couldn't start the token server ({e})");
            None
        }
    }
}

/// Whether a bgutil server answers on [`SERVER_PORT`]. A raw request rather
/// than an HTTP client: one GET to localhost, from threads with no runtime.
fn ping() -> bool {
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], SERVER_PORT));
    let Ok(mut stream) = std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(300))
    else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
    if stream
        .write_all(b"GET /ping HTTP/1.0\r\nHost: 127.0.0.1\r\n\r\n")
        .is_err()
    {
        return false;
    }
    let mut reply = String::new();
    let _ = stream.take(4096).read_to_string(&mut reply);
    is_bgutil_pong(&reply)
}

/// A `/ping` answer from bgutil's server, and not just anything on the port.
fn is_bgutil_pong(reply: &str) -> bool {
    reply.starts_with("HTTP/1.") && reply.contains(" 200 ") && reply.contains("\"server_uptime\"")
}

/// Both halves are in place: the checked plugin, and a script that was built.
#[must_use]
pub fn installed() -> bool {
    plugin_ok(&plugin_zip()) && server_dir().join("node_modules").is_dir()
}

fn plugin_ok(zip: &Path) -> bool {
    std::fs::read(zip).is_ok_and(|bytes| sha256_hex(&bytes) == PLUGIN_SHA256)
}

fn sha256_hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    Sha256::digest(bytes)
        .iter()
        .fold(String::with_capacity(64), |mut out, b| {
            let _ = write!(out, "{b:02x}");
            out
        })
}

/// A JavaScript runtime the token script can run on, deno preferred as yt-dlp's is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Runtime {
    Deno,
    Node,
}

impl Runtime {
    #[must_use]
    pub fn find() -> Option<Self> {
        if which::which("deno").is_ok() {
            Some(Self::Deno)
        } else if which::which("node").is_ok() && which::which("npm").is_ok() {
            Some(Self::Node)
        } else {
            None
        }
    }

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Deno => "deno",
            Self::Node => "node",
        }
    }
}

/// What stands between this machine and Premium audio, for a frontend to show.
#[derive(Debug, Clone)]
pub struct Status {
    /// `yt-dlp --version`, `None` when it isn't installed.
    pub yt_dlp: Option<String>,
    pub runtime: Option<Runtime>,
    pub installed: bool,
}

impl Status {
    #[must_use]
    pub fn check() -> Self {
        Self {
            yt_dlp: yt_dlp_version(),
            runtime: Runtime::find(),
            installed: installed(),
        }
    }

    #[must_use]
    pub fn yt_dlp_new_enough(&self) -> bool {
        self.yt_dlp.as_deref().is_some_and(new_enough)
    }

    /// Everything in place.
    #[must_use]
    pub fn ready(&self) -> bool {
        self.installed && self.yt_dlp_new_enough() && self.runtime.is_some()
    }

    /// What is missing, in the order to fix it; empty when [`Self::ready`].
    #[must_use]
    pub fn missing(&self) -> Vec<String> {
        let mut out = Vec::new();
        match &self.yt_dlp {
            None => out.push("yt-dlp isn't installed".to_string()),
            Some(v) if !new_enough(v) => {
                out.push(format!(
                    "yt-dlp {v} is too old — {MIN_YT_DLP} or later is needed"
                ));
            }
            Some(_) => {}
        }
        if self.runtime.is_none() {
            out.push("no JavaScript runtime — install deno or node".to_string());
        }
        if !self.installed {
            out.push("the token provider isn't set up yet".to_string());
        }
        out
    }
}

/// yt-dlp versions are dates, `2026.11.23` or a nightly `2026.11.23.233012`,
/// so comparing them as dotted numbers orders them.
fn new_enough(version: &str) -> bool {
    let parts =
        |v: &str| -> Vec<u64> { v.trim().split('.').map_while(|p| p.parse().ok()).collect() };
    parts(version) >= parts(MIN_YT_DLP)
}

fn yt_dlp_version() -> Option<String> {
    let out = crate::ytdlp::command().arg("--version").output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
        .filter(|v| !v.is_empty())
}

/// Runs `program` in `dir`, failing with its last line of output.
fn run(program: &str, args: &[&str], dir: &Path) -> Result<(), String> {
    // On Windows `npm` and `npx` are `.cmd` scripts, which only a PATH search finds.
    let exe = which::which(program).map_err(|_| format!("{program} isn't installed"))?;
    let out = Command::new(exe)
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("couldn't run {program}: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    let text = String::from_utf8_lossy(if out.stderr.is_empty() {
        &out.stdout
    } else {
        &out.stderr
    })
    .into_owned();
    Err(format!(
        "{program} {} failed: {}",
        args.first().copied().unwrap_or_default(),
        text.lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("no output")
            .trim()
    ))
}

/// Installs the provider, reporting each step through `step`. Blocking — it
/// downloads and builds, so seconds to a minute — and safe to run again: a
/// finished install is replaced, a half-finished one removed first.
///
/// Every frontend must only run this when the user has asked to: it fetches
/// the plugin and the script's npm dependencies, whose install scripts run.
pub fn install(mut step: impl FnMut(&str)) -> Result<(), String> {
    let runtime = Runtime::find().ok_or("install deno or node first, then try again")?;
    // It runs out of the folder about to be replaced.
    stop_server();
    if which::which("git").is_err() {
        return Err("git isn't installed".to_string());
    }
    let root = root();
    if root.exists() {
        std::fs::remove_dir_all(&root)
            .map_err(|e| format!("couldn't clear {}: {e}", root.display()))?;
    }
    std::fs::create_dir_all(plugins_dir()).map_err(|e| e.to_string())?;

    step("Downloading the yt-dlp plugin…");
    let url = format!(
        "https://github.com/Brainicism/bgutil-ytdlp-pot-provider/releases/download/{BGUTIL_VERSION}/bgutil-ytdlp-pot-provider.zip"
    );
    let bytes = download(&url)?;
    let got = sha256_hex(&bytes);
    if got != PLUGIN_SHA256 {
        return Err(format!(
            "the plugin's checksum is wrong ({got}) — not installing it"
        ));
    }
    std::fs::write(plugin_zip(), &bytes).map_err(|e| e.to_string())?;

    step("Fetching the token script…");
    let src = source_dir();
    run(
        "git",
        &[
            "clone",
            "--quiet",
            "--depth",
            "1",
            "--branch",
            BGUTIL_VERSION,
            REPO,
            &src.to_string_lossy(),
        ],
        &root,
    )?;
    let head = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(&src)
        .output()
        .map_err(|e| e.to_string())?;
    let head = String::from_utf8_lossy(&head.stdout).trim().to_string();
    if head != SCRIPT_COMMIT {
        return Err(format!(
            "the token script isn't the pinned commit ({head}) — not building it"
        ));
    }

    let server = server_dir();
    match runtime {
        Runtime::Node => {
            step("Installing the script's dependencies with npm…");
            run("npm", &["ci", "--no-audit", "--no-fund"], &server)?;
            step("Building the script…");
            run("npx", &["tsc"], &server)?;
        }
        Runtime::Deno => {
            step("Installing the script's dependencies with deno…");
            run(
                "deno",
                &["install", "--allow-scripts=npm:canvas", "--frozen"],
                &server,
            )?;
        }
    }
    if !installed() {
        return Err("the build finished but left no dependencies behind".to_string());
    }
    step("Premium audio is set up.");
    Ok(())
}

/// Removes everything [`install`] put in place.
pub fn uninstall() -> std::io::Result<()> {
    match std::fs::remove_dir_all(root()) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

fn download(url: &str) -> Result<Vec<u8>, String> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    rt.block_on(async {
        let resp = reqwest::get(url)
            .await
            .map_err(|e| format!("download failed: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("download failed: HTTP {}", resp.status()));
        }
        resp.bytes()
            .await
            .map(|b| b.to_vec())
            .map_err(|e| format!("download failed: {e}"))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_bgutils_answer_counts_as_its_server() {
        let pong = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{\"server_uptime\":1.4,\"version\":\"2.0.2\"}";
        assert!(is_bgutil_pong(pong));
        assert!(!is_bgutil_pong(
            "HTTP/1.1 404 Not Found\r\n\r\n{\"server_uptime\":1}"
        ));
        assert!(!is_bgutil_pong(
            "HTTP/1.1 200 OK\r\n\r\n<html>some other app</html>"
        ));
        assert!(!is_bgutil_pong(""));
    }

    /// Starts the real server and checks it answers. `cargo test -p ytm-core
    /// premium -- --ignored`, with the provider installed.
    #[test]
    #[ignore = "starts the installed token server"]
    fn the_token_server_starts_and_answers() {
        assert!(installed(), "set up Premium audio first");
        let args = server_args().expect("server");
        assert!(args.iter().any(|a| a.contains("bgutilhttp")), "{args:?}");
        assert!(ping());
        stop_server();
    }

    #[test]
    fn yt_dlp_versions_compare_as_dates() {
        assert!(new_enough("2026.11.23"));
        assert!(new_enough("2026.11.23.233012"), "a nightly of the same day");
        assert!(new_enough("2026.12.01"));
        assert!(new_enough("2027.01.02"));
        assert!(!new_enough("2026.10.26"));
        assert!(!new_enough("2026.11.9"));
        assert!(!new_enough("garbage"));
    }

    #[test]
    fn a_missing_piece_is_named() {
        let s = Status {
            yt_dlp: Some("2026.10.26".into()),
            runtime: None,
            installed: false,
        };
        assert!(!s.ready());
        let missing = s.missing().join(" | ");
        assert!(missing.contains("too old"), "{missing}");
        assert!(missing.contains("deno or node"), "{missing}");
        assert!(missing.contains("isn't set up"), "{missing}");
        let ok = Status {
            yt_dlp: Some("2026.11.23".into()),
            runtime: Some(Runtime::Deno),
            installed: true,
        };
        assert!(ok.ready());
        assert_eq!(ok.missing(), Vec::<String>::new());
    }

    #[test]
    fn the_checksum_is_of_the_bytes() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    /// Installs for real — network, git, and npm or deno — then checks that
    /// signed-in yt-dlp now offers format 141. `cargo test -p ytm-core premium
    /// -- --ignored --nocapture`.
    #[test]
    #[ignore = "network + installs the provider on this machine"]
    fn live_install_and_141_appears() {
        install(|step| eprintln!("{step}")).expect("installed");
        assert!(installed());
        let status = Status::check();
        eprintln!("{status:?}");
        assert!(status.missing().is_empty(), "{:?}", status.missing());
        let dir = std::env::temp_dir().join("ytm-premium-probe");
        std::fs::create_dir_all(&dir).unwrap();
        let Ok(json) = std::fs::read_to_string(crate::session::browser_json_path()) else {
            eprintln!("no browser.json — stopping after the install");
            return;
        };
        let Ok(header) = serde_json::from_str::<serde_json::Value>(&json).map(|v| {
            v.get("cookie")
                .and_then(|c| c.as_str())
                .unwrap_or_default()
                .to_string()
        }) else {
            eprintln!("browser.json has no cookie header — stopping after the install");
            return;
        };
        let jar = dir.join("cookies.txt");
        std::fs::write(&jar, crate::download::cookies_txt(&header)).unwrap();
        let out = crate::ytdlp::command()
            .args([
                "--cookies",
                &jar.to_string_lossy(),
                "-F",
                "--no-playlist",
                "https://music.youtube.com/watch?v=YB0ZasQXzL0",
            ])
            .args(yt_dlp_args())
            .output()
            .expect("yt-dlp ran");
        let text = String::from_utf8_lossy(&out.stdout);
        eprintln!("{text}");
        assert!(
            text.lines().any(|l| l.trim_start().starts_with("141 ")),
            "no 141 in the list"
        );
    }
}
