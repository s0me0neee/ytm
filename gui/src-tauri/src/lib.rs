mod actions;
mod auth;
#[cfg(test)]
mod bindings;
mod cover;
mod downloads;
mod history;
mod library;
mod lyrics;
mod media;
mod persist;
mod player;
mod profile;
mod radio;
mod search;
mod settings;
mod state;
mod traffic_lights;
mod translate;

use std::sync::{Arc, Mutex};

use state::AppState;
use tauri::{Emitter, Manager};

/// Opens `app.log` in the config directory — the same file, at the same level,
/// that `tui/src/main.rs` opens.
///
/// Truncating rather than appending, again as the TUI does: the file describes
/// the most recent start, and a log that only grows is one nobody reads. A GUI
/// needs this more than a terminal app does, having no console to have printed
/// to instead — without it every `log::` line in `ytm-core` is discarded, which
/// is most of what the app knows about its own auth, playback and media
/// backends.
///
/// Failure is not fatal and cannot be reported through the log: a read-only
/// home directory should cost the diagnostics, not the player.
fn init_logging() {
    let Ok(dir) = ytm_core::session::ensure_config_dir() else {
        eprintln!("[gui] no config directory; logging disabled");
        return;
    };
    let path = dir.join("app.log");
    match std::fs::File::create(&path) {
        Ok(file) => {
            if simplelog::WriteLogger::init(
                simplelog::LevelFilter::Debug,
                simplelog::Config::default(),
                file,
            )
            .is_ok()
            {
                log::info!("start up — config dir: {}", dir.display());
            }
        }
        Err(e) => eprintln!("[gui] could not open {}: {e}", path.display()),
    }
}

/// The player, set up from what was saved before it is shared, so nothing can
/// observe it at the defaults and then see it jump. `settings.json` is the
/// TUI's file, read the same way — see `persist.rs`.
fn saved_player(rt: &tokio::runtime::Handle, config: &ytm_core::Config) -> ytm_core::Player {
    let mut player = ytm_core::Player::new(rt.clone(), config.audio);
    let settings = ytm_core::persistence::load_settings();
    player.set_volume(settings.volume);
    player.set_play_downloads(settings.play_downloads);
    player.set_downloads(ytm_core::download::Downloads::load().files());
    player
}

/// Everything the commands share, before anything has been fetched.
fn initial_state(
    session: ytm_core::Session,
    player: ytm_core::Player,
    config: ytm_core::Config,
    downloader: ytm_core::download::Downloader,
) -> AppState {
    AppState {
        session,
        library: Arc::new(Mutex::new(ytm_core::Library::default())),
        player: Arc::new(Mutex::new(player)),
        client: Arc::new(Mutex::new(None)),
        fetcher: Arc::new(Mutex::new(None)),
        config: Arc::new(std::sync::RwLock::new(Arc::new(config))),
        lyrics_overrides: Arc::new(Mutex::new(ytm_core::persistence::load_lyrics_overrides())),
        translations: Arc::new(Mutex::new(ytm_core::persistence::load_translations())),
        pending_refresh: Arc::new(Mutex::new(std::collections::HashMap::new())),
        last_emitted: Arc::new(Mutex::new(None)),
        // Resolved by `persist::try_restore_queue` as the playlists it
        // names arrive; nothing to do here but read the file.
        pending_queue_restore: Arc::new(Mutex::new(ytm_core::persistence::load_queue())),
        last_published: Arc::new(Mutex::new(None)),
        history: Arc::new(Mutex::new(ytm_core::persistence::load_history())),
        last_noted: Arc::new(Mutex::new(None)),
        station: Arc::new(Mutex::new(None)),
        bootstrapping: Arc::new(std::sync::atomic::AtomicBool::new(false)),
        downloads: Arc::new(downloads::DownloadState::new(downloader)),
    }
}

