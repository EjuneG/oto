use crate::scanner::fnv1a64;
use crate::ytdlp::resolve_proxy;
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType as PngFilterType, PngEncoder};
use image::imageops::FilterType;
use image::{GenericImageView, ImageEncoder};
use reqwest::Client;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};
use tauri::http::{header, Request, Response, StatusCode, Uri};
use tauri::UriSchemeResponder;
use tokio::sync::{watch, Mutex, Semaphore};

pub const BLANK_COVER_SVG: &[u8] = include_bytes!("../../public/img/cover-blank.svg");
pub const APP_ICON_PNG: &[u8] = include_bytes!("../icons/icon.png");

/// Discrete thumbnail width buckets (`?w=` / `?size=` snaps to smallest bucket >= requested).
/// Omitted or >512 serves original full-resolution artwork.
pub const THUMB_BUCKETS: [u32; 4] = [96, 160, 256, 512];

/// Default in-memory LRU budget for decoded/encoded cover payloads (24 MiB).
pub const DEFAULT_MEM_CACHE_BYTES: usize = 24 * 1024 * 1024;

const USER_AGENT: &str =
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36";
const PROXY_CACHE_TTL: Duration = Duration::from_secs(30);
const MAX_COVER_BYTES: usize = 12 * 1024 * 1024;
const THUMB_JPEG_QUALITY: u8 = 85;
const LRU_ENTRY_OVERHEAD_BYTES: usize = 64;

static TMP_FILE_NONCE: AtomicU64 = AtomicU64::new(1);

#[derive(Clone)]
pub struct CachedImage {
    pub bytes: Vec<u8>,
    pub mime: &'static str,
}

struct LruNode {
    key: String,
    val: Arc<CachedImage>,
    cost: usize,
    prev: Option<usize>,
    next: Option<usize>,
}

/// O(1) byte-budgeted in-memory LRU cache backed by an intrusive doubly-linked arena.
struct CoverLruCache {
    nodes: Vec<Option<LruNode>>,
    free_list: Vec<usize>,
    map: HashMap<String, usize>,
    head: Option<usize>,
    tail: Option<usize>,
    used_bytes: usize,
    max_bytes: usize,
}

impl CoverLruCache {
    fn new(max_bytes: usize) -> Self {
        Self {
            nodes: Vec::new(),
            free_list: Vec::new(),
            map: HashMap::new(),
            head: None,
            tail: None,
            used_bytes: 0,
            max_bytes,
        }
    }

    fn stats(&self) -> (usize, usize, usize) {
        (self.map.len(), self.used_bytes, self.max_bytes)
    }

    fn detach(&mut self, idx: usize) {
        let (prev, next) = {
            let node = self.nodes[idx].as_mut().expect("valid LRU node");
            let p = node.prev.take();
            let n = node.next.take();
            (p, n)
        };
        match prev {
            Some(p) => {
                if let Some(p_node) = self.nodes[p].as_mut() {
                    p_node.next = next;
                }
            }
            None => self.head = next,
        }
        match next {
            Some(n) => {
                if let Some(n_node) = self.nodes[n].as_mut() {
                    n_node.prev = prev;
                }
            }
            None => self.tail = prev,
        }
    }

    fn attach_front(&mut self, idx: usize) {
        let old_head = self.head;
        {
            let node = self.nodes[idx].as_mut().expect("valid LRU node");
            node.prev = None;
            node.next = old_head;
        }
        match old_head {
            Some(h) => {
                if let Some(h_node) = self.nodes[h].as_mut() {
                    h_node.prev = Some(idx);
                }
            }
            None => self.tail = Some(idx),
        }
        self.head = Some(idx);
    }

    fn evict_tail(&mut self) -> bool {
        let Some(idx) = self.tail else {
            return false;
        };
        self.detach(idx);
        if let Some(node) = self.nodes[idx].take() {
            self.map.remove(&node.key);
            self.used_bytes = self.used_bytes.saturating_sub(node.cost);
            self.free_list.push(idx);
        }
        true
    }

    fn get(&mut self, key: &str) -> Option<Arc<CachedImage>> {
        let &idx = self.map.get(key)?;
        if self.head != Some(idx) {
            self.detach(idx);
            self.attach_front(idx);
        }
        self.nodes[idx].as_ref().map(|n| Arc::clone(&n.val))
    }

