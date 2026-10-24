use crate::scanner::fnv1a64;
use crate::ytdlp::resolve_proxy;
use reqwest::Client;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};
use tauri::http::{header, Request, Response, StatusCode, Uri};
use tauri::UriSchemeResponder;
use tokio::sync::{watch, Mutex, Semaphore};

pub const BLANK_COVER_SVG: &[u8] = include_bytes!("../../public/img/cover-blank.svg");
pub const APP_ICON_PNG: &[u8] = include_bytes!("../icons/icon.png");

const USER_AGENT: &str =
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36";
const PROXY_CACHE_TTL: Duration = Duration::from_secs(30);
const MAX_COVER_BYTES: usize = 12 * 1024 * 1024;

pub fn blank_cover_response() -> Response<Vec<u8>> {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "image/svg+xml")
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .body(BLANK_COVER_SVG.to_vec())
        .unwrap_or_else(|_| Response::new(BLANK_COVER_SVG.to_vec()))
}

pub fn image_ok_response(bytes: Vec<u8>, mime: &str, cache_control: &str) -> Response<Vec<u8>> {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime)
        .header(header::CACHE_CONTROL, cache_control)
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .body(bytes)
        .unwrap_or_else(|_| blank_cover_response())
}

pub fn sniff_image_mime(bytes: &[u8], fallback_name: &str) -> Option<&'static str> {
    if bytes.len() < 16 {
        return None;
    }
    if bytes.starts_with(b"\xff\xd8\xff") {
        return Some("image/jpeg");
    }
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some("image/png");
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some("image/webp");
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some("image/gif");
    }

    let head_len = bytes.len().min(512);
    if let Ok(head_str) = std::str::from_utf8(&bytes[..head_len]) {
        let trimmed = head_str.trim_start();
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with("<!doctype html") || lower.starts_with("<html") {
            return None;
        }
        if lower.starts_with("<svg") || (lower.starts_with("<?xml") && lower.contains("<svg")) {
            return Some("image/svg+xml");
        }
    }

    let lower_name = fallback_name.to_ascii_lowercase();
    if lower_name.ends_with(".png") {
        Some("image/png")
    } else if lower_name.ends_with(".webp") {
        Some("image/webp")
    } else if lower_name.ends_with(".gif") {
        Some("image/gif")
    } else if lower_name.ends_with(".svg") {
        Some("image/svg+xml")
    } else if lower_name.ends_with(".jpg") || lower_name.ends_with(".jpeg") {
        Some("image/jpeg")
    } else {
        None
    }
}

pub fn is_safe_remote_cover_url(url: &str) -> bool {
    let rest = if let Some(r) = url.strip_prefix("https://") {
        r
    } else if let Some(r) = url.strip_prefix("http://") {
        r
    } else {
        return false;
    };

    if url.contains("126.net") {
        return false;
    }

    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() {
        return false;
    }

    // Strip userinfo if present
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    let host = if host_port.starts_with('[') {
        host_port
            .split(']')
            .next()
            .unwrap_or("")
            .trim_start_matches('[')
            .to_ascii_lowercase()
    } else {
        host_port
            .split(':')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase()
    };

    if host.is_empty()
        || host == "localhost"
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || host == "0.0.0.0"
        || host == "::1"
        || host.starts_with("127.")
        || host.starts_with("10.")
        || host.starts_with("192.168.")
        || host.starts_with("169.254.")
    {
        return false;
    }

    if let Some(second_octet) = host
        .strip_prefix("172.")
        .and_then(|s| s.split('.').next())
        .and_then(|o| o.parse::<u8>().ok())
    {
        if (16..=31).contains(&second_octet) {
            return false;
        }
    }

    true
}

pub fn extract_remote_url(uri: &Uri) -> Option<String> {
    let path = uri.path().trim_matches('/');
    if path != "remote" {
        return None;
    }
    let query = uri.query()?;
    for pair in query.split('&') {
        if let Some(val) = pair.strip_prefix("url=") {
            if let Ok(decoded) = urlencoding::decode(val) {
                let trimmed = decoded.trim();
                if !trimmed.is_empty() {
                    return Some(trimmed.to_string());
                }
            }
        }
    }
    None
}

