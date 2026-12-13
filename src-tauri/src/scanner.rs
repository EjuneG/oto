use crate::db::{
    to_num_id, Database, LocalTrackBatchItem, LocalTrackFingerprint, BLANK_COVER_URL,
};
use lofty::file::{AudioFile, TaggedFileExt};
use lofty::probe::Probe;
use lofty::tag::{Accessor, ItemKey};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::UNIX_EPOCH;
use tokio::process::Command;

const SUPPORTED_EXTS: &[&str] = &["flac", "mp3", "m4a", "aac", "ogg", "wav"];
const DB_BATCH_CHUNK_SIZE: usize = 2_500;

/// 64-bit FNV-1a hash for cover artwork byte streams.
pub fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &byte in bytes {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

/// Native directory picker using zenity/kdialog on Linux or FolderBrowserDialog on Windows.
pub async fn pick_music_folder() -> Option<String> {
    #[cfg(windows)]
    {
        let mut cmd = Command::new("powershell");
        cmd.creation_flags(0x08000000);
        if let Ok(output) = cmd
            .args([
                "-NoProfile",
                "-Sta",
                "-Command",
                "Add-Type -AssemblyName System.Windows.Forms; $f = New-Object System.Windows.Forms.FolderBrowserDialog; $f.Description = 'Select Folder'; if ($f.ShowDialog() -eq 'OK') { [Console]::Out.Write($f.SelectedPath) }",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output()
            .await
        {
            if output.status.success() {
                let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
                if !path.is_empty() {
                    return Some(path);
                }
            }
        }
        return None;
    }

    #[cfg(not(windows))]
    {
        // 1. Try zenity first (standard on GNOME / Ubuntu / Pop!_OS)
        if let Ok(output) = Command::new("zenity")
            .args([
                "--file-selection",
                "--directory",
                "--title=Select Music Folder",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output()
            .await
        {
            if output.status.success() {
                let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
                if !path.is_empty() {
                    return Some(path);
                }
            }
        }

        // 2. Fallback to kdialog (KDE Plasma)
        if let Ok(output) = Command::new("kdialog")
            .args(["--getexistingdirectory", "--title", "Select Music Folder"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .output()
            .await
        {
            if output.status.success() {
                let path = String::from_utf8_lossy(&output.stdout).trim().to_string();
                if !path.is_empty() {
                    return Some(path);
                }
            }
        }

        None
    }
}

/// Expand leading `~/` into the user's home directory path.
pub fn expand_tilde(path: &str) -> PathBuf {
    let trimmed = path.trim();
    if trimmed.starts_with("~/") || trimmed == "~" {
        if let Some(home) = dirs::home_dir() {
            if trimmed == "~" {
                return home;
            }
            return home.join(&trimmed[2..]);
        }
    }
    PathBuf::from(trimmed)
}

#[inline]
fn is_supported_audio_ext(ext: &OsStr) -> bool {
    let Some(s) = ext.to_str() else {
        return false;
    };
    SUPPORTED_EXTS.iter().any(|e| s.eq_ignore_ascii_case(e))
}

#[inline]
fn is_lrc_ext(ext: &OsStr) -> bool {
    #[cfg(windows)]
    {
        ext.to_str()
            .map(|s| s.eq_ignore_ascii_case("lrc"))
            .unwrap_or(false)
    }
    #[cfg(not(windows))]
    {
        ext == OsStr::new("lrc")
    }
}

#[inline]
fn dir_cover_priority(name: &OsStr) -> Option<(usize, &'static str)> {
    let s = name.to_str()?;
    match s {
        "cover.jpg" => Some((0, "jpg")),
        "cover.png" => Some((1, "png")),
        "folder.jpg" => Some((2, "jpg")),
        "folder.png" => Some((3, "png")),
        _ => None,
    }
}

#[inline]
fn mtime_ms_and_ns(meta: &fs::Metadata) -> (i64, i128) {
    match meta.modified() {
        Ok(st) => match st.duration_since(UNIX_EPOCH) {
            Ok(d) => (d.as_millis() as i64, d.as_nanos() as i128),
            Err(e) => {
                let d = e.duration();
                (-(d.as_millis() as i64), -(d.as_nanos() as i128))
            }
        },
        Err(_) => (0, 0),
    }
}

#[inline]
fn compute_dir_cover_sig(slot_idx: usize, mtime_ns: i128, size: u64) -> u64 {
    let mut buf = [0u8; 25];
    buf[0] = (slot_idx as u8).wrapping_add(1);
    buf[1..17].copy_from_slice(&mtime_ns.to_le_bytes());
    buf[17..25].copy_from_slice(&size.to_le_bytes());
    fnv1a64(&buf)
}

#[inline]
fn compute_aux_sig(
    file_mtime_ns: i128,
    dir_cover_sig: u64,
    has_lrc: bool,
    lrc_mtime_ns: i128,
    lrc_size: u64,
) -> i64 {
    let mut buf = [0u8; 49];
    buf[0..16].copy_from_slice(&file_mtime_ns.to_le_bytes());
    buf[16..24].copy_from_slice(&dir_cover_sig.to_le_bytes());
    buf[24] = if has_lrc { 1 } else { 0 };
    buf[25..41].copy_from_slice(&lrc_mtime_ns.to_le_bytes());
    buf[41..49].copy_from_slice(&lrc_size.to_le_bytes());
    let h = fnv1a64(&buf);
    if h == 0 {
        1
    } else {
        h as i64
    }
}

/// Directory-level external cover cache shared across all pending tracks in the same folder.
/// Ensures `cover.jpg`/`cover.png`/`folder.jpg`/`folder.png` is read, hashed, and persisted at most ONCE.
struct DirCoverSlot {
    path: PathBuf,
    ext: &'static str,
    resolved: OnceLock<Option<String>>,
}

impl DirCoverSlot {
    fn new(path: PathBuf, ext: &'static str) -> Self {
        Self {
            path,
            ext,
            resolved: OnceLock::new(),
        }
    }

    fn resolve(
        &self,
        covers_dir: &Path,
        local_seen: &mut HashSet<String>,
        shared_seen: &Mutex<HashSet<String>>,
    ) -> Option<&str> {
        self.resolved
            .get_or_init(|| {
                let bytes = fs::read(&self.path).ok()?;
                if bytes.is_empty() {
                    return None;
                }
                let hash = fnv1a64(&bytes);
                let filename = format!("{:016x}.{}", hash, self.ext);
                persist_cover_dedup(covers_dir, &filename, &bytes, local_seen, shared_seen);
                Some(format!("otocover://localhost/{}", filename))
            })
            .as_deref()
    }
}

fn persist_cover_dedup(
    covers_dir: &Path,
    filename: &str,
    bytes: &[u8],
    local_seen: &mut HashSet<String>,
    shared_seen: &Mutex<HashSet<String>>,
) {
    if local_seen.contains(filename) {
        return;
    }
    let should_check_disk = {
        let mut guard = shared_seen.lock().unwrap_or_else(|p| p.into_inner());
        guard.insert(filename.to_string())
    };
    if should_check_disk {
        let target = covers_dir.join(filename);
        if !target.exists() {
            let _ = fs::write(&target, bytes);
        }
    }
    local_seen.insert(filename.to_string());
}

struct PendingTrack {
    path: PathBuf,
    canonical_str: String,
    file_size: i64,
    file_mtime_ms: i64,
    scan_aux_sig: i64,
    lrc_path: Option<PathBuf>,
    dir_cover: Option<Arc<DirCoverSlot>>,
}

struct DirWalkOutput {
    subdirs: Vec<PathBuf>,
    pending: Vec<PendingTrack>,
    unchanged_count: usize,
}

/// Inspect a single canonical directory in one `read_dir` pass:
/// discovers subdirectories, audio files, sibling `.lrc` map, and highest-priority external cover,
/// then O(stat)-skips any unchanged tracks matching `existing_fps`.
fn scan_single_dir(
    dir: &Path,
    existing_fps: &HashMap<String, LocalTrackFingerprint>,
) -> DirWalkOutput {
    let mut out = DirWalkOutput {
        subdirs: Vec::new(),
        pending: Vec::new(),
        unchanged_count: 0,
    };

    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return out,
    };

    let mut audio_entries: Vec<(fs::DirEntry, PathBuf)> = Vec::new();
    let mut lrc_entries: Option<HashMap<OsString, (fs::DirEntry, PathBuf)>> = None;
    let mut cover_candidates: [Option<(fs::DirEntry, PathBuf, &'static str)>; 4] =
        [None, None, None, None];

    for entry_res in entries {
        let entry = match entry_res {
            Ok(e) => e,
            Err(_) => continue,
        };

        let file_name = entry.file_name();
        if file_name.as_encoded_bytes().starts_with(b".") {
            continue;
        }

        let file_type = match entry.file_type() {
            Ok(ft) => ft,
            Err(_) => continue,
        };

        let path = entry.path();
        if file_type.is_dir() {
            out.subdirs.push(path);
            continue;
        }

        if !file_type.is_file() {
            continue;
        }

        if let Some((slot_idx, ext)) = dir_cover_priority(&file_name) {
            cover_candidates[slot_idx] = Some((entry, path, ext));
            continue;
        }

        if let Some(ext) = path.extension() {
            if is_supported_audio_ext(ext) {
                audio_entries.push((entry, path));
            } else if is_lrc_ext(ext) {
                if let Some(stem) = path.file_stem() {
                    lrc_entries
                        .get_or_insert_with(HashMap::new)
                        .insert(stem.to_os_string(), (entry, path));
                }
            }
        }
    }

    if audio_entries.is_empty() {
        return out;
    }

    // Resolve directory external cover metadata ONCE per directory in exact precedence order.
    let mut dir_cover_sig: u64 = 0;
    let mut dir_cover_slot: Option<Arc<DirCoverSlot>> = None;
    for (slot_idx, cand_opt) in cover_candidates.into_iter().enumerate() {
        if let Some((cand_entry, cand_path, ext)) = cand_opt {
            if let Ok(meta) = cand_entry.metadata() {
                let sz = meta.len();
                if sz > 0 {
                    let (_, mtime_ns) = mtime_ms_and_ns(&meta);
                    dir_cover_sig = compute_dir_cover_sig(slot_idx, mtime_ns, sz);
                    dir_cover_slot = Some(Arc::new(DirCoverSlot::new(cand_path, ext)));
                    break;
                }
            }
        }
    }

    // Lazily stat only sibling .lrc files that actually correspond to an audio file in this dir.
    let mut lrc_meta_cache: Option<HashMap<OsString, (PathBuf, i128, u64)>> = None;

    for (entry, path) in audio_entries {
        let meta = match entry.metadata() {
            Ok(m) => m,
            Err(_) => continue,
        };
        let file_size = meta.len() as i64;
        let (file_mtime_ms, file_mtime_ns) = mtime_ms_and_ns(&meta);

        let (has_lrc, lrc_mtime_ns, lrc_size, lrc_path) = if let Some(ref mut lrcs) = lrc_entries {
            if let Some(stem) = path.file_stem() {
                if let Some((lp, lmt, lsz)) = lrc_meta_cache.as_ref().and_then(|c| c.get(stem)) {
                    (true, *lmt, *lsz, Some(lp.clone()))
                } else if let Some((lrc_entry, lp)) = lrcs.remove(stem) {
                    if let Ok(lm) = lrc_entry.metadata() {
                        let lsz = lm.len();
                        let (_, lmt) = mtime_ms_and_ns(&lm);
                        lrc_meta_cache
                            .get_or_insert_with(HashMap::new)
                            .insert(stem.to_os_string(), (lp.clone(), lmt, lsz));
                        (true, lmt, lsz, Some(lp))
                    } else {
                        (false, 0, 0, None)
                    }
                } else {
                    (false, 0, 0, None)
                }
            } else {
                (false, 0, 0, None)
            }
        } else {
            (false, 0, 0, None)
        };

        let scan_aux_sig = compute_aux_sig(
            file_mtime_ns,
            dir_cover_sig,
            has_lrc,
            lrc_mtime_ns,
            lrc_size,
        );

        let canonical_cow = path.to_string_lossy();
        if !existing_fps.is_empty() {
            if let Some(existing) = existing_fps.get(canonical_cow.as_ref()) {
                if existing.file_mtime_ms == file_mtime_ms
                    && existing.file_size == file_size
                    && existing.scan_aux_sig == scan_aux_sig
                {
                    out.unchanged_count += 1;
                    continue;
                }
            }
        }

        out.pending.push(PendingTrack {
            canonical_str: canonical_cow.into_owned(),
            path,
            file_size,
            file_mtime_ms,
            scan_aux_sig,
            lrc_path,
            dir_cover: dir_cover_slot.clone(),
        });
    }

    out
}

#[derive(Serialize)]
struct CompactArtist<'a> {
    id: &'a str,
    name: &'a str,
}

#[derive(Serialize)]
struct CompactAlbum<'a> {
    id: &'a str,
    name: &'a str,
    #[serde(rename = "picUrl")]
    pic_url: &'a str,
}

fn probe_pending_track(
    item: &PendingTrack,
    covers_dir: &Path,
    local_seen_covers: &mut HashSet<String>,
    shared_seen_covers: &Mutex<HashSet<String>>,
) -> Option<LocalTrackBatchItem> {
    let probed = Probe::open(&item.path).ok()?.read().ok()?;
    let tag = probed.primary_tag().or_else(|| probed.first_tag());
    let duration_ms = probed.properties().duration().as_millis() as i64;

    let stem_name = item
        .path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Untitled");

    let (title, artist, album, track_no, disc_no, mut embedded_lyrics) = if let Some(t) = tag {
        let title = t
            .title()
            .as_deref()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| stem_name.to_string());
        let artist = t
            .artist()
            .as_deref()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Unknown Artist".to_string());
        let album = t
            .album()
            .as_deref()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Local Audio".to_string());
        let track_no = (t.track().unwrap_or(1) as i64).max(1);
        let disc_no = t.disk().unwrap_or(1).to_string();
        let lyrics = t.get_string(&ItemKey::Lyrics).map(|s| s.to_string());
        (title, artist, album, track_no, disc_no, lyrics)
    } else {
        (
            stem_name.to_string(),
            "Unknown Artist".to_string(),
            "Local Audio".to_string(),
            1,
            "1".to_string(),
            None,
        )
    };

    // 1. Embedded cover art (with in-memory hash dedup avoiding redundant stat/write calls)
    let mut cover_url = String::new();
    if let Some(t) = tag {
        if let Some(pic) = t.pictures().first() {
            let pic_data = pic.data();
            if !pic_data.is_empty() {
                let hash = fnv1a64(pic_data);
                let ext = if pic
                    .mime_type()
                    .map(|m| m.as_str().contains("png"))
                    .unwrap_or(false)
                    || pic_data.starts_with(&[0x89, 0x50, 0x4e, 0x47])
                {
                    "png"
                } else {
                    "jpg"
                };
                let filename = format!("{:016x}.{}", hash, ext);
                persist_cover_dedup(
                    covers_dir,
                    &filename,
                    pic_data,
                    local_seen_covers,
                    shared_seen_covers,
                );
                cover_url = format!("otocover://localhost/{}", filename);
            }
        }
    }

    // 2. Fallback to directory-level cached external cover (read & hashed at most once per dir)
    if cover_url.is_empty() {
        if let Some(ref slot) = item.dir_cover {
            if let Some(resolved) =
                slot.resolve(covers_dir, local_seen_covers, shared_seen_covers)
            {
                cover_url = resolved.to_string();
            }
        }
    }

    if cover_url.is_empty() {
        cover_url = BLANK_COVER_URL.to_string();
    }

    // 3. Fallback to sibling .lrc if no embedded lyrics
    if embedded_lyrics.is_none() {
        if let Some(ref lrc_path) = item.lrc_path {
            if let Ok(content) = fs::read_to_string(lrc_path) {
                if !content.trim().is_empty() {
                    embedded_lyrics = Some(content);
                }
            }
        }
    }

    let raw_id = format!("local:{}", item.canonical_str);
    let num_id = to_num_id(&raw_id);
    let artist_id = format!("local:artist:{}", artist);
    let album_id = format!("local:album:{}::{}", album, artist);

    let artists_json = serde_json::to_string(&[CompactArtist {
        id: &artist_id,
        name: &artist,
    }])
    .unwrap_or_else(|_| "[]".to_string());

    let pic_for_json = if cover_url.is_empty() || cover_url.contains("126.net") {
        BLANK_COVER_URL
    } else {
        cover_url.as_str()
    };
    let album_json = serde_json::to_string(&CompactAlbum {
        id: &album_id,
        name: &album,
        pic_url: pic_for_json,
    })
    .unwrap_or_else(|_| "{}".to_string());

    let album_pic = if pic_for_json == BLANK_COVER_URL {
        String::new()
    } else {
        pic_for_json.trim().to_string()
    };

    Some(LocalTrackBatchItem {
        num_id,
        raw_id,
        name: title,
        artists_json,
        album_json,
        search_artists: artist,
        search_album: album,
        album_pic,
        duration_ms: if duration_ms > 0 {
            duration_ms
        } else {
            210_000
        },
        audio_path: item.canonical_str.clone(),
        file_size: item.file_size,
        file_mtime_ms: item.file_mtime_ms,
        scan_aux_sig: item.scan_aux_sig,
        track_no,
        disc_no,
        lyrics: embedded_lyrics,
    })
}

fn worker_thread_count() -> usize {
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(2, 12)
}

/// Scans a directory recursively and indexes audio tracks into SQLite.
/// Uses O(stat) fingerprint skipping on unchanged tracks, directory-level cover caching,
/// multi-threaded directory walk + `lofty` probing (`std::thread::scope`), and single-transaction
/// chunked batch upserts into SQLite.
pub fn scan_directory(db: &Database, folder_path: &Path) -> Result<usize, String> {
    let canonical_root = folder_path
        .canonicalize()
        .map_err(|e| format!("Invalid folder path {:?}: {}", folder_path, e))?;

    if !canonical_root.is_dir() {
        return Err(format!("{:?} is not a directory", canonical_root));
    }

    let root_str = canonical_root.to_string_lossy().to_string();
    let existing_fps = db.load_local_track_fingerprints(&root_str);

    // Stage 1 + 2 (fused): Walk root first, then if subdirectories exist run ONE shared
    // worker pool that walks subdirectories and probes normal album dirs (<=128 pending tracks)
    // inline on the owning worker thread — eliminating cross-thread OnceLock cover convoys and
    // avoiding a second thread-pool spawn/join. Any giant flat dir (>128 pending tracks) fans out
    // in contiguous chunks of 32 across all workers.
    let shared_seen_covers: Mutex<HashSet<String>> = Mutex::new(HashSet::with_capacity(128));
    let root_out = scan_single_dir(&canonical_root, &existing_fps);
    let mut unchanged_count = root_out.unchanged_count;
    let mut overflow_pending = root_out.pending;
    let mut batch_items: Vec<LocalTrackBatchItem> = Vec::new();

    if !root_out.subdirs.is_empty() {
        struct WalkState {
            queue: Vec<PathBuf>,
            active: usize,
        }

        let workers = if existing_fps.is_empty() {
            worker_thread_count()
        } else {
            worker_thread_count().min(8)
        };
        let walk_state = Mutex::new(WalkState {
            queue: root_out.subdirs,
            active: 0,
        });
        let walk_cv = Condvar::new();
        let results_acc: Mutex<(Vec<LocalTrackBatchItem>, Vec<PendingTrack>, usize)> =
            Mutex::new((Vec::new(), Vec::new(), 0));

        std::thread::scope(|s| {
            for _ in 0..workers {
                s.spawn(|| {
                    let mut local_items: Vec<LocalTrackBatchItem> = Vec::new();
                    let mut local_overflow: Vec<PendingTrack> = Vec::new();
                    let mut local_unchanged: usize = 0;
                    let mut local_seen_covers: HashSet<String> = HashSet::with_capacity(64);

                    loop {
                        let next_dir = {
                            let mut st = walk_state.lock().unwrap_or_else(|p| p.into_inner());
                            loop {
                                if let Some(dir) = st.queue.pop() {
                                    st.active += 1;
                                    break Some(dir);
                                }
                                if st.active == 0 {
                                    break None;
                                }
                                st = walk_cv.wait(st).unwrap_or_else(|p| p.into_inner());
                            }
                        };

                        let Some(dir) = next_dir else {
                            break;
                        };

                        let dir_out = scan_single_dir(&dir, &existing_fps);
                        local_unchanged += dir_out.unchanged_count;

                        // Publish discovered subdirectories immediately so idle workers can pick them up
                        // while this worker probes the current album folder's files.
                        if !dir_out.subdirs.is_empty() {
                            let mut st = walk_state.lock().unwrap_or_else(|p| p.into_inner());
                            st.queue.extend(dir_out.subdirs);
                            walk_cv.notify_all();
                        }

                        if dir_out.pending.len() <= 128 {
                            for item in &dir_out.pending {
                                if let Some(probed) = probe_pending_track(
                                    item,
                                    &db.covers_dir,
                                    &mut local_seen_covers,
                                    &shared_seen_covers,
                                ) {
                                    local_items.push(probed);
                                }
                            }
                        } else {
                            local_overflow.extend(dir_out.pending);
                        }

                        let mut st = walk_state.lock().unwrap_or_else(|p| p.into_inner());
                        st.active -= 1;
                        if st.active == 0 && st.queue.is_empty() {
                            walk_cv.notify_all();
                        }
                    }

                    if !local_items.is_empty() || !local_overflow.is_empty() || local_unchanged > 0
                    {
                        let mut acc = results_acc.lock().unwrap_or_else(|p| p.into_inner());
                        acc.0.extend(local_items);
                        acc.1.extend(local_overflow);
                        acc.2 += local_unchanged;
                    }
                });
            }
        });

        let (probed_items, more_overflow, more_unchanged) =
            results_acc.into_inner().unwrap_or_else(|p| p.into_inner());
        batch_items.extend(probed_items);
        overflow_pending.extend(more_overflow);
        unchanged_count += more_unchanged;
    }

    // Probe any root-level or giant-flat-dir overflow tracks (contiguous 32-track chunks avoid cover convoys)
    if !overflow_pending.is_empty() {
        if overflow_pending.len() <= 8 {
            let mut local_seen = HashSet::new();
            for item in &overflow_pending {
                if let Some(probed) = probe_pending_track(
                    item,
                    &db.covers_dir,
                    &mut local_seen,
                    &shared_seen_covers,
                ) {
                    batch_items.push(probed);
                }
            }
        } else {
            const CHUNK: usize = 32;
            let workers = worker_thread_count().min((overflow_pending.len() + CHUNK - 1) / CHUNK);
            let next_idx = AtomicUsize::new(0);
            let collected: Mutex<Vec<LocalTrackBatchItem>> =
                Mutex::new(Vec::with_capacity(overflow_pending.len()));

            std::thread::scope(|s| {
                for _ in 0..workers {
                    s.spawn(|| {
                        let mut local_seen: HashSet<String> = HashSet::with_capacity(64);
                        let mut local_items: Vec<LocalTrackBatchItem> =
                            Vec::with_capacity(overflow_pending.len() / workers + 8);
                        loop {
                            let start = next_idx.fetch_add(CHUNK, Ordering::Relaxed);
                            if start >= overflow_pending.len() {
                                break;
                            }
                            let end = (start + CHUNK).min(overflow_pending.len());
                            for item in &overflow_pending[start..end] {
                                if let Some(probed) = probe_pending_track(
                                    item,
                                    &db.covers_dir,
                                    &mut local_seen,
                                    &shared_seen_covers,
                                ) {
                                    local_items.push(probed);
                                }
                            }
                        }
                        if !local_items.is_empty() {
                            let mut guard = collected.lock().unwrap_or_else(|p| p.into_inner());
                            guard.extend(local_items);
                        }
                    });
                }
            });

            batch_items.extend(collected.into_inner().unwrap_or_else(|p| p.into_inner()));
        }
    }

    // Fast path: 0 modified/new tracks -> zero lofty reads, zero cover hashing, zero SQLite writes!
    if batch_items.is_empty() {
        return Ok(unchanged_count);
    }

    // Stage 3: Sort by num_id for sequential PK rowid B-tree appends in `tracks` & `lyrics_cache`,
    // then commit in chunked ACID transactions (single transaction for typical <=2,500-track scans).
    batch_items.sort_unstable_by_key(|item| item.num_id);
    let mut upserted_total = 0usize;
    for chunk in batch_items.chunks(DB_BATCH_CHUNK_SIZE) {
        upserted_total += db.upsert_local_tracks_batch(chunk)?;
    }

    Ok(unchanged_count + upserted_total)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_minimal_wav(path: &Path) {
        // 44-byte canonical PCM WAV header + 44100 bytes (0.5s of 44.1kHz 16-bit mono silence)
        let data_len: u32 = 44_100;
        let riff_len: u32 = 36 + data_len;
        let mut buf = Vec::with_capacity(44 + data_len as usize);
        buf.extend_from_slice(b"RIFF");
        buf.extend_from_slice(&riff_len.to_le_bytes());
        buf.extend_from_slice(b"WAVEfmt ");
        buf.extend_from_slice(&16u32.to_le_bytes());
        buf.extend_from_slice(&1u16.to_le_bytes()); // PCM
        buf.extend_from_slice(&1u16.to_le_bytes()); // Mono
        buf.extend_from_slice(&44_100u32.to_le_bytes());
        buf.extend_from_slice(&88_200u32.to_le_bytes());
        buf.extend_from_slice(&2u16.to_le_bytes());
        buf.extend_from_slice(&16u16.to_le_bytes());
        buf.extend_from_slice(b"data");
        buf.extend_from_slice(&data_len.to_le_bytes());
        buf.resize(44 + data_len as usize, 0);
        fs::write(path, buf).expect("write test wav");
    }

    #[test]
    fn test_scan_directory_indexes_wav_cover_and_lrc() {
        let test_root = std::env::temp_dir().join(format!(
            "oto_scanner_unit_test_{}_{}",
            std::process::id(),
            crate::db::now_ms()
        ));
        let _ = fs::remove_dir_all(&test_root);
        let db_dir = test_root.join("db");
        let tmp_dir = test_root.join("music");
        fs::create_dir_all(&tmp_dir).expect("mkdir");
        let db = Database::init_at(db_dir).expect("init temp db");

        let wav_path = tmp_dir.join("Unit Test Groove.wav");
        write_minimal_wav(&wav_path);

        let lrc_path = tmp_dir.join("Unit Test Groove.lrc");
        fs::write(&lrc_path, "[00:00.00] Studio Cassette Test Line\n").expect("write lrc");

        // 1x1 valid PNG magic bytes
        let png_bytes: &[u8] = &[
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00,
            0x00, 0x90, 0x77, 0x53, 0xDE,
        ];
        fs::write(tmp_dir.join("cover.png"), png_bytes).expect("write cover");

        let count = scan_directory(&db, &tmp_dir).expect("scan_directory");
        assert_eq!(count, 1);

        let local_tracks = db.list_local_tracks();
        let canonical = wav_path.canonicalize().unwrap().to_string_lossy().to_string();
        let expected_raw = format!("local:{}", canonical);
        let found = local_tracks
            .iter()
            .find(|t| t.get("rawId").and_then(|v| v.as_str()) == Some(&expected_raw))
            .expect("indexed local track found");

        assert_eq!(
            found.get("storageTier").and_then(|v| v.as_str()),
            Some("local")
        );
        let pic = found
            .pointer("/al/picUrl")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        assert!(pic.starts_with("otocover://localhost/"));

        let num_id = found.get("id").and_then(|v| v.as_i64()).unwrap();
        let cached_lrc = db.get_cached_lyrics(num_id).expect("sidecar lrc cached");
        assert!(cached_lrc.0.contains("Studio Cassette Test Line"));

        let removed = db.remove_local_folder_tracks(&tmp_dir.canonicalize().unwrap().to_string_lossy());
        assert_eq!(removed, 1);
        let _ = fs::remove_dir_all(&test_root);
    }
}
