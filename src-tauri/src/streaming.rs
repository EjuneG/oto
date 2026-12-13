use crate::db::Database;
use crate::providers::{build_client_with_timeout, build_direct_client};
use crate::stream_resolver::{has_streamable_header, ResolvedStream, DEFAULT_RANGE_CHUNK_BYTES};
use crate::ytdlp::{
    find_ffmpeg, write_clean_tags_with_ffmpeg_cancellable, CancelToken, CANCELLED_ERR_PREFIX,
};
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI64, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Duration;
use symphonia::core::io::MediaSource;
use tokio::sync::watch;

pub const STREAM_URI_PREFIX: &str = "otostream://";
const STREAM_READY_MIN_BYTES: u64 = 32 * 1024; // 32 KiB threshold for fast progressive playback
const HEADER_PROBE_LIMIT: usize = 64 * 1024; // 64 KiB top-level MP4 box scan window
const READER_WAIT_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone)]
pub enum StreamPhase {
    Downloading,
    DownloadedRaw(PathBuf),
    Archived(PathBuf),
    Failed(String),
    Cancelled,
}

#[derive(Debug, Clone)]
pub enum StreamReadiness {
    Pending,
    Streamable,
    Archived(PathBuf),
    Failed(String),
    Cancelled,
}

#[derive(Debug, Clone)]
pub struct ArchiveMeta {
    pub title: String,
    pub artist: String,
    pub album: String,
}

pub struct StreamSession {
    pub stream_id: String,
    pub num_id: i64,
    pub part_path: PathBuf,
    pub ext: String,
    pub duration_ms: AtomicI64,
    pub downloaded_bytes: AtomicU64,
    pub content_length: AtomicU64,
    pub active_readers: AtomicUsize,
    pub cancel: CancelToken,
    phase: Mutex<StreamPhase>,
    data_cv: Condvar,
    ready_tx: watch::Sender<StreamReadiness>,
    ready_rx: watch::Receiver<StreamReadiness>,
    part_cleaned: Mutex<bool>,
}

impl StreamSession {
    fn new(
        stream_id: String,
        num_id: i64,
        part_path: PathBuf,
        ext: String,
        duration_ms: i64,
        content_length: u64,
        cancel: CancelToken,
    ) -> Arc<Self> {
        let (ready_tx, ready_rx) = watch::channel(StreamReadiness::Pending);
        Arc::new(Self {
            stream_id,
            num_id,
            part_path,
            ext,
            duration_ms: AtomicI64::new(duration_ms),
            downloaded_bytes: AtomicU64::new(0),
            content_length: AtomicU64::new(content_length),
            active_readers: AtomicUsize::new(0),
            cancel,
            phase: Mutex::new(StreamPhase::Downloading),
            data_cv: Condvar::new(),
            ready_tx,
            ready_rx,
            part_cleaned: Mutex::new(false),
        })
    }

    pub fn stream_uri(&self) -> String {
        format!("{}{}", STREAM_URI_PREFIX, self.stream_id)
    }

    pub fn phase(&self) -> StreamPhase {
        self.phase
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
    }

    /// Returns a seekable local file path if download has already finished (preferring archived M4A).
    pub fn completed_local_path(&self) -> Option<PathBuf> {
        match self.phase() {
            StreamPhase::Archived(p) if p.exists() => Some(p),
            StreamPhase::DownloadedRaw(p) if p.exists() => Some(p),
            _ => None,
        }
    }

