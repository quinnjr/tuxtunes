pub mod commands;
pub mod db;
pub mod device;
pub mod fs;
pub mod gui_args;
pub mod integration;
pub mod library;
pub mod playback;
pub mod runtime;
pub mod sync;

use runtime::AppState;
use std::path::PathBuf;
use std::sync::Arc;
use tauri::{Listener, Manager};

fn data_dir(app: &tauri::App) -> PathBuf {
    app.path().app_data_dir().expect("app data dir resolves")
}

/// Public test hook: open a Db at the given path. Used only by
/// integration tests that need to stand up the schema outside the
/// normal Tauri setup() flow.
#[doc(hidden)]
pub async fn smoke_open_db(db_path: &std::path::Path) -> Result<(), db::DbError> {
    db::Db::open(db_path).await.map(|_| ())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let runtime = tokio::runtime::Runtime::new().expect("tokio runtime");

    tauri::Builder::default()
        // Must be registered first, per the plugin's contract: a second
        // launch has to be intercepted before the rest of the app sets
        // itself up. One process owns the SQLite library and the mpv
        // instance; a second would fight the first over both, and the
        // user would be looking at two windows disagreeing about what
        // is playing.
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            integration::tray::reveal_main_window(app);
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_shell::init())
        .invoke_handler(tauri::generate_handler![
            commands::library::get_library_stats,
            commands::library::list_tracks,
            commands::library::list_albums,
            commands::library::list_artists,
            commands::library::tracks_for_album,
            commands::library::resolve_album_artwork,
            commands::library::resolve_track_artwork,
            commands::library::get_distinct,
            commands::library::pick_and_add_track,
            commands::library::pick_and_add_folder,
            commands::library::verify_library,
            commands::network::list_network_libraries,
            commands::network::add_network_library,
            commands::network::rescan_network_library,
            commands::network::remove_network_library,
            commands::network::network_library_roots,
            commands::library::update_track_metadata,
            commands::library::write_tags_to_files,
            commands::library::remove_track,
            commands::library::remove_tracks,
            commands::library::trash_tracks,
            commands::library::trash_track,
            commands::library::show_in_files,
            commands::playback::play_track,
            commands::playback::pause,
            commands::playback::resume,
            commands::playback::stop,
            commands::playback::seek,
            commands::playback::set_volume,
            commands::playback::prefetch_next,
            commands::playback::clear_prefetch,
            commands::audio::list_audio_devices,
            commands::audio::set_audio_device,
            commands::audio::get_audio_prefs,
            commands::convert::convert_available,
            commands::convert::get_convert_prefs,
            commands::convert::set_convert_prefs,
            commands::convert::convert_tracks,
            commands::convert::cancel_convert,
            commands::window::host_os,
            commands::window::quit_app,
            commands::sync::list_sync_sources,
            commands::sync::add_sync_source,
            commands::sync::run_sync_now,
            commands::device::list_devices,
            commands::device::get_device,
            commands::device::add_filesystem_device,
            commands::device::pick_and_add_device,
            commands::device::refresh_devices,
            commands::device::update_device_selection,
            commands::device::update_device_settings,
            commands::device::forget_device,
            commands::device::preview_device_sync,
            commands::device::run_device_sync,
            commands::device::cancel_device_sync,
            commands::smart::evaluate_smart_rule,
            commands::smart::preview_smart_rule,
            commands::playlists::list_playlists,
            commands::playlists::create_playlist,
            commands::playlists::add_tracks_to_playlist,
            commands::playlists::remove_tracks_from_playlist,
            commands::playlists::create_smart_playlist,
            commands::playlists::update_smart_playlist,
            commands::playlists::delete_playlist,
            commands::playlists::get_smart_playlist_rule,
            commands::playlists::rename_playlist,
            commands::playlists::open_smart_playlist,
            commands::playlists::open_playlist,
            commands::preferences::get_library_root,
            commands::preferences::set_library_root,
            commands::preferences::get_organize_scheme,
            commands::preferences::set_organize_scheme,
            commands::preferences::get_keep_organized,
            commands::preferences::set_keep_organized,
            commands::preferences::reorganize_track,
            commands::preferences::consolidate_library,
            commands::preferences::reclaimable_originals,
            commands::preferences::reclaim_originals,
            commands::releases::get_new_releases,
            commands::releases::check_new_releases,
            commands::releases::get_release_prefs,
            commands::releases::set_release_prefs,
            commands::releases::open_release_link,
        ])
        .setup(move |app| {
            let dir = data_dir(app);
            std::fs::create_dir_all(&dir).expect("create app data dir");
            let db_path = dir.join("tuxtunes.db");
            let handle = app.handle().clone();
            let state = runtime
                .block_on(AppState::new(&db_path, handle))
                .expect("AppState init");
            app.manage(state);

            let state_ref = app.state::<AppState>();

            // Mount the system tray. Failures are logged inside install()
            // — the app continues without a tray rather than crashing.
            integration::tray::install(app.handle());

            // Watch for library changes committed by other processes
            // (tuxtunes-cli, direct sqlite edits) and tell the UI to
            // refresh. A poll failure ends the watcher with a warning
            // rather than crashing — the app just loses live refresh.
            {
                use tauri::Emitter;
                let engine = Arc::clone(&state_ref.db).engine.clone();
                let app_for_watch = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    let conn = match crate::db::watch::checkout(&engine).await {
                        Ok(c) => c,
                        Err(e) => {
                            log::warn!("db watch: checkout failed: {e}");
                            return;
                        }
                    };
                    let mut last = match crate::db::watch::data_version(&conn).await {
                        Ok(v) => v,
                        Err(e) => {
                            log::warn!("db watch: baseline failed: {e}");
                            return;
                        }
                    };
                    loop {
                        tokio::time::sleep(crate::db::watch::POLL_INTERVAL).await;
                        match crate::db::watch::changed_since(&conn, last).await {
                            Ok((v, changed)) => {
                                last = v;
                                if changed
                                    && let Err(e) =
                                        app_for_watch.emit(fs::events::LIBRARY_CHANGED, ())
                                {
                                    log::warn!("db watch: emit failed: {e}");
                                }
                            }
                            Err(e) => {
                                log::warn!("db watch: poll failed, stopping: {e}");
                                return;
                            }
                        }
                    }
                });
            }

            // Keep the new-releases feed fresh once the user has opted
            // in by checking once (see `ReleaseFeedService::is_stale`).
            // Waits a minute first so startup is not competing with it.
            {
                let releases = Arc::clone(&state_ref.releases);
                let engine = Arc::clone(&state_ref.db.engine);
                let app_for_releases = app.handle().clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_secs(60)).await;
                    loop {
                        if releases.is_stale().await {
                            releases.start(app_for_releases.clone(), Arc::clone(&engine), false);
                        }
                        tokio::time::sleep(std::time::Duration::from_secs(60 * 60)).await;
                    }
                });
            }

            // Mount the MPRIS server. Returns a handle the event
            // listeners below mutate on engine state changes; failures
            // are logged but don't take the app down (e.g. running
            // outside a session bus during dev).
            let mpris = match runtime.block_on(integration::mpris::install(app.handle().clone())) {
                Ok(m) => Some(m),
                Err(e) => {
                    log::warn!("MPRIS install failed: {e}");
                    None
                }
            };
            app.manage(integration::MprisHandle { mpris });

            // Track-changed → tray label, notification, MPRIS metadata.
            // Listens on the same Tauri event channel the frontend's
            // PlaybackService uses so all three surfaces stay in sync.
            {
                let app_for_listener = app.handle().clone();
                let db = Arc::clone(&state_ref.db);
                app.handle().listen("playback:track-changed", move |event| {
                    let app = app_for_listener.clone();
                    let db = Arc::clone(&db);
                    let payload: serde_json::Value =
                        serde_json::from_str(event.payload()).unwrap_or(serde_json::Value::Null);
                    let track_id = payload.get("track_id").and_then(|v| v.as_i64());
                    tauri::async_runtime::spawn(async move {
                        let row = match track_id {
                            Some(id) => match crate::db::tracks::get(&db.engine, id).await {
                                Ok(r) => Some(r),
                                Err(e) => {
                                    log::warn!("track-changed lookup failed for {id}: {e}");
                                    None
                                }
                            },
                            None => None,
                        };
                        let label = row.as_ref().map(integration::tray::track_label);
                        integration::tray::set_now_playing_label(&app, label.as_deref());

                        // Desktop notification — only when the window
                        // is unfocused, to avoid notifying a user
                        // who's actively looking at the player.
                        if let Some(row) = &row {
                            let focused = app
                                .get_webview_window("main")
                                .and_then(|w| w.is_focused().ok())
                                .unwrap_or(false);
                            if !focused && let Err(e) = integration::notify::show_track(row) {
                                log::warn!("notification failed: {e}");
                            }
                        }

                        // MPRIS metadata update — track row goes into
                        // shared state and PropertiesChanged signals
                        // notify external consumers (gnome-shell etc.).
                        if let Some(handle) = app.try_state::<integration::MprisHandle>()
                            && let Some(m) = &handle.mpris
                        {
                            let row_clone = row.clone();
                            if let Err(e) =
                                integration::mpris::update_state(&m.conn, &m.state, |s| {
                                    s.track = row_clone;
                                    s.position_us = 0;
                                })
                                .await
                            {
                                log::warn!("mpris track update failed: {e}");
                            }
                        }
                    });
                });
            }

            // State-changed → MPRIS PlaybackStatus.
            {
                let app_for_listener = app.handle().clone();
                app.handle().listen("playback:state-changed", move |event| {
                    let app = app_for_listener.clone();
                    let payload: serde_json::Value =
                        serde_json::from_str(event.payload()).unwrap_or(serde_json::Value::Null);
                    let state_str = payload
                        .get("state")
                        .and_then(|v| v.as_str())
                        .unwrap_or("stopped")
                        .to_string();
                    tauri::async_runtime::spawn(async move {
                        let Some(handle) = app.try_state::<integration::MprisHandle>() else {
                            return;
                        };
                        let Some(m) = &handle.mpris else {
                            return;
                        };
                        let new_status = match state_str.as_str() {
                            "playing" => integration::mpris::PlaybackStatus::Playing,
                            "paused" => integration::mpris::PlaybackStatus::Paused,
                            _ => integration::mpris::PlaybackStatus::Stopped,
                        };
                        if let Err(e) = integration::mpris::update_state(&m.conn, &m.state, |s| {
                            s.status = new_status;
                        })
                        .await
                        {
                            log::warn!("mpris state update failed: {e}");
                        }
                    });
                });
            }

            // Position-update → MPRIS Position. Throttled to once
            // per second by the engine already; no extra debouncing here.
            {
                let app_for_listener = app.handle().clone();
                app.handle()
                    .listen("playback:position-update", move |event| {
                        let app = app_for_listener.clone();
                        let payload: serde_json::Value = serde_json::from_str(event.payload())
                            .unwrap_or(serde_json::Value::Null);
                        let position_ms = payload
                            .get("position_ms")
                            .and_then(|v| v.as_i64())
                            .unwrap_or(0);
                        tauri::async_runtime::spawn(async move {
                            let Some(handle) = app.try_state::<integration::MprisHandle>() else {
                                return;
                            };
                            let Some(m) = &handle.mpris else {
                                return;
                            };
                            let _ = integration::mpris::update_state(&m.conn, &m.state, |s| {
                                s.position_us = position_ms.saturating_mul(1000);
                            })
                            .await;
                        });
                    });
            }

            // Volume-changed → MPRIS Volume.
            {
                let app_for_listener = app.handle().clone();
                app.handle()
                    .listen("playback:volume-changed", move |event| {
                        let app = app_for_listener.clone();
                        let payload: serde_json::Value = serde_json::from_str(event.payload())
                            .unwrap_or(serde_json::Value::Null);
                        let pct = payload
                            .get("volume")
                            .and_then(|v| v.as_i64())
                            .unwrap_or(100);
                        tauri::async_runtime::spawn(async move {
                            let Some(handle) = app.try_state::<integration::MprisHandle>() else {
                                return;
                            };
                            let Some(m) = &handle.mpris else {
                                return;
                            };
                            let _ = integration::mpris::update_state(&m.conn, &m.state, |s| {
                                s.volume = (pct as f64 / 100.0).clamp(0.0, 1.0);
                            })
                            .await;
                        });
                    });
            }

            // Restore audio device + exclusive + ReplayGain prefs. Sent
            // as a single ApplyDevice command so the engine resolves
            // them as one transition rather than three separate ones.
            {
                let db = std::sync::Arc::clone(&state_ref.db);
                let engine = std::sync::Arc::clone(&state_ref.engine);
                runtime.spawn(async move {
                    use crate::db::preferences::{
                        self, KEY_AUDIO_DEVICE, KEY_AUDIO_EXCLUSIVE, KEY_REPLAYGAIN_MODE,
                        KEY_VOLUME,
                    };
                    use crate::playback::EngineCommand;
                    use crate::playback::config::{PlaybackPrefs, ReplayGainMode};
                    let device_id = preferences::get::<String>(&db.engine, KEY_AUDIO_DEVICE)
                        .await
                        .ok()
                        .flatten();
                    if device_id.is_none() {
                        return;
                    }
                    let exclusive = preferences::get::<bool>(&db.engine, KEY_AUDIO_EXCLUSIVE)
                        .await
                        .ok()
                        .flatten()
                        .unwrap_or(false);
                    let replaygain_mode =
                        preferences::get::<ReplayGainMode>(&db.engine, KEY_REPLAYGAIN_MODE)
                            .await
                            .ok()
                            .flatten()
                            .unwrap_or(ReplayGainMode::Off);
                    let volume = preferences::get::<i64>(&db.engine, KEY_VOLUME)
                        .await
                        .ok()
                        .flatten()
                        .map(|v| v.clamp(0, 100) as u8)
                        .unwrap_or(100);
                    let prefs = PlaybackPrefs {
                        selected_device_id: device_id,
                        exclusive_mode: exclusive,
                        replaygain_mode,
                        volume,
                    };
                    let _ = engine.send(EngineCommand::ApplyDevice { prefs });
                });
            }

            // Tracking consumer: reads TrackEnded + VolumeChanged events
            // from the engine thread and writes to the DB.
            if let Some(mut rx) = state_ref.engine.take_tracking_rx() {
                let db = std::sync::Arc::clone(&state_ref.db);
                runtime.spawn(async move {
                    use crate::db::{preferences, tracks};
                    use crate::playback::PlaybackTracking;
                    use crate::playback::stats::{CountDecision, decide};

                    while let Some(event) = rx.recv().await {
                        match event {
                            PlaybackTracking::TrackEnded {
                                track_id,
                                position_ms,
                                duration_ms,
                            } => match decide(position_ms, duration_ms) {
                                CountDecision::Play => {
                                    if let Err(e) =
                                        tracks::bump_play_count(&db.engine, track_id).await
                                    {
                                        log::warn!("bump play_count failed for {track_id}: {e}");
                                    }
                                }
                                CountDecision::Skip => {
                                    if let Err(e) =
                                        tracks::bump_skip_count(&db.engine, track_id).await
                                    {
                                        log::warn!("bump skip_count failed for {track_id}: {e}");
                                    }
                                }
                                CountDecision::None => {}
                            },
                            PlaybackTracking::VolumeChanged { volume } => {
                                if let Err(e) = preferences::set(
                                    &db.engine,
                                    preferences::KEY_VOLUME,
                                    &(volume as i64),
                                )
                                .await
                                {
                                    log::warn!("persist volume failed: {e}");
                                }
                            }
                        }
                    }
                });
            }

            // Keep the tokio runtime alive for the app's lifetime. Tauri
            // drops the setup closure (and everything it captured) as soon
            // as it returns — see `app.setup.take()` in tauri's App::run —
            // which would tear down this runtime and cancel every task
            // spawned on it: the sync worker loop, the tracking consumer,
            // and the preference-restore tasks above.
            app.manage(runtime);

            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
