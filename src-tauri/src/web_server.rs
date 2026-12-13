use crate::covers::CoverFetcher;
use crate::db::{to_num_id, Database, TrackInput};
use crate::ytdlp::{self, ImportJobs};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::SeekFrom;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use tauri::http::Uri;
use tauri::AppHandle;
use tokio::fs::File;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncSeekExt, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::process::Command;
use tokio::sync::oneshot;

pub const DEFAULT_WEB_PORT: u16 = 18420;
const MAX_HTTP_BODY_BYTES: usize = 2 * 1024 * 1024; // 2 MB

#[derive(Clone)]
pub struct WebContext {
    pub db: Arc<Database>,
    pub covers: Arc<CoverFetcher>,
    pub jobs: Arc<ImportJobs>,
    pub app: Option<AppHandle>,
    pub manager: Arc<WebHostManager>,
}

pub struct WebHostInner {
    pub enabled: bool,
    pub running: bool,
    pub port: u16,
    pub last_error: Option<String>,
    pub shutdown_tx: Option<oneshot::Sender<()>>,
}

pub struct WebHostManager {
    pub inner: Mutex<WebHostInner>,
}

impl Default for WebHostManager {
    fn default() -> Self {
        Self::new(true, DEFAULT_WEB_PORT)
    }
}

impl WebHostManager {
    pub fn new(enabled: bool, port: u16) -> Self {
        Self {
            inner: Mutex::new(WebHostInner {
                enabled,
                running: false,
                port: if port == 0 { DEFAULT_WEB_PORT } else { port },
                last_error: None,
                shutdown_tx: None,
            }),
        }
    }

    pub async fn status_json(&self) -> Value {
        let (enabled, running, port, last_error) = {
            let guard = self
                .inner
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            (
                guard.enabled,
                guard.running,
                guard.port,
                guard.last_error.clone(),
            )
        };
        let ips = discover_lan_ips().await;
        let mut urls: Vec<String> = ips
            .into_iter()
            .map(|ip| format!("http://{}:{}", ip, port))
            .collect();
        urls.push(format!("http://127.0.0.1:{}", port));
        urls.dedup();

        json!({
            "enabled": enabled,
            "running": running,
            "port": port,
            "urls": urls,
            "error": last_error
        })
    }

    pub fn start_or_restart<'a>(
        &'a self,
        ctx: WebContext,
        enabled: bool,
        port: u16,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Value> + Send + 'a>> {
        Box::pin(async move {
            let clean_port = if port < 1024 { DEFAULT_WEB_PORT } else { port };

            // Stop any existing server listener first
            {
                let mut guard = self
                    .inner
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if let Some(tx) = guard.shutdown_tx.take() {
                    let _ = tx.send(());
                }
                guard.enabled = enabled;
                guard.port = clean_port;
                guard.running = false;
                guard.last_error = None;
            }

            ctx.db
                .set_kv("web_host_enabled", if enabled { "true" } else { "false" });
            ctx.db.set_kv("web_host_port", &clean_port.to_string());

            if !enabled {
                return self.status_json().await;
            }

            // Small yield so previous listener socket releases the port if restarting on same port
            tokio::time::sleep(std::time::Duration::from_millis(40)).await;

            let bind_addr = SocketAddr::from(([0, 0, 0, 0], clean_port));
            match TcpListener::bind(bind_addr).await {
                Ok(listener) => {
                    let (tx, mut rx) = oneshot::channel::<()>();
                    {
                        let mut guard = self
                            .inner
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        guard.running = true;
                        guard.last_error = None;
                        guard.shutdown_tx = Some(tx);
                    }

                    let server_ctx = ctx.clone();
                    tokio::spawn(async move {
                        loop {
                            tokio::select! {
                                _ = &mut rx => {
                                    break;
                                }
                                accept_res = listener.accept() => {
                                    match accept_res {
                                        Ok((stream, _peer)) => {
                                            let conn_ctx = server_ctx.clone();
                                            tokio::spawn(async move {
                                                let _ = handle_connection(stream, conn_ctx).await;
                                            });
                                        }
                                        Err(_) => {
                                            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                                        }
                                    }
                                }
                            }
                        }
                    });
                }
                Err(e) => {
                    let mut guard = self
                        .inner
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    guard.running = false;
                    guard.last_error = Some(format!("Port {} bind failed: {}", clean_port, e));
                }
            }

            self.status_json().await
        })
    }
}

