use crate::providers::{build_client_with_timeout, build_direct_client, search_ytm_first_video_id};
use crate::ytdlp::{proxy_epoch, CancelToken};
use reqwest::Client;
use serde_json::{json, Value};
use std::process::Stdio;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};
use tokio::sync::watch;

pub const DEFAULT_RANGE_CHUNK_BYTES: u64 = 10 * 1024 * 1024; // 10 MiB (unlocks YouTube CDN throttle)

const VISIONOS_USER_AGENT: &str =
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.0 Safari/605.1.15";
const BILI_USER_AGENT: &str =
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36";

const VISITOR_DATA_TTL: Duration = Duration::from_secs(3 * 3600);
const VISIONOS_COOLDOWN: Duration = Duration::from_secs(5 * 60);
const VISIONOS_MAX_FAIL_STREAK: usize = 3;

#[derive(Debug, Clone)]
pub struct ResolvedStream {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub backup_urls: Vec<String>,
    pub content_length: Option<u64>,
    pub duration_ms: Option<i64>,
    pub ext: String,
    pub is_dash_fmp4: bool,
    pub range_chunk_bytes: u64,
    pub prefer_no_proxy: bool,
    pub source_tag: &'static str,
    /// Optional resolved canonical URL (e.g. when a legacy ncm/itunes track resolves to a YTM videoId)
    pub resolved_source_url: Option<String>,
}

static VISITOR_DATA_CACHE: OnceLock<RwLock<Option<(String, Instant, u64)>>> = OnceLock::new();
static VISITOR_IN_FLIGHT: OnceLock<Mutex<Option<watch::Receiver<Option<Option<String>>>>>> =
    OnceLock::new();
static VISIONOS_FAIL_STREAK: AtomicUsize = AtomicUsize::new(0);
static VISIONOS_COOLDOWN_UNTIL: OnceLock<Mutex<Option<Instant>>> = OnceLock::new();

pub fn invalidate_visitor_data() {
    if let Some(lock) = VISITOR_DATA_CACHE.get() {
        if let Ok(mut g) = lock.write() {
            *g = None;
        }
    }
}

fn is_visionos_in_cooldown() -> bool {
    let lock = VISIONOS_COOLDOWN_UNTIL.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = lock.lock() {
        if let Some(until) = *guard {
            if Instant::now() < until {
                return true;
            }
            *guard = None;
            VISIONOS_FAIL_STREAK.store(0, Ordering::Release);
        }
    }
    false
}

fn record_visionos_success() {
    VISIONOS_FAIL_STREAK.store(0, Ordering::Release);
    if let Some(lock) = VISIONOS_COOLDOWN_UNTIL.get() {
        if let Ok(mut guard) = lock.lock() {
            *guard = None;
        }
    }
}

fn record_visionos_global_failure() {
    let streak = VISIONOS_FAIL_STREAK.fetch_add(1, Ordering::AcqRel) + 1;
    if streak >= VISIONOS_MAX_FAIL_STREAK {
        let lock = VISIONOS_COOLDOWN_UNTIL.get_or_init(|| Mutex::new(None));
        if let Ok(mut guard) = lock.lock() {
            *guard = Some(Instant::now() + VISIONOS_COOLDOWN);
        }
    }
}

fn extract_visitor_data_from_json(v: &Value) -> Option<String> {
    if let Some(exact) = v.pointer("/0/2/0/0/13").and_then(|x| x.as_str()) {
        if exact.len() >= 12 {
            return Some(exact.to_string());
        }
    }
    fn scan(val: &Value) -> Option<String> {
        match val {
            Value::String(s) => {
                if s.len() >= 16
                    && s.len() <= 96
                    && (s.starts_with("Cg") || s.starts_with("Cgt"))
                    && !s.contains(' ')
                    && !s.contains('/')
                {
                    return Some(s.clone());
                }
                None
            }
            Value::Array(arr) => {
                for item in arr {
                    if let Some(found) = scan(item) {
                        return Some(found);
                    }
                }
                None
            }
            Value::Object(map) => {
                if let Some(vd) = map.get("visitorData").and_then(|x| x.as_str()) {
                    if vd.len() >= 12 {
                        return Some(vd.to_string());
                    }
                }
                for item in map.values() {
                    if let Some(found) = scan(item) {
                        return Some(found);
                    }
                }
                None
            }
            _ => None,
        }
    }
    scan(v)
}

