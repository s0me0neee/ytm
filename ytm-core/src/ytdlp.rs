//! Finding the yt-dlp to run.
//!
//! More than one is on a machine sooner or later — Homebrew's, a `pipx` or
//! `uv tool` copy in `~/.local/bin`, a standalone binary — and the newest wins
//! rather than whichever comes first on `PATH`. That matters: YouTube's player
//! changes under older releases, and Homebrew lags (2026.10.26 was still the
//! bottle when 2026.11.23 fixed the challenge solver), so `PATH` order deciding
//! this left the app on a release that could not play at all.
//!
//! It is asked once and remembered. A `OnceLock` rather than a `static mut`:
//! one process, one answer, and the audio thread and a download can ask
//! concurrently.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::OnceLock;

/// The yt-dlp to run, or `None` when there is none to run.
#[must_use]
pub fn find() -> Option<PathBuf> {
    static FOUND: OnceLock<Option<PathBuf>> = OnceLock::new();
    FOUND.get_or_init(scan).clone()
}

/// [`find`] as a command, ready for arguments.
#[must_use]
pub fn command() -> Command {
    Command::new(find().unwrap_or_else(|| PathBuf::from("yt-dlp")))
}

/// Every `yt-dlp` on `PATH`, newest version first.
fn scan() -> Option<PathBuf> {
    let mut found: Vec<(Vec<u64>, PathBuf)> = Vec::new();
    for dir in std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()) {
        let candidate = dir.join(exe_name());
        if !candidate.is_file() {
            continue;
        }
        let Some(version) = version_of(&candidate) else {
            continue;
        };
        found.push((version, candidate));
    }
    found.sort_by(|a, b| b.0.cmp(&a.0));
    found.first().map(|(_, path)| {
        if found.len() > 1 {
            log::info!(
                "yt-dlp: {} of {} found, using the newest",
                path.display(),
                found.len()
            );
        }
        path.clone()
    })
}

fn exe_name() -> &'static str {
    if cfg!(windows) {
        "yt-dlp.exe"
    } else {
        "yt-dlp"
    }
}

/// `2026.11.23` or a nightly `2026.11.23.233012`, as numbers so they order.
fn version_of(path: &std::path::Path) -> Option<Vec<u64>> {
    let out = Command::new(path)
        .arg("--version")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let parts: Vec<u64> = text
        .trim()
        .split('.')
        .map_while(|p| p.parse().ok())
        .collect();
    (!parts.is_empty()).then_some(parts)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `version_of` on the machine's own yt-dlp, which is the one thing only
    /// a real binary can answer.
    #[test]
    #[ignore = "needs yt-dlp installed"]
    fn a_real_install_reports_a_dated_version() {
        let path = find().expect("yt-dlp installed");
        let version = version_of(&path).expect("a version");
        assert!(version[0] >= 2020, "{version:?}");
        eprintln!("{}: {version:?}", path.display());
    }
}