pub async fn discover_lan_ips() -> Vec<String> {
    let mut ips = Vec::new();

    // 1. Try `ip -4 -o addr show` on Linux for all LAN + Tailscale interfaces
    if let Ok(out) = Command::new("ip")
        .args(["-4", "-o", "addr", "show"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .await
    {
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout);
            for line in text.lines() {
                // Format: `2: wlan0    inet 192.168.1.25/24 brd ...`
                let parts: Vec<&str> = line.split_whitespace().collect();
                let iface = parts.get(1).copied().unwrap_or("");
                if iface == "lo" || iface.starts_with("docker") || iface.starts_with("br-") || iface.starts_with("veth") {
                    continue;
                }
                if let Some(inet_idx) = parts.iter().position(|&p| p == "inet") {
                    if let Some(cidr) = parts.get(inet_idx + 1) {
                        let ip = cidr.split('/').next().unwrap_or("").trim();
                        if !ip.is_empty() && !ip.starts_with("127.") && !ip.starts_with("169.254.") {
                            ips.push(ip.to_string());
                        }
                    }
                }
            }
        }
    }

    // 2. Fallback: UDP connect trick to determine primary outbound interface IP
    if ips.is_empty() {
        if let Ok(sock) = std::net::UdpSocket::bind("0.0.0.0:0") {
            if sock.connect("8.8.8.8:80").is_ok() {
                if let Ok(local_addr) = sock.local_addr() {
                    let ip = local_addr.ip().to_string();
                    if !ip.starts_with("127.") {
                        ips.push(ip);
                    }
                }
            }
        }
    }

    ips.dedup();
    ips
}

fn locate_dist_dir() -> PathBuf {
    if let Ok(custom) = std::env::var("OTO_DIST_DIR") {
        let p = PathBuf::from(custom);
        if p.join("index.html").is_file() {
            return p;
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        for cand in [cwd.join("dist"), cwd.join("../dist")] {
            if cand.join("index.html").is_file() {
                return cand;
            }
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            for cand in [
                parent.join("dist"),
                parent.join("../dist"),
                parent.join("../../dist"),
                parent.join("../../../dist"),
                parent.join("../lib/oto/dist"),
                parent.join("../share/oto/dist"),
            ] {
                if cand.join("index.html").is_file() {
                    return cand;
                }
            }
        }
    }
    let compile_time_dist = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../dist");
    if compile_time_dist.join("index.html").is_file() {
        return compile_time_dist;
    }
    PathBuf::from("dist")
}

fn mime_for_path(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "application/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "ttf" => "font/ttf",
        "m4a" | "mp4" | "aac" => "audio/mp4",
        "mp3" => "audio/mpeg",
        "flac" => "audio/flac",
        "ogg" | "opus" => "audio/ogg",
        "wav" => "audio/wav",
        _ => "application/octet-stream",
    }
}

async fn write_simple_response(
    stream: &mut TcpStream,
    status_line: &str,
    content_type: &str,
    cache_control: &str,
    body: &[u8],
    is_head: bool,
) -> std::io::Result<()> {
    let header = format!(
        "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nCache-Control: {}\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Methods: GET, POST, HEAD, OPTIONS\r\nAccess-Control-Allow-Headers: Content-Type, Range\r\nConnection: close\r\n\r\n",
        status_line,
        content_type,
        body.len(),
        cache_control
    );
    stream.write_all(header.as_bytes()).await?;
    if !is_head && !body.is_empty() {
        stream.write_all(body).await?;
    }
    stream.flush().await
}