async fn fetch_visitor_data_network(client: &Client, cancel: &CancelToken) -> Option<String> {
    let fut = client
        .get("https://www.youtube.com/sw.js_data")
        .header("User-Agent", VISIONOS_USER_AGENT)
        .header("Accept", "*/*")
        .send();

    let resp = tokio::select! {
        biased;
        _ = cancel.cancelled() => return None,
        r = fut => r.ok()?,
    };
    if !resp.status().is_success() {
        return None;
    }
    let text = tokio::select! {
        biased;
        _ = cancel.cancelled() => return None,
        t = resp.text() => t.ok()?,
    };
    let trimmed = text.trim_start();
    let json_body = trimmed
        .strip_prefix(")]}'")
        .map(|s| s.trim_start())
        .unwrap_or(trimmed);
    let parsed: Value = serde_json::from_str(json_body).ok()?;
    extract_visitor_data_from_json(&parsed)
}

/// Get cached or freshly fetched `X-Goog-Visitor-Id` (singleflight protected, proxy-epoch aware).
pub async fn get_visitor_data(client: &Client, cancel: &CancelToken) -> Option<String> {
    let epoch = proxy_epoch();
    let cache = VISITOR_DATA_CACHE.get_or_init(|| RwLock::new(None));
    if let Ok(guard) = cache.read() {
        if let Some((ref vd, ts, cached_epoch)) = *guard {
            if cached_epoch == epoch && ts.elapsed() < VISITOR_DATA_TTL {
                return Some(vd.clone());
            }
        }
    }

    enum Slot {
        Leader(watch::Sender<Option<Option<String>>>),
        Follower(watch::Receiver<Option<Option<String>>>),
    }

    let slot = {
        let inflight = VISITOR_IN_FLIGHT.get_or_init(|| Mutex::new(None));
        let mut guard = inflight.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(rx) = guard.as_ref() {
            Slot::Follower(rx.clone())
        } else {
            let (tx, rx) = watch::channel(None);
            *guard = Some(rx);
            Slot::Leader(tx)
        }
    };

    match slot {
        Slot::Leader(tx) => {
            let fetched = fetch_visitor_data_network(client, cancel).await;
            if let Some(ref vd) = fetched {
                if let Ok(mut g) = cache.write() {
                    *g = Some((vd.clone(), Instant::now(), epoch));
                }
            }
            let _ = tx.send(Some(fetched.clone()));
            if let Some(inflight) = VISITOR_IN_FLIGHT.get() {
                if let Ok(mut g) = inflight.lock() {
                    *g = None;
                }
            }
            fetched
        }
        Slot::Follower(mut rx) => {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => None,
                res = rx.wait_for(|v| v.is_some()) => {
                    res.ok().and_then(|val| val.clone().flatten())
                }
            }
        }
    }
}

/// Background pre-warm for YouTube `visitorData` on app startup so the very first click saves ~190ms.
pub fn prewarm_visitor_data() {
    tauri::async_runtime::spawn(async {
        let proxy = crate::ytdlp::resolve_proxy(None).await;
        let client = build_client_with_timeout(proxy.as_deref(), 10);
        let cancel = CancelToken::new();
        let _ = get_visitor_data(&client, &cancel).await;
    });
}