    /// Blocks synchronously (on a helper thread, never the audio callback thread) until the
    /// session finishes downloading (Archived or DownloadedRaw) or fails/cancels.
    pub fn wait_for_complete_path_blocking(&self, timeout: Duration) -> Option<PathBuf> {
        let deadline = std::time::Instant::now() + timeout;
        let mut guard = self.phase.lock().unwrap_or_else(|p| p.into_inner());
        loop {
            match &*guard {
                StreamPhase::Archived(p) if p.exists() => return Some(p.clone()),
                StreamPhase::DownloadedRaw(p) if p.exists() => return Some(p.clone()),
                StreamPhase::Failed(_) | StreamPhase::Cancelled => return None,
                _ => {
                    let now = std::time::Instant::now();
                    if now >= deadline {
                        return None;
                    }
                    let rem = deadline.saturating_duration_since(now);
                    let (g, res) = self
                        .data_cv
                        .wait_timeout(guard, rem)
                        .unwrap_or_else(|p| p.into_inner());
                    guard = g;
                    if res.timed_out() {
                        return match &*guard {
                            StreamPhase::Archived(p) if p.exists() => Some(p.clone()),
                            StreamPhase::DownloadedRaw(p) if p.exists() => Some(p.clone()),
                            _ => None,
                        };
                    }
                }
            }
        }
    }

    pub fn subscribe_readiness(&self) -> watch::Receiver<StreamReadiness> {
        self.ready_rx.clone()
    }

    fn set_phase(&self, new_phase: StreamPhase) {
        {
            let mut guard = self.phase.lock().unwrap_or_else(|p| p.into_inner());
            *guard = new_phase;
        }
        self.data_cv.notify_all();
    }

    fn mark_streamable(&self) {
        let cur = self.ready_rx.borrow().clone();
        if matches!(cur, StreamReadiness::Pending) {
            let _ = self.ready_tx.send(StreamReadiness::Streamable);
        }
    }

    fn mark_archived(&self, path: PathBuf) {
        self.set_phase(StreamPhase::Archived(path.clone()));
        let _ = self.ready_tx.send(StreamReadiness::Archived(path));
        self.try_cleanup_part();
    }

    fn mark_failed(&self, msg: String) {
        self.set_phase(StreamPhase::Failed(msg.clone()));
        let _ = self.ready_tx.send(StreamReadiness::Failed(msg));
        self.try_cleanup_part();
    }

    fn mark_cancelled(&self) {
        self.set_phase(StreamPhase::Cancelled);
        let _ = self.ready_tx.send(StreamReadiness::Cancelled);
        self.try_cleanup_part();
    }

    /// Windows-safe cleanup: only deletes `.part` once no audio reader holds an open handle
    /// AND the download is no longer actively needed (Archived / Failed / Cancelled).
    pub fn try_cleanup_part(&self) {
        if self.active_readers.load(Ordering::Acquire) > 0 {
            return;
        }
        let can_remove = matches!(
            self.phase(),
            StreamPhase::Archived(_) | StreamPhase::Failed(_) | StreamPhase::Cancelled
        );
        if !can_remove {
            return;
        }
        let mut cleaned = self.part_cleaned.lock().unwrap_or_else(|p| p.into_inner());
        if *cleaned {
            return;
        }
        *cleaned = true;
        let _ = fs::remove_file(&self.part_path);
    }
}

/// Non-seekable progressive `MediaSource` backed by a write-through `.part` file.
///
/// Crucially reports `is_seekable() == false` and `byte_len() == None` so Symphonia's
/// `IsoMp4Reader` breaks immediately after reading `ftyp + moov + sidx` (4-8 KiB)
/// instead of scanning 60-96% of the entire file to EOF.
pub struct ProgressiveStreamSource {
    session: Arc<StreamSession>,
    file: File,
    pos: u64,
}

impl ProgressiveStreamSource {
    pub fn open(session: Arc<StreamSession>) -> Result<Self, String> {
        session.active_readers.fetch_add(1, Ordering::AcqRel);
        match File::open(&session.part_path) {
            Ok(file) => Ok(Self {
                session,
                file,
                pos: 0,
            }),
            Err(e) => {
                session.active_readers.fetch_sub(1, Ordering::AcqRel);
                session.try_cleanup_part();
                Err(format!("Failed to open progressive stream file: {}", e))
            }
        }
    }
}

impl Drop for ProgressiveStreamSource {
    fn drop(&mut self) {
        self.session.active_readers.fetch_sub(1, Ordering::AcqRel);
        self.session.try_cleanup_part();
    }
}