async fn write_json_response(
    stream: &mut TcpStream,
    status_line: &str,
    val: &Value,
) -> std::io::Result<()> {
    let bytes = serde_json::to_vec(val).unwrap_or_else(|_| b"{}".to_vec());
    write_simple_response(
        stream,
        status_line,
        "application/json; charset=utf-8",
        "no-store",
        &bytes,
        false,
    )
    .await
}

async fn handle_connection(stream: TcpStream, ctx: WebContext) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream);
    let mut request_line = String::new();
    let n = tokio::time::timeout(
        std::time::Duration::from_secs(15),
        reader.read_line(&mut request_line),
    )
    .await
    .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "read request line timeout"))??;

    if n == 0 {
        return Ok(());
    }

    let parts: Vec<&str> = request_line.trim().split_whitespace().collect();
    if parts.len() < 2 {
        return Ok(());
    }
    let method = parts[0].to_ascii_uppercase();
    let target = parts[1].to_string();

    let mut headers: HashMap<String, String> = HashMap::new();
    loop {
        let mut line = String::new();
        let read = reader.read_line(&mut line).await?;
        if read == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
        }
    }

    if method == "OPTIONS" {
        let mut stream = reader.into_inner();
        return write_simple_response(&mut stream, "204 No Content", "text/plain", "no-store", b"", true).await;
    }

    let content_length: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
        .min(MAX_HTTP_BODY_BYTES);

    let mut body = vec![0u8; content_length];
    if content_length > 0 {
        reader.read_exact(&mut body).await?;
    }

    let mut stream = reader.into_inner();
    let is_head = method == "HEAD";

    // 1. RPC Invoke endpoint: POST /__oto/invoke
    if method == "POST" && target.starts_with("/__oto/invoke") {
        let payload: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        let cmd = payload.get("cmd").and_then(|v| v.as_str()).unwrap_or("");
        let args = payload.get("args").cloned().unwrap_or_else(|| json!({}));

        match dispatch_web_invoke(&ctx, cmd, args).await {
            Ok(data) => {
                return write_json_response(
                    &mut stream,
                    "200 OK",
                    &json!({ "ok": true, "data": data }),
                )
                .await;
            }
            Err(err) => {
                return write_json_response(
                    &mut stream,
                    "200 OK",
                    &json!({ "ok": false, "error": err }),
                )
                .await;
            }
        }
    }

    // 2. Cover proxy endpoint: GET /__oto/cover/...
    if (method == "GET" || is_head) && target.starts_with("/__oto/cover/") {
        let rest = &target["/__oto/cover".len()..];
        let full_uri_str = format!("http://otocover.localhost{}", rest);
        if let Ok(uri) = full_uri_str.parse::<Uri>() {
            let resp = ctx.covers.resolve_http_request(&uri).await;
            let ct = resp
                .headers()
                .get(tauri::http::header::CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("image/jpeg")
                .to_string();
            let cc = resp
                .headers()
                .get(tauri::http::header::CACHE_CONTROL)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("public, max-age=604800")
                .to_string();
            return write_simple_response(&mut stream, "200 OK", &ct, &cc, resp.body(), is_head)
                .await;
        }
    }

    // 3. Audio streaming endpoint with Range support: GET / HEAD /__oto/audio/<id>
    if (method == "GET" || is_head) && target.starts_with("/__oto/audio/") {
        let raw_seg = target["/__oto/audio/".len()..]
            .split('?')
            .next()
            .unwrap_or("");
        let decoded = urlencoding::decode(raw_seg)
            .map(|s| s.into_owned())
            .unwrap_or_else(|_| raw_seg.to_string());
        let num_id = to_num_id(&decoded);
        let range_hdr = headers.get("range").map(|s| s.as_str());
        return serve_audio_stream(&mut stream, &ctx, num_id, range_hdr, is_head).await;
    }

    // 4. Static frontend files & SPA index.html fallback
    let clean_path = target.split('?').next().unwrap_or("/");
    serve_static_or_spa(&mut stream, clean_path, is_head).await
}