/// Extract 11-character YouTube video ID from common YouTube / YTM URLs or `yt:<vid>` raw IDs.
pub fn extract_youtube_video_id(input: &str) -> Option<String> {
    let s = input.trim();
    if let Some(rest) = s.strip_prefix("yt:") {
        let vid = rest.trim();
        if is_valid_yt_video_id(vid) {
            return Some(vid.to_string());
        }
    }
    if !(s.contains("youtube.com") || s.contains("youtu.be")) {
        return None;
    }
    // Check `v=<id>` query parameter
    if let Some(q_idx) = s.find('?') {
        for pair in s[q_idx + 1..].split('&') {
            if let Some(val) = pair.strip_prefix("v=") {
                let vid = val.split('#').next().unwrap_or(val);
                if is_valid_yt_video_id(vid) {
                    return Some(vid.to_string());
                }
            }
        }
    }
    // Check `youtu.be/<id>` or `/shorts/<id>` or `/embed/<id>`
    for marker in ["youtu.be/", "/shorts/", "/embed/"] {
        if let Some(idx) = s.find(marker) {
            let after = &s[idx + marker.len()..];
            let vid = after
                .split(|c| c == '?' || c == '&' || c == '#' || c == '/')
                .next()
                .unwrap_or("");
            if is_valid_yt_video_id(vid) {
                return Some(vid.to_string());
            }
        }
    }
    None
}

fn is_valid_yt_video_id(vid: &str) -> bool {
    vid.len() == 11
        && vid
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Extract Bilibili BVID (`BV...`) and optional 1-based page number (`?p=N`).
pub fn extract_bilibili_bvid(url: &str) -> Option<(String, usize)> {
    if !url.contains("bilibili.com") && !url.starts_with("bili:") {
        return None;
    }
    let idx = url.find("BV")?;
    let rest = &url[idx..];
    let bvid: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric())
        .collect();
    if bvid.len() < 10 {
        return None;
    }
    let mut page = 1usize;
    if let Some(q_idx) = url.find('?') {
        for pair in url[q_idx + 1..].split('&') {
            if let Some(v) = pair.strip_prefix("p=") {
                if let Ok(p) = v.split('#').next().unwrap_or(v).parse::<usize>() {
                    if p >= 1 {
                        page = p;
                    }
                }
            }
        }
    }
    Some((bvid, page))
}

async fn call_visionos_player(
    client: &Client,
    video_id: &str,
    visitor_data: Option<&str>,
    cancel: &CancelToken,
) -> Result<Value, String> {
    let body = json!({
        "videoId": video_id,
        "context": {
            "client": {
                "clientName": "VISIONOS",
                "clientVersion": "1.02",
                "hl": "en",
                "gl": "US"
            }
        },
        "contentCheckOk": true,
        "racyCheckOk": true
    });

    let mut req = client
        .post("https://www.youtube.com/youtubei/v1/player?prettyPrint=false")
        .header("User-Agent", VISIONOS_USER_AGENT)
        .header("X-YouTube-Client-Name", "101")
        .header("X-YouTube-Client-Version", "1.02")
        .header("Origin", "https://www.youtube.com")
        .header("Referer", "https://www.youtube.com/");
    if let Some(vd) = visitor_data {
        req = req.header("X-Goog-Visitor-Id", vd);
    }

    let resp = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(format!("{} superseded", crate::ytdlp::CANCELLED_ERR_PREFIX)),
        r = req.json(&body).send() => r.map_err(|e| format!("VISIONOS request failed: {}", e))?,
    };
    if !resp.status().is_success() {
        return Err(format!("VISIONOS HTTP {}", resp.status()));
    }
    tokio::select! {
        biased;
        _ = cancel.cancelled() => Err(format!("{} superseded", crate::ytdlp::CANCELLED_ERR_PREFIX)),
        j = resp.json::<Value>() => j.map_err(|e| format!("VISIONOS JSON parse failed: {}", e)),
    }
}

