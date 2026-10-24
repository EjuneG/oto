use crate::db::{AlbumItem, ArtistItem, Database, TrackInput};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use tauri::{AppHandle, Emitter};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;

const PROGRESS_PREFIX: &str = "CASSETTE_PROGRESS|";
const FILE_PREFIX: &str = "CASSETTE_FILE|";
const PROGRESS_TEMPLATE: &str = "download:CASSETTE_PROGRESS|%(progress.status)s|%(progress._percent_str)s|%(progress.downloaded_bytes)s|%(progress.total_bytes)s|%(progress.total_bytes_estimate)s|%(info.title)s";

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x08000000;

fn quiet_command(program: &str) -> Command {
    #[allow(unused_mut)]
    let mut cmd = Command::new(program);
    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

pub struct ImportJobs {
    pub cancelled: Mutex<HashMap<String, bool>>,
}

impl Default for ImportJobs {
    fn default() -> Self {
        Self {
            cancelled: Mutex::new(HashMap::new()),
        }
    }
}

pub fn ytdlp_candidates(explicit: Option<&str>) -> Vec<String> {
    let mut list = Vec::new();
    if let Some(s) = explicit.map(|s| s.trim()).filter(|s| !s.is_empty()) {
        list.push(s.to_string());
    }
    if let Ok(exe) = env::current_exe() {
        if let Some(dir) = exe.parent() {
            list.push(dir.join("yt-dlp.exe").to_string_lossy().to_string());
            list.push(dir.join("yt-dlp").to_string_lossy().to_string());
            list.push(dir.join("bin").join("yt-dlp.exe").to_string_lossy().to_string());
            list.push(dir.join("bin").join("yt-dlp").to_string_lossy().to_string());
        }
    }
    let base_dir = crate::db::Database::resolve_base_dir();
    list.push(base_dir.join("bin").join("yt-dlp.exe").to_string_lossy().to_string());
    list.push(base_dir.join("bin").join("yt-dlp").to_string_lossy().to_string());
    if let Some(home) = dirs::home_dir() {
        list.push(home.join(".local/bin/yt-dlp").to_string_lossy().to_string());
        list.push(home.join("scoop/shims/yt-dlp.exe").to_string_lossy().to_string());
    }
    #[cfg(windows)]
    {
        list.push("yt-dlp.exe".to_string());
    }
    list.push("yt-dlp".to_string());
    #[cfg(not(windows))]
    {
        list.push("/usr/local/bin/yt-dlp".to_string());
        list.push("/usr/bin/yt-dlp".to_string());
        list.push("/snap/bin/yt-dlp".to_string());
    }
    list
}

pub fn ffmpeg_candidates() -> Vec<String> {
    let mut list = Vec::new();
    if let Ok(exe) = env::current_exe() {
        if let Some(dir) = exe.parent() {
            list.push(dir.join("ffmpeg.exe").to_string_lossy().to_string());
            list.push(dir.join("ffmpeg").to_string_lossy().to_string());
            list.push(dir.join("bin").join("ffmpeg.exe").to_string_lossy().to_string());
            list.push(dir.join("bin").join("ffmpeg").to_string_lossy().to_string());
        }
    }
    let base_dir = crate::db::Database::resolve_base_dir();
    list.push(base_dir.join("bin").join("ffmpeg.exe").to_string_lossy().to_string());
    list.push(base_dir.join("bin").join("ffmpeg").to_string_lossy().to_string());
    #[cfg(windows)]
    {
        list.push("ffmpeg.exe".to_string());
    }
    list.push("ffmpeg".to_string());
    #[cfg(not(windows))]
    {
        list.push("/usr/bin/ffmpeg".to_string());
        list.push("/usr/local/bin/ffmpeg".to_string());
        list.push("/snap/bin/ffmpeg".to_string());
    }
    if let Some(home) = dirs::home_dir() {
        list.push(home.join(".local/bin/ffmpeg").to_string_lossy().to_string());
        list.push(home.join("scoop/shims/ffmpeg.exe").to_string_lossy().to_string());
    }
    list
}

pub async fn probe_exe(exe: &str, arg: &str) -> Option<(String, String)> {
    let p = Path::new(exe);
    if p.is_absolute() && !p.exists() {
        return None;
    }
    let output = quiet_command(exe)
        .arg(arg)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .await
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let first_line = String::from_utf8_lossy(&output.stdout)
        .lines()
        .next()
        .unwrap_or("")
        .trim()
        .to_string();
    Some((exe.to_string(), first_line))
}

pub async fn find_ytdlp(explicit: Option<&str>) -> Option<(String, String)> {
    for cand in ytdlp_candidates(explicit) {
        if let Some(found) = probe_exe(&cand, "--version").await {
            return Some(found);
        }
    }
    None
}

pub async fn find_ffmpeg() -> Option<(String, String)> {
    for cand in ffmpeg_candidates() {
        if let Some(found) = probe_exe(&cand, "-version").await {
            return Some(found);
        }
    }
    None
}

static CONFIGURED_PROXY: OnceLock<RwLock<Option<String>>> = OnceLock::new();

pub fn set_configured_proxy(proxy: Option<String>) {
    let cleaned = proxy
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let lock = CONFIGURED_PROXY.get_or_init(|| RwLock::new(None));
    if let Ok(mut guard) = lock.write() {
        *guard = cleaned;
    }
}

pub fn get_configured_proxy() -> Option<String> {
    let lock = CONFIGURED_PROXY.get_or_init(|| RwLock::new(None));
    lock.read().ok().and_then(|g| g.clone())
}

/// Resolve proxy from explicit setting, user Settings proxy URI, environment variables, or GNOME/COSMIC system gsettings.
pub async fn resolve_proxy(explicit: Option<&str>) -> Option<String> {
    if let Some(s) = explicit.map(|s| s.trim()).filter(|s| !s.is_empty()) {
        return Some(s.to_string());
    }
    if let Some(cfg) = get_configured_proxy() {
        return Some(cfg);
    }
    for key in ["HTTPS_PROXY", "https_proxy", "HTTP_PROXY", "http_proxy", "ALL_PROXY", "all_proxy"] {
        if let Ok(val) = env::var(key) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    #[cfg(target_os = "linux")]
    {
        // Check GNOME / Pop!_OS system proxy via gsettings
        if let Ok(mode_out) = quiet_command("gsettings")
            .args(["get", "org.gnome.system.proxy", "mode"])
            .output()
            .await
        {
            let mode = String::from_utf8_lossy(&mode_out.stdout);
            if mode.contains("manual") {
                for proto in ["http", "https"] {
                    let schema = format!("org.gnome.system.proxy.{}", proto);
                    let host = quiet_command("gsettings")
                        .args(["get", &schema, "host"])
                        .output()
                        .await
                        .ok()
                        .map(|o| {
                            String::from_utf8_lossy(&o.stdout)
                                .trim()
                                .trim_matches('\'')
                                .to_string()
                        })
                        .unwrap_or_default();
                    let port = quiet_command("gsettings")
                        .args(["get", &schema, "port"])
                        .output()
                        .await
                        .ok()
                        .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse::<u16>().ok())
                        .unwrap_or(0);
                    if !host.is_empty() && port > 0 {
                        return Some(format!("http://{}:{}", host, port));
                    }
                }
            }
        }
    }
    #[cfg(windows)]
    {
        for port in [7890u16, 7897u16, 10809u16] {
            if let Ok(Ok(_)) = tokio::time::timeout(
                std::time::Duration::from_millis(60),
                tokio::net::TcpStream::connect(("127.0.0.1", port)),
            )
            .await
            {
                return Some(format!("http://127.0.0.1:{}", port));
            }
        }
    }
    None
}

fn parse_progress_line(line: &str) -> Option<(f64, String)> {
    if !line.starts_with(PROGRESS_PREFIX) {
        return None;
    }
    let rest = &line[PROGRESS_PREFIX.len()..];
    let parts: Vec<&str> = rest.split('|').collect();
    if parts.len() < 6 {
        return None;
    }
    let percent_str = parts[1].trim().trim_end_matches('%').trim();
    let downloaded: Option<f64> = parts[2].trim().parse().ok();
    let total: Option<f64> = parts[3]
        .trim()
        .parse()
        .ok()
        .or_else(|| parts[4].trim().parse().ok());

    let mut pct = percent_str.parse::<f64>().ok();
    if pct.is_none() {
        if let (Some(d), Some(t)) = (downloaded, total) {
            if t > 0.0 {
                pct = Some((d / t) * 100.0);
            }
        }
    }
    let pct_clamped = pct.unwrap_or(0.0).clamp(0.0, 100.0);
    let title = parts[5..].join("|");
    Some((pct_clamped, title))
}

fn pick_title(info: &Value) -> String {
    info.get("track")
        .and_then(|v| v.as_str())
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            info.get("title")
                .and_then(|v| v.as_str())
                .filter(|s| !s.trim().is_empty())
        })
        .unwrap_or("Untitled")
        .trim()
        .to_string()
}