async fn serve_audio_stream(
    stream: &mut TcpStream,
    ctx: &WebContext,
    num_id: i64,
    range_header: Option<&str>,
    is_head: bool,
) -> std::io::Result<()> {
    let mut resolved = ctx.db.get_cached_audio_path(num_id);

    // If not yet downloaded on disk, try resolving via stored track metadata
    if resolved.is_none() {
        if let Some(meta) = ctx.db.get_track_json(num_id) {
            let artists = meta
                .get("ar")
                .or_else(|| meta.get("artists"))
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter()
                        .map(|a| crate::db::ArtistItem {
                            id: a.get("id").cloned().unwrap_or(json!(0)),
                            name: a
                                .get("name")
                                .and_then(|n| n.as_str())
                                .unwrap_or("")
                                .to_string(),
                        })
                        .collect()
                })
                .unwrap_or_default();
            let album = meta.get("al").or_else(|| meta.get("album")).map(|al| {
                crate::db::AlbumItem {
                    id: al.get("id").cloned().unwrap_or(json!(0)),
                    name: al
                        .get("name")
                        .and_then(|n| n.as_str())
                        .unwrap_or("")
                        .to_string(),
                    pic_url: al
                        .get("picUrl")
                        .and_then(|n| n.as_str())
                        .unwrap_or("")
                        .to_string(),
                }
            });
            let track_input = TrackInput {
                id: meta
                    .get("rawId")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| num_id.to_string()),
                name: meta
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Untitled")
                    .to_string(),
                dt: meta.get("dt").and_then(|v| v.as_i64()).unwrap_or(0),
                artists,
                album,
                source_url: meta
                    .get("sourceUrl")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string()),
                source_type: meta
                    .get("sourceType")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string()),
                track_no: None,
                disc_no: None,
                audio_path: None,
                storage_tier: None,
                file_size: None,
            };
            let _ = ytdlp::resolve_track_audio_arc_scoped(
                Arc::clone(&ctx.db),
                track_input,
                None,
                None,
                false,
                true, // Web Host / iOS Safari always serves archived standard +faststart M4A
                ytdlp::ForegroundScope::Web,
            )
            .await;
            resolved = ctx.db.get_cached_audio_path(num_id);
        }
    }

    let Some((file_path, _)) = resolved else {
        return write_simple_response(
            stream,
            "404 Not Found",
            "text/plain; charset=utf-8",
            "no-store",
            b"Audio track not found",
            is_head,
        )
        .await;
    };

    let mut file = match File::open(&file_path).await {
        Ok(f) => f,
        Err(_) => {
            return write_simple_response(
                stream,
                "404 Not Found",
                "text/plain; charset=utf-8",
                "no-store",
                b"Audio file missing on disk",
                is_head,
            )
            .await;
        }
    };

    let total_len = match file.metadata().await {
        Ok(m) => m.len(),
        Err(_) => 0,
    };
    if total_len == 0 {
        return write_simple_response(
            stream,
            "404 Not Found",
            "text/plain; charset=utf-8",
            "no-store",
            b"Empty audio file",
            is_head,
        )
        .await;
    }

    let mime = mime_for_path(&file_path);

    // Parse Range header (e.g. `bytes=0-1` or `bytes=1024-`)
    let parsed_range = range_header
        .and_then(|h| h.strip_prefix("bytes="))
        .and_then(|r| r.split(',').next())
        .and_then(|spec| {
            let (s_str, e_str) = spec.trim().split_once('-')?;
            if s_str.is_empty() {
                // Suffix range `bytes=-500`
                let suffix: u64 = e_str.parse().ok()?;
                let start = total_len.saturating_sub(suffix);
                Some((start, total_len - 1))
            } else {
                let start: u64 = s_str.parse().ok()?;
                let end: u64 = if e_str.is_empty() {
                    total_len - 1
                } else {
                    e_str.parse::<u64>().ok()?.min(total_len - 1)
                };
                if start <= end && start < total_len {
                    Some((start, end))
                } else {
                    None
                }
            }
        });

    let (status_line, start, end, is_partial) = match parsed_range {
        Some((s, e)) => ("206 Partial Content", s, e, true),
        None => ("200 OK", 0, total_len - 1, false),
    };

    let chunk_len = end - start + 1;
    let mut header = format!(
        "HTTP/1.1 {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nAccept-Ranges: bytes\r\nCache-Control: public, max-age=3600\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n",
        status_line, mime, chunk_len
    );
    if is_partial {
        header.push_str(&format!(
            "Content-Range: bytes {}-{}/{}\r\n",
            start, end, total_len
        ));
    }
    header.push_str("\r\n");

    stream.write_all(header.as_bytes()).await?;
    if is_head {
        return stream.flush().await;
    }

    if start > 0 {
        file.seek(SeekFrom::Start(start)).await?;
    }

    let mut remaining = chunk_len;
    let mut buf = vec![0u8; 64 * 1024];
    while remaining > 0 {
        let to_read = (remaining as usize).min(buf.len());
        let n = file.read(&mut buf[..to_read]).await?;
        if n == 0 {
            break;
        }
        stream.write_all(&buf[..n]).await?;
        remaining -= n as u64;
    }
    stream.flush().await
}