fn pick_best_visionos_audio_format(payload: &Value) -> Option<ResolvedStream> {
    let streaming = payload.get("streamingData")?;
    let mut candidates: Vec<&Value> = Vec::new();
    if let Some(arr) = streaming.get("adaptiveFormats").and_then(|v| v.as_array()) {
        candidates.extend(arr.iter());
    }
    if let Some(arr) = streaming.get("formats").and_then(|v| v.as_array()) {
        candidates.extend(arr.iter());
    }

    // Filter direct-URL audio/mp4 (AAC-LC / mp4a) streams without signatureCipher.
    // Symphonia 0.5 has no native Opus/AC-3 decoder and iOS Safari requires MP4/AAC.
    let mut best_itag140: Option<&Value> = None;
    let mut best_other: Option<(&Value, u64)> = None;

    for fmt in candidates {
        let Some(url) = fmt.get("url").and_then(|v| v.as_str()) else {
            continue;
        };
        if url.is_empty() || fmt.get("signatureCipher").is_some() || fmt.get("cipher").is_some() {
            continue;
        }
        let mime = fmt
            .get("mimeType")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_lowercase();
        if !mime.contains("audio/mp4") {
            continue;
        }
        // Exclude Dolby / AC-3 / EC-3 codecs
        if mime.contains("ec-3") || mime.contains("ac-3") || mime.contains("opus") {
            continue;
        }
        let itag = fmt.get("itag").and_then(|v| v.as_i64()).unwrap_or(0);
        let bitrate = fmt
            .get("averageBitrate")
            .or_else(|| fmt.get("bitrate"))
            .and_then(|v| v.as_u64())
            .unwrap_or(0);

        if itag == 140 {
            best_itag140 = Some(fmt);
            break;
        }
        if best_other.map(|(_, b)| bitrate > b).unwrap_or(true) {
            best_other = Some((fmt, bitrate));
        }
    }

    let chosen = best_itag140.or_else(|| best_other.map(|(f, _)| f))?;
    let url = chosen.get("url")?.as_str()?.to_string();
    let content_length = chosen
        .get("contentLength")
        .and_then(|v| v.as_str().and_then(|s| s.parse::<u64>().ok()).or_else(|| v.as_u64()));
    let duration_ms = chosen
        .get("approxDurationMs")
        .and_then(|v| v.as_str().and_then(|s| s.parse::<i64>().ok()).or_else(|| v.as_i64()))
        .or_else(|| {
            payload
                .pointer("/videoDetails/lengthSeconds")
                .and_then(|v| v.as_str().and_then(|s| s.parse::<i64>().ok()))
                .map(|s| s * 1000)
        });

    Some(ResolvedStream {
        url,
        headers: vec![
            ("User-Agent".into(), VISIONOS_USER_AGENT.into()),
            ("Origin".into(), "https://www.youtube.com".into()),
            ("Referer".into(), "https://www.youtube.com/".into()),
        ],
        backup_urls: Vec::new(),
        content_length,
        duration_ms,
        ext: "m4a".into(),
        is_dash_fmp4: true,
        range_chunk_bytes: DEFAULT_RANGE_CHUNK_BYTES,
        prefer_no_proxy: false,
        source_tag: "yt_visionos",
        resolved_source_url: None,
    })
}

/// Fast zero-subprocess YouTube/YTM direct audio resolver using VISIONOS Innertube API.
pub async fn resolve_youtube_visionos(
    video_id: &str,
    proxy: Option<&str>,
    cancel: &CancelToken,
) -> Result<ResolvedStream, String> {
    if is_visionos_in_cooldown() {
        return Err("VISIONOS resolver in temporary cooldown".into());
    }
    let client = build_client_with_timeout(proxy, 12);

    for attempt in 0..2 {
        if cancel.is_cancelled() {
            return Err(format!("{} superseded", crate::ytdlp::CANCELLED_ERR_PREFIX));
        }
        let vd = get_visitor_data(&client, cancel).await;
        let payload = call_visionos_player(&client, video_id, vd.as_deref(), cancel).await?;
        let status = payload
            .pointer("/playabilityStatus/status")
            .and_then(|v| v.as_str())
            .unwrap_or("");

        if status == "OK" {
            if let Some(stream) = pick_best_visionos_audio_format(&payload) {
                record_visionos_success();
                return Ok(stream);
            }
            return Err("VISIONOS returned no direct audio/mp4 stream".into());
        }

        // Refresh visitorData once on LOGIN_REQUIRED / bot check before tripping breaker
        if attempt == 0 && (status == "LOGIN_REQUIRED" || status == "UNPLAYABLE" || status.is_empty()) {
            invalidate_visitor_data();
            continue;
        }
        if status == "LOGIN_REQUIRED" {
            record_visionos_global_failure();
        }
        let reason = payload
            .pointer("/playabilityStatus/reason")
            .and_then(|v| v.as_str())
            .unwrap_or(status);
        return Err(format!("VISIONOS playability {}: {}", status, reason));
    }

    record_visionos_global_failure();
    Err("VISIONOS failed after visitorData refresh".into())
}

