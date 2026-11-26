//! The settings page: `config.toml` as written, saved back key by key, and
//! applied to the running app wherever the setting allows.
// tauri::command's macro expansion emits an unreachable!() on async fns, which the workspace lints deny by default.
#![allow(clippy::unreachable)]

use serde::Serialize;
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_opener::OpenerExt;
use ytm_core::Config;
use ytm_core::config::{LOUDNESS_TARGET_RANGE, MAX_LYRICS_OFFSET, MIN_HEADROOM_DB, Settings};
use ytm_core::session::Browser;
use ytm_core::translate::{Provider, language_name};

use crate::state::AppState;

#[derive(Serialize)]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct Choice {
    value: String,
    label: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
#[cfg_attr(test, derive(ts_rs::TS))]
pub struct SettingsView {
    settings: Settings,
    /// Why the file couldn't be read; the page shows it and saves nothing over it.
    error: Option<String>,
    path: String,
    default_download_dir: String,
    languages: Vec<Choice>,
    browsers: Vec<Choice>,
    /// Whether the variable `aiKeyEnv` names is set *for this process* — a
    /// windowed app started from the Dock does not see a shell's exports.
    ai_key_found: bool,
    ai_provider: &'static str,
    ai_default_model: &'static str,
    max_lyrics_offset: f64,
    min_headroom_db: f64,
    loudness_target_range: (f64, f64),
    /// The token provider is installed, which Premium streaming needs.
    premium_installed: bool,
}

fn view(settings: Settings, error: Option<String>) -> SettingsView {
    let provider = Provider::for_key_env(&settings.ai_key_env);
    let mut languages: Vec<Choice> = ytm_core::translate::supported_languages()
        .into_iter()
        .map(|code| Choice {
            value: code.to_string(),
            label: language_name(code).unwrap_or(code).to_string(),
        })
        .collect();
    languages.sort_by(|a, b| a.label.cmp(&b.label));
    SettingsView {
        ai_key_found: ytm_core::config::key_in_env(&settings.ai_key_env).is_some(),
        settings,
        error,
        path: ytm_core::session::config_toml_path().display().to_string(),
        default_download_dir: ytm_core::config::default_download_dir()
            .display()
            .to_string(),
        languages,
        browsers: Browser::ALL
            .into_iter()
            .map(|b| Choice {
                value: b.as_config_str().to_string(),
                label: b.label().to_string(),
            })
            .collect(),
        ai_provider: provider.label(),
        ai_default_model: provider.default_model(),
        max_lyrics_offset: MAX_LYRICS_OFFSET,
        min_headroom_db: MIN_HEADROOM_DB,
        loudness_target_range: LOUDNESS_TARGET_RANGE,
        premium_installed: ytm_core::premium::installed(),
    }
}

#[tauri::command]
pub fn get_settings() -> SettingsView {
    match Settings::read() {
        Ok(settings) => view(settings, None),
        Err(e) => view(Settings::default(), Some(e)),
    }
}

/// Writes what changed, then hands the running app the result: the limiter
/// and normalising mid-song, Premium streaming from the next song, the next
/// download's folder, translation and the lyric offset at once. Only
/// `ui.covers` (the terminal app's) waits for a restart.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // tauri::command requires State by value
pub async fn save_settings(
    app: AppHandle,
    state: State<'_, AppState>,
    settings: Settings,
) -> Result<SettingsView, String> {
    // Off the main thread: a save is a read, an fsync'd write and a reload.
    crate::state::off_main(&state, move |state| {
        settings.write()?;
        let config = Config::load();
        // Unconditionally: the audio thread skips rebuilding a chain that hasn't changed.
        state
            .player
            .lock()
            .map_err(|e| e.to_string())?
            .set_audio(config.audio);
        state.downloads.downloader.configure(&config.download);
        state.set_config(config);
        let _ = app.emit("config-changed", ());
        // What was just written is what the file now says, so no third read.
        Ok(view(settings, None))
    })
    .await
}

/// Shows `config.toml` in the file manager, writing the commented template first if there is none.
#[tauri::command]
#[allow(clippy::needless_pass_by_value)] // tauri::command hands the handle over by value
pub fn reveal_config(app: AppHandle) -> Result<(), String> {
    let path = ytm_core::session::config_toml_path();
    if !path.exists() {
        ytm_core::session::write_private(&path, ytm_core::config::TEMPLATE)
            .map_err(|e| e.to_string())?;
    }
    app.opener()
        .reveal_item_in_dir(&path)
        .map_err(|e| e.to_string())
}
