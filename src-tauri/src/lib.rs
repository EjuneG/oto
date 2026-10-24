pub mod audio;
pub mod cli;
pub mod covers;
pub mod db;
pub mod mini_window;
pub mod mpris;
pub mod providers;
pub mod scanner;
pub mod web_server;
pub mod ytdlp;

use audio::{AudioCommand, AudioEngine};
use covers::CoverFetcher;
use db::{to_num_id, Database, TrackInput, BLANK_COVER_URL, LIKED_PLAYLIST_ID};
use mini_window::MiniPlayerState;
use mpris::MprisManager;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, State, WindowEvent};
use web_server::{WebContext, WebHostManager, DEFAULT_WEB_PORT};
use ytdlp::ImportJobs;

pub struct AppState {
    pub db: Arc<Database>,
    pub audio: AudioEngine,
    pub jobs: Arc<ImportJobs>,
    pub mini: MiniPlayerState,
    pub covers: Arc<CoverFetcher>,
    pub web_host: Arc<WebHostManager>,
    pub mpris: Arc<MprisManager>,
}

#[tauri::command]
fn audio_load(
    state: State<'_, AppState>,
    path: String,
    autoplay: bool,
    volume: f32,
) -> Result<(), String> {
    state.audio.load_sync(PathBuf::from(path), autoplay, volume)
}

#[tauri::command]
fn audio_play(state: State<'_, AppState>) -> Result<(), String> {
    state.audio.send(AudioCommand::Play)
}

#[tauri::command]
fn audio_pause(state: State<'_, AppState>) -> Result<(), String> {
    state.audio.send(AudioCommand::Pause)
}

#[tauri::command]
fn audio_stop(state: State<'_, AppState>) -> Result<(), String> {
    state.audio.send(AudioCommand::Stop)
}

#[tauri::command]
fn audio_seek(state: State<'_, AppState>, position: f64) -> Result<(), String> {
    state.audio.send(AudioCommand::Seek(position))
}

#[tauri::command]
fn audio_set_volume(state: State<'_, AppState>, volume: f32) -> Result<(), String> {
    state.audio.send(AudioCommand::SetVolume(volume))
}

#[tauri::command]
async fn resolve_track_audio(
    state: State<'_, AppState>,
    track: TrackInput,
    proxy_uri: Option<String>,
    yt_dlp_exe: Option<String>,
    preload: Option<bool>,
) -> Result<Value, String> {
    ytdlp::resolve_track_audio(
        &state.db,
        track,
        proxy_uri,
        yt_dlp_exe,
        preload.unwrap_or(false),
    )
    .await
}

#[tauri::command]
fn get_cache_stats(state: State<'_, AppState>) -> Value {
    state.db.get_cache_stats()
}

#[tauri::command]
fn clear_lru_cache(state: State<'_, AppState>) -> Result<(), String> {
    state.db.clear_lru_cache()
}

#[tauri::command]
fn set_cache_limit(state: State<'_, AppState>, limit_mb: Option<u64>) -> Result<(), String> {
    state.db.set_cache_limit_mb(limit_mb);
    Ok(())
}

// ----------------------------------------------------------------------------
// Local Folders Commands
// ----------------------------------------------------------------------------

pub fn handle_local_get_folders(db: &Database) -> Value {
    let folders = db.list_local_folders();
    let stats = db.get_cache_stats();
    let total = stats.get("localCount").and_then(|v| v.as_i64()).unwrap_or(0);
    json!({
        "folders": folders,
        "totalLocalTracks": total
    })
}

pub fn handle_local_add_folder(db: &Database, path: String) -> Result<Value, String> {
    let expanded = scanner::expand_tilde(&path);
    let canonical = expanded
        .canonicalize()
        .map_err(|e| format!("Invalid folder path '{}': {}", path, e))?;

    let canonical_str = canonical.to_string_lossy().to_string();
    db.add_local_folder(&canonical_str);

    let scanned = scanner::scan_directory(db, &canonical)?;
    let folders = db.list_local_folders();
    let stats = db.get_cache_stats();
    let total = stats.get("localCount").and_then(|v| v.as_i64()).unwrap_or(0);

    Ok(json!({
        "ok": true,
        "path": canonical_str,
        "scanned": scanned,
        "folders": folders,
        "totalLocalTracks": total
    }))
}