    fn insert(&mut self, key: String, val: Arc<CachedImage>) {
        let cost = key
            .len()
            .saturating_add(val.bytes.len())
            .saturating_add(LRU_ENTRY_OVERHEAD_BYTES);
        if self.max_bytes == 0 || cost > self.max_bytes {
            return;
        }

        if let Some(&idx) = self.map.get(&key) {
            let old_cost = self.nodes[idx].as_ref().map(|n| n.cost).unwrap_or(0);
            self.used_bytes = self.used_bytes.saturating_sub(old_cost).saturating_add(cost);
            if let Some(node) = self.nodes[idx].as_mut() {
                node.val = val;
                node.cost = cost;
            }
            if self.head != Some(idx) {
                self.detach(idx);
                self.attach_front(idx);
            }
            while self.used_bytes > self.max_bytes && self.tail != Some(idx) {
                if !self.evict_tail() {
                    break;
                }
            }
            return;
        }

        while self.used_bytes.saturating_add(cost) > self.max_bytes {
            if !self.evict_tail() {
                break;
            }
        }

        let node = LruNode {
            key: key.clone(),
            val,
            cost,
            prev: None,
            next: None,
        };
        let idx = if let Some(free_idx) = self.free_list.pop() {
            self.nodes[free_idx] = Some(node);
            free_idx
        } else {
            let i = self.nodes.len();
            self.nodes.push(Some(node));
            i
        };
        self.map.insert(key, idx);
        self.used_bytes = self.used_bytes.saturating_add(cost);
        self.attach_front(idx);
    }
}

pub fn blank_cover_response() -> Response<Vec<u8>> {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "image/svg+xml")
        .header(header::CACHE_CONTROL, "no-store")
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .header(
            header::HeaderName::from_static("cross-origin-resource-policy"),
            "cross-origin",
        )
        .body(BLANK_COVER_SVG.to_vec())
        .unwrap_or_else(|_| Response::new(BLANK_COVER_SVG.to_vec()))
}