async fn resolve_bilibili_with_client(
    client: &Client,
    bvid: &str,
    page: usize,
    prefer_no_proxy: bool,
    cancel: &CancelToken,
) -> Result<ResolvedStream, String> {
    let view_url = format!("https://api.bilibili.com/x/web-interface/view?bvid={}", bvid);
    let view_resp = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(format!("{} superseded", crate::ytdlp::CANCELLED_ERR_PREFIX)),
        r = client
            .get(&view_url)
            .header("User-Agent", BILI_USER_AGENT)
            .header("Referer", "https://www.bilibili.com/")
            .send() => r.map_err(|e| format!("Bilibili view request failed: {}", e))?,
    };
    let view_json: Value = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(format!("{} superseded", crate::ytdlp::CANCELLED_ERR_PREFIX)),
        j = view_resp.json() => j.map_err(|e| format!("Bilibili view JSON failed: {}", e))?,
    };
    if view_json.get("code").and_then(|v| v.as_i64()).unwrap_or(-1) != 0 {
        return Err(format!(
            "Bilibili view error: {}",
            view_json
                .get("message")
                .and_then(|v| v.as_str())
                .unwrap_or("unknown")
        ));
    }

    let pages = view_json
        .pointer("/data/pages")
        .and_then(|v| v.as_array());
    let (cid, duration_secs) = if let Some(arr) = pages {
        let p_obj = arr
            .get(page.saturating_sub(1))
            .or_else(|| arr.first());
        let cid = p_obj
            .and_then(|p| p.get("cid"))
            .and_then(|v| v.as_i64())
            .or_else(|| view_json.pointer("/data/cid").and_then(|v| v.as_i64()))
            .ok_or_else(|| "Bilibili missing cid".to_string())?;
        let dur = p_obj
            .and_then(|p| p.get("duration"))
            .and_then(|v| v.as_i64())
            .or_else(|| view_json.pointer("/data/duration").and_then(|v| v.as_i64()));
        (cid, dur)
    } else {
        let cid = view_json
            .pointer("/data/cid")
            .and_then(|v| v.as_i64())
            .ok_or_else(|| "Bilibili missing cid".to_string())?;
        let dur = view_json
            .pointer("/data/duration")
            .and_then(|v| v.as_i64());
        (cid, dur)
    };

    let play_url = format!(
        "https://api.bilibili.com/x/player/playurl?bvid={}&cid={}&qn=64&fnval=16&fourk=0",
        bvid, cid
    );
    let play_resp = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(format!("{} superseded", crate::ytdlp::CANCELLED_ERR_PREFIX)),
        r = client
            .get(&play_url)
            .header("User-Agent", BILI_USER_AGENT)
            .header("Referer", "https://www.bilibili.com/")
            .send() => r.map_err(|e| format!("Bilibili playurl request failed: {}", e))?,
    };
    let play_json: Value = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(format!("{} superseded", crate::ytdlp::CANCELLED_ERR_PREFIX)),
        j = play_resp.json() => j.map_err(|e| format!("Bilibili playurl JSON failed: {}", e))?,
    };
    if play_json.get("code").and_then(|v| v.as_i64()).unwrap_or(-1) != 0 {
        return Err(format!(
            "Bilibili playurl error: {}",
            play_json
                .get("message")
                .and_then(|v| v.as_str())
                .unwrap_or("unknown")
        ));
    }

    let audios = play_json
        .pointer("/data/dash/audio")
        .and_then(|v| v.as_array())
        .ok_or_else(|| "Bilibili response missing dash.audio".to_string())?;

    // Prefer highest-bandwidth mp4a stream (exclude 30250 Dolby / 30251 Hi-Res FLAC)
    let best = audios
        .iter()
        .filter(|a| {
            let id = a.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
            if id == 30250 || id == 30251 {
                return false;
            }
            let codecs = a
                .get("codecs")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_lowercase();
            let has_url = a
                .get("baseUrl")
                .or_else(|| a.get("base_url"))
                .and_then(|v| v.as_str())
                .map(|s| !s.is_empty())
                .unwrap_or(false);
            has_url && (codecs.is_empty() || codecs.starts_with("mp4a"))
        })
        .max_by_key(|a| a.get("bandwidth").and_then(|v| v.as_u64()).unwrap_or(0))
        .ok_or_else(|| "Bilibili has no compatible mp4a audio stream".to_string())?;

    let main_url = best
        .get("baseUrl")
        .or_else(|| best.get("base_url"))
        .and_then(|v| v.as_str())
        .ok_or_else(|| "Bilibili missing baseUrl".to_string())?
        .to_string();

    let backup_urls: Vec<String> = best
        .get("backupUrl")
        .or_else(|| best.get("backup_url"))
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().filter(|s| s.starts_with("http")).map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();

    let duration_ms = play_json
        .pointer("/data/timelength")
        .and_then(|v| v.as_i64())
        .filter(|&d| d > 0)
        .or_else(|| duration_secs.map(|s| s * 1000));

    Ok(ResolvedStream {
        url: main_url,
        headers: vec![
            ("User-Agent".into(), BILI_USER_AGENT.into()),
            ("Referer".into(), "https://www.bilibili.com/".into()),
            ("Origin".into(), "https://www.bilibili.com".into()),
        ],
        backup_urls,
        content_length: None,
        duration_ms,
        ext: "m4a".into(),
        is_dash_fmp4: true,
        range_chunk_bytes: DEFAULT_RANGE_CHUNK_BYTES,
        prefer_no_proxy,
        source_tag: "bili_api",
        resolved_source_url: None,
    })
}