impl Read for ProgressiveStreamSource {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        loop {
            let avail = self.session.downloaded_bytes.load(Ordering::Acquire);
            if self.pos < avail {
                let to_read = ((avail - self.pos) as usize).min(buf.len());
                let n = self.file.read(&mut buf[..to_read])?;
                if n > 0 {
                    self.pos += n as u64;
                    return Ok(n);
                }
                // File length lagged behind atomic counter briefly; re-seek to self.pos and retry
                let _ = self.file.seek(SeekFrom::Start(self.pos));
            }

            let guard = self
                .session
                .phase
                .lock()
                .unwrap_or_else(|p| p.into_inner());

            // Re-check after acquiring lock to avoid lost wakeups
            let avail_after = self.session.downloaded_bytes.load(Ordering::Acquire);
            if self.pos < avail_after {
                drop(guard);
                continue;
            }

            match &*guard {
                StreamPhase::DownloadedRaw(_) | StreamPhase::Archived(_) => {
                    return Ok(0); // Clean EOF
                }
                StreamPhase::Cancelled => {
                    return Err(io::Error::new(
                        io::ErrorKind::Interrupted,
                        "stream cancelled",
                    ));
                }
                StreamPhase::Failed(msg) => {
                    return Err(io::Error::new(io::ErrorKind::BrokenPipe, msg.clone()));
                }
                StreamPhase::Downloading => {
                    let (_g, wait_res) = self
                        .session
                        .data_cv
                        .wait_timeout(guard, READER_WAIT_TIMEOUT)
                        .unwrap_or_else(|p| p.into_inner());
                    if wait_res.timed_out() {
                        let avail_now = self.session.downloaded_bytes.load(Ordering::Acquire);
                        if self.pos >= avail_now {
                            return Err(io::Error::new(
                                io::ErrorKind::TimedOut,
                                "progressive stream read timed out",
                            ));
                        }
                    }
                }
            }
        }
    }
}

impl Seek for ProgressiveStreamSource {
    fn seek(&mut self, _pos: SeekFrom) -> io::Result<u64> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "ProgressiveStreamSource is non-seekable during initial download",
        ))
    }
}

impl MediaSource for ProgressiveStreamSource {
    fn is_seekable(&self) -> bool {
        false
    }

    fn byte_len(&self) -> Option<u64> {
        None
    }
}

struct StreamRegistry {
    by_track: HashMap<i64, Arc<StreamSession>>,
    by_id: HashMap<String, Arc<StreamSession>>,
}

static STREAM_REGISTRY: OnceLock<Mutex<StreamRegistry>> = OnceLock::new();
static STREAM_NONCE: AtomicU64 = AtomicU64::new(1);

fn registry() -> &'static Mutex<StreamRegistry> {
    STREAM_REGISTRY.get_or_init(|| {
        Mutex::new(StreamRegistry {
            by_track: HashMap::new(),
            by_id: HashMap::new(),
        })
    })
}

pub fn get_stream_session(stream_id: &str) -> Option<Arc<StreamSession>> {
    let guard = registry().lock().unwrap_or_else(|p| p.into_inner());
    guard.by_id.get(stream_id).cloned()
}

pub fn get_active_session_for_track(num_id: i64) -> Option<Arc<StreamSession>> {
    let guard = registry().lock().unwrap_or_else(|p| p.into_inner());
    guard
        .by_track
        .get(&num_id)
        .filter(|s| {
            !s.cancel.is_cancelled()
                && !matches!(s.phase(), StreamPhase::Failed(_) | StreamPhase::Cancelled)
        })
        .cloned()
}

fn parse_staging_pid(file_name: &str) -> Option<u32> {
    let stem = file_name.split('.').next()?;
    let mut parts = stem.split('-');
    let _num_id = parts.next()?;
    let pid_str = parts.next()?;
    let _nonce = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    pid_str.parse::<u32>().ok().filter(|&pid| pid > 0)
}