async fn serve_static_or_spa(
    stream: &mut TcpStream,
    clean_path: &str,
    is_head: bool,
) -> std::io::Result<()> {
    let dist_dir = locate_dist_dir();
    let rel = clean_path.trim_start_matches('/');

    // Guard against path traversal
    if !rel.contains("..") && !rel.is_empty() {
        let candidate = dist_dir.join(rel);
        if candidate.is_file() {
            if let Ok(bytes) = tokio::fs::read(&candidate).await {
                let mime = mime_for_path(&candidate);
                let cache = if rel.starts_with("assets/") {
                    "public, max-age=31536000, immutable"
                } else {
                    "public, max-age=3600"
                };
                return write_simple_response(stream, "200 OK", mime, cache, &bytes, is_head).await;
            }
        }
    }

    // SPA fallback to index.html
    let index_path = dist_dir.join("index.html");
    if let Ok(bytes) = tokio::fs::read(&index_path).await {
        return write_simple_response(
            stream,
            "200 OK",
            "text/html; charset=utf-8",
            "no-store, no-cache, must-revalidate",
            &bytes,
            is_head,
        )
        .await;
    }

    let fallback_msg = b"Oto Web Host is running, but dist/index.html was not found. Run `npm run build` in the project root.";
    write_simple_response(
        stream,
        "404 Not Found",
        "text/plain; charset=utf-8",
        "no-store",
        fallback_msg,
        is_head,
    )
    .await
}