pub fn handle_local_remove_folder(db: &Database, path: String) -> Result<Value, String> {
    let expanded = scanner::expand_tilde(&path);
    let path_str = expanded.to_string_lossy().to_string();

    db.remove_local_folder(&path_str);
    let _ = db.remove_local_folder_tracks(&path_str);

    let folders = db.list_local_folders();
    let stats = db.get_cache_stats();
    let total = stats.get("localCount").and_then(|v| v.as_i64()).unwrap_or(0);

    Ok(json!({
        "ok": true,
        "folders": folders,
        "totalLocalTracks": total
    }))
}

pub fn handle_local_rescan(db: &Database) -> Result<Value, String> {
    let removed = db.prune_missing_local_tracks();
    let folders = db.list_local_folders();
    let mut total_scanned = 0;

    for f in &folders {
        if let Some(p) = f.get("path").and_then(|v| v.as_str()) {
            let path_buf = PathBuf::from(p);
            if path_buf.is_dir() {
                if let Ok(c) = scanner::scan_directory(db, &path_buf) {
                    total_scanned += c;
                }
            }
        }
    }

    let updated_folders = db.list_local_folders();
    let stats = db.get_cache_stats();
    let total = stats.get("localCount").and_then(|v| v.as_i64()).unwrap_or(0);

    Ok(json!({
        "ok": true,
        "scanned": total_scanned,
        "removedMissing": removed,
        "folders": updated_folders,
        "totalLocalTracks": total
    }))
}

#[tauri::command]
fn local_get_folders(state: State<'_, AppState>) -> Value {
    handle_local_get_folders(&state.db)
}

#[tauri::command]
async fn local_pick_folder() -> Option<String> {
    scanner::pick_music_folder().await
}

#[tauri::command]
async fn local_add_folder(state: State<'_, AppState>, path: String) -> Result<Value, String> {
    handle_local_add_folder(&state.db, path)
}

#[tauri::command]
fn local_remove_folder(state: State<'_, AppState>, path: String) -> Result<Value, String> {
    handle_local_remove_folder(&state.db, path)
}

#[tauri::command]
async fn local_rescan(state: State<'_, AppState>) -> Result<Value, String> {
    handle_local_rescan(&state.db)
}

#[tauri::command]
async fn web_host_status(state: State<'_, AppState>) -> Result<Value, String> {
    Ok(state.web_host.status_json().await)
}

#[tauri::command]
async fn web_host_configure(
    app: AppHandle,
    state: State<'_, AppState>,
    enabled: bool,
    port: u16,
) -> Result<Value, String> {
    let ctx = WebContext {
        db: Arc::clone(&state.db),
        covers: Arc::clone(&state.covers),
        jobs: Arc::clone(&state.jobs),
        app: Some(app),
        manager: Arc::clone(&state.web_host),
    };
    Ok(state.web_host.start_or_restart(ctx, enabled, port).await)
}