/// Fast zero-subprocess Bilibili direct DASH audio resolver (direct first, proxy fallback).
pub async fn resolve_bilibili_api(
    url: &str,
    proxy: Option<&str>,
    cancel: &CancelToken,
) -> Result<ResolvedStream, String> {
    let (bvid, page) = extract_bilibili_bvid(url)
        .ok_or_else(|| "Not a valid Bilibili BV URL".to_string())?;

    let direct_client = build_direct_client(10);
    match resolve_bilibili_with_client(&direct_client, &bvid, page, true, cancel).await {
        Ok(stream) => Ok(stream),
        Err(err) if !crate::ytdlp::is_cancelled_err(&err) => {
            if let Some(p) = proxy {
                let proxy_client = build_client_with_timeout(Some(p), 10);
                resolve_bilibili_with_client(&proxy_client, &bvid, page, false, cancel).await
            } else {
                Err(err)
            }
        }
        Err(err) => Err(err),
    }
}

/// Fast-path for legacy `ncm` / `itunes` tracks without `source_url`:
/// query YTM Innertube for the matching `videoId`, then resolve directly via VISIONOS.
pub async fn resolve_legacy_track_via_ytm(
    query: &str,
    proxy: Option<&str>,
    cancel: &CancelToken,
) -> Result<ResolvedStream, String> {
    if cancel.is_cancelled() {
        return Err(format!("{} superseded", crate::ytdlp::CANCELLED_ERR_PREFIX));
    }
    let client = build_client_with_timeout(proxy, 10);
    let vid = tokio::select! {
        biased;
        _ = cancel.cancelled() => return Err(format!("{} superseded", crate::ytdlp::CANCELLED_ERR_PREFIX)),
        res = search_ytm_first_video_id(&client, query) => res,
    }
    .ok_or_else(|| "YTM Innertube returned no matching videoId".to_string())?;

    let mut stream = resolve_youtube_visionos(&vid, proxy, cancel).await?;
    stream.resolved_source_url = Some(format!("https://music.youtube.com/watch?v={}", vid));
    Ok(stream)
}

