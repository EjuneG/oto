use crate::db::{AlbumItem, ArtistItem, Database, TrackInput};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::env;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::watch;

/// Lightweight cooperative cancellation token backed by `tokio::sync::watch`.
/// Zero extra crate dependencies and safe against missed wakeups.
#[derive(Clone)]
pub struct CancelToken {
    flag: Arc<AtomicBool>,
    tx: Arc<watch::Sender<bool>>,
    _rx: Arc<watch::Receiver<bool>>,
}

impl CancelToken {
    pub fn new() -> Self {
        let (tx, rx) = watch::channel(false);
        Self {
            flag: Arc::new(AtomicBool::new(false)),
            tx: Arc::new(tx),
            _rx: Arc::new(rx),
        }
    }

    pub fn cancel(&self) {
        self.flag.store(true, Ordering::Release);
        let _ = self.tx.send(true);
    }

    pub fn is_cancelled(&self) -> bool {
        self.flag.load(Ordering::Acquire)
    }

    pub async fn cancelled(&self) {
        if self.is_cancelled() {
            return;
        }
        let mut rx = self.tx.subscribe();
        if self.is_cancelled() {
            return;
        }
        let _ = rx.wait_for(|&v| v).await;
    }
}

impl Default for CancelToken {
    fn default() -> Self {
        Self::new()
    }
}

pub const CANCELLED_ERR_PREFIX: &str = "CANCELLED:";

pub fn is_cancelled_err(err: &str) -> bool {
    err.starts_with(CANCELLED_ERR_PREFIX)
}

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
    // 1. User-configured explicit override always wins.
    if let Some(s) = explicit.map(|s| s.trim()).filter(|s| !s.is_empty()) {
        list.push(s.to_string());
    }
    // 2. Prefer user / system-installed yt-dlp so users who maintain their own
    //    (e.g. via pip/pipx/winget/scoop/package manager) get their latest version.
    #[cfg(not(windows))]
    if let Some(home) = dirs::home_dir() {
        list.push(home.join(".local/bin/yt-dlp").to_string_lossy().to_string());
    }
    #[cfg(windows)]
    {
        list.push("yt-dlp.exe".to_string());
    }
    list.push("yt-dlp".to_string());
    #[cfg(windows)]
    if let Some(home) = dirs::home_dir() {
        list.push(home.join("scoop/shims/yt-dlp.exe").to_string_lossy().to_string());
    }
    #[cfg(not(windows))]
    {
        list.push("/usr/local/bin/yt-dlp".to_string());
        list.push("/usr/bin/yt-dlp".to_string());
        list.push("/snap/bin/yt-dlp".to_string());
    }
    // 3. Oto data-dir binary (user-dropped override in app data dir).
    let base_dir = crate::db::Database::resolve_base_dir();
    #[cfg(windows)]
    list.push(base_dir.join("bin").join("yt-dlp.exe").to_string_lossy().to_string());
    list.push(base_dir.join("bin").join("yt-dlp").to_string_lossy().to_string());
    // 4. Bundled fallback shipped alongside the Oto executable (e.g. Windows NSIS installer).
    if let Ok(exe) = env::current_exe() {
        if let Some(dir) = exe.parent() {
            #[cfg(windows)]
            {
                list.push(dir.join("yt-dlp.exe").to_string_lossy().to_string());
                list.push(dir.join("bin").join("yt-dlp.exe").to_string_lossy().to_string());
            }
            list.push(dir.join("yt-dlp").to_string_lossy().to_string());
            list.push(dir.join("bin").join("yt-dlp").to_string_lossy().to_string());
        }
    }
    list
}