/// Remove stale temporary staging files left behind by a previous process crash
/// without deleting live `.part`/`.final` files owned by another running Oto process.
pub fn cleanup_staging_dir(base_dir: &Path) {
    let staging = base_dir.join("audio").join(".staging");
    let Ok(entries) = fs::read_dir(&staging) else {
        return;
    };
    let my_pid = std::process::id();
    let now = std::time::SystemTime::now();
    const STALE_FALLBACK_AGE: Duration = Duration::from_secs(600);

    for entry in entries.flatten() {
        let p = entry.path();
        if !p.is_file() {
            continue;
        }
        let file_name = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if let Some(pid) = parse_staging_pid(file_name) {
            if pid == my_pid {
                continue;
            }
            #[cfg(target_os = "linux")]
            if Path::new(&format!("/proc/{}", pid)).exists() {
                continue;
            }
            #[cfg(not(target_os = "linux"))]
            {
                let is_recent = p
                    .metadata()
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .and_then(|mt| now.duration_since(mt).ok())
                    .map(|age| age < STALE_FALLBACK_AGE)
                    .unwrap_or(false);
                if is_recent {
                    continue;
                }
            }
        } else {
            let is_recent = p
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|mt| now.duration_since(mt).ok())
                .map(|age| age < STALE_FALLBACK_AGE)
                .unwrap_or(false);
            if is_recent {
                continue;
            }
        }
        let _ = fs::remove_file(p);
    }
}

fn parse_content_range_total(header_val: &str) -> Option<u64> {
    // Format: "bytes 0-10485759/3567890"
    let slash = header_val.rfind('/')?;
    let total_str = header_val[slash + 1..].trim();
    if total_str == "*" {
        return None;
    }
    total_str.parse::<u64>().ok()
}

/// Start a write-through HTTP Range streaming download session and background archive pipeline.
///
/// The returned `Arc<StreamSession>` becomes `StreamReadiness::Streamable` as soon as 32 KiB
/// (and a valid streamable header) is written to `.staging/{num_id}-{nonce}.part`, while the
/// background task finishes downloading and atomically archives a standard `+faststart` M4A
/// into `audio/cache/` or `audio/library/` via `db.attach_audio_file`.
pub fn start_stream_session(
    db: Arc<Database>,
    num_id: i64,
    stream: ResolvedStream,
    meta: ArchiveMeta,
    proxy: Option<String>,
    cancel: CancelToken,
) -> Result<Arc<StreamSession>, String> {
    let staging_dir = db.base_dir.join("audio").join(".staging");
    fs::create_dir_all(&staging_dir).map_err(|e| format!("create .staging failed: {}", e))?;

    let nonce = STREAM_NONCE.fetch_add(1, Ordering::AcqRel);
    let stream_id = format!("{}-{}-{}", num_id, std::process::id(), nonce);
    let part_path = staging_dir.join(format!("{}.part", stream_id));

    // Pre-create `.part` so `ProgressiveStreamSource::open` always sees the file immediately
    OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&part_path)
        .map_err(|e| format!("create .part failed: {}", e))?;

    let session = StreamSession::new(
        stream_id.clone(),
        num_id,
        part_path,
        stream.ext.clone(),
        stream.duration_ms.unwrap_or(0),
        stream.content_length.unwrap_or(0),
        cancel.clone(),
    );

    {
        let mut reg = registry().lock().unwrap_or_else(|p| p.into_inner());
        // Prune dead sessions to keep map compact
        if reg.by_id.len() > 64 {
            reg.by_id.retain(|_, s| {
                s.active_readers.load(Ordering::Acquire) > 0
                    || matches!(s.phase(), StreamPhase::Downloading | StreamPhase::DownloadedRaw(_))
            });
        }
        reg.by_track.insert(num_id, session.clone());
        reg.by_id.insert(stream_id.clone(), session.clone());
    }

    let session_bg = session.clone();
    tokio::spawn(async move {
        run_stream_download_and_archive(db, session_bg, stream, meta, proxy).await;
    });

    Ok(session)
}