/// Fallback L1: `yt-dlp -j --skip-download` to obtain a direct HTTP/HTTPS audio stream URL
/// without blocking on full download when the format is natively streamable by Symphonia.
pub async fn resolve_via_ytdlp_url(
    target: &str,
    proxy: Option<&str>,
    ytdlp_exe: &str,
    cancel: &CancelToken,
) -> Result<ResolvedStream, String> {
    if cancel.is_cancelled() {
        return Err(format!("{} superseded", crate::ytdlp::CANCELLED_ERR_PREFIX));
    }

    let mut args = vec![
        "-j".to_string(),
        "--skip-download".to_string(),
        "--no-playlist".to_string(),
        "--playlist-items".to_string(),
        "1".to_string(),
        "--no-warnings".to_string(),
        "-f".to_string(),
        "bestaudio[ext=m4a]/bestaudio[ext=mp3]/bestaudio[ext=flac]/bestaudio[ext=ogg]/bestaudio/best".to_string(),
        "--socket-timeout".to_string(),
        "15".to_string(),
    ];
    if let Some(p) = proxy {
        args.push("--proxy".to_string());
        args.push(p.to_string());
    }
    args.push("--".to_string());
    args.push(target.to_string());

    #[allow(unused_mut)]
    let mut cmd = tokio::process::Command::new(ytdlp_exe);
    #[cfg(windows)]
    {
        cmd.creation_flags(0x08000000);
    }
    cmd.args(&args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let child = cmd
        .spawn()
        .map_err(|e| format!("Failed to spawn yt-dlp -j: {}", e))?;

    let output = tokio::select! {
        biased;
        _ = cancel.cancelled() => {
            return Err(format!("{} superseded", crate::ytdlp::CANCELLED_ERR_PREFIX));
        }
        res = child.wait_with_output() => {
            res.map_err(|e| format!("Failed waiting yt-dlp -j: {}", e))?
        }
    };

    if !output.status.success() {
        return Err("yt-dlp -j failed".into());
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let info_line = stdout
        .lines()
        .find(|l| l.starts_with('{'))
        .ok_or_else(|| "yt-dlp -j produced no JSON".to_string())?;
    let info: Value = serde_json::from_str(info_line)
        .map_err(|e| format!("yt-dlp -j invalid JSON: {}", e))?;

    let protocol = info
        .get("protocol")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_lowercase();
    if protocol != "https" && protocol != "http" {
        return Err(format!("Unsupported stream protocol for direct streaming: {}", protocol));
    }

    let ext = info
        .get("ext")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .to_lowercase();
    if !matches!(ext.as_str(), "m4a" | "mp4" | "mp3" | "flac" | "ogg" | "wav") {
        return Err(format!("Non-streamable container ext: {}", ext));
    }

    let url = info
        .get("url")
        .and_then(|v| v.as_str())
        .filter(|s| s.starts_with("http"))
        .ok_or_else(|| "yt-dlp -j missing direct url".to_string())?
        .to_string();

    let mut headers = Vec::new();
    if let Some(map) = info.get("http_headers").and_then(|v| v.as_object()) {
        for (k, v) in map {
            if let Some(val) = v.as_str() {
                headers.push((k.clone(), val.to_string()));
            }
        }
    }

    let content_length = info
        .get("filesize")
        .or_else(|| info.get("filesize_approx"))
        .and_then(|v| v.as_u64());
    let duration_ms = info
        .get("duration")
        .and_then(|v| v.as_f64())
        .map(|s| (s * 1000.0) as i64);

    let is_dash_fmp4 = ext == "m4a" || ext == "mp4";

    Ok(ResolvedStream {
        url,
        headers,
        backup_urls: Vec::new(),
        content_length,
        duration_ms,
        ext,
        is_dash_fmp4,
        range_chunk_bytes: DEFAULT_RANGE_CHUNK_BYTES,
        prefer_no_proxy: false,
        source_tag: "ytdlp_url",
        resolved_source_url: None,
    })
}

/// Inspect the initial bytes (up to 64 KiB) to determine whether progressive non-seekable
/// playback can start immediately without hitting `missing moov atom`.
///
/// - For `m4a`/`mp4`: scans top-level MP4 boxes and returns `true` iff a `moov` box header
///   appears within the buffered prefix (true for both faststart M4A and DASH fMP4).
///   Returns `false` for `moov`-at-end files so the caller waits for full download.
/// - For `mp3`/`flac`/`ogg`/`wav`: always returns `true`.
pub fn has_streamable_header(head: &[u8], ext: &str) -> bool {
    let lower = ext.to_ascii_lowercase();
    if matches!(lower.as_str(), "mp3" | "flac" | "ogg" | "wav") {
        return head.len() >= 16;
    }
    if lower != "m4a" && lower != "mp4" {
        return false;
    }

    let mut offset = 0usize;
    while offset + 8 <= head.len() {
        let size32 = u32::from_be_bytes([
            head[offset],
            head[offset + 1],
            head[offset + 2],
            head[offset + 3],
        ]) as u64;
        let box_type = &head[offset + 4..offset + 8];
        if box_type == b"moov" {
            // Ensure we have enough bytes to cover the moov atom itself when small,
            // or at least 8KB past its start so Symphonia doesn't hit premature EOF.
            let moov_end = if size32 >= 8 {
                offset.saturating_add(size32 as usize)
            } else {
                offset + 8
            };
            return head.len() >= moov_end.min(64 * 1024);
        }
        if box_type == b"mdat" {
            // Encountered media data before moov -> moov-at-end, not progressively streamable
            return false;
        }

        let box_len = if size32 == 1 {
            if offset + 16 > head.len() {
                return false;
            }
            u64::from_be_bytes([
                head[offset + 8],
                head[offset + 9],
                head[offset + 10],
                head[offset + 11],
                head[offset + 12],
                head[offset + 13],
                head[offset + 14],
                head[offset + 15],
            ])
        } else if size32 == 0 {
            return false;
        } else {
            size32
        };

        if box_len < 8 {
            return false;
        }
        match offset.checked_add(box_len as usize) {
            Some(next) if next > offset => offset = next,
            _ => return false,
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_youtube_and_bilibili_ids() {
        assert_eq!(
            extract_youtube_video_id("https://music.youtube.com/watch?v=h-ABOSYsOSY&feature=share"),
            Some("h-ABOSYsOSY".into())
        );
        assert_eq!(
            extract_youtube_video_id("https://youtu.be/R4Td1hb6_Ho?si=abc"),
            Some("R4Td1hb6_Ho".into())
        );
        assert_eq!(
            extract_youtube_video_id("yt:dBUTJAx2s0c"),
            Some("dBUTJAx2s0c".into())
        );
        assert_eq!(extract_youtube_video_id("https://example.com/foo"), None);

        assert_eq!(
            extract_bilibili_bvid("https://www.bilibili.com/video/BV177E66ZEks?p=2"),
            Some(("BV177E66ZEks".into(), 2))
        );
        assert_eq!(
            extract_bilibili_bvid("https://www.bilibili.com/video/BV1satqzPEnB/"),
            Some(("BV1satqzPEnB".into(), 1))
        );
    }

    #[test]
    fn test_has_streamable_header_mp4_boxes() {
        // ftyp(24B) + moov(32B) -> streamable
        let mut dash = Vec::new();
        dash.extend_from_slice(&24u32.to_be_bytes());
        dash.extend_from_slice(b"ftyp");
        dash.resize(24, 0);
        dash.extend_from_slice(&32u32.to_be_bytes());
        dash.extend_from_slice(b"moov");
        dash.resize(24 + 32, 0);
        assert!(has_streamable_header(&dash, "m4a"));

        // ftyp(24B) + mdat(large) -> moov-at-end -> NOT streamable
        let mut moov_end = Vec::new();
        moov_end.extend_from_slice(&24u32.to_be_bytes());
        moov_end.extend_from_slice(b"ftyp");
        moov_end.resize(24, 0);
        moov_end.extend_from_slice(&3_000_000u32.to_be_bytes());
        moov_end.extend_from_slice(b"mdat");
        moov_end.resize(128, 0);
        assert!(!has_streamable_header(&moov_end, "m4a"));

        // mp3 -> streamable
        assert!(has_streamable_header(&[0u8; 64], "mp3"));
    }
}
