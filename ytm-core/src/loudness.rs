//! How loud a song is, in LUFS, for normalising by gain alone.
//!
//! Two sources that agree: YouTube's own measurement, which a signed-in
//! `player` response carries as `trackAbsoluteLoudnessLkfs`, and ffmpeg's EBU
//! R128 integrated loudness of a downloaded file. Checked against each other on
//! one song: −6.98 from YouTube, −7.0 from ffmpeg. yt-dlp reads neither.

use std::path::Path;
use std::process::{Command, Stdio};

use serde_json::{Value, json};
use ytmusicapi::YTMusicClient;

/// YouTube's figure for `video_id`, from the same `player` request the web client makes.
pub async fn of(yt: &YTMusicClient, video_id: &str) -> Option<f64> {
    let response = yt
        .send_request("player", json!({ "videoId": video_id }))
        .await
        .ok()?;
    from_player(&response)
}

/// The absolute figure where there is one, else the relative one against its target.
fn from_player(response: &Value) -> Option<f64> {
    let audio = response.pointer("/playerConfig/audioConfig")?;
    let absolute = audio
        .get("trackAbsoluteLoudnessLkfs")
        .and_then(Value::as_f64);
    let relative = || {
        let db = audio.get("loudnessDb").and_then(Value::as_f64)?;
        let target = audio.get("loudnessTargetLkfs").and_then(Value::as_f64)?;
        Some(db + target)
    };
    absolute.or_else(relative).filter(|l| l.is_finite())
}

/// ffmpeg's integrated loudness of `file`. Decodes the whole song, so about a
/// second of CPU; `None` without ffmpeg or for a file it can't read.
#[must_use]
pub fn measure(file: &Path) -> Option<f64> {
    let out = Command::new("ffmpeg")
        .args(["-hide_banner", "-nostats", "-i"])
        .arg(file)
        .args(["-af", "ebur128", "-f", "null", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    integrated(&String::from_utf8_lossy(&out.stderr))
}

/// The `I:` line of the ebur128 filter's closing summary, which follows every per-frame line.
fn integrated(log: &str) -> Option<f64> {
    let (_, summary) = log.rsplit_once("Summary:")?;
    summary
        .lines()
        .find_map(|l| l.trim().strip_prefix("I:"))
        .and_then(|rest| rest.trim().trim_end_matches("LUFS").trim().parse().ok())
        .filter(|l: &f64| l.is_finite())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_absolute_figure_is_read_first() {
        let r = json!({ "playerConfig": { "audioConfig": {
            "loudnessDb": 0.02, "trackAbsoluteLoudnessLkfs": -6.98, "loudnessTargetLkfs": -7
        }}});
        assert_eq!(from_player(&r), Some(-6.98));
    }

    #[test]
    fn the_relative_figure_is_put_against_its_target() {
        let r = json!({ "playerConfig": { "audioConfig": { "loudnessDb": -2.82, "loudnessTargetLkfs": -7 }}});
        assert!((from_player(&r).expect("figure") - -9.82).abs() < 1e-9);
    }

    #[test]
    fn an_unplayable_response_has_no_figure() {
        assert_eq!(
            from_player(&json!({ "playabilityStatus": { "status": "UNPLAYABLE" }})),
            None
        );
    }

    #[test]
    fn ffmpegs_summary_is_read_not_its_running_lines() {
        let log = "\
[Parsed_ebur128_0 @ 0x1] t: 1.0  TARGET:-23 LUFS    M: -12.0 S:-120.7     I: -12.0 LUFS       LRA:   0.0 LU
[Parsed_ebur128_0 @ 0x1] Summary:

  Integrated loudness:
    I:          -7.0 LUFS
    Threshold: -17.3 LUFS

  Loudness range:
    LRA:         7.8 LU
";
        assert_eq!(integrated(log), Some(-7.0));
        assert_eq!(integrated("no summary here"), None);
    }

    /// `cargo test -p ytm-core loudness -- --ignored`, signed in.
    #[test]
    #[ignore = "asks YouTube, with the saved session"]
    fn youtube_says_how_loud_a_song_is() {
        let yt = crate::Session::new()
            .and_then(|s| s.build_client())
            .expect("a session");
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let lufs = rt.block_on(of(&yt, "0s_YL9Zg-HA")).expect("a figure");
        assert!((-40.0..0.0).contains(&lufs), "{lufs}");
    }

    /// With something downloaded.
    #[test]
    #[ignore = "decodes a real downloaded file with ffmpeg"]
    fn a_download_measures() {
        let downloads = crate::download::Downloads::load();
        let file = downloads.files().into_values().next().expect("a download");
        let lufs = measure(&file.path).expect("measured");
        assert!((-40.0..0.0).contains(&lufs), "{lufs}");
    }
}