async fn run_stream_download_and_archive(
    db: Arc<Database>,
    session: Arc<StreamSession>,
    stream: ResolvedStream,
    meta: ArchiveMeta,
    proxy: Option<String>,
) {
    let client = if stream.prefer_no_proxy {
        build_direct_client(30)
    } else {
        build_client_with_timeout(proxy.as_deref(), 30)
    };

    let mut urls = Vec::with_capacity(1 + stream.backup_urls.len());
    urls.push(stream.url.clone());
    urls.extend(stream.backup_urls.iter().cloned());

    let chunk_size = if stream.range_chunk_bytes > 0 {
        stream.range_chunk_bytes
    } else {
        DEFAULT_RANGE_CHUNK_BYTES
    };

    let mut writer = match OpenOptions::new()
        .write(true)
        .truncate(true)
        .open(&session.part_path)
    {
        Ok(f) => f,
        Err(e) => {
            session.mark_failed(format!("open .part writer failed: {}", e));
            cleanup_registry_track(&session);
            return;
        }
    };

    let mut offset: u64 = 0;
    let mut total_len: Option<u64> = stream.content_length.filter(|&v| v > 0);
    let mut head_buf: Vec<u8> = Vec::with_capacity(HEADER_PROBE_LIMIT);
    let mut header_checked = false;
    let mut streamable_ok = false;
    let mut url_idx: usize = 0;
    let mut retries: usize = 0;

    'download: loop {
        if session.cancel.is_cancelled() {
            drop(writer);
            session.mark_cancelled();
            cleanup_registry_track(&session);
            return;
        }

        if let Some(total) = total_len {
            if offset >= total {
                break 'download;
            }
        }

        let current_url = &urls[url_idx % urls.len()];
        let range_end = match total_len {
            Some(total) => (offset + chunk_size - 1).min(total.saturating_sub(1)),
            None => offset + chunk_size - 1,
        };

        let mut req = client
            .get(current_url)
            .header("Range", format!("bytes={}-{}", offset, range_end));
        for (k, v) in &stream.headers {
            req = req.header(k.as_str(), v.as_str());
        }

        let resp_res = tokio::select! {
            biased;
            _ = session.cancel.cancelled() => {
                drop(writer);
                session.mark_cancelled();
                cleanup_registry_track(&session);
                return;
            }
            r = req.send() => r,
        };

        let mut resp = match resp_res {
            Ok(r) if r.status().is_success() || r.status().as_u16() == 206 => r,
            Ok(r) => {
                let status = r.status();
                if retries < 2 {
                    retries += 1;
                    if urls.len() > 1 {
                        url_idx += 1;
                    }
                    tokio::time::sleep(Duration::from_millis(120)).await;
                    continue 'download;
                }
                drop(writer);
                session.mark_failed(format!("Stream HTTP {} ({})", status, stream.source_tag));
                cleanup_registry_track(&session);
                return;
            }
            Err(e) => {
                if retries < 2 {
                    retries += 1;
                    if urls.len() > 1 {
                        url_idx += 1;
                    }
                    tokio::time::sleep(Duration::from_millis(120)).await;
                    continue 'download;
                }
                drop(writer);
                session.mark_failed(format!("Stream network error: {}", e));
                cleanup_registry_track(&session);
                return;
            }
        };

        let status_code = resp.status().as_u16();
        if status_code == 206 {
            if let Some(cr) = resp
                .headers()
                .get(reqwest::header::CONTENT_RANGE)
                .and_then(|v| v.to_str().ok())
            {
                if let Some(t) = parse_content_range_total(cr) {
                    total_len = Some(t);
                    session.content_length.store(t, Ordering::Release);
                }
            }
        } else if status_code == 200 {
            if offset > 0 {
                // Server ignored Range on a retry; restart cleanly from 0
                offset = 0;
                head_buf.clear();
                let _ = writer.set_len(0);
                let _ = writer.seek(SeekFrom::Start(0));
                session.downloaded_bytes.store(0, Ordering::Release);
            }
            if let Some(cl) = resp.content_length().filter(|&v| v > 0) {
                total_len = Some(cl);
                session.content_length.store(cl, Ordering::Release);
            }
        }

        let mut chunk_bytes_read: u64 = 0;
        let mut chunk_errored = false;

        loop {
            let next_chunk = tokio::select! {
                biased;
                _ = session.cancel.cancelled() => {
                    drop(writer);
                    session.mark_cancelled();
                    cleanup_registry_track(&session);
                    return;
                }
                c = resp.chunk() => c,
            };

            match next_chunk {
                Ok(Some(bytes)) => {
                    if bytes.is_empty() {
                        continue;
                    }
                    if let Err(e) = writer.write_all(&bytes) {
                        drop(writer);
                        session.mark_failed(format!("write .part failed: {}", e));
                        cleanup_registry_track(&session);
                        return;
                    }
                    let n = bytes.len() as u64;
                    offset += n;
                    chunk_bytes_read += n;
                    session.downloaded_bytes.store(offset, Ordering::Release);
                    session.data_cv.notify_all();

                    if !header_checked {
                        let need = HEADER_PROBE_LIMIT.saturating_sub(head_buf.len());
                        if need > 0 {
                            let take = need.min(bytes.len());
                            head_buf.extend_from_slice(&bytes[..take]);
                        }
                        if offset >= STREAM_READY_MIN_BYTES || head_buf.len() >= HEADER_PROBE_LIMIT {
                            if has_streamable_header(&head_buf, &stream.ext) {
                                header_checked = true;
                                streamable_ok = true;
                                let _ = writer.flush();
                                session.mark_streamable();
                            } else if head_buf.len() >= HEADER_PROBE_LIMIT {
                                header_checked = true;
                                streamable_ok = false;
                            }
                        }
                    }
                }
                Ok(None) => break,
                Err(e) => {
                    chunk_errored = true;
                    if retries < 2 {
                        retries += 1;
                        if urls.len() > 1 {
                            url_idx += 1;
                        }
                        let _ = writer.flush();
                        tokio::time::sleep(Duration::from_millis(120)).await;
                        break;
                    }
                    drop(writer);
                    session.mark_failed(format!("Stream read error: {}", e));
                    cleanup_registry_track(&session);
                    return;
                }
            }
        }

        if chunk_errored {
            continue 'download;
        }

        // If the server returned 200 OK (full body) or fewer bytes than requested range, we hit EOF
        if status_code == 200 {
            break 'download;
        }
        if let Some(total) = total_len {
            if offset >= total {
                break 'download;
            }
        }
        let expected_range_len = range_end.saturating_sub(offset - chunk_bytes_read) + 1;
        if chunk_bytes_read == 0 || chunk_bytes_read < expected_range_len {
            break 'download;
        }
    }

    let _ = writer.flush();
    drop(writer);

    if offset < 128 {
        session.mark_failed("Stream download produced empty audio".into());
        cleanup_registry_track(&session);
        return;
    }

    // Small file (<32KB) that finished before triggering header probe
    if !header_checked && has_streamable_header(&head_buf, &stream.ext) {
        streamable_ok = true;
    }
    if streamable_ok {
        session.mark_streamable();
    }

    // Transition to DownloadedRaw so any in-progress Seek immediately upgrades to Seekable
    session.set_phase(StreamPhase::DownloadedRaw(session.part_path.clone()));

    // Background archival into an independent file (Windows-safe: never rename/delete `.part` while readers hold it)
    let staging_dir = db.base_dir.join("audio").join(".staging");
    let final_staging = staging_dir.join(format!("{}.final.{}", session.stream_id, stream.ext));

    let archive_input = if let Some((ff_exe, _)) = find_ffmpeg().await {
        // Always faststart-remux DASH fMP4 (and tag cleanly) into an independent file for iOS Safari / Web Host compatibility
        match write_clean_tags_with_ffmpeg_cancellable(
            &ff_exe,
            &session.part_path,
            &final_staging,
            &meta.title,
            &meta.artist,
            &meta.album,
            Some(&session.cancel),
        )
        .await
        {
            Some(tagged_path) => tagged_path,
            None => {
                if session.cancel.is_cancelled() {
                    let _ = fs::remove_file(&final_staging);
                    session.mark_cancelled();
                    cleanup_registry_track(&session);
                    return;
                }
                // Fallback to independent copy if ffmpeg failed
                if fs::copy(&session.part_path, &final_staging).is_ok() {
                    final_staging.clone()
                } else {
                    session.mark_failed("Failed to stage independent archive copy".into());
                    cleanup_registry_track(&session);
                    return;
                }
            }
        }
    } else if fs::copy(&session.part_path, &final_staging).is_ok() {
        final_staging.clone()
    } else {
        session.mark_failed("Failed to copy stream for archival".into());
        cleanup_registry_track(&session);
        return;
    };

    let dur_opt = {
        let d = session.duration_ms.load(Ordering::Acquire);
        if d > 0 { Some(d) } else { None }
    };

    match db.attach_audio_file(session.num_id, &archive_input, dur_opt, false) {
        Ok(saved_path) => {
            let _ = fs::remove_file(&final_staging);
            session.mark_archived(saved_path);
        }
        Err(e) => {
            let _ = fs::remove_file(&final_staging);
            session.mark_failed(format!("attach_audio_file failed: {}", e));
        }
    }
    cleanup_registry_track(&session);
}