fn pick_artist(info: &Value) -> String {
    for key in ["artist", "creator", "uploader", "channel"] {
        if let Some(s) = info.get(key).and_then(|v| v.as_str()) {
            if !s.trim().is_empty() {
                return s.trim().to_string();
            }
        }
    }
    "Unknown Artist".to_string()
}

fn pick_album(info: &Value) -> String {
    if let Some(s) = info.get("album").and_then(|v| v.as_str()) {
        if !s.trim().is_empty() {
            return s.trim().to_string();
        }
    }
    let ext = info
        .get("extractor_key")
        .or_else(|| info.get("extractor"))
        .and_then(|v| v.as_str())
        .unwrap_or("Web");
    match ext.to_lowercase().as_str() {
        "youtube" => "YouTube".into(),
        "youtubemusic" => "YouTube Music".into(),
        "bilibili" => "Bilibili".into(),
        _ => ext.to_string(),
    }
}

fn pick_thumbnail(info: &Value) -> String {
    info.get("thumbnail")
        .and_then(|v| v.as_str())
        .filter(|s| s.starts_with("http"))
        .unwrap_or("/img/cover-blank.svg")
        .to_string()
}

async fn write_clean_tags_with_ffmpeg(
    ffmpeg_exe: &str,
    input_path: &Path,
    title: &str,
    artist: &str,
    album: &str,
) -> Option<PathBuf> {
    let ext = input_path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("m4a");
    let tagged_path = input_path.with_file_name(format!("tagged.{}", ext));
    let mut args = vec![
        "-y".to_string(),
        "-loglevel".to_string(),
        "error".to_string(),
        "-i".to_string(),
        input_path.to_string_lossy().to_string(),
        "-map".to_string(),
        "0:a:0".to_string(),
        "-c".to_string(),
        "copy".to_string(),
    ];
    if ext.eq_ignore_ascii_case("m4a") || ext.eq_ignore_ascii_case("mp4") {
        args.push("-movflags".to_string());
        args.push("+faststart".to_string());
    }
    args.extend([
        "-map_metadata".to_string(),
        "-1".to_string(),
        "-metadata".to_string(),
        format!("title={}", title),
        "-metadata".to_string(),
        format!("artist={}", artist),
        "-metadata".to_string(),
        format!("album={}", album),
        tagged_path.to_string_lossy().to_string(),
    ]);
    let status = quiet_command(ffmpeg_exe)
        .args(&args)
        .status()
        .await
        .ok()?;
    if status.success() && tagged_path.exists() {
        Some(tagged_path)
    } else {
        None
    }
}