#[tauri::command]
fn ipc_send(
    app: AppHandle,
    state: State<'_, AppState>,
    channel: String,
    payload: Value,
) -> Result<(), String> {
    match channel.as_str() {
        "mini:toggle" => {
            mini_window::toggle_mini(&app, &state.db, &state.mini);
        }
        "mini:player-state" => {
            if let Ok(mut guard) = state.mini.last_state.lock() {
                *guard = Some(payload.clone());
            }
            if let Ok(serialized) = serde_json::to_string(&payload) {
                state.db.set_kv("last_player_state", &serialized);
            }
            state
                .mpris
                .update_from_player_state(&state.db, &state.covers, &payload);
            let _ = app.emit("mini:state", payload);
        }
        "updateTrayPlayState" => {
            if let Some(playing) = payload.as_bool() {
                state.mpris.notify_playing(playing);
            }
        }
        "playerCurrentTrackTime" => {
            if let Some(secs) = payload.as_f64() {
                state.mpris.notify_position_secs(secs);
            }
        }
        "seeked" => {
            if let Some(secs) = payload.as_f64() {
                state.mpris.notify_seeked_secs(secs);
            }
        }
        "switchRepeatMode" => {
            if let Some(mode) = payload.as_str() {
                state.mpris.notify_repeat_mode(mode);
            }
        }
        "switchShuffle" => {
            if let Some(shuf) = payload.as_bool() {
                state.mpris.notify_shuffle(shuf);
            }
        }
        "mini:lyrics" => {
            if let Ok(mut guard) = state.mini.last_lyrics.lock() {
                *guard = Some(payload.clone());
            }
            let _ = app.emit("mini:lyrics", payload);
        }
        "mini:command" => {
            mini_window::handle_mini_command(&app, &state.db, &state.mini, &payload);
        }
        "settings" => {
            let proxy_opt = payload
                .get("unmProxyUri")
                .and_then(|v| v.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            state
                .db
                .set_kv("proxy_uri", proxy_opt.as_deref().unwrap_or(""));
            ytdlp::set_configured_proxy(proxy_opt);
            let covers = Arc::clone(&state.covers);
            tauri::async_runtime::spawn(async move {
                covers.invalidate_proxy_cache().await;
            });
        }
        _ => {}
    }
    Ok(())
}

#[tauri::command]
async fn ipc_invoke(
    app: AppHandle,
    state: State<'_, AppState>,
    channel: String,
    args: Vec<Value>,
) -> Result<Value, String> {
    match channel.as_str() {
        "mini:get-snapshot" => {
            if state.mini.needs_lyrics_refresh() {
                let _ = app.emit("mini:request-lyrics", Value::Null);
            }
            Ok(state.mini.snapshot_json())
        }
        "unm-status" => Ok(json!({ "available": true })),
        "link-import:status" => {
            let ytdlp = ytdlp::find_ytdlp(None).await;
            let ffmpeg = ytdlp::find_ffmpeg().await;
            Ok(json!({
                "ytdlp": {
                    "available": ytdlp.is_some(),
                    "version": ytdlp.map(|(_, v)| v).unwrap_or_default()
                },
                "ffmpeg": {
                    "available": ffmpeg.is_some(),
                    "version": ffmpeg.map(|(_, v)| v).unwrap_or_default()
                }
            }))
        }
        "link-import:add" => {
            let url = args
                .first()
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let proxy = args
                .get(1)
                .and_then(|v| v.get("proxy"))
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            Ok(ytdlp::run_link_import(Some(&app), &state.db, &state.jobs, url, proxy, None).await)
        }
        "link-import:cancel" => {
            if let Some(url) = args.first().and_then(|v| v.as_str()) {
                if let Ok(mut map) = state.jobs.cancelled.lock() {
                    map.insert(url.to_string(), true);
                }
            }
            Ok(json!({ "ok": true }))
        }
        "vault:status" => Ok(state.db.get_vault_status()),
        "vault:sync" => {
            let dir_opt = args
                .first()
                .and_then(|v| v.get("vaultDir"))
                .and_then(|v| v.as_str())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty());
            let target = dir_opt
                .map(PathBuf::from)
                .or_else(|| state.db.resolve_vault_dir())
                .ok_or_else(|| "Cloud Vault directory not configured".to_string())?;
            let res = state.db.sync_with_vault_dir(&target)?;
            let _ = app.emit("library:refresh", json!({ "toast": "VAULT SYNCED" }));
            Ok(res)
        }
        _ => Ok(Value::Null),
    }
}

fn param_str(params: &Value, key: &str) -> String {
    params
        .get(key)
        .and_then(|v| {
            v.as_str()
                .map(|s| s.to_string())
                .or_else(|| v.as_i64().map(|n| n.to_string()))
        })
        .unwrap_or_default()
}

fn param_i64(params: &Value, key: &str, default: i64) -> i64 {
    params
        .get(key)
        .and_then(|v| {
            v.as_i64()
                .or_else(|| v.as_str().and_then(|s| s.parse::<i64>().ok()))
        })
        .unwrap_or(default)
}

#[tauri::command]
async fn api_request(
    state: State<'_, AppState>,
    url: String,
    method: String,
    params: Value,
) -> Result<Value, String> {
    handle_api_request(&state.db, url, method, params).await
}

pub async fn handle_api_request(
    db: &Database,
    url: String,
    method: String,
    params: Value,
) -> Result<Value, String> {
    handle_api_request_with_source(db, url, method, params, false).await
}