fn cleanup_registry_track(session: &StreamSession) {
    let mut reg = registry().lock().unwrap_or_else(|p| p.into_inner());
    if let Some(cur) = reg.by_track.get(&session.num_id) {
        if cur.stream_id == session.stream_id {
            reg.by_track.remove(&session.num_id);
        }
    }
}

/// Wait on a `StreamSession` according to caller needs:
/// - `wait_for_archive == false` (Desktop foreground): returns as soon as 32KB streamable OR Archived!
/// - `wait_for_archive == true` (Web Host / Preload): waits until full `Archived(path)` M4A is ready.
pub async fn await_session_ready(
    session: &Arc<StreamSession>,
    wait_for_archive: bool,
    cancel: &CancelToken,
) -> Result<(String, bool), String> {
    let mut rx = session.subscribe_readiness();
    loop {
        let state = rx.borrow().clone();
        match state {
            StreamReadiness::Archived(p) => {
                return Ok((p.to_string_lossy().to_string(), false));
            }
            StreamReadiness::Streamable if !wait_for_archive => {
                return Ok((session.stream_uri(), true));
            }
            StreamReadiness::Failed(msg) => return Err(msg),
            StreamReadiness::Cancelled => {
                return Err(format!("{} superseded by newer track", CANCELLED_ERR_PREFIX));
            }
            _ => {}
        }

        tokio::select! {
            biased;
            _ = cancel.cancelled() => {
                return Err(format!("{} superseded by newer track", CANCELLED_ERR_PREFIX));
            }
            changed = rx.changed() => {
                if changed.is_err() {
                    return Err("Stream session closed unexpectedly".into());
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_staging_pid_parsing_and_safe_cleanup() {
        let my_pid = std::process::id();
        assert_eq!(
            parse_staging_pid(&format!("12345-{}-1.part", my_pid)),
            Some(my_pid)
        );
        assert_eq!(
            parse_staging_pid(&format!("12345-{}-7.final.m4a", my_pid)),
            Some(my_pid)
        );
        assert_eq!(parse_staging_pid("12345-1.part"), None);

        let temp_root =
            std::env::temp_dir().join(format!("oto-staging-cleanup-{}", crate::db::now_ms()));
        let staging = temp_root.join("audio").join(".staging");
        fs::create_dir_all(&staging).unwrap();

        let live_file = staging.join(format!("111-{}-1.part", my_pid));
        let dead_file = staging.join("222-99999999-1.part");
        let fresh_legacy = staging.join("333-1.part");
        fs::write(&live_file, b"live").unwrap();
        fs::write(&dead_file, b"dead").unwrap();
        fs::write(&fresh_legacy, b"fresh").unwrap();

        cleanup_staging_dir(&temp_root);

        assert!(live_file.exists(), "live process staging file must survive");
        assert!(
            fresh_legacy.exists(),
            "recent legacy staging file must survive"
        );
        #[cfg(target_os = "linux")]
        assert!(!dead_file.exists(), "dead PID staging file should be removed");

        let _ = fs::remove_dir_all(&temp_root);
    }
}