async fn dispatch_web_invoke(
    ctx: &WebContext,
    cmd: &str,
    args: Value,
) -> Result<Value, String> {
    match cmd {
        "api_request" => {
            let url = args
                .get("url")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let method = args
                .get("method")
                .and_then(|v| v.as_str())
                .unwrap_or("get")
                .to_string();
            let params = args.get("params").cloned().unwrap_or_else(|| json!({}));
            crate::handle_api_request_with_source(&ctx.db, url, method, params, true).await
        }
        "resolve_track_audio" => {
            let track_val = args.get("track").cloned().unwrap_or_else(|| json!({}));
            let track: TrackInput =
                serde_json::from_value(track_val).map_err(|e| format!("Invalid track: {}", e))?;
            let num_id = to_num_id(&track.id);
            let proxy_uri = args
                .get("proxyUri")
                .or_else(|| args.get("proxy_uri"))
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let yt_dlp_exe = args
                .get("ytDlpExe")
                .or_else(|| args.get("yt_dlp_exe"))
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let preload = args
                .get("preload")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);

            let mut res = ytdlp::resolve_track_audio_arc_scoped(
                Arc::clone(&ctx.db),
                track,
                proxy_uri,
                yt_dlp_exe,
                preload,
                true, // Web Host / iOS Safari always waits for archived standard +faststart M4A
                ytdlp::ForegroundScope::Web,
            )
            .await?;
            if let Some(obj) = res.as_object_mut() {
                obj.insert(
                    "streamUrl".into(),
                    json!(format!("/__oto/audio/{}", num_id)),
                );
            }
            Ok(res)
        }
        "get_cache_stats" => Ok(ctx.db.get_cache_stats()),
        "clear_lru_cache" => {
            ctx.db.clear_lru_cache()?;
            Ok(json!({ "ok": true }))
        }
        "set_cache_limit" => {
            let limit_mb = args
                .get("limitMb")
                .or_else(|| args.get("limit_mb"))
                .and_then(|v| v.as_u64());
            ctx.db.set_cache_limit_mb(limit_mb);
            Ok(json!({ "ok": true }))
        }
        "local_get_folders" => Ok(crate::handle_local_get_folders(&ctx.db)),
        "local_add_folder" => {
            let path = args
                .get("path")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            crate::handle_local_add_folder(&ctx.db, path)
        }
        "local_remove_folder" => {
            let path = args
                .get("path")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            crate::handle_local_remove_folder(&ctx.db, path)
        }
        "local_rescan" => crate::handle_local_rescan(&ctx.db),
        "web_host_status" => Ok(ctx.manager.status_json().await),
        "web_host_configure" => {
            let enabled = args
                .get("enabled")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            let port = args
                .get("port")
                .and_then(|v| v.as_u64())
                .map(|p| p as u16)
                .unwrap_or(DEFAULT_WEB_PORT);
            let ctx_clone = ctx.clone();
            let jh = tokio::spawn(async move {
                ctx_clone
                    .manager
                    .start_or_restart(ctx_clone.clone(), enabled, port)
                    .await
            });
            jh.await.map_err(|e| e.to_string())
        }
        "ipc_send" => {
            let channel = args
                .get("channel")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let payload = args.get("payload").cloned().unwrap_or(Value::Null);
            if channel == "settings" {
                let proxy_opt = payload
                    .get("unmProxyUri")
                    .and_then(|v| v.as_str())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
                ctx.db
                    .set_kv("proxy_uri", proxy_opt.as_deref().unwrap_or(""));
                ytdlp::set_configured_proxy(proxy_opt);
                let covers = Arc::clone(&ctx.covers);
                tokio::spawn(async move {
                    covers.invalidate_proxy_cache().await;
                });
            }
            Ok(json!({ "ok": true }))
        }
        "ipc_invoke" => {
            let channel = args
                .get("channel")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let invoke_args = args
                .get("args")
                .and_then(|v| v.as_array())
                .cloned()
                .unwrap_or_default();
            match channel {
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
                    let url = invoke_args
                        .first()
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let proxy = invoke_args
                        .get(1)
                        .and_then(|v| v.get("proxy"))
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string());
                    Ok(ytdlp::run_link_import(
                        ctx.app.as_ref(),
                        &ctx.db,
                        &ctx.jobs,
                        url,
                        proxy,
                        None,
                    )
                    .await)
                }
                "link-import:cancel" => {
                    if let Some(url) = invoke_args.first().and_then(|v| v.as_str()) {
                        if let Ok(mut map) = ctx.jobs.cancelled.lock() {
                            map.insert(url.to_string(), true);
                        }
                    }
                    Ok(json!({ "ok": true }))
                }
                _ => Ok(Value::Null),
            }
        }
        _ => Ok(Value::Null),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;

    #[tokio::test]
    async fn test_web_host_invoke_and_range_audio_streaming() {
        let temp_root =
            std::env::temp_dir().join(format!("oto-web-test-{}", crate::db::now_ms()));
        std::fs::create_dir_all(&temp_root).unwrap();
        let db = Arc::new(Database::init_at(temp_root.join("db")).expect("init test db"));
        let prev_enabled = db.get_kv("web_host_enabled");
        let prev_port = db.get_kv("web_host_port");

        // Seed a dummy audio track file (>1024 bytes as required by `db.get_cached_audio_path`)
        let dummy_audio = temp_root.join("sample.m4a");
        let mut sample_bytes = b"0123456789ABCDEF".to_vec();
        sample_bytes.resize(2048, b'X');
        std::fs::write(&dummy_audio, &sample_bytes).unwrap();

        let num_id = db
            .upsert_track(&TrackInput {
                id: "yt:test_web_track".into(),
                name: "Web Test Song".into(),
                dt: 180_000,
                artists: vec![],
                album: None,
                source_url: None,
                source_type: Some("local".into()),
                track_no: Some(1),
                disc_no: Some("1".into()),
                audio_path: Some(dummy_audio.to_string_lossy().to_string()),
                storage_tier: Some("local".into()),
                file_size: Some(2048),
            })
            .unwrap();

        let covers = Arc::new(CoverFetcher::with_dir(db.covers_dir.clone()));
        let jobs = Arc::new(ImportJobs::default());
        let port = 29421u16;
        let manager = Arc::new(WebHostManager::new(true, port));
        let ctx = WebContext {
            db: Arc::clone(&db),
            covers,
            jobs,
            app: None,
            manager: Arc::clone(&manager),
        };

        let status = manager.start_or_restart(ctx.clone(), true, port).await;
        assert_eq!(status.get("running").and_then(|v| v.as_bool()), Some(true));

        let client = reqwest::Client::new();

        // 1. Test POST /__oto/invoke (`api_request` -> `/likelist`)
        let rpc_resp = client
            .post(format!("http://127.0.0.1:{}/__oto/invoke", port))
            .json(&json!({
                "cmd": "api_request",
                "args": {
                    "url": "/likelist",
                    "method": "get",
                    "params": {}
                }
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(rpc_resp.status(), 200);
        let rpc_json: Value = rpc_resp.json().await.unwrap();
        assert_eq!(rpc_json.get("ok").and_then(|v| v.as_bool()), Some(true));
        assert_eq!(
            rpc_json.pointer("/data/code").and_then(|v| v.as_i64()),
            Some(200)
        );

        // 2. Test GET /__oto/audio/<num_id> with `Range: bytes=2-7` (iOS Safari Partial Content requirement)
        let audio_resp = client
            .get(format!("http://127.0.0.1:{}/__oto/audio/{}", port, num_id))
            .header("Range", "bytes=2-7")
            .send()
            .await
            .unwrap();
        assert_eq!(audio_resp.status(), 206);
        assert_eq!(
            audio_resp
                .headers()
                .get("content-range")
                .and_then(|v| v.to_str().ok()),
            Some("bytes 2-7/2048")
        );
        let chunk = audio_resp.bytes().await.unwrap();
        assert_eq!(&chunk[..], b"234567");

        // Stop server and clean up, restoring previous user kv settings
        let _ = manager.start_or_restart(ctx, false, port).await;
        db.set_kv(
            "web_host_enabled",
            prev_enabled.as_deref().unwrap_or("true"),
        );
        db.set_kv(
            "web_host_port",
            prev_port.as_deref().unwrap_or(&DEFAULT_WEB_PORT.to_string()),
        );
        if let Ok(conn) = db.conn.lock() {
            let _ = conn.execute(
                "DELETE FROM tracks WHERE num_id = ?1",
                rusqlite::params![num_id],
            );
        }
        let _ = std::fs::remove_dir_all(&temp_root);
    }
}