pub fn resize_remote_cover_url(url: &str, size: u32) -> String {
    if url.contains("googleusercontent.com") {
        if let Some(eq_idx) = url.rfind("=w") {
            let suffix = &url[eq_idx..];
            if let Some(h_idx) = suffix.find("-h") {
                let after_h = &suffix[h_idx + 2..];
                let digits_len = after_h.chars().take_while(|c| c.is_ascii_digit()).count();
                if digits_len > 0 {
                    let tail = &after_h[digits_len..];
                    return format!("{}=w{}-h{}{}", &url[..eq_idx], size, size, tail);
                }
            }
        }
    } else if url.contains("mzstatic.com") {
        if let Some(bb_idx) = url.rfind("bb.") {
            let prefix = &url[..bb_idx];
            if let Some(slash_idx) = prefix.rfind('/') {
                let dim_part = &prefix[slash_idx + 1..];
                if dim_part.contains('x')
                    && dim_part
                        .chars()
                        .all(|c| c.is_ascii_digit() || c == 'x')
                {
                    return format!("{}/{}x{}bb.{}", &url[..slash_idx], size, size, &url[bb_idx + 3..]);
                }
            }
        }
    }
    url.to_string()
}

fn referer_for_cover(url: &str) -> Option<&'static str> {
    if url.contains("hdslb.com") || url.contains("bilibili.com") {
        Some("https://www.bilibili.com/")
    } else if url.contains("googleusercontent.com")
        || url.contains("ytimg.com")
        || url.contains("ggpht.com")
    {
        Some("https://music.youtube.com/")
    } else {
        None
    }
}

type InFlightMap = StdMutex<HashMap<String, watch::Receiver<bool>>>;

struct InFlightGuard<'a> {
    map: &'a InFlightMap,
    key: String,
    tx: watch::Sender<bool>,
}

impl Drop for InFlightGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.map.lock() {
            guard.remove(&self.key);
        }
        let _ = self.tx.send(true);
    }
}

pub struct CoverFetcher {
    pub covers_dir: PathBuf,
    semaphore: Semaphore,
    client_slot: Mutex<Option<(Option<String>, Instant, Client)>>,
    in_flight: InFlightMap,
}

impl Default for CoverFetcher {
    fn default() -> Self {
        Self::new()
    }
}

impl CoverFetcher {
    pub fn new() -> Self {
        let covers_dir = crate::db::Database::resolve_base_dir().join("covers");
        Self::with_dir(covers_dir)
    }

    pub fn with_dir(covers_dir: PathBuf) -> Self {
        Self {
            covers_dir,
            semaphore: Semaphore::new(8),
            client_slot: Mutex::new(None),
            in_flight: StdMutex::new(HashMap::new()),
        }
    }

    pub async fn invalidate_proxy_cache(&self) {
        let mut guard = self.client_slot.lock().await;
        *guard = None;
    }