pub fn ffmpeg_candidates() -> Vec<String> {
    let mut list = Vec::new();
    // 1. Prefer user / system-installed ffmpeg.
    #[cfg(not(windows))]
    if let Some(home) = dirs::home_dir() {
        list.push(home.join(".local/bin/ffmpeg").to_string_lossy().to_string());
    }
    #[cfg(windows)]
    {
        list.push("ffmpeg.exe".to_string());
    }
    list.push("ffmpeg".to_string());
    #[cfg(windows)]
    if let Some(home) = dirs::home_dir() {
        list.push(home.join("scoop/shims/ffmpeg.exe").to_string_lossy().to_string());
    }
    #[cfg(not(windows))]
    {
        list.push("/usr/local/bin/ffmpeg".to_string());
        list.push("/usr/bin/ffmpeg".to_string());
        list.push("/snap/bin/ffmpeg".to_string());
    }
    // 2. Oto data-dir binary.
    let base_dir = crate::db::Database::resolve_base_dir();
    #[cfg(windows)]
    list.push(base_dir.join("bin").join("ffmpeg.exe").to_string_lossy().to_string());
    list.push(base_dir.join("bin").join("ffmpeg").to_string_lossy().to_string());
    // 3. Bundled fallback alongside the Oto executable.
    if let Ok(exe) = env::current_exe() {
        if let Some(dir) = exe.parent() {
            #[cfg(windows)]
            {
                list.push(dir.join("ffmpeg.exe").to_string_lossy().to_string());
                list.push(dir.join("bin").join("ffmpeg.exe").to_string_lossy().to_string());
            }
            list.push(dir.join("ffmpeg").to_string_lossy().to_string());
            list.push(dir.join("bin").join("ffmpeg").to_string_lossy().to_string());
        }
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

static YTDLP_CACHE: OnceLock<RwLock<HashMap<String, (Option<(String, String)>, Instant)>>> =
    OnceLock::new();
static FFMPEG_CACHE: OnceLock<RwLock<Option<(Option<(String, String)>, Instant)>>> =
    OnceLock::new();
static SYSTEM_PROXY_CACHE: OnceLock<RwLock<Option<(Option<String>, Instant, u64)>>> =
    OnceLock::new();
static PROXY_EPOCH: AtomicU64 = AtomicU64::new(1);

const NEGATIVE_PROBE_TTL: Duration = Duration::from_secs(10);
const SYSTEM_PROXY_TTL: Duration = Duration::from_secs(30);

pub fn proxy_epoch() -> u64 {
    PROXY_EPOCH.load(Ordering::Acquire)
}

fn cached_exe_still_valid(found: &Option<(String, String)>, checked_at: Instant) -> bool {
    match found {
        Some((exe, _)) => {
            let p = Path::new(exe);
            !p.is_absolute() || p.exists()
        }
        None => checked_at.elapsed() < NEGATIVE_PROBE_TTL,
    }
}

pub async fn find_ytdlp(explicit: Option<&str>) -> Option<(String, String)> {
    let key = explicit.unwrap_or("").trim().to_string();
    let cache = YTDLP_CACHE.get_or_init(|| RwLock::new(HashMap::new()));
    if let Ok(guard) = cache.read() {
        if let Some((found, ts)) = guard.get(&key) {
            if cached_exe_still_valid(found, *ts) {
                return found.clone();
            }
        }
    }

    let mut result = None;
    for cand in ytdlp_candidates(explicit) {
        if let Some(found) = probe_exe(&cand, "--version").await {
            result = Some(found);
            break;
        }
    }
    if let Ok(mut guard) = cache.write() {
        if guard.len() > 32 {
            guard.clear();
        }
        guard.insert(key, (result.clone(), Instant::now()));
    }
    result
}

pub async fn find_ffmpeg() -> Option<(String, String)> {
    let cache = FFMPEG_CACHE.get_or_init(|| RwLock::new(None));
    if let Ok(guard) = cache.read() {
        if let Some((found, ts)) = guard.as_ref() {
            if cached_exe_still_valid(found, *ts) {
                return found.clone();
            }
        }
    }

    let mut result = None;
    for cand in ffmpeg_candidates() {
        if let Some(found) = probe_exe(&cand, "-version").await {
            result = Some(found);
            break;
        }
    }
    if let Ok(mut guard) = cache.write() {
        *guard = Some((result.clone(), Instant::now()));
    }
    result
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
    PROXY_EPOCH.fetch_add(1, Ordering::AcqRel);
    crate::stream_resolver::invalidate_visitor_data();
    if let Some(sys_cache) = SYSTEM_PROXY_CACHE.get() {
        if let Ok(mut g) = sys_cache.write() {
            *g = None;
        }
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

    let epoch = proxy_epoch();
    let sys_cache = SYSTEM_PROXY_CACHE.get_or_init(|| RwLock::new(None));
    if let Ok(guard) = sys_cache.read() {
        if let Some((cached_proxy, ts, cached_epoch)) = guard.as_ref() {
            if *cached_epoch == epoch && ts.elapsed() < SYSTEM_PROXY_TTL {
                return cached_proxy.clone();
            }
        }
    }

    let detected = detect_system_proxy().await;
    if let Ok(mut guard) = sys_cache.write() {
        *guard = Some((detected.clone(), Instant::now(), epoch));
    }
    detected
}

async fn detect_system_proxy() -> Option<String> {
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

/// Fast container magic-byte header validation (~20µs) to avoid redundant full Symphonia
/// probe + first-frame decode on cached audio hits before `audio_load`.
pub fn quick_validate_audio_file(path: &Path) -> bool {
    let Ok(mut file) = fs::File::open(path) else {
        return false;
    };
    let Ok(meta) = file.metadata() else {
        return false;
    };
    if meta.len() < 128 {
        return false;
    }
    let mut head = [0u8; 32];
    let Ok(n) = file.read(&mut head) else {
        return false;
    };
    if n < 12 {
        return false;
    }
    let slice = &head[..n];
    // MP4 / M4A (`....ftyp`)
    if &slice[4..8] == b"ftyp" {
        return true;
    }
    // FLAC
    if &slice[0..4] == b"fLaC" {
        return true;
    }
    // OGG / OPUS
    if &slice[0..4] == b"OggS" {
        return true;
    }
    // WAV (`RIFF....WAVE`)
    if &slice[0..4] == b"RIFF" && &slice[8..12] == b"WAVE" {
        return true;
    }
    // MP3 (ID3 tag or MPEG frame sync)
    if &slice[0..3] == b"ID3" || (slice[0] == 0xFF && (slice[1] & 0xE0) == 0xE0) {
        return true;
    }
    // WebM / Matroska EBML
    if slice[0..4] == [0x1A, 0x45, 0xDF, 0xA3] {
        return true;
    }
    // Fallback to Symphonia for less common containers (AIFF, ALAC, raw ADTS, etc.)
    crate::audio::SymphoniaSource::try_from_path(path).is_ok()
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

pub(crate) async fn write_clean_tags_with_ffmpeg_cancellable(
    ffmpeg_exe: &str,
    input_path: &Path,
    output_path: &Path,
    title: &str,
    artist: &str,
    album: &str,
    cancel: Option<&CancelToken>,
) -> Option<PathBuf> {
    let ext = input_path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("m4a");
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
        output_path.to_string_lossy().to_string(),
    ]);
    let mut cmd = quiet_command(ffmpeg_exe);
    cmd.args(&args)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let mut child = cmd.spawn().ok()?;
    let status = if let Some(tok) = cancel {
        tokio::select! {
            biased;
            _ = tok.cancelled() => {
                let _ = child.kill().await;
                let _ = child.wait().await;
                let _ = fs::remove_file(output_path);
                return None;
            }
            res = child.wait() => res.ok()?,
        }
    } else {
        child.wait().await.ok()?
    };
    if status.success() && output_path.exists() {
        Some(output_path.to_path_buf())
    } else {
        None
    }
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
    write_clean_tags_with_ffmpeg_cancellable(
        ffmpeg_exe,
        input_path,
        &tagged_path,
        title,
        artist,
        album,
        None,
    )
    .await
}

struct InFlightResolveEntry {
    cancel: CancelToken,
    result_rx: watch::Receiver<Option<Result<Value, String>>>,
    session_rx: watch::Receiver<Option<Arc<crate::streaming::StreamSession>>>,
    is_foreground: AtomicBool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ForegroundScope {
    Desktop = 0,
    Web = 1,
}

static ACTIVE_PLAYBACK_GEN: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];
static ACTIVE_FOREGROUND: OnceLock<Mutex<[Option<(i64, u64, CancelToken)>; 2]>> = OnceLock::new();
static IN_FLIGHT_RESOLVES: OnceLock<Mutex<HashMap<i64, Arc<InFlightResolveEntry>>>> =
    OnceLock::new();

pub fn current_playback_gen() -> u64 {
    current_playback_gen_scoped(ForegroundScope::Desktop)
}

fn current_playback_gen_scoped(scope: ForegroundScope) -> u64 {
    ACTIVE_PLAYBACK_GEN[scope as usize].load(Ordering::Acquire)
}

/// Bump foreground playback generation for `scope` and cancel any prior foreground resolve
/// in that same scope unless the other scope is still actively tracking that track.
pub fn activate_foreground_track(num_id: i64, token: Option<CancelToken>) -> u64 {
    activate_foreground_track_scoped(ForegroundScope::Desktop, num_id, token)
}

pub fn activate_foreground_track_scoped(
    scope: ForegroundScope,
    num_id: i64,
    token: Option<CancelToken>,
) -> u64 {
    let idx = scope as usize;
    let other_idx = 1 - idx;
    let gen = ACTIVE_PLAYBACK_GEN[idx].fetch_add(1, Ordering::AcqRel) + 1;
    let fg_lock = ACTIVE_FOREGROUND.get_or_init(|| Mutex::new([None, None]));
    let prev_to_cancel = {
        let mut guard = fg_lock.lock().unwrap_or_else(|p| p.into_inner());
        let old = guard[idx].take();
        if let Some(tok) = token {
            guard[idx] = Some((num_id, gen, tok));
        }
        old.and_then(|(old_id, _old_gen, old_tok)| {
            let shared_with_other = guard[other_idx]
                .as_ref()
                .map(|(other_id, _, _)| *other_id == old_id)
                .unwrap_or(false);
            if old_id != num_id && !shared_with_other {
                Some(old_tok)
            } else {
                None
            }
        })
    };
    if let Some(old_tok) = prev_to_cancel {
        old_tok.cancel();
    }
    gen
}

struct ResolveMapGuard {
    num_id: i64,
    tx: Option<watch::Sender<Option<Result<Value, String>>>>,
    session_tx: watch::Sender<Option<Arc<crate::streaming::StreamSession>>>,
}

impl ResolveMapGuard {
    fn publish_session(&self, session: Arc<crate::streaming::StreamSession>) {
        let _ = self.session_tx.send(Some(session));
    }

    fn finish(mut self, res: Result<Value, String>) {
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(Some(res));
        }
        if let Some(m) = IN_FLIGHT_RESOLVES.get() {
            if let Ok(mut g) = m.lock() {
                g.remove(&self.num_id);
            }
        }
    }
}

impl Drop for ResolveMapGuard {
    fn drop(&mut self) {
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(Some(Err(format!(
                "{} resolve task aborted",
                CANCELLED_ERR_PREFIX
            ))));
        }
        if let Some(m) = IN_FLIGHT_RESOLVES.get() {
            if let Ok(mut g) = m.lock() {
                g.remove(&self.num_id);
            }
        }
    }
}

enum ResolveSlot {
    Leader {
        token: CancelToken,
        guard: ResolveMapGuard,
    },
    Follower {
        entry: Arc<InFlightResolveEntry>,
    },
}

fn acquire_resolve_slot(
    num_id: i64,
    preload: bool,
    scope: ForegroundScope,
) -> (ResolveSlot, u64) {
    let map = IN_FLIGHT_RESOLVES.get_or_init(|| Mutex::new(HashMap::new()));
    let existing = {
        let guard = map.lock().unwrap_or_else(|p| p.into_inner());
        guard
            .get(&num_id)
            .filter(|e| !e.cancel.is_cancelled())
            .cloned()
    };

    if let Some(entry) = existing {
        let gen = if !preload {
            // Promote ongoing preload task to foreground seamlessly without restarting download
            entry.is_foreground.store(true, Ordering::Release);
            activate_foreground_track_scoped(scope, num_id, Some(entry.cancel.clone()))
        } else {
            current_playback_gen_scoped(scope)
        };
        return (ResolveSlot::Follower { entry }, gen);
    }

    let token = CancelToken::new();
    let gen = if !preload {
        activate_foreground_track_scoped(scope, num_id, Some(token.clone()))
    } else {
        current_playback_gen_scoped(scope)
    };

    let (tx, rx) = watch::channel(None);
    let (session_tx, session_rx) = watch::channel(None);
    let entry = Arc::new(InFlightResolveEntry {
        cancel: token.clone(),
        result_rx: rx,
        session_rx,
        is_foreground: AtomicBool::new(!preload),
    });

    {
        let mut guard = map.lock().unwrap_or_else(|p| p.into_inner());
        guard.insert(num_id, entry);
    }

    (
        ResolveSlot::Leader {
            token,
            guard: ResolveMapGuard {
                num_id,
                tx: Some(tx),
                session_tx,
            },
        },
        gen,
    )
}

/// Compatibility wrapper using `&Database` (keeps `<0.2ms` fast path for cached hits
/// without opening a second SQLite handle; only opens an Arc handle on cache miss).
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

    let is_local_tier = db.get_track_storage_tier(num_id).as_deref() == Some("local")
        || track.storage_tier.as_deref() == Some("local")
        || track.source_type.as_deref() == Some("local");

    if let Some((cached_path, dur_ms)) = db.get_cached_audio_path(num_id) {
        if quick_validate_audio_file(&cached_path) {
            if !preload {
                activate_foreground_track(num_id, None);
            }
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

    let wait_for_archive = preload;
    let db_arc = Arc::new(Database::init_at(db.base_dir.clone())?);
    resolve_track_audio_arc(
        db_arc,
        track,
        explicit_proxy,
        explicit_ytdlp,
        preload,
        wait_for_archive,
    )
    .await
}

/// Resolve and stream/cache audio for a track using the C3 three-tier pipeline:
///
/// 1. Fast disk hit (`<0.2ms`) via lightweight magic-byte validation for local / cached tracks.
/// 2. Seamless adoption of any active `StreamSession` for the same track across Desktop / Web Host / Preload.
/// 3. Zero-subprocess direct stream resolution (YouTube VISIONOS / Bilibili API / legacy YTM lookup)
///    -> write-through 10MB HTTP Range `StreamSession` -> returns `otostream://<id>` at 32 KiB
///    for Desktop foreground (`wait_for_archive == false`), or waits for background `+faststart` M4A
///    archival for Web Host / Preload (`wait_for_archive == true`).
/// 4. Automatic fallback to cancellable `yt-dlp` (`kill_on_drop(true)`).
pub async fn resolve_track_audio_arc(
    db: Arc<Database>,
    track: TrackInput,
    explicit_proxy: Option<String>,
    explicit_ytdlp: Option<String>,
    preload: bool,
    wait_for_archive: bool,
) -> Result<Value, String> {
    resolve_track_audio_arc_scoped(
        db,
        track,
        explicit_proxy,
        explicit_ytdlp,
        preload,
        wait_for_archive,
        ForegroundScope::Desktop,
    )
    .await
}

pub async fn resolve_track_audio_arc_scoped(
    db: Arc<Database>,
    track: TrackInput,
    explicit_proxy: Option<String>,
    explicit_ytdlp: Option<String>,
    preload: bool,
    wait_for_archive: bool,
    scope: ForegroundScope,
) -> Result<Value, String> {
    let num_id = db.upsert_track(&track)?;
    if !preload {
        db.record_play(num_id);
    }

    // 1. Fast path: local disk hit (lightweight magic-byte header validation)
    let is_local_tier = db.get_track_storage_tier(num_id).as_deref() == Some("local")
        || track.storage_tier.as_deref() == Some("local")
        || track.source_type.as_deref() == Some("local");

    if let Some((cached_path, dur_ms)) = db.get_cached_audio_path(num_id) {
        if quick_validate_audio_file(&cached_path) {
            if !preload {
                // Switching to a cached/local track cancels any previous uncached foreground download in this scope
                activate_foreground_track_scoped(scope, num_id, None);
            }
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

    // 1.5 Reuse an already active write-through StreamSession for this track (e.g. Desktop adopting Preload, or Web sharing Desktop)
    if let Some(active_session) = crate::streaming::get_active_session_for_track(num_id) {
        if !preload {
            activate_foreground_track_scoped(scope, num_id, Some(active_session.cancel.clone()));
        }
        let (path_or_uri, is_streaming) = crate::streaming::await_session_ready(
            &active_session,
            wait_for_archive,
            &active_session.cancel,
        )
        .await?;
        let dur = active_session
            .duration_ms
            .load(Ordering::Acquire);
        return Ok(json!({
            "path": path_or_uri,
            "durationMs": if dur > 0 { dur } else { track.dt },
            "cached": false,
            "streaming": is_streaming
        }));
    }

    // 2. Coordinate foreground preemption / preload adoption / singleflight deduplication
    let (slot, my_gen) = acquire_resolve_slot(num_id, preload, scope);
    match slot {
        ResolveSlot::Follower { entry } => {
            let mut rx = entry.result_rx.clone();
            let mut sess_rx = entry.session_rx.clone();
            loop {
                if !wait_for_archive {
                    let existing_sess = sess_rx.borrow().clone();
                    if let Some(session) = existing_sess {
                        let (path_or_uri, is_streaming) = crate::streaming::await_session_ready(
                            &session,
                            false,
                            &entry.cancel,
                        )
                        .await?;
                        let dur = session.duration_ms.load(Ordering::Acquire);
                        return Ok(json!({
                            "path": path_or_uri,
                            "durationMs": if dur > 0 { dur } else { track.dt },
                            "cached": false,
                            "streaming": is_streaming
                        }));
                    }
                }
                let next_event: Result<Option<Arc<crate::streaming::StreamSession>>, Option<Result<Value, String>>> = tokio::select! {
                    biased;
                    _ = entry.cancel.cancelled(), if !preload => {
                        return Err(format!("{} superseded by newer track", CANCELLED_ERR_PREFIX));
                    }
                    changed = sess_rx.changed(), if !wait_for_archive => {
                        if changed.is_ok() {
                            Ok(sess_rx.borrow().clone())
                        } else {
                            Ok(None)
                        }
                    }
                    wait_res = rx.wait_for(|v| v.is_some()) => {
                        let cloned = wait_res.ok().and_then(|val| val.clone());
                        Err(cloned)
                    }
                };

                match next_event {
                    Ok(Some(session)) => {
                        let (path_or_uri, is_streaming) = crate::streaming::await_session_ready(
                            &session,
                            false,
                            &entry.cancel,
                        )
                        .await?;
                        let dur = session.duration_ms.load(Ordering::Acquire);
                        return Ok(json!({
                            "path": path_or_uri,
                            "durationMs": if dur > 0 { dur } else { track.dt },
                            "cached": false,
                            "streaming": is_streaming
                        }));
                    }
                    Ok(None) => continue,
                    Err(Some(res)) => {
                        // If we need archived file (Web Host/Preload) but leader returned otostream://, wait for archival
                        if wait_for_archive {
                            if let Ok(ref ok_val) = res {
                                if let Some(p) = ok_val.get("path").and_then(|v| v.as_str()) {
                                    if let Some(sid) = p.strip_prefix(crate::streaming::STREAM_URI_PREFIX) {
                                        if let Some(sess) = crate::streaming::get_stream_session(sid) {
                                            let (archived_path, _) = crate::streaming::await_session_ready(
                                                &sess,
                                                true,
                                                &entry.cancel,
                                            )
                                            .await?;
                                            let dur = sess.duration_ms.load(Ordering::Acquire);
                                            return Ok(json!({
                                                "path": archived_path,
                                                "durationMs": if dur > 0 { dur } else { track.dt },
                                                "cached": false,
                                                "streaming": false
                                            }));
                                        }
                                    }
                                }
                            }
                        }
                        return res;
                    }
                    Err(None) => {
                        return Err(format!("{} superseded by newer track", CANCELLED_ERR_PREFIX));
                    }
                }
            }
        }
        ResolveSlot::Leader { token, guard } => {
            // Re-check cache after acquiring leader slot (another task may have just finished)
            if let Some((cached_path, dur_ms)) = db.get_cached_audio_path(num_id) {
                if quick_validate_audio_file(&cached_path) {
                    let res = Ok(json!({
                        "path": cached_path.to_string_lossy().to_string(),
                        "durationMs": dur_ms,
                        "cached": true
                    }));
                    guard.finish(res.clone());
                    return res;
                }
            }

            let res = resolve_track_c3_pipeline(
                db,
                num_id,
                &track,
                explicit_proxy.as_deref(),
                explicit_ytdlp.as_deref(),
                preload,
                wait_for_archive,
                my_gen,
                scope,
                &token,
                &guard,
            )
            .await;

            guard.finish(res.clone());
            res
        }
    }
}

async fn resolve_track_c3_pipeline(
    db: Arc<Database>,
    num_id: i64,
    track: &TrackInput,
    explicit_proxy: Option<&str>,
    explicit_ytdlp: Option<&str>,
    preload: bool,
    wait_for_archive: bool,
    my_gen: u64,
    scope: ForegroundScope,
    cancel: &CancelToken,
    guard: &ResolveMapGuard,
) -> Result<Value, String> {
    if cancel.is_cancelled() || (!preload && current_playback_gen_scoped(scope) != my_gen) {
        return Err(format!("{} superseded by newer track", CANCELLED_ERR_PREFIX));
    }

    let stored_meta = db.get_track_json(num_id);
    let source_url = track.source_url.clone().or_else(|| {
        stored_meta
            .as_ref()
            .and_then(|m| m.get("sourceUrl"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
    });
    let raw_id = stored_meta
        .as_ref()
        .and_then(|m| m.get("rawId"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| track.id.clone());

    let artist_names: String = track
        .artists
        .iter()
        .map(|a| a.name.trim())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let album_name = track
        .album
        .as_ref()
        .map(|a| a.name.clone())
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Cassette".to_string());

    let proxy = resolve_proxy(explicit_proxy).await;
    if cancel.is_cancelled() {
        return Err(format!("{} superseded by newer track", CANCELLED_ERR_PREFIX));
    }

    // Tier 1: Zero-subprocess direct stream resolvers (YouTube VISIONOS / Bilibili API / legacy YTM lookup)
    let mut resolved_stream: Option<crate::stream_resolver::ResolvedStream> = None;

    let yt_vid = source_url
        .as_deref()
        .and_then(crate::stream_resolver::extract_youtube_video_id)
        .or_else(|| crate::stream_resolver::extract_youtube_video_id(&raw_id));

    if let Some(vid) = yt_vid {
        match crate::stream_resolver::resolve_youtube_visionos(&vid, proxy.as_deref(), cancel).await {
            Ok(s) => resolved_stream = Some(s),
            Err(e) if is_cancelled_err(&e) => return Err(e),
            Err(_) => {}
        }
    } else if let Some(ref url) = source_url {
        if crate::stream_resolver::extract_bilibili_bvid(url).is_some() {
            match crate::stream_resolver::resolve_bilibili_api(url, proxy.as_deref(), cancel).await {
                Ok(s) => resolved_stream = Some(s),
                Err(e) if is_cancelled_err(&e) => return Err(e),
                Err(_) => {}
            }
        }
    } else if explicit_ytdlp.is_none() {
        // Legacy ncm / itunes track without source_url: look up via YTM Innertube -> VISIONOS
        let query = if artist_names.is_empty() {
            track.name.clone()
        } else {
            format!("{} {}", artist_names, track.name)
        };
        match crate::stream_resolver::resolve_legacy_track_via_ytm(&query, proxy.as_deref(), cancel)
            .await
        {
            Ok(s) => {
                if let Some(ref canon_url) = s.resolved_source_url {
                    db.set_track_source_url_if_empty(num_id, canon_url);
                }
                resolved_stream = Some(s);
            }
            Err(e) if is_cancelled_err(&e) => return Err(e),
            Err(_) => {}
        }
    }

    // Tier 2 (Fallback L1): yt-dlp -j --skip-download for generic sites (SoundCloud, Bandcamp, etc.)
    // Skip L1 when caller explicitly passed a custom yt-dlp binary for a non-YT/Bili URL to avoid double-spawning custom wrappers.
    if resolved_stream.is_none() && explicit_ytdlp.is_none() && !cancel.is_cancelled() {
        if let Some((ytdlp_exe, _)) = find_ytdlp(explicit_ytdlp).await {
            let target = if let Some(ref url) = source_url.as_ref().filter(|u| u.starts_with("http")) {
                (*url).clone()
            } else if artist_names.is_empty() {
                format!("ytsearch1:{} audio", track.name)
            } else {
                format!("ytsearch1:{} - {} audio", artist_names, track.name)
            };
            match crate::stream_resolver::resolve_via_ytdlp_url(
                &target,
                proxy.as_deref(),
                &ytdlp_exe,
                cancel,
            )
            .await
            {
                Ok(s) => resolved_stream = Some(s),
                Err(e) if is_cancelled_err(&e) => return Err(e),
                Err(_) => {}
            }
        }
    }

    // If Tier 1 or Tier 2 resolved a direct stream, feed it into the write-through StreamSession engine!
    if let Some(mut stream) = resolved_stream {
        if stream.duration_ms.unwrap_or(0) <= 0 && track.dt > 0 {
            stream.duration_ms = Some(track.dt);
        }
        let duration_ms = stream.duration_ms.unwrap_or(track.dt);
        let meta = crate::streaming::ArchiveMeta {
            title: track.name.clone(),
            artist: artist_names.clone(),
            album: album_name.clone(),
        };
        if let Ok(session) = crate::streaming::start_stream_session(
            Arc::clone(&db),
            num_id,
            stream,
            meta,
            proxy.clone(),
            cancel.clone(),
        ) {
            guard.publish_session(session.clone());
            match crate::streaming::await_session_ready(&session, wait_for_archive, cancel).await {
                Ok((path_or_uri, is_streaming)) => {
                    return Ok(json!({
                        "path": path_or_uri,
                        "durationMs": duration_ms,
                        "cached": false,
                        "streaming": is_streaming
                    }));
                }
                Err(e) if is_cancelled_err(&e) => return Err(e),
                Err(_) => {
                    // Direct stream download failed (e.g. expired CDN signature / 403) -> fall through to L2 yt-dlp full download
                }
            }
        }
    }

    // Tier 3 (Fallback L2): Full cancellable yt-dlp download + ffmpeg faststart
    resolve_track_via_ytdlp_cancellable(
        &db,
        num_id,
        track,
        explicit_proxy,
        explicit_ytdlp,
        preload,
        my_gen,
        scope,
        cancel,
    )
    .await
}

async fn resolve_track_via_ytdlp_cancellable(
    db: &Database,
    num_id: i64,
    track: &TrackInput,
    explicit_proxy: Option<&str>,
    explicit_ytdlp: Option<&str>,
    preload: bool,
    my_gen: u64,
    scope: ForegroundScope,
    cancel: &CancelToken,
) -> Result<Value, String> {
    if cancel.is_cancelled() || (!preload && current_playback_gen_scoped(scope) != my_gen) {
        return Err(format!("{} superseded by newer track", CANCELLED_ERR_PREFIX));
    }

    // Check DB for stored metadata (rawId, sourceType, sourceUrl)
    let stored_meta = db.get_track_json(num_id);
    let source_url = track.source_url.clone().or_else(|| {
        stored_meta
            .as_ref()
            .and_then(|m| m.get("sourceUrl"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
    });

    let ffmpeg = find_ffmpeg().await;
    if cancel.is_cancelled() {
        return Err(format!("{} superseded by newer track", CANCELLED_ERR_PREFIX));
    }

    let artist_names: String = track
        .artists
        .iter()
        .map(|a| a.name.trim())
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");

    let temp_dir = env::temp_dir().join(format!("oto-resolve-{}-{}", num_id, crate::db::now_ms()));
    fs::create_dir_all(&temp_dir).map_err(|e| e.to_string())?;

    let (ytdlp_exe, _) = find_ytdlp(explicit_ytdlp)
        .await
        .ok_or_else(|| {
            let _ = fs::remove_dir_all(&temp_dir);
            "yt-dlp not found. Please install yt-dlp.".to_string()
        })?;
    let proxy = resolve_proxy(explicit_proxy).await;

    if cancel.is_cancelled() {
        let _ = fs::remove_dir_all(&temp_dir);
        return Err(format!("{} superseded by newer track", CANCELLED_ERR_PREFIX));
    }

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

    let mut cmd = quiet_command(&ytdlp_exe);
    cmd.args(&args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let child = cmd
        .spawn()
        .map_err(|e| {
            let _ = fs::remove_dir_all(&temp_dir);
            format!("Failed to spawn yt-dlp: {}", e)
        })?;

    let output = tokio::select! {
        biased;
        _ = cancel.cancelled() => {
            // Dropping `wait_with_output()` drops `child` with `kill_on_drop(true)` -> instant SIGKILL/TerminateProcess
            let _ = fs::remove_dir_all(&temp_dir);
            return Err(format!("{} superseded by newer track", CANCELLED_ERR_PREFIX));
        }
        res = child.wait_with_output() => {
            res.map_err(|e| {
                let _ = fs::remove_dir_all(&temp_dir);
                format!("Failed waiting for yt-dlp: {}", e)
            })?
        }
    };

    if cancel.is_cancelled() {
        let _ = fs::remove_dir_all(&temp_dir);
        return Err(format!("{} superseded by newer track", CANCELLED_ERR_PREFIX));
    }

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let _ = fs::remove_dir_all(&temp_dir);
        return Err(format!(
            "yt-dlp failed: {}",
            stderr.lines().last().unwrap_or("unknown error")
        ));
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
        let ext = audio_file
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("m4a");
        let tagged_out = audio_file.with_file_name(format!("tagged.{}", ext));
        if let Some(tagged) = write_clean_tags_with_ffmpeg_cancellable(
            ff_exe,
            &audio_file,
            &tagged_out,
            &track.name,
            &artist_names,
            album_name,
            Some(cancel),
        )
        .await
        {
            audio_file = tagged;
        } else if cancel.is_cancelled() {
            let _ = fs::remove_dir_all(&temp_dir);
            return Err(format!("{} superseded by newer track", CANCELLED_ERR_PREFIX));
        }
    }

    if cancel.is_cancelled() {
        let _ = fs::remove_dir_all(&temp_dir);
        return Err(format!("{} superseded by newer track", CANCELLED_ERR_PREFIX));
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_foreground_scopes_are_isolated() {
        let tok_desktop_1 = CancelToken::new();
        let tok_web_1 = CancelToken::new();
        let tok_desktop_2 = CancelToken::new();

        let _g1 = activate_foreground_track_scoped(
            ForegroundScope::Desktop,
            1001,
            Some(tok_desktop_1.clone()),
        );
        let g_web = activate_foreground_track_scoped(
            ForegroundScope::Web,
            2001,
            Some(tok_web_1.clone()),
        );

        assert!(!tok_desktop_1.is_cancelled());
        assert!(!tok_web_1.is_cancelled());

        // Switching desktop track must cancel previous desktop track, NOT web track
        let _g2 = activate_foreground_track_scoped(
            ForegroundScope::Desktop,
            1002,
            Some(tok_desktop_2.clone()),
        );
        assert!(tok_desktop_1.is_cancelled());
        assert!(!tok_web_1.is_cancelled());
        assert_eq!(current_playback_gen_scoped(ForegroundScope::Web), g_web);

        // Clean up active foreground slots
        activate_foreground_track_scoped(ForegroundScope::Desktop, 1002, None);
        activate_foreground_track_scoped(ForegroundScope::Web, 2001, None);
    }

    #[test]
    fn test_ytdlp_candidates_prefer_system_over_bundled() {
        let cands = ytdlp_candidates(Some("/custom/yt-dlp"));
        assert_eq!(cands.first().map(String::as_str), Some("/custom/yt-dlp"));

        let path_idx = cands
            .iter()
            .position(|c| c == "yt-dlp")
            .expect("PATH yt-dlp candidate missing");
        let exe_dir = env::current_exe().unwrap().parent().unwrap().to_path_buf();
        let bundled_idx = cands
            .iter()
            .position(|c| c == &exe_dir.join("bin").join("yt-dlp").to_string_lossy())
            .expect("bundled yt-dlp fallback missing");
        assert!(
            path_idx < bundled_idx,
            "system PATH yt-dlp ({path_idx}) should precede bundled fallback ({bundled_idx})"
        );
    }

    #[test]
    fn test_ffmpeg_candidates_prefer_system_over_bundled() {
        let cands = ffmpeg_candidates();
        let path_idx = cands
            .iter()
            .position(|c| c == "ffmpeg")
            .expect("PATH ffmpeg candidate missing");
        let exe_dir = env::current_exe().unwrap().parent().unwrap().to_path_buf();
        let bundled_idx = cands
            .iter()
            .position(|c| c == &exe_dir.join("bin").join("ffmpeg").to_string_lossy())
            .expect("bundled ffmpeg fallback missing");
        assert!(
            path_idx < bundled_idx,
            "system PATH ffmpeg ({path_idx}) should precede bundled fallback ({bundled_idx})"
        );
    }
}