pub async fn handle_api_request_with_source(
    db: &Database,
    url: String,
    _method: String,
    params: Value,
    is_web: bool,
) -> Result<Value, String> {
    let path = url.trim_start_matches("/api");

    match path {
        "/user/account" => Ok(json!({
            "code": 200,
            "profile": {
                "userId": 1,
                "nickname": "Oto",
                "avatarUrl": BLANK_COVER_URL
            }
        })),
        "/likelist" => {
            let ids = if is_web {
                db.get_web_liked_song_ids()
            } else {
                db.get_liked_song_ids()
            };
            Ok(json!({
                "code": 200,
                "ids": ids
            }))
        }
        "/like" => {
            let id_raw = param_str(&params, "id");
            let num_id = to_num_id(&id_raw);
            let like = params
                .get("like")
                .and_then(|v| {
                    v.as_bool()
                        .or_else(|| v.as_str().map(|s| s != "false"))
                })
                .unwrap_or(true);
            if is_web {
                db.like_track_web(num_id, like)?;
            } else {
                db.like_track(num_id, like)?;
            }
            Ok(json!({ "code": 200 }))
        }
        "/user/playlist" => {
            let list = db.list_playlists();
            Ok(json!({
                "code": 200,
                "playlist": list,
                "more": false
            }))
        }
        "/playlist/detail" => {
            let pid = param_i64(&params, "id", LIKED_PLAYLIST_ID);
            if let Some(detail) = db.get_playlist_detail(pid) {
                return Ok(detail);
            }
            Ok(json!({
                "code": 404,
                "playlist": null,
                "privileges": []
            }))
        }
        "/playlist/create" => {
            let name = param_str(&params, "name");
            let owner = if is_web { "family" } else { "me" };
            let pid = db.create_playlist_with_owner(
                if name.is_empty() { "New Playlist" } else { &name },
                "",
                "",
                owner,
            )?;
            Ok(json!({
                "code": 200,
                "id": pid,
                "playlist": { "id": pid, "name": name, "owner": owner }
            }))
        }
        "/playlist/delete" => {
            let pid = param_i64(&params, "id", 0);
            db.delete_playlist(pid)?;
            Ok(json!({ "code": 200 }))
        }
        "/playlist/update" | "/playlist/rename" | "/playlist/name/update" => {
            let pid = param_i64(&params, "id", 0);
            let name = param_str(&params, "name");
            db.rename_playlist(pid, &name)?;
            Ok(json!({
                "code": 200,
                "id": pid,
                "name": name.trim()
            }))
        }
        "/playlist/tracks" => {
            let op = param_str(&params, "op");
            let pid = param_i64(&params, "pid", LIKED_PLAYLIST_ID);
            let tracks_str = param_str(&params, "tracks");
            let track_ids: Vec<i64> = tracks_str
                .split(',')
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .map(to_num_id)
                .collect();

            if op == "del" {
                for tid in track_ids {
                    db.remove_track_from_playlist(pid, tid)?;
                }
                Ok(json!({ "status": 200, "body": { "code": 200 } }))
            } else {
                let mut any_inserted = false;
                for tid in &track_ids {
                    if db.add_track_to_playlist(pid, *tid)? {
                        any_inserted = true;
                    }
                }
                if !any_inserted && track_ids.len() == 1 {
                    Ok(json!({ "status": 200, "body": { "code": 502, "message": "歌曲已存在" } }))
                } else {
                    Ok(json!({ "status": 200, "body": { "code": 200 } }))
                }
            }
        }
        "/playlist/subscribe" => {
            Ok(json!({ "code": 200 }))
        }
        "/song/detail" => {
            let ids_str = param_str(&params, "ids");
            let requested: Vec<i64> = ids_str
                .split(',')
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .map(to_num_id)
                .collect();

            let mut songs = Vec::with_capacity(requested.len());
            for id in &requested {
                if let Some(t) = db.get_track_json(*id) {
                    songs.push(t);
                }
            }

            let privileges: Vec<Value> = songs
                .iter()
                .filter_map(|s| s.get("privilege").cloned())
                .collect();

            Ok(json!({
                "code": 200,
                "songs": songs,
                "privileges": privileges
            }))
        }
        "/user/record" => {
            let history = db.get_play_history(100);
            Ok(json!({
                "code": 200,
                "allData": history,
                "weekData": history
            }))
        }
        "/scrobble" => {
            let id_str = param_str(&params, "id");
            let num_id = if !id_str.is_empty() && id_str != "0" {
                to_num_id(&id_str)
            } else {
                0
            };
            if num_id > 0 {
                if is_web {
                    db.record_web_play(num_id);
                } else {
                    db.record_play(num_id);
                }
            }
            let source_id = param_i64(&params, "sourceid", 0);
            if source_id > 0 {
                db.record_playlist_play(source_id);
            }
            Ok(json!({ "code": 200 }))
        }
        "/lyric" => {
            let id_str = param_str(&params, "id");
            let num_id = to_num_id(&id_str);
            Ok(providers::fetch_lyrics(db, num_id).await)
        }
        "/cloudsearch" | "/search" => {
            let keywords = param_str(&params, "keywords");
            let search_type = param_i64(&params, "type", 1);
            let limit = param_i64(&params, "limit", 20);
            let offset = param_i64(&params, "offset", 0);
            let source = param_str(&params, "source");
            let src = if source.is_empty() { "catalog" } else { &source };
            Ok(providers::search_all(db, &keywords, search_type, limit, offset, src).await)
        }
        "/album" => {
            let id_str = param_str(&params, "id");
            Ok(providers::get_album_detail(db, &id_str).await)
        }
        "/album/detail/dynamic" => {
            let id_str = param_str(&params, "id");
            let is_sub = db.is_album_saved(&id_str);
            Ok(json!({
                "code": 200,
                "isSub": is_sub,
                "subCount": if is_sub { 1 } else { 0 },
                "shareCount": 0,
                "commentCount": 0
            }))
        }
        "/album/sub" => {
            let id_str = param_str(&params, "id");
            let t = param_i64(&params, "t", 1);
            if t == 1 {
                let detail = providers::get_album_detail(db, &id_str).await;
                if let Some(album_obj) = detail.get("album").filter(|v| !v.is_null()) {
                    db.save_album(&id_str, album_obj, true);
                } else {
                    db.save_album(
                        &id_str,
                        &json!({
                            "id": id_str,
                            "name": id_str,
                            "picUrl": BLANK_COVER_URL
                        }),
                        true,
                    );
                }
            } else {
                db.save_album(&id_str, &Value::Null, false);
            }
            Ok(json!({ "code": 200, "ok": true }))
        }
        "/album/sublist" => {
            let list = db.list_library_albums();
            let count = list.len();
            Ok(json!({
                "code": 200,
                "data": list,
                "count": count,
                "hasMore": false
            }))
        }
        "/artist/sublist" => {
            let list = db.list_library_artists();
            let count = list.len();
            Ok(json!({
                "code": 200,
                "data": list,
                "count": count,
                "hasMore": false
            }))
        }
        "/local/tracks" => {
            let list = db.list_local_tracks();
            let total = list.len();
            Ok(json!({
                "code": 200,
                "songs": list,
                "total": total
            }))
        }
        "/artists" => {
            let id_str = param_str(&params, "id");
            Ok(providers::get_artist_detail(db, &id_str).await)
        }
        "/artist/album" => {
            let id_str = param_str(&params, "id");
            let detail = providers::get_artist_detail(db, &id_str).await;
            let hot_albums = detail
                .get("hotAlbums")
                .cloned()
                .unwrap_or_else(|| json!([]));
            Ok(json!({
                "code": 200,
                "hotAlbums": hot_albums,
                "more": false
            }))
        }
        "/artist/mv" => Ok(json!({
            "code": 200,
            "mvs": [],
            "hasMore": false
        })),
        "/simi/artist" => Ok(json!({
            "code": 200,
            "artists": []
        })),
        "/user/cloud" => Ok(json!({
            "code": 200,
            "data": [],
            "count": 0,
            "hasMore": false
        })),
        _ => Ok(json!({ "code": 200, "data": [] })),
    }
}