    async fn get_client(&self) -> Client {
        let mut guard = self.client_slot.lock().await;
        let now = Instant::now();
        if let Some((_, ts, ref client)) = *guard {
            if now.duration_since(ts) < PROXY_CACHE_TTL {
                return client.clone();
            }
        }

        let proxy = resolve_proxy(None).await;
        if let Some((ref prev_proxy, _, ref prev_client)) = *guard {
            if *prev_proxy == proxy {
                let cloned = prev_client.clone();
                *guard = Some((proxy, Instant::now(), cloned.clone()));
                return cloned;
            }
        }

        let mut builder = Client::builder()
            .user_agent(USER_AGENT)
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(10));
        if let Some(ref p) = proxy {
            if let Ok(px) = reqwest::Proxy::all(p) {
                builder = builder.proxy(px);
            }
        }
        let client = builder.build().unwrap_or_else(|_| Client::new());
        *guard = Some((proxy, Instant::now(), client.clone()));
        client
    }

    pub fn default_icon_file_url(&self) -> String {
        let hicolor = dirs::data_local_dir()
            .unwrap_or_else(|| PathBuf::from("/tmp"))
            .join("icons/hicolor/256x256/apps/oto.png");
        if hicolor.is_file() {
            return format!("file://{}", hicolor.to_string_lossy());
        }
        let fallback = self.covers_dir.join("oto_app_icon.png");
        if !fallback.is_file() {
            if let Some(parent) = fallback.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let _ = std::fs::write(&fallback, APP_ICON_PNG);
        }
        if fallback.is_file() {
            format!("file://{}", fallback.to_string_lossy())
        } else {
            String::new()
        }
    }

    pub fn find_cached_cover_path(&self, raw_url: &str) -> Option<PathBuf> {
        let trimmed = raw_url.trim();
        if trimmed.is_empty() || trimmed.ends_with("cover-blank.svg") {
            return None;
        }

        // Unwrap custom protocol / web cover wrapper if present
        let remote_candidate = if let Some(rest) = trimmed
            .strip_prefix("otocover://localhost/remote?url=")
            .or_else(|| trimmed.strip_prefix("http://otocover.localhost/remote?url="))
            .or_else(|| trimmed.strip_prefix("/__oto/cover/remote?url="))
        {
            let encoded = rest.split('&').next().unwrap_or(rest);
            urlencoding::decode(encoded)
                .ok()
                .map(|s| s.trim().to_string())
        } else if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
            Some(trimmed.to_string())
        } else if trimmed.starts_with("//") {
            Some(format!("https:{}", trimmed))
        } else {
            None
        };

        if let Some(remote) = remote_candidate {
            let mut candidates = vec![remote.clone()];
            for size in [512u32, 224u32] {
                let resized = resize_remote_cover_url(&remote, size);
                if !candidates.contains(&resized) {
                    candidates.push(resized);
                }
            }
            for cand in candidates {
                let hash = fnv1a64(cand.as_bytes());
                let cache_path = self.covers_dir.join(format!("rc_{:016x}.img", hash));
                if let Ok(meta) = std::fs::metadata(&cache_path) {
                    if meta.is_file() && meta.len() >= 32 {
                        return Some(cache_path);
                    }
                }
            }
            return None;
        }

        // Local extracted cover (`otocover://localhost/<hash>.<ext>` or `/__oto/cover/<hash>.<ext>`)
        let local_name = trimmed
            .strip_prefix("otocover://localhost/")
            .or_else(|| trimmed.strip_prefix("http://otocover.localhost/"))
            .or_else(|| trimmed.strip_prefix("/__oto/cover/"))
            .unwrap_or(trimmed);
        let safe_name: String = local_name
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-' || *c == '_')
            .collect();
        if safe_name.is_empty() || safe_name.starts_with('.') {
            return None;
        }
        let file_path = self.covers_dir.join(&safe_name);
        if let Ok(meta) = std::fs::metadata(&file_path) {
            if meta.is_file() && meta.len() >= 16 {
                return Some(file_path);
            }
        }
        None
    }

    pub async fn ensure_local_cover_file_url(self: &Arc<Self>, raw_url: &str) -> String {
        if let Some(path) = self.find_cached_cover_path(raw_url) {
            return format!("file://{}", path.to_string_lossy());
        }

        let trimmed = raw_url.trim();
        let remote_url = if let Some(rest) = trimmed
            .strip_prefix("otocover://localhost/remote?url=")
            .or_else(|| trimmed.strip_prefix("http://otocover.localhost/remote?url="))
            .or_else(|| trimmed.strip_prefix("/__oto/cover/remote?url="))
        {
            let encoded = rest.split('&').next().unwrap_or(rest);
            urlencoding::decode(encoded)
                .ok()
                .map(|s| s.trim().to_string())
                .unwrap_or_default()
        } else if trimmed.starts_with("//") {
            format!("https:{}", trimmed)
        } else if trimmed.starts_with("http://") {
            format!("https://{}", &trimmed[7..])
        } else {
            trimmed.to_string()
        };

        if is_safe_remote_cover_url(&remote_url) {
            let resized = resize_remote_cover_url(&remote_url, 512);
            let hash = fnv1a64(resized.as_bytes());
            let cache_key = format!("rc_{:016x}.img", hash);
            let cache_path = self.covers_dir.join(&cache_key);
            let _ = self
                .fetch_remote_and_cache(&resized, &cache_key, &cache_path)
                .await;
            if let Ok(meta) = tokio::fs::metadata(&cache_path).await {
                if meta.is_file() && meta.len() >= 32 {
                    return format!("file://{}", cache_path.to_string_lossy());
                }
            }
        }

        self.default_icon_file_url()
    }

    pub async fn resolve_http_request(self: &Arc<Self>, uri: &Uri) -> Response<Vec<u8>> {
        if let Some(remote_url) = extract_remote_url(uri) {
            if !is_safe_remote_cover_url(&remote_url) {
                return blank_cover_response();
            }

            let hash = fnv1a64(remote_url.as_bytes());
            let cache_key = format!("rc_{:016x}.img", hash);
            let cache_path = self.covers_dir.join(&cache_key);

            if let Some(resp) = read_cached_cover(&cache_path, "public, max-age=604800").await {
                return resp;
            }
            return self
                .fetch_remote_and_cache(&remote_url, &cache_key, &cache_path)
                .await;
        }

        // Local extracted cover (`otocover://localhost/<hash>.<ext>` or `/__oto/cover/<hash>.<ext>`)
        let raw_path = uri.path().trim_start_matches('/');
        let safe_name: String = raw_path
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-' || *c == '_')
            .collect();

        if safe_name.is_empty() || safe_name.starts_with('.') {
            return blank_cover_response();
        }

        let file_path = self.covers_dir.join(&safe_name);
        read_local_cover(&file_path, &safe_name, "public, max-age=31536000, immutable")
            .await
            .unwrap_or_else(blank_cover_response)
    }

    pub fn handle_protocol_request(
        self: &Arc<Self>,
        req: Request<Vec<u8>>,
        responder: UriSchemeResponder,
    ) {
        let uri = req.uri().clone();
        let fetcher = Arc::clone(self);
        tauri::async_runtime::spawn(async move {
            let resp = fetcher.resolve_http_request(&uri).await;
            responder.respond(resp);
        });
    }

    async fn fetch_remote_and_cache(
        &self,
        remote_url: &str,
        cache_key: &str,
        cache_path: &Path,
    ) -> Response<Vec<u8>> {
        // Deduplicate concurrent identical cover downloads using a state-carrying `watch` channel
        // + RAII drop guard so neither lost wakeups nor panic/abort deadlocks can occur.
        enum FlightRole {
            Leader(watch::Sender<bool>),
            Follower(watch::Receiver<bool>),
        }

        let role = {
            let mut map = self
                .in_flight
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(existing_rx) = map.get(cache_key) {
                FlightRole::Follower(existing_rx.clone())
            } else {
                let (tx, rx) = watch::channel(false);
                map.insert(cache_key.to_string(), rx);
                FlightRole::Leader(tx)
            }
        };

        match role {
            FlightRole::Follower(mut rx) => {
                let _ = rx.wait_for(|&done| done).await;
                if let Some(resp) = read_cached_cover(cache_path, "public, max-age=604800").await {
                    return resp;
                }
                blank_cover_response()
            }
            FlightRole::Leader(tx) => {
                let _flight_guard = InFlightGuard {
                    map: &self.in_flight,
                    key: cache_key.to_string(),
                    tx,
                };
                let result = self.download_cover_inner(remote_url, cache_path).await;
                drop(_flight_guard);
                result.unwrap_or_else(blank_cover_response)
            }
        }
    }

    async fn download_cover_inner(
        &self,
        remote_url: &str,
        cache_path: &Path,
    ) -> Option<Response<Vec<u8>>> {
        let _permit = self.semaphore.acquire().await.ok()?;
        let client = self.get_client().await;

        let mut req = client.get(remote_url);
        if let Some(referer) = referer_for_cover(remote_url) {
            req = req.header(reqwest::header::REFERER, referer);
        }

        let resp = req.send().await.ok()?;
        if !resp.status().is_success() {
            return None;
        }

        if let Some(len) = resp.content_length() {
            if len as usize > MAX_COVER_BYTES {
                return None;
            }
        }

        let header_ct = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();

        let bytes = resp.bytes().await.ok()?;
        if bytes.len() < 32 || bytes.len() > MAX_COVER_BYTES {
            return None;
        }

        let mime = if let Some(m) = sniff_image_mime(&bytes, "") {
            m
        } else if header_ct.starts_with("image/jpeg") || header_ct.starts_with("image/jpg") {
            "image/jpeg"
        } else if header_ct.starts_with("image/png") {
            "image/png"
        } else if header_ct.starts_with("image/webp") {
            "image/webp"
        } else if header_ct.starts_with("image/gif") {
            "image/gif"
        } else {
            return None;
        };

        let data = bytes.to_vec();
        if let Some(parent) = cache_path.parent() {
            let _ = tokio::fs::create_dir_all(parent).await;
        }
        let tmp_path = cache_path.with_extension("tmp");
        if tokio::fs::write(&tmp_path, &data).await.is_ok() {
            let _ = tokio::fs::rename(&tmp_path, cache_path).await;
        }

        Some(image_ok_response(data, mime, "public, max-age=604800"))
    }
}