pub fn image_ok_response(bytes: Vec<u8>, mime: &str, cache_control: &str) -> Response<Vec<u8>> {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime)
        .header(header::CACHE_CONTROL, cache_control)
        .header(header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
        .header(
            header::HeaderName::from_static("cross-origin-resource-policy"),
            "cross-origin",
        )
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

/// Extract optional `?w=<px>` (or fallback `?size=<px>`) query parameter from a cover URI.
pub fn extract_requested_width(uri: &Uri) -> Option<u32> {
    let query = uri.query()?;
    let mut size_alias: Option<u32> = None;
    for pair in query.split('&') {
        if let Some(val) = pair.strip_prefix("w=") {
            if let Ok(n) = val.trim().parse::<u32>() {
                if n > 0 {
                    return Some(n);
                }
            }
        } else if size_alias.is_none() {
            if let Some(val) = pair.strip_prefix("size=") {
                if let Ok(n) = val.trim().parse::<u32>() {
                    if n > 0 {
                        size_alias = Some(n);
                    }
                }
            }
        }
    }
    size_alias
}

/// Snap requested thumbnail width into discrete buckets `[96, 160, 256, 512]`.
/// Returns `None` when omitted, zero, or `> 512` (serve original full-res).
pub fn bucket_cover_width(requested: Option<u32>) -> Option<u32> {
    let w = requested?;
    if w == 0 || w > *THUMB_BUCKETS.last().unwrap_or(&512) {
        return None;
    }
    THUMB_BUCKETS.iter().copied().find(|&b| b >= w)
}

/// Downscale cover image bytes into a thumbnail fitting within `target x target`.
/// Returns `Some((encoded_bytes, mime, ext))` when downscaled, or `None` when the image
/// is already `<= target` on both axes, non-raster (SVG/GIF), or undecodable.
pub fn generate_thumbnail_bytes(
    src_bytes: &[u8],
    target: u32,
) -> Option<(Vec<u8>, &'static str, &'static str)> {
    if target == 0 || src_bytes.len() < 16 {
        return None;
    }
    match sniff_image_mime(src_bytes, "") {
        Some("image/svg+xml") | Some("image/gif") => return None,
        _ => {}
    }

    let img = image::load_from_memory(src_bytes).ok()?;
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 || (w <= target && h <= target) {
        return None;
    }

    let resized = if w.max(h) >= target.saturating_mul(2) {
        // Fast integer box downscale: optimal anti-aliasing and very fast for >=2x reduction
        img.thumbnail(target, target)
    } else {
        // Smooth bilinear filter when downscale factor is <2x to avoid box aliasing
        img.resize(target, target, FilterType::Triangle)
    };

    if resized.color().has_alpha() {
        let rgba = resized.to_rgba8();
        if rgba.pixels().any(|p| p[3] < 255) {
            let (rw, rh) = rgba.dimensions();
            let mut out = Vec::with_capacity((rw as usize * rh as usize) / 2);
            let encoder = PngEncoder::new_with_quality(
                &mut out,
                CompressionType::Fast,
                PngFilterType::Adaptive,
            );
            encoder
                .write_image(rgba.as_raw(), rw, rh, image::ExtendedColorType::Rgba8)
                .ok()?;
            return if sniff_image_mime(&out, "thumb.png") == Some("image/png") {
                Some((out, "image/png", "png"))
            } else {
                None
            };
        }
    }

    let rgb = resized.to_rgb8();
    let (rw, rh) = rgb.dimensions();
    let mut out = Vec::with_capacity((rw as usize * rh as usize) / 4);
    let mut encoder = JpegEncoder::new_with_quality(&mut out, THUMB_JPEG_QUALITY);
    encoder
        .encode(rgb.as_raw(), rw, rh, image::ExtendedColorType::Rgb8)
        .ok()?;
    if sniff_image_mime(&out, "thumb.jpg") == Some("image/jpeg") {
        Some((out, "image/jpeg", "jpg"))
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

fn extract_query_param_url(query: &str) -> Option<String> {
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

pub fn extract_remote_url(uri: &Uri) -> Option<String> {
    let path = uri.path().trim_matches('/');
    if path != "remote" {
        return None;
    }
    extract_query_param_url(uri.query()?)
}

fn unwrap_remote_wrapper(trimmed: &str) -> Option<String> {
    let query = trimmed
        .strip_prefix("otocover://localhost/remote?")
        .or_else(|| trimmed.strip_prefix("http://otocover.localhost/remote?"))
        .or_else(|| trimmed.strip_prefix("https://otocover.localhost/remote?"))
        .or_else(|| trimmed.strip_prefix("/__oto/cover/remote?"))?;
    extract_query_param_url(query)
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
                    return format!(
                        "{}/{}x{}bb.{}",
                        &url[..slash_idx],
                        size,
                        size,
                        &url[bb_idx + 3..]
                    );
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
    mem_cache: StdMutex<CoverLruCache>,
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
        Self::with_dir_and_cache_bytes(covers_dir, DEFAULT_MEM_CACHE_BYTES)
    }

    pub fn with_dir_and_cache_bytes(covers_dir: PathBuf, max_mem_cache_bytes: usize) -> Self {
        Self {
            covers_dir,
            semaphore: Semaphore::new(8),
            client_slot: Mutex::new(None),
            in_flight: StdMutex::new(HashMap::new()),
            mem_cache: StdMutex::new(CoverLruCache::new(max_mem_cache_bytes)),
        }
    }

    /// Returns `(entry_count, used_bytes, max_bytes)` for the bounded in-memory LRU cache.
    pub fn memory_cache_stats(&self) -> (usize, usize, usize) {
        self.mem_cache
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .stats()
    }

    fn mem_get(&self, key: &str) -> Option<Arc<CachedImage>> {
        self.mem_cache
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(key)
    }

    fn mem_insert(&self, key: String, bytes: Vec<u8>, mime: &'static str) -> Arc<CachedImage> {
        let entry = Arc::new(CachedImage { bytes, mime });
        self.mem_cache
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(key, Arc::clone(&entry));
        entry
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
            .unwrap_or_else(std::env::temp_dir)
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
        let path_part = trimmed.split(['?', '#']).next().unwrap_or(trimmed);
        if trimmed.is_empty() || path_part.ends_with("cover-blank.svg") {
            return None;
        }

        // Unwrap custom protocol / web cover wrapper if present (handles `?url=...&w=...` and `?w=...&url=...`)
        let remote_candidate = if let Some(unwrapped) = unwrap_remote_wrapper(trimmed) {
            Some(unwrapped)
        } else if trimmed.starts_with("otocover://localhost/remote")
            || trimmed.starts_with("http://otocover.localhost/remote")
            || trimmed.starts_with("https://otocover.localhost/remote")
            || trimmed.starts_with("/__oto/cover/remote")
        {
            None
        } else if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
            if trimmed.starts_with("http://otocover.localhost/")
                || trimmed.starts_with("https://otocover.localhost/")
            {
                None
            } else {
                Some(trimmed.to_string())
            }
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

        // Local extracted cover (`otocover://localhost/<hash>.<ext>[?w=...]` or `/__oto/cover/<hash>.<ext>[?w=...]`)
        let local_name = path_part
            .strip_prefix("otocover://localhost/")
            .or_else(|| path_part.strip_prefix("http://otocover.localhost/"))
            .or_else(|| path_part.strip_prefix("https://otocover.localhost/"))
            .or_else(|| path_part.strip_prefix("/__oto/cover/"))
            .unwrap_or(path_part);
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
        let remote_url = if let Some(unwrapped) = unwrap_remote_wrapper(trimmed) {
            unwrapped
        } else if trimmed.starts_with("//") {
            format!("https:{}", trimmed)
        } else if trimmed.starts_with("http://") && !trimmed.starts_with("http://otocover.localhost/")
        {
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
        let bucket = bucket_cover_width(extract_requested_width(uri));

        if let Some(remote_url) = extract_remote_url(uri) {
            if !is_safe_remote_cover_url(&remote_url) {
                return blank_cover_response();
            }

            let hash = fnv1a64(remote_url.as_bytes());
            let cache_key = format!("rc_{:016x}.img", hash);
            let cache_path = self.covers_dir.join(&cache_key);
            let cache_control = "public, max-age=604800";
            let mem_key = match bucket {
                Some(b) => format!("t:{}:{}", b, cache_key),
                None => format!("o:{}", cache_key),
            };

            // 1. RAM LRU fast path
            if let Some(hit) = self.mem_get(&mem_key) {
                return image_ok_response(hit.bytes.clone(), hit.mime, cache_control);
            }

            // 2. Disk thumbnail cache fast path
            if let Some(b) = bucket {
                if let Some((thumb_bytes, thumb_mime)) =
                    read_disk_thumb(&self.covers_dir, b, &cache_key).await
                {
                    let entry = self.mem_insert(mem_key, thumb_bytes, thumb_mime);
                    return image_ok_response(entry.bytes.clone(), entry.mime, cache_control);
                }
            }

            // 3. Load or download full-res original
            let orig_mem_key = format!("o:{}", cache_key);
            let orig_opt = if let Some(hit) = self.mem_get(&orig_mem_key) {
                Some((hit.bytes.clone(), hit.mime))
            } else if let Some((bytes, mime)) = read_cached_cover_bytes(&cache_path).await {
                Some((bytes, mime))
            } else {
                self.fetch_remote_bytes(&remote_url, &cache_key, &cache_path)
                    .await
            };

            let Some((orig_bytes, orig_mime)) = orig_opt else {
                return blank_cover_response();
            };

            return self
                .serve_original_or_thumb(
                    bucket,
                    &cache_key,
                    mem_key,
                    orig_bytes,
                    orig_mime,
                    cache_control,
                )
                .await;
        }

        // Local extracted cover (`otocover://localhost/<hash>.<ext>[?w=...]` or `/__oto/cover/<hash>.<ext>[?w=...]`)
        let raw_path = uri.path().trim_start_matches('/');
        let safe_name: String = raw_path
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '-' || *c == '_')
            .collect();

        if safe_name.is_empty() || safe_name.starts_with('.') {
            return blank_cover_response();
        }

        let cache_control = "public, max-age=31536000, immutable";
        let mem_key = match bucket {
            Some(b) => format!("t:{}:{}", b, safe_name),
            None => format!("o:{}", safe_name),
        };

        // 1. RAM LRU fast path
        if let Some(hit) = self.mem_get(&mem_key) {
            return image_ok_response(hit.bytes.clone(), hit.mime, cache_control);
        }

        // 2. Disk thumbnail cache fast path
        if let Some(b) = bucket {
            if let Some((thumb_bytes, thumb_mime)) =
                read_disk_thumb(&self.covers_dir, b, &safe_name).await
            {
                let entry = self.mem_insert(mem_key, thumb_bytes, thumb_mime);
                return image_ok_response(entry.bytes.clone(), entry.mime, cache_control);
            }
        }

        // 3. Read local original
        let file_path = self.covers_dir.join(&safe_name);
        let Some((orig_bytes, orig_mime)) = read_local_cover_bytes(&file_path, &safe_name).await
        else {
            return blank_cover_response();
        };

        self.serve_original_or_thumb(
            bucket,
            &safe_name,
            mem_key,
            orig_bytes,
            orig_mime,
            cache_control,
        )
        .await
    }

    async fn serve_original_or_thumb(
        &self,
        bucket: Option<u32>,
        disk_key: &str,
        mem_key: String,
        orig_bytes: Vec<u8>,
        orig_mime: &'static str,
        cache_control: &str,
    ) -> Response<Vec<u8>> {
        let Some(target) = bucket else {
            let entry = self.mem_insert(mem_key, orig_bytes, orig_mime);
            return image_ok_response(entry.bytes.clone(), entry.mime, cache_control);
        };

        let outcome = tokio::task::spawn_blocking(move || {
            match generate_thumbnail_bytes(&orig_bytes, target) {
                Some(thumb) => Ok(thumb),
                None => Err(orig_bytes),
            }
        })
        .await;

        match outcome {
            Ok(Ok((thumb_bytes, thumb_mime, ext))) => {
                write_disk_thumb(&self.covers_dir, target, disk_key, ext, &thumb_bytes).await;
                let entry = self.mem_insert(mem_key, thumb_bytes, thumb_mime);
                image_ok_response(entry.bytes.clone(), entry.mime, cache_control)
            }
            Ok(Err(orig_bytes)) => {
                // Already <= target px (or SVG/GIF): serve original without upscaling and cache under `mem_key`
                let entry = self.mem_insert(mem_key, orig_bytes, orig_mime);
                image_ok_response(entry.bytes.clone(), entry.mime, cache_control)
            }
            Err(_) => blank_cover_response(),
        }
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
        match self
            .fetch_remote_bytes(remote_url, cache_key, cache_path)
            .await
        {
            Some((bytes, mime)) => image_ok_response(bytes, mime, "public, max-age=604800"),
            None => blank_cover_response(),
        }
    }

    async fn fetch_remote_bytes(
        &self,
        remote_url: &str,
        cache_key: &str,
        cache_path: &Path,
    ) -> Option<(Vec<u8>, &'static str)> {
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
                read_cached_cover_bytes(cache_path).await
            }
            FlightRole::Leader(tx) => {
                let _flight_guard = InFlightGuard {
                    map: &self.in_flight,
                    key: cache_key.to_string(),
                    tx,
                };
                let result = self.download_cover_inner(remote_url, cache_path).await;
                drop(_flight_guard);
                result
            }
        }
    }

    async fn download_cover_inner(
        &self,
        remote_url: &str,
        cache_path: &Path,
    ) -> Option<(Vec<u8>, &'static str)> {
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
        let nonce = TMP_FILE_NONCE.fetch_add(1, Ordering::Relaxed);
        let tmp_path = cache_path.with_extension(format!("tmp.{}", nonce));
        if tokio::fs::write(&tmp_path, &data).await.is_ok() {
            let _ = tokio::fs::rename(&tmp_path, cache_path).await;
        }

        Some((data, mime))
    }
}

fn thumb_file_path(covers_dir: &Path, bucket: u32, disk_key: &str, ext: &str) -> PathBuf {
    covers_dir
        .join("thumbs")
        .join(format!("t_{}_{}.{}", bucket, disk_key, ext))
}

async fn read_disk_thumb(
    covers_dir: &Path,
    bucket: u32,
    disk_key: &str,
) -> Option<(Vec<u8>, &'static str)> {
    for (ext, expected_mime) in [("jpg", "image/jpeg"), ("png", "image/png")] {
        let p = thumb_file_path(covers_dir, bucket, disk_key, ext);
        if let Ok(bytes) = tokio::fs::read(&p).await {
            if let Some(mime) = sniff_image_mime(&bytes, &format!("t.{}", ext)) {
                if mime == expected_mime {
                    return Some((bytes, mime));
                }
            }
        }
    }
    None
}

async fn write_disk_thumb(
    covers_dir: &Path,
    bucket: u32,
    disk_key: &str,
    ext: &str,
    bytes: &[u8],
) {
    let thumbs_dir = covers_dir.join("thumbs");
    if tokio::fs::create_dir_all(&thumbs_dir).await.is_err() {
        return;
    }
    let final_path = thumb_file_path(covers_dir, bucket, disk_key, ext);
    let nonce = TMP_FILE_NONCE.fetch_add(1, Ordering::Relaxed);
    let tmp_path = thumbs_dir.join(format!(
        ".tmp_{}_{}_{}_{}",
        bucket,
        disk_key,
        std::process::id(),
        nonce
    ));
    if tokio::fs::write(&tmp_path, bytes).await.is_ok() {
        let _ = tokio::fs::rename(&tmp_path, &final_path).await;
    }
}

async fn read_cached_cover_bytes(path: &Path) -> Option<(Vec<u8>, &'static str)> {
    let bytes = tokio::fs::read(path).await.ok()?;
    let mime = sniff_image_mime(&bytes, "")?;
    Some((bytes, mime))
}

async fn read_local_cover_bytes(
    path: &Path,
    fallback_name: &str,
) -> Option<(Vec<u8>, &'static str)> {
    let bytes = tokio::fs::read(path).await.ok()?;
    if bytes.is_empty() {
        return None;
    }
    let mime = sniff_image_mime(&bytes, fallback_name).unwrap_or("image/jpeg");
    Some((bytes, mime))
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

        let uri_with_w: Uri =
            "otocover://localhost/remote?url=https%3A%2F%2Fi.ytimg.com%2Fvi%2F123%2Fhqdefault.jpg&w=128"
                .parse()
                .unwrap();
        assert_eq!(
            extract_remote_url(&uri_with_w).as_deref(),
            Some("https://i.ytimg.com/vi/123/hqdefault.jpg")
        );
        assert_eq!(extract_requested_width(&uri_with_w), Some(128));
        assert_eq!(
            bucket_cover_width(extract_requested_width(&uri_with_w)),
            Some(160)
        );

        let win_uri: Uri =
            "http://otocover.localhost/remote?w=90&url=https%3A%2F%2Fi.ytimg.com%2Fvi%2F123%2Fhqdefault.jpg"
                .parse()
                .unwrap();
        assert_eq!(
            extract_remote_url(&win_uri).as_deref(),
            Some("https://i.ytimg.com/vi/123/hqdefault.jpg")
        );
        assert_eq!(
            bucket_cover_width(extract_requested_width(&win_uri)),
            Some(96)
        );

        let local_uri: Uri = "otocover://localhost/0123456789abcdef.jpg".parse().unwrap();
        assert_eq!(extract_remote_url(&local_uri), None);
        assert_eq!(extract_requested_width(&local_uri), None);
    }

    #[test]
    fn test_width_bucketing_and_size_alias() {
        assert_eq!(bucket_cover_width(None), None);
        assert_eq!(bucket_cover_width(Some(0)), None);
        assert_eq!(bucket_cover_width(Some(48)), Some(96));
        assert_eq!(bucket_cover_width(Some(96)), Some(96));
        assert_eq!(bucket_cover_width(Some(97)), Some(160));
        assert_eq!(bucket_cover_width(Some(128)), Some(160));
        assert_eq!(bucket_cover_width(Some(160)), Some(160));
        assert_eq!(bucket_cover_width(Some(200)), Some(256));
        assert_eq!(bucket_cover_width(Some(256)), Some(256));
        assert_eq!(bucket_cover_width(Some(400)), Some(512));
        assert_eq!(bucket_cover_width(Some(512)), Some(512));
        assert_eq!(bucket_cover_width(Some(513)), None);
        assert_eq!(bucket_cover_width(Some(1024)), None);

        let alias_uri: Uri = "otocover://localhost/abc.jpg?size=200".parse().unwrap();
        assert_eq!(extract_requested_width(&alias_uri), Some(200));
        assert_eq!(
            bucket_cover_width(extract_requested_width(&alias_uri)),
            Some(256)
        );

        let both_uri: Uri = "otocover://localhost/abc.jpg?size=200&w=80".parse().unwrap();
        assert_eq!(extract_requested_width(&both_uri), Some(80));
    }

    #[test]
    fn test_lru_cache_byte_budget_and_eviction_order() {
        let mut lru = CoverLruCache::new(500);
        // Each entry cost = key.len() (2) + bytes.len() (100) + 64 = 166 bytes.
        // 3 entries = 498 <= 500; inserting 4th must evict oldest!
        for k in ["k1", "k2", "k3"] {
            lru.insert(
                k.to_string(),
                Arc::new(CachedImage {
                    bytes: vec![1u8; 100],
                    mime: "image/jpeg",
                }),
            );
        }
        assert_eq!(lru.stats().0, 3);
        assert!(lru.stats().1 <= 500);

        // Touch k1 so k2 becomes LRU
        assert!(lru.get("k1").is_some());

        lru.insert(
            "k4".to_string(),
            Arc::new(CachedImage {
                bytes: vec![2u8; 100],
                mime: "image/jpeg",
            }),
        );
        assert!(lru.stats().1 <= 500);
        assert!(lru.get("k2").is_none(), "k2 should be evicted as LRU");
        assert!(lru.get("k1").is_some(), "k1 was touched and must stay");
        assert!(lru.get("k3").is_some());
        assert!(lru.get("k4").is_some());

        // Oversized entry (> max_bytes) must be skipped without breaking budget
        lru.insert(
            "huge".to_string(),
            Arc::new(CachedImage {
                bytes: vec![9u8; 600],
                mime: "image/png",
            }),
        );
        assert!(lru.get("huge").is_none());
        assert!(lru.stats().1 <= 500);
    }

    #[test]
    fn test_find_cached_cover_path_strips_query_params() {
        let tmp_dir = std::env::temp_dir().join(format!(
            "oto_cover_mpris_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir).unwrap();

        let local_file = tmp_dir.join("deadbeef01234567.jpg");
        let mut fake_jpg = vec![0xff, 0xd8, 0xff, 0xe0];
        fake_jpg.resize(64, 1);
        std::fs::write(&local_file, &fake_jpg).unwrap();

        let remote_url = "https://yt3.googleusercontent.com/abc=w512-h512-l90-rj";
        let remote_hash = fnv1a64(remote_url.as_bytes());
        let remote_file = tmp_dir.join(format!("rc_{:016x}.img", remote_hash));
        std::fs::write(&remote_file, &fake_jpg).unwrap();

        let fetcher = CoverFetcher::with_dir(tmp_dir.clone());

        assert_eq!(
            fetcher.find_cached_cover_path("otocover://localhost/deadbeef01234567.jpg?w=160"),
            Some(local_file.clone())
        );
        assert_eq!(
            fetcher.find_cached_cover_path("http://otocover.localhost/deadbeef01234567.jpg?size=96"),
            Some(local_file.clone())
        );
        assert_eq!(
            fetcher.find_cached_cover_path("https://otocover.localhost/deadbeef01234567.jpg?w=96"),
            Some(local_file.clone())
        );
        assert_eq!(
            fetcher.find_cached_cover_path("/__oto/cover/deadbeef01234567.jpg?w=256"),
            Some(local_file)
        );

        let encoded = urlencoding::encode(remote_url);
        assert_eq!(
            fetcher.find_cached_cover_path(&format!(
                "otocover://localhost/remote?url={}&w=160",
                encoded
            )),
            Some(remote_file.clone())
        );
        assert_eq!(
            fetcher.find_cached_cover_path(&format!(
                "http://otocover.localhost/remote?url={}&w=160",
                encoded
            )),
            Some(remote_file.clone())
        );
        assert_eq!(
            fetcher.find_cached_cover_path(&format!(
                "https://otocover.localhost/remote?url={}&w=160",
                encoded
            )),
            Some(remote_file.clone())
        );
        assert_eq!(
            fetcher.find_cached_cover_path(&format!(
                "/__oto/cover/remote?w=160&url={}",
                encoded
            )),
            Some(remote_file)
        );

        let _ = std::fs::remove_dir_all(&tmp_dir);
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