fn setup_tray(app: &AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    let show_item = MenuItem::with_id(app, "show", "显示 Oto", true, None::<&str>)?;
    let play_item = MenuItem::with_id(app, "play", "播放 / 暂停", true, None::<&str>)?;
    let next_item = MenuItem::with_id(app, "next", "下一首", true, None::<&str>)?;
    let prev_item = MenuItem::with_id(app, "previous", "上一首", true, None::<&str>)?;
    let mini_item = MenuItem::with_id(app, "mini", "切换迷你磁带模式", true, None::<&str>)?;
    let quit_item = MenuItem::with_id(app, "quit", "退出", true, None::<&str>)?;

    let menu = Menu::with_items(
        app,
        &[
            &show_item,
            &mini_item,
            &play_item,
            &prev_item,
            &next_item,
            &quit_item,
        ],
    )?;

    let mut builder = TrayIconBuilder::new()
        .menu(&menu)
        .tooltip("Oto")
        .on_menu_event(|app, event| match event.id.as_ref() {
            "show" => {
                if let Some(st) = app.try_state::<AppState>() {
                    mini_window::exit_mini(app, &st.db);
                }
            }
            "mini" => {
                if let Some(st) = app.try_state::<AppState>() {
                    mini_window::toggle_mini(app, &st.db, &st.mini);
                }
            }
            "play" => {
                let _ = app.emit("play", Value::Null);
            }
            "next" => {
                let _ = app.emit("next", Value::Null);
            }
            "previous" => {
                let _ = app.emit("previous", Value::Null);
            }
            "quit" => {
                app.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let app = tray.app_handle();
                if let Some(st) = app.try_state::<AppState>() {
                    mini_window::exit_mini(app, &st.db);
                }
            }
        });

    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }

    let _ = builder.build(app)?;
    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let cover_fetcher = Arc::new(CoverFetcher::new());
    let protocol_covers = Arc::clone(&cover_fetcher);

    tauri::Builder::default()
        .register_asynchronous_uri_scheme_protocol("otocover", move |_ctx, req, responder| {
            protocol_covers.handle_protocol_request(req, responder);
        })
        .setup(move |app| {
            let db = Arc::new(Database::init().expect("failed to initialize Oto SQLite database"));
            if let Some(saved_proxy) = db.get_kv("proxy_uri").filter(|s| !s.trim().is_empty()) {
                ytdlp::set_configured_proxy(Some(saved_proxy));
            }
            // Auto-merge from Cloud Vault snapshot on startup if a configured/detected Vault exists
            let boot_db = Arc::clone(&db);
            let boot_app = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                if let Some(vault_dir) = boot_db.resolve_vault_dir() {
                    if vault_dir.join("library.snapshot.db").is_file() {
                        if boot_db.sync_with_vault_dir(&vault_dir).is_ok() {
                            let _ = boot_app.emit("library:refresh", json!({}));
                        }
                    }
                }
            });
            let web_enabled = db
                .get_kv("web_host_enabled")
                .map(|s| s != "false")
                .unwrap_or(true);
            let web_port = db
                .get_kv("web_host_port")
                .and_then(|s| s.parse::<u16>().ok())
                .filter(|&p| p >= 1024)
                .unwrap_or(DEFAULT_WEB_PORT);

            let mini = MiniPlayerState::default();
            mini.load_from_db(&db);
            let mpris = Arc::new(MprisManager::new(
                app.handle().clone(),
                &db,
                &cover_fetcher,
            ));
            let audio = AudioEngine::new(app.handle().clone());
            let jobs = Arc::new(ImportJobs::default());
            let web_host = Arc::new(WebHostManager::new(web_enabled, web_port));

            let web_ctx = WebContext {
                db: Arc::clone(&db),
                covers: Arc::clone(&cover_fetcher),
                jobs: Arc::clone(&jobs),
                app: Some(app.handle().clone()),
                manager: Arc::clone(&web_host),
            };
            let boot_web_host = Arc::clone(&web_host);
            tauri::async_runtime::spawn(async move {
                let _ = boot_web_host
                    .start_or_restart(web_ctx, web_enabled, web_port)
                    .await;
            });

            app.manage(AppState {
                db,
                audio,
                jobs,
                mini,
                covers: Arc::clone(&cover_fetcher),
                web_host,
                mpris,
            });

            let _ = setup_tray(app.handle());
            cli::start_ipc_server(app.handle().clone());
            Ok(())
        })
        .on_window_event(|window, event| {
            if window.label() == "mini" {
                if let WindowEvent::CloseRequested { api, .. } = event {
                    api.prevent_close();
                    let app = window.app_handle();
                    if let Some(st) = app.try_state::<AppState>() {
                        mini_window::exit_mini(app, &st.db);
                    }
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            audio_load,
            audio_play,
            audio_pause,
            audio_stop,
            audio_seek,
            audio_set_volume,
            resolve_track_audio,
            get_cache_stats,
            clear_lru_cache,
            set_cache_limit,
            local_get_folders,
            local_pick_folder,
            local_add_folder,
            local_remove_folder,
            local_rescan,
            web_host_status,
            web_host_configure,
            ipc_send,
            ipc_invoke,
            api_request,
        ])
        .run(tauri::generate_context!())
        .expect("error while running Oto Tauri application");
}