async fn read_cached_cover(path: &Path, cache_control: &str) -> Option<Response<Vec<u8>>> {
    let bytes = tokio::fs::read(path).await.ok()?;
    let mime = sniff_image_mime(&bytes, "")?;
    Some(image_ok_response(bytes, mime, cache_control))
}

async fn read_local_cover(
    path: &Path,
    fallback_name: &str,
    cache_control: &str,
) -> Option<Response<Vec<u8>>> {
    let bytes = tokio::fs::read(path).await.ok()?;
    if bytes.is_empty() {
        return None;
    }
    let mime = sniff_image_mime(&bytes, fallback_name).unwrap_or("image/jpeg");
    Some(image_ok_response(bytes, mime, cache_control))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_remote_url() {
        let uri: Uri =
            "otocover://localhost/remote?url=https%3A%2F%2Fyt3.googleusercontent.com%2Fabc%3Dw512-h512-l90-rj"
                .parse()
                .unwrap();
        assert_eq!(
            extract_remote_url(&uri).as_deref(),
            Some("https://yt3.googleusercontent.com/abc=w512-h512-l90-rj")
        );

        let win_uri: Uri =
            "http://otocover.localhost/remote?url=https%3A%2F%2Fi.ytimg.com%2Fvi%2F123%2Fhqdefault.jpg"
                .parse()
                .unwrap();
        assert_eq!(
            extract_remote_url(&win_uri).as_deref(),
            Some("https://i.ytimg.com/vi/123/hqdefault.jpg")
        );

        let local_uri: Uri = "otocover://localhost/0123456789abcdef.jpg".parse().unwrap();
        assert_eq!(extract_remote_url(&local_uri), None);
    }

    #[test]
    fn test_is_safe_remote_cover_url() {
        assert!(is_safe_remote_cover_url(
            "https://yt3.googleusercontent.com/abc=w512-h512"
        ));
        assert!(is_safe_remote_cover_url(
            "https://is1-ssl.mzstatic.com/image/thumb/Music/v4/512x512bb.jpg"
        ));
        assert!(is_safe_remote_cover_url(
            "https://i0.hdslb.com/bfs/archive/test.jpg"
        ));

        assert!(!is_safe_remote_cover_url(
            "https://p1.music.126.net/dead/cover.jpg"
        ));
        assert!(!is_safe_remote_cover_url("http://localhost:8080/test.jpg"));
        assert!(!is_safe_remote_cover_url("http://127.0.0.1:7890/test.jpg"));
        assert!(!is_safe_remote_cover_url("http://192.168.1.1/admin.png"));
        assert!(!is_safe_remote_cover_url("http://172.20.0.1/secret.png"));
        assert!(!is_safe_remote_cover_url("file:///etc/passwd"));
    }

    #[test]
    fn test_sniff_image_mime() {
        let mut jpeg = vec![0xff, 0xd8, 0xff, 0xe0];
        jpeg.resize(32, 0);
        assert_eq!(sniff_image_mime(&jpeg, ""), Some("image/jpeg"));

        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.resize(32, 0);
        assert_eq!(sniff_image_mime(&png, ""), Some("image/png"));

        assert_eq!(sniff_image_mime(BLANK_COVER_SVG, ""), Some("image/svg+xml"));

        let html = b"<!DOCTYPE html><html><body>502 Bad Gateway</body></html>";
        assert_eq!(sniff_image_mime(html, "test.jpg"), None);
    }

    #[tokio::test]
    async fn test_inflight_dedup_and_deferred_dir_creation() {
        let tmp_dir = std::env::temp_dir().join(format!(
            "oto_cover_test_{}",
            std::process::id()
        ));
        let _ = tokio::fs::remove_dir_all(&tmp_dir).await;

        let fetcher = Arc::new(CoverFetcher::with_dir(tmp_dir.clone()));
        // `with_dir` must not eagerly create the directory before `Database::init()`
        assert!(!tmp_dir.exists());

        // Spawn 6 concurrent requests against an unreachable/invalid port (fast failure fallback)
        // to verify zero deadlocks, zero lost wakeups, and automatic RAII `in_flight` map cleanup.
        let mut handles = Vec::new();
        for _ in 0..6 {
            let f = Arc::clone(&fetcher);
            let cache_path = tmp_dir.join("rc_test.img");
            handles.push(tokio::spawn(async move {
                f.fetch_remote_and_cache(
                    "https://invalid.example.invalid/nonexistent.jpg",
                    "rc_test.img",
                    &cache_path,
                )
                .await
            }));
        }

        for h in handles {
            let resp = h.await.unwrap();
            assert_eq!(resp.status(), StatusCode::OK);
            assert_eq!(
                resp.headers().get(header::CONTENT_TYPE).unwrap(),
                "image/svg+xml"
            );
        }

        assert!(fetcher.in_flight.lock().unwrap().is_empty());
        let _ = tokio::fs::remove_dir_all(&tmp_dir).await;
    }
}