/// Builds the shared state and starts everything that runs beside the window.
fn setup(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    let session = ytm_core::Session::new()?;
    let rt_handle = tauri::async_runtime::handle().inner().clone();
    // Hoisted out of the struct literal below: the player is built
    // from it too, so reading it there would mean loading the file
    // twice and logging every warning in it twice with it.
    let config = ytm_core::Config::load();
    let player = saved_player(&rt_handle, &config);
    let (downloader, download_rx) = downloads::downloader(&rt_handle, &config);
    let state = initial_state(session.clone(), player, config, downloader);
    if let Some(window) = app.get_webview_window("main") {
        traffic_lights::place(window.ns_window().ok());
    }
    app.manage(state.clone());
    downloads::spawn_listener(app.handle().clone(), state.clone(), download_rx);

    // On the main thread, which is the one requirement: macOS delivers
    // remote-command handlers through its run loop and will not hand
    // AppKit objects to anything else.
    media::init(&rt_handle);
    media::spawn_listener(app.handle().clone(), state.clone());
    player::spawn_ticker(app.handle().clone(), state.clone());

    if session.is_set_up() {
        let app_handle = app.handle().clone();
        tauri::async_runtime::spawn_blocking(move || {
            if let Err(e) = library::bootstrap(&app_handle, &state) {
                eprintln!("[gui] bootstrap failed: {e}");
                let _ = app_handle.emit("bootstrap-error", e);
            }
        });
    }
    Ok(())
}

/// # Errors
/// Returns an error if the Tauri runtime fails to start.
// `generate_context!` expands to a `process::exit`; it is tauri's code, not ours.
#[allow(clippy::exit)]
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() -> tauri::Result<()> {
    init_logging();
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .register_asynchronous_uri_scheme_protocol("cover", |_ctx, request, responder| {
            cover::handle(&request, responder);
        })
        .setup(setup)
        .on_page_load(|webview, payload| {
            if payload.event() == tauri::webview::PageLoadEvent::Finished {
                traffic_lights::place(webview.window().ns_window().ok());
            }
        })
        .on_window_event(|window, event| {
            if matches!(
                event,
                tauri::WindowEvent::Resized(_)
                    | tauri::WindowEvent::Focused(_)
                    | tauri::WindowEvent::ThemeChanged(_)
                    | tauri::WindowEvent::ScaleFactorChanged { .. }
            ) {
                traffic_lights::place(window.ns_window().ok());
            }
        })
        .invoke_handler(tauri::generate_handler![
            auth::auth_status,
            auth::list_browsers,
            auth::sign_in,
            library::get_playlists,
            library::get_songs,
            library::refetch_playlist,
            player::playback_state,
            player::current_track,
            player::play_pause,
            player::next,
            player::prev,
            player::seek,
            player::seek_to,
            player::set_volume,
            player::toggle_mute,
            player::cycle_mode,
            player::set_mode,
            player::remove_from_queue,
            player::jump_to,
            player::prefetch,
            player::get_queue,
            player::get_up_next,
            player::clear_queue,
            search::search,
            search::search_suggestions,
            search::search_library,
            search::add_to_playlist,
            actions::play_target,
            actions::play_tracks,
            actions::queue_target,
            actions::queue_tracks,
            actions::queue_playlist,
            actions::radio_target,
            actions::liked_ids,
            actions::set_liked,
            actions::remove_from_playlist,
            actions::create_playlist,
            actions::get_album,
            actions::get_artist,
            actions::open_in_browser,
            actions::copy_link,
            lyrics::get_lyrics,
            lyrics::get_lyrics_choices,
            lyrics::choose_lyrics,
            lyrics::clear_lyrics_override,
            translate::get_config,
            settings::get_settings,
            settings::save_settings,
            settings::reveal_config,
            translate::translate_lyrics,
            profile::log_render_timing,
            history::get_history,
            downloads::downloads_state,
            downloads::download_target,
            downloads::download_tracks,
            downloads::download_playlist,
            downloads::set_playlist_synced,
            downloads::delete_download,
            downloads::delete_playlist_downloads,
            downloads::delete_orphans,
            downloads::set_play_downloads,
            downloads::premium_status,
            downloads::premium_install,
        ])
        .build(tauri::generate_context!())?
        // `build` + `run` rather than `run` alone, purely to get here. This is
        // where the TUI's own save-on-exit block lives, at the end of
        // `App::run` once the terminal has been restored: the queue and the
        // volume are written on the way out, not on every change, so a volume
        // drag is not a file write per frame.
        .run(|handle, event| {
            if matches!(event, tauri::RunEvent::Exit) {
                if let Some(state) = handle.try_state::<AppState>() {
                    persist::save(&state);
                }
                // Unconditional, and after the save rather than instead of it:
                // this is the last moment the media handle can be given up
                // while its worker thread is still alive. See `media::shutdown`.
                media::shutdown();
                // The Premium token server, if this run started one.
                ytm_core::premium::stop_server();
            }
        });
    Ok(())
}