static IN_FLIGHT_RESOLVES: OnceLock<Mutex<HashMap<i64, Arc<tokio::sync::Mutex<()>>>>> =
    OnceLock::new();

fn get_resolve_lock(num_id: i64) -> Arc<tokio::sync::Mutex<()>> {
    let map_mutex = IN_FLIGHT_RESOLVES.get_or_init(|| Mutex::new(HashMap::new()));
    let mut guard = map_mutex.lock().unwrap_or_else(|p| p.into_inner());
    guard
        .entry(num_id)
        .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
        .clone()
}

/// Resolve and cache audio for a track when played in `Player.js`.
///
/// 1. Returns immediately (`<1ms`) if already cached in `~/.local/share/oto/audio/{library,cache}/`
///    or if this is a local disk track (`storage_tier == "local"`).
/// 2. Otherwise runs `yt-dlp` to download the best `.m4a` stream, tags it, and saves into `library/` or `cache/`.
pub async fn resolve_track_audio(
    db: &Database,
    track: TrackInput,
    explicit_proxy: Option<String>,
    explicit_ytdlp: Option<String>,
    preload: bool,
) -> Result<Value, String> {
    let num_id = db.upsert_track(&track)?;
    if !preload {
        db.record_play(num_id);
    }

    let track_lock = get_resolve_lock(num_id);
    let _resolve_guard = track_lock.lock().await;

    // 1. Fast path: local disk hit (verified decodable)
    let is_local_tier = db.get_track_storage_tier(num_id).as_deref() == Some("local")
        || track.storage_tier.as_deref() == Some("local")
        || track.source_type.as_deref() == Some("local");

    if let Some((cached_path, dur_ms)) = db.get_cached_audio_path(num_id) {
        if crate::audio::SymphoniaSource::try_from_path(&cached_path).is_ok() {
            return Ok(json!({
                "path": cached_path.to_string_lossy().to_string(),
                "durationMs": dur_ms,
                "cached": true
            }));
        } else if is_local_tier {
            return Err(format!(
                "Local audio file cannot be decoded: {}",
                cached_path.to_string_lossy()
            ));
        } else {
            db.invalidate_cached_audio(num_id);
        }
    } else if is_local_tier {
        return Err("Local audio file is missing or unmounted on disk".into());
    }

    // 2. Check DB for stored metadata (rawId, sourceType, sourceUrl)
    let stored_meta = db.get_track_json(num_id);
    let source_url = track.source_url.clone().or_else(|| {
        stored_meta
            .as_ref()
            .and_then(|m| m.get("sourceUrl"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
    });
    let _source_type = track.source_type.clone().or_else(|| {
        stored_meta
            .as_ref()
            .and_then(|m| m.get("sourceType"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
    });
    let _raw_id = stored_meta
        .as_ref()
        .and_then(|m| m.get("rawId"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| track.id.clone());

    let ffmpeg = find_ffmpeg().await;
    let artist_names: String = track
        .artists
        .iter()
        .map(|a| a.name.trim())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");

    let temp_dir = env::temp_dir().join(format!("oto-resolve-{}-{}", num_id, crate::db::now_ms()));
    fs::create_dir_all(&temp_dir).map_err(|e| e.to_string())?;

    let (ytdlp_exe, _) = find_ytdlp(explicit_ytdlp.as_deref())
        .await
        .ok_or_else(|| {
            let _ = fs::remove_dir_all(&temp_dir);
            "yt-dlp not found. Please install yt-dlp.".to_string()
        })?;
    let proxy = resolve_proxy(explicit_proxy.as_deref()).await;

    // Build yt-dlp target: direct URL if available, else YouTube search query
    let query_target = if let Some(url) = source_url.filter(|u| u.starts_with("http")) {
        url
    } else if artist_names.is_empty() {
        format!("ytsearch1:{} audio", track.name)
    } else {
        format!("ytsearch1:{} - {} audio", artist_names, track.name)
    };

    let out_template = temp_dir.join("audio.%(ext)s").to_string_lossy().to_string();

    let mut args = vec![
        "-j".to_string(),
        "--no-simulate".to_string(),
        "--no-playlist".to_string(),
        "--playlist-items".to_string(),
        "1".to_string(),
        "--no-warnings".to_string(),
        "-f".to_string(),
        "bestaudio[ext=m4a]/bestaudio/best".to_string(),
        "-o".to_string(),
        out_template,
        "--print".to_string(),
        format!("after_move:{}%(filepath)s", FILE_PREFIX),
        "--socket-timeout".to_string(),
        "25".to_string(),
        "--retries".to_string(),
        "2".to_string(),
    ];

    if let Some((ref ff_exe, _)) = ffmpeg {
        if Path::new(ff_exe).is_absolute() {
            args.push("--ffmpeg-location".to_string());
            args.push(ff_exe.clone());
        }
    }
    if let Some(ref p) = proxy {
        args.push("--proxy".to_string());
        args.push(p.clone());
    }
    args.push("--".to_string());
    args.push(query_target);

    let output = quiet_command(&ytdlp_exe)
        .args(&args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output()
        .await
        .map_err(|e| format!("Failed to spawn yt-dlp: {}", e))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let _ = fs::remove_dir_all(&temp_dir);
        return Err(format!("yt-dlp failed: {}", stderr.lines().last().unwrap_or("unknown error")));
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut info_json: Option<Value> = None;
    let mut final_file: Option<PathBuf> = None;

    for line in stdout.lines() {
        if line.starts_with('{') && info_json.is_none() {
            info_json = serde_json::from_str::<Value>(line).ok();
        } else if let Some(rest) = line.strip_prefix(FILE_PREFIX) {
            final_file = Some(PathBuf::from(rest.trim()));
        }
    }

    let dl_path = final_file.or_else(|| {
        fs::read_dir(&temp_dir)
            .ok()?
            .filter_map(Result::ok)
            .map(|e| e.path())
            .find(|p| p.is_file())
    });

    let Some(mut audio_file) = dl_path.filter(|p| p.exists()) else {
        let _ = fs::remove_dir_all(&temp_dir);
        return Err("yt-dlp finished but produced no audio file".into());
    };

    let duration_ms = info_json
        .as_ref()
        .and_then(|v| v.get("duration"))
        .and_then(|d| d.as_f64())
        .map(|secs| (secs * 1000.0) as i64)
        .or(if track.dt > 0 { Some(track.dt) } else { None });

    if let Some((ref ff_exe, _)) = ffmpeg {
        let album_name = track
            .album
            .as_ref()
            .map(|a| a.name.as_str())
            .unwrap_or("Cassette");
        if let Some(tagged) = write_clean_tags_with_ffmpeg(
            ff_exe,
            &audio_file,
            &track.name,
            &artist_names,
            album_name,
        )
        .await
        {
            audio_file = tagged;
        }
    }

    let saved_path = db.attach_audio_file(num_id, &audio_file, duration_ms, false)?;
    let _ = fs::remove_dir_all(&temp_dir);

    Ok(json!({
        "path": saved_path.to_string_lossy().to_string(),
        "durationMs": duration_ms.unwrap_or(track.dt),
        "cached": false
    }))
}

/// Handle `link-import:add`:
/// Downloads the audio from YouTube / Bilibili / SoundCloud / Bandcamp etc. via `yt-dlp`,
/// tags it, and stores it permanently in `library/`.
pub async fn run_link_import(
    app: Option<&AppHandle>,
    db: &Database,
    jobs: &ImportJobs,
    url: String,
    explicit_proxy: Option<String>,
    explicit_ytdlp: Option<String>,
) -> Value {
    let trimmed = url.trim().to_string();
    if !trimmed.starts_with("http://") && !trimmed.starts_with("https://") {
        return json!({
            "ok": false,
            "error": { "code": "invalidUrl", "message": "Invalid URL" }
        });
    }

    let proxy = resolve_proxy(explicit_proxy.as_deref()).await;

    let Some((ytdlp_exe, _)) = find_ytdlp(explicit_ytdlp.as_deref()).await else {
        return json!({
            "ok": false,
            "error": { "code": "ytdlpMissing", "message": "yt-dlp not found" }
        });
    };
    let ffmpeg = find_ffmpeg().await;

    if let Ok(mut map) = jobs.cancelled.lock() {
        map.insert(trimmed.clone(), false);
    }

    if let Some(a) = app {
        let _ = a.emit(
            "link-import:progress",
            json!({
                "url": trimmed,
                "phase": "resolving",
                "percent": 0
            }),
        );
    }

    let temp_dir = env::temp_dir().join(format!("oto-import-{}", crate::db::now_ms()));
    if let Err(e) = fs::create_dir_all(&temp_dir) {
        return json!({
            "ok": false,
            "error": { "code": "failed", "message": e.to_string() }
        });
    }
    let out_template = temp_dir.join("audio.%(ext)s").to_string_lossy().to_string();

    let mut args = vec![
        "-j".to_string(),
        "--no-simulate".to_string(),
        "--no-playlist".to_string(),
        "--playlist-items".to_string(),
        "1".to_string(),
        "--no-warnings".to_string(),
        "--progress".to_string(),
        "--newline".to_string(),
        "--progress-template".to_string(),
        PROGRESS_TEMPLATE.to_string(),
        "-f".to_string(),
        "bestaudio[ext=m4a]/bestaudio/best".to_string(),
        "-o".to_string(),
        out_template,
        "--print".to_string(),
        format!("after_move:{}%(filepath)s", FILE_PREFIX),
        "--socket-timeout".to_string(),
        "30".to_string(),
        "--retries".to_string(),
        "3".to_string(),
    ];

    if let Some((ref ff_exe, _)) = ffmpeg {
        if Path::new(ff_exe).is_absolute() {
            args.push("--ffmpeg-location".to_string());
            args.push(ff_exe.clone());
        }
    }
    if let Some(ref p) = proxy {
        args.push("--proxy".to_string());
        args.push(p.clone());
    }
    args.push("--".to_string());
    args.push(trimmed.clone());

    let mut child = match quiet_command(&ytdlp_exe)
        .args(&args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            let _ = fs::remove_dir_all(&temp_dir);
            return json!({
                "ok": false,
                "error": { "code": "failed", "message": e.to_string() }
            });
        }
    };

    let stdout = child.stdout.take().unwrap();
    let mut reader = BufReader::new(stdout).lines();
    let mut info_json: Option<Value> = None;
    let mut final_file: Option<PathBuf> = None;

    while let Ok(Some(line)) = reader.next_line().await {
        let is_cancelled = jobs
            .cancelled
            .lock()
            .ok()
            .and_then(|m| m.get(&trimmed).copied())
            .unwrap_or(false);
        if is_cancelled {
            let _ = child.kill().await;
            let _ = fs::remove_dir_all(&temp_dir);
            return json!({
                "ok": false,
                "error": { "code": "cancelled", "message": "" }
            });
        }

        if line.starts_with('{') && info_json.is_none() {
            if let Ok(parsed) = serde_json::from_str::<Value>(&line) {
                let title = pick_title(&parsed);
                if let Some(a) = app {
                    let _ = a.emit(
                        "link-import:progress",
                        json!({
                            "url": trimmed,
                            "phase": "downloading",
                            "percent": 0,
                            "title": title
                        }),
                    );
                }
                info_json = Some(parsed);
            }
        } else if let Some(rest) = line.strip_prefix(FILE_PREFIX) {
            final_file = Some(PathBuf::from(rest.trim()));
        } else if let Some((pct, progress_title)) = parse_progress_line(&line) {
            let title = if !progress_title.is_empty() {
                progress_title
            } else {
                info_json.as_ref().map(pick_title).unwrap_or_default()
            };
            if let Some(a) = app {
                let _ = a.emit(
                    "link-import:progress",
                    json!({
                        "url": trimmed,
                        "phase": "downloading",
                        "percent": pct,
                        "title": title
                    }),
                );
            }
        }
    }

    let status = child.wait().await;
    if !status.map(|s| s.success()).unwrap_or(false) || info_json.is_none() {
        let _ = fs::remove_dir_all(&temp_dir);
        return json!({
            "ok": false,
            "error": { "code": "failed", "message": "yt-dlp download failed" }
        });
    }

    let info = info_json.unwrap();
    let title = pick_title(&info);
    let artist = pick_artist(&info);
    let album = pick_album(&info);
    let thumb = pick_thumbnail(&info);
    let duration_ms = info
        .get("duration")
        .and_then(|d| d.as_f64())
        .map(|s| (s * 1000.0) as i64)
        .unwrap_or(210_000);

    if let Some(a) = app {
        let _ = a.emit(
            "link-import:progress",
            json!({
                "url": trimmed,
                "phase": "uploading",
                "percent": 100,
                "title": title
            }),
        );
    }

    let dl_path = final_file.or_else(|| {
        fs::read_dir(&temp_dir)
            .ok()?
            .filter_map(Result::ok)
            .map(|e| e.path())
            .find(|p| p.is_file())
    });

    let Some(mut audio_file) = dl_path.filter(|p| p.exists()) else {
        let _ = fs::remove_dir_all(&temp_dir);
        return json!({
            "ok": false,
            "error": { "code": "failed", "message": "Downloaded file missing" }
        });
    };

    if let Some((ref ff_exe, _)) = ffmpeg {
        if let Some(tagged) =
            write_clean_tags_with_ffmpeg(ff_exe, &audio_file, &title, &artist, &album).await
        {
            audio_file = tagged;
        }
    }

    let raw_key = info
        .get("id")
        .and_then(|v| v.as_str())
        .map(|vid| format!("link:{}", vid))
        .unwrap_or_else(|| format!("link:{}", trimmed));

    let num_id = match db.upsert_track(&TrackInput {
        id: raw_key,
        name: title.clone(),
        dt: duration_ms,
        artists: vec![ArtistItem {
            id: json!(0),
            name: artist,
        }],
        album: Some(AlbumItem {
            id: json!(0),
            name: album,
            pic_url: thumb,
        }),
        source_url: Some(trimmed.clone()),
        source_type: Some("yt".into()),
        track_no: None,
        disc_no: None,
        audio_path: None,
        storage_tier: None,
        file_size: None,
    }) {
        Ok(id) => id,
        Err(e) => {
            let _ = fs::remove_dir_all(&temp_dir);
            return json!({
                "ok": false,
                "error": { "code": "failed", "message": e }
            });
        }
    };

    // Always add imported link songs to Liked Songs by default so they never get lost
    let _ = db.like_track(num_id, true);
    let _ = db.attach_audio_file(num_id, &audio_file, Some(duration_ms), true);
    let _ = fs::remove_dir_all(&temp_dir);

    json!({
        "ok": true,
        "songId": num_id,
        "title": title
    })
}
