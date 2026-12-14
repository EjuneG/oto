use rusqlite::{params, Connection, OpenFlags, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

pub const LIKED_PLAYLIST_ID: i64 = 1;
pub const LIKED_PLAYLIST_SYNC_UID: &str = "liked-songs";
pub const VAULT_SYNC_MANIFEST_FILE: &str = "vault_sync_v2.json";
pub const DEFAULT_CACHE_LIMIT_MB: u64 = 2048;
pub const BLANK_COVER_URL: &str = "/img/cover-blank.svg";
const READ_POOL_SIZE: usize = 4;
const TOMBSTONE_RETENTION_MS: i64 = 365 * 24 * 60 * 60 * 1000;

static SYNC_UID_COUNTER: AtomicU64 = AtomicU64::new(1);

struct ReadConnPool {
    conns: Mutex<Vec<Connection>>,
    avail: Condvar,
}

impl ReadConnPool {
    fn open(db_path: &Path, size: usize) -> Result<Self, String> {
        let mut conns = Vec::with_capacity(size);
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_URI;
        for _ in 0..size {
            let conn = Connection::open_with_flags(db_path, flags).map_err(|e| e.to_string())?;
            configure_connection(&conn, true)?;
            conns.push(conn);
        }
        Ok(Self {
            conns: Mutex::new(conns),
            avail: Condvar::new(),
        })
    }

    fn get(&self) -> Option<ReadConnGuard<'_>> {
        let mut guard = self.conns.lock().ok()?;
        while guard.is_empty() {
            guard = self.avail.wait(guard).ok()?;
        }
        let conn = guard.pop()?;
        Some(ReadConnGuard {
            pool: self,
            conn: Some(conn),
        })
    }
}

struct ReadConnGuard<'a> {
    pool: &'a ReadConnPool,
    conn: Option<Connection>,
}

impl Deref for ReadConnGuard<'_> {
    type Target = Connection;
    fn deref(&self) -> &Self::Target {
        self.conn.as_ref().expect("ReadConnGuard holds connection")
    }
}

impl DerefMut for ReadConnGuard<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.conn.as_mut().expect("ReadConnGuard holds connection")
    }
}

impl Drop for ReadConnGuard<'_> {
    fn drop(&mut self) {
        if let Some(conn) = self.conn.take() {
            if let Ok(mut guard) = self.pool.conns.lock() {
                guard.push(conn);
                self.pool.avail.notify_one();
            }
        }
    }
}

fn configure_connection(conn: &Connection, read_only: bool) -> Result<(), String> {
    conn.set_prepared_statement_cache_capacity(64);
    let pragmas = if read_only {
        "PRAGMA query_only = ON;
         PRAGMA busy_timeout = 5000;
         PRAGMA temp_store = MEMORY;
         PRAGMA cache_size = -16384;
         PRAGMA mmap_size = 67108864;"
    } else {
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA busy_timeout = 5000;
         PRAGMA temp_store = MEMORY;
         PRAGMA cache_size = -16384;
         PRAGMA mmap_size = 67108864;"
    };
    conn.execute_batch(pragmas).map_err(|e| e.to_string())
}

#[derive(Deserialize)]
struct FastArtist {
    #[serde(default)]
    id: Option<Value>,
    #[serde(default)]
    name: Option<String>,
}

#[derive(Deserialize)]
struct FastAlbum {
    #[serde(default)]
    id: Option<Value>,
    #[serde(default)]
    name: Option<String>,
    #[serde(rename = "picUrl", default)]
    pic_url: Option<String>,
}

fn needs_synthesized_id(id: &Option<Value>) -> bool {
    match id {
        None | Some(Value::Null) => true,
        Some(Value::Number(n)) => n.as_i64().unwrap_or(0) == 0,
        Some(Value::String(s)) => s.is_empty() || s == "0",
        _ => false,
    }
}

/// Extract clean searchable text columns (`search_artists`, `search_album`, `album_pic`) from raw JSON.
fn extract_search_columns_from_json(artists_str: &str, album_str: &str) -> (String, String, String) {
    let mut artist_names = Vec::new();
    if let Ok(arr) = serde_json::from_str::<Vec<FastArtist>>(artists_str) {
        for a in arr {
            if let Some(n) = a.name {
                let clean = n.trim();
                if !clean.is_empty() {
                    artist_names.push(clean.to_string());
                }
            }
        }
    }
    let search_artists = artist_names.join("\n");

    let (search_album, album_pic) = if let Ok(al) = serde_json::from_str::<FastAlbum>(album_str) {
        let name = al.name.unwrap_or_default().trim().to_string();
        let pic = al
            .pic_url
            .map(|p| p.trim().to_string())
            .filter(|p| !p.is_empty() && p != BLANK_COVER_URL && !p.contains("126.net"))
            .unwrap_or_default();
        (name, pic)
    } else {
        (String::new(), String::new())
    };

    (search_artists, search_album, album_pic)
}

/// Format a standard 13-column `tracks` query row into the Vue Track JSON object without redundant locks.
/// Expected columns:
/// 0: num_id, 1: raw_id, 2: name, 3: artists_json, 4: album_json, 5: duration_ms,
/// 6: source_type, 7: source_url, 8: storage_tier, 9: audio_path, 10: track_no, 11: disc_no, 12: play_count
fn row_to_track_json(r: &Row<'_>) -> rusqlite::Result<Value> {
    let id: i64 = r.get(0)?;
    let raw_id: String = r.get(1)?;
    let name: String = r.get(2)?;
    let artists_str: String = r.get(3)?;
    let album_str: String = r.get(4)?;
    let dt: i64 = r.get(5)?;
    let source_type: String = r.get(6)?;
    let source_url: Option<String> = r.get(7)?;
    let storage_tier: String = r.get(8)?;
    let audio_path: Option<String> = r.get(9)?;
    let track_no: i64 = r.get(10)?;
    let disc_no: String = r.get(11)?;
    let play_count: i64 = r.get(12)?;

    Ok(build_track_json(
        id,
        raw_id,
        name,
        &artists_str,
        &album_str,
        dt,
        source_type,
        source_url,
        storage_tier,
        audio_path,
        track_no,
        disc_no,
        play_count,
    ))
}

/// Build `ar` and `al` JSON values from raw stored JSON strings, normalizing missing IDs and legacy covers.
fn parse_artists_and_album_json(artists_str: &str, album_str: &str) -> (Value, Value) {
    let mut first_artist = String::from("Unknown");
    let ar: Value = match serde_json::from_str::<Vec<FastArtist>>(artists_str) {
        Ok(parsed) => {
            let mut arr = Vec::with_capacity(parsed.len());
            for (idx, item) in parsed.into_iter().enumerate() {
                let a_name = item.name.unwrap_or_else(|| "Unknown".to_string());
                if idx == 0 {
                    first_artist = a_name.clone();
                }
                let id_val = if needs_synthesized_id(&item.id) {
                    Value::String(format!("local:artist:{}", a_name))
                } else {
                    item.id.unwrap()
                };
                let mut m = Map::new();
                m.insert("id".into(), id_val);
                m.insert("name".into(), Value::String(a_name));
                arr.push(Value::Object(m));
            }
            Value::Array(arr)
        }
        Err(_) => json!([{ "id": "local:artist:Unknown", "name": "Unknown" }]),
    };

    let al: Value = match serde_json::from_str::<FastAlbum>(album_str) {
        Ok(parsed) => {
            let al_name = parsed.name.unwrap_or_else(|| "Single".to_string());
            let id_val = if needs_synthesized_id(&parsed.id) {
                Value::String(format!("local:album:{}::{}", al_name, first_artist))
            } else {
                parsed.id.unwrap()
            };
            let pic_val = match parsed.pic_url {
                Some(ref p) if !p.is_empty() && !p.contains("126.net") => parsed.pic_url.unwrap(),
                _ => BLANK_COVER_URL.to_string(),
            };
            let mut m = Map::new();
            m.insert("id".into(), id_val);
            m.insert("name".into(), Value::String(al_name));
            m.insert("picUrl".into(), Value::String(pic_val));
            Value::Object(m)
        }
        Err(_) => json!({
            "id": format!("local:album:Single::{}", first_artist),
            "name": "Single",
            "picUrl": BLANK_COVER_URL
        }),
    };

    (ar, al)
}

#[inline]
fn build_privilege_json(id: i64) -> Value {
    let priv_map = Map::from_iter([
        ("cs".to_string(), Value::Bool(true)),
        ("fee".to_string(), Value::from(0)),
        ("id".to_string(), Value::from(id)),
        ("maxbr".to_string(), Value::from(320000)),
        ("pl".to_string(), Value::from(320000)),
        ("st".to_string(), Value::from(0)),
    ]);
    Value::Object(priv_map)
}

#[allow(clippy::too_many_arguments)]
fn assemble_track_json(
    id: i64,
    raw_id: String,
    name: String,
    ar: Value,
    al: Value,
    dt: i64,
    source_type: String,
    source_url: Option<String>,
    storage_tier: String,
    audio_path: Option<String>,
    track_no: i64,
    disc_no: String,
    play_count: i64,
) -> Value {
    let map = Map::from_iter([
        ("al".to_string(), al.clone()),
        ("album".to_string(), al),
        ("ar".to_string(), ar.clone()),
        ("artists".to_string(), ar),
        (
            "audioPath".to_string(),
            audio_path.map(Value::String).unwrap_or(Value::Null),
        ),
        ("cd".to_string(), Value::String(disc_no.clone())),
        ("discNo".to_string(), Value::String(disc_no)),
        ("dt".to_string(), Value::from(if dt > 0 { dt } else { 210_000 })),
        ("id".to_string(), Value::from(id)),
        ("name".to_string(), Value::String(name)),
        ("no".to_string(), Value::from(track_no)),
        ("playCount".to_string(), Value::from(play_count)),
        ("playable".to_string(), Value::Bool(true)),
        ("privilege".to_string(), build_privilege_json(id)),
        ("rawId".to_string(), Value::String(raw_id)),
        ("reason".to_string(), Value::String(String::new())),
        ("sourceType".to_string(), Value::String(source_type)),
        (
            "sourceUrl".to_string(),
            source_url.map(Value::String).unwrap_or(Value::Null),
        ),
        ("storageTier".to_string(), Value::String(storage_tier)),
        ("trackNo".to_string(), Value::from(track_no)),
    ]);
    Value::Object(map)
}

/// Per-query cache avoiding repeated `serde_json::from_str` when many tracks share identical
/// `artists_json` or `album_json` strings (e.g. album tracks / playlists).
struct TrackJsonCache {
    ar_cache: HashMap<String, (Value, String)>,
    al_cache: HashMap<String, Value>,
}

impl TrackJsonCache {
    fn new() -> Self {
        Self {
            ar_cache: HashMap::with_capacity(64),
            al_cache: HashMap::with_capacity(64),
        }
    }

    fn parse_ar_al(&mut self, artists_str: &str, album_str: &str) -> (Value, Value) {
        if !self.ar_cache.contains_key(artists_str) {
            let mut first = String::from("Unknown");
            let parsed_ar: Value = match serde_json::from_str::<Vec<FastArtist>>(artists_str) {
                Ok(parsed) => {
                    let mut arr = Vec::with_capacity(parsed.len());
                    for (idx, item) in parsed.into_iter().enumerate() {
                        let a_name = item.name.unwrap_or_else(|| "Unknown".to_string());
                        if idx == 0 {
                            first = a_name.clone();
                        }
                        let id_val = if needs_synthesized_id(&item.id) {
                            Value::String(format!("local:artist:{}", a_name))
                        } else {
                            item.id.unwrap()
                        };
                        let m = Map::from_iter([
                            ("id".to_string(), id_val),
                            ("name".to_string(), Value::String(a_name)),
                        ]);
                        arr.push(Value::Object(m));
                    }
                    Value::Array(arr)
                }
                Err(_) => json!([{ "id": "local:artist:Unknown", "name": "Unknown" }]),
            };
            self.ar_cache
                .insert(artists_str.to_string(), (parsed_ar, first));
        }

        let (ar, first_artist_ref) = match self.ar_cache.get(artists_str) {
            Some((v, f)) => (v.clone(), f.as_str()),
            None => unreachable!(),
        };

        let al = if let Some(cached_al) = self.al_cache.get(album_str) {
            cached_al.clone()
        } else {
            let (parsed_al, cacheable) = match serde_json::from_str::<FastAlbum>(album_str) {
                Ok(parsed) => {
                    let al_name = parsed.name.unwrap_or_else(|| "Single".to_string());
                    let synth = needs_synthesized_id(&parsed.id);
                    let id_val = if synth {
                        Value::String(format!("local:album:{}::{}", al_name, first_artist_ref))
                    } else {
                        parsed.id.unwrap()
                    };
                    let pic_val = match parsed.pic_url {
                        Some(ref p) if !p.is_empty() && !p.contains("126.net") => {
                            parsed.pic_url.unwrap()
                        }
                        _ => BLANK_COVER_URL.to_string(),
                    };
                    let m = Map::from_iter([
                        ("id".to_string(), id_val),
                        ("name".to_string(), Value::String(al_name)),
                        ("picUrl".to_string(), Value::String(pic_val)),
                    ]);
                    (Value::Object(m), !synth)
                }
                Err(_) => (
                    json!({
                        "id": format!("local:album:Single::{}", first_artist_ref),
                        "name": "Single",
                        "picUrl": BLANK_COVER_URL
                    }),
                    false,
                ),
            };
            if cacheable {
                self.al_cache.insert(album_str.to_string(), parsed_al.clone());
            }
            parsed_al
        };

        (ar, al)
    }

    fn row_to_track_json(&mut self, r: &Row<'_>) -> rusqlite::Result<Value> {
        let id: i64 = r.get(0)?;
        let raw_id: String = r.get(1)?;
        let name: String = r.get(2)?;
        let artists_str: String = r.get(3)?;
        let album_str: String = r.get(4)?;
        let dt: i64 = r.get(5)?;
        let source_type: String = r.get(6)?;
        let source_url: Option<String> = r.get(7)?;
        let storage_tier: String = r.get(8)?;
        let audio_path: Option<String> = r.get(9)?;
        let track_no: i64 = r.get(10)?;
        let disc_no: String = r.get(11)?;
        let play_count: i64 = r.get(12)?;

        let (ar, al) = self.parse_ar_al(&artists_str, &album_str);
        Ok(assemble_track_json(
            id,
            raw_id,
            name,
            ar,
            al,
            dt,
            source_type,
            source_url,
            storage_tier,
            audio_path,
            track_no,
            disc_no,
            play_count,
        ))
    }
}

#[allow(clippy::too_many_arguments)]
fn build_track_json(
    id: i64,
    raw_id: String,
    name: String,
    artists_str: &str,
    album_str: &str,
    dt: i64,
    source_type: String,
    source_url: Option<String>,
    storage_tier: String,
    audio_path: Option<String>,
    track_no: i64,
    disc_no: String,
    play_count: i64,
) -> Value {
    let (ar, al) = parse_artists_and_album_json(artists_str, album_str);
    assemble_track_json(
        id,
        raw_id,
        name,
        ar,
        al,
        dt,
        source_type,
        source_url,
        storage_tier,
        audio_path,
        track_no,
        disc_no,
        play_count,
    )
}

pub struct Database {
    pub conn: Mutex<Connection>,
    read_pool: ReadConnPool,
    pub base_dir: PathBuf,
    pub library_audio_dir: PathBuf,
    pub cache_audio_dir: PathBuf,
    pub covers_dir: PathBuf,
}

#[derive(Debug, Default)]
struct PlaylistSummary {
    track_count: i64,
    total_duration_ms: i64,
    preview_covers: Vec<String>,
    preview_artists: Vec<String>,
    preview_tracks: Vec<Value>,
    search_index: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArtistItem {
    #[serde(default)]
    pub id: Value,
    #[serde(default)]
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlbumItem {
    #[serde(default)]
    pub id: Value,
    #[serde(default)]
    pub name: String,
    #[serde(rename = "picUrl", default)]
    pub pic_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrackInput {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub dt: i64,
    #[serde(default)]
    pub artists: Vec<ArtistItem>,
    #[serde(default)]
    pub album: Option<AlbumItem>,
    #[serde(rename = "sourceUrl", default)]
    pub source_url: Option<String>,
    #[serde(rename = "sourceType", default)]
    pub source_type: Option<String>,
    #[serde(rename = "trackNo", default)]
    pub track_no: Option<i64>,
    #[serde(rename = "discNo", default)]
    pub disc_no: Option<String>,
    #[serde(rename = "audioPath", default)]
    pub audio_path: Option<String>,
    #[serde(rename = "storageTier", default)]
    pub storage_tier: Option<String>,
    #[serde(rename = "fileSize", default)]
    pub file_size: Option<i64>,
}

/// Persisted fingerprint for fast O(stat) skip during local folder rescans.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LocalTrackFingerprint {
    pub file_mtime_ms: i64,
    pub file_size: i64,
    pub scan_aux_sig: i64,
}

/// Pre-formatted local track record ready for single-transaction bulk upsert (including optional lyrics).
#[derive(Debug, Clone)]
pub struct LocalTrackBatchItem {
    pub num_id: i64,
    pub raw_id: String,
    pub name: String,
    pub artists_json: String,
    pub album_json: String,
    pub search_artists: String,
    pub search_album: String,
    pub album_pic: String,
    pub duration_ms: i64,
    pub audio_path: String,
    pub file_size: i64,
    pub file_mtime_ms: i64,
    pub scan_aux_sig: i64,
    pub track_no: i64,
    pub disc_no: String,
    pub lyrics: Option<String>,
}

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

pub fn generate_sync_uid() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    let seq = SYNC_UID_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id() as u64;
    let mixed = splitmix64(nanos ^ (pid.rotate_left(21)) ^ seq.wrapping_mul(0x9e37_79b9_7f4a_7c15));
    format!("pl-{:016x}", mixed)
}

fn deterministic_legacy_sync_uid(name: &str, owner: &str, created_at: i64) -> String {
    let key = format!("legacy::{}::{}::{}", owner.trim(), created_at, name.trim());
    format!("pl-legacy-{:016x}", fnv1a_64(key.as_bytes()))
}

fn atomic_write_bytes(dest: &Path, data: &[u8]) -> Result<(), String> {
    if let Some(parent) = dest.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let fname = dest
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "vault".to_string());
    let tmp = dest.with_file_name(format!(".{}.tmp.{}.{}", fname, std::process::id(), now_ms()));
    fs::write(&tmp, data).map_err(|e| e.to_string())?;

    #[cfg(unix)]
    {
        if fs::rename(&tmp, dest).is_ok() {
            return Ok(());
        }
    }
    // Windows cannot rename over an existing file; some FUSE mounts may also reject cross-state rename.
    let copy_res = fs::copy(&tmp, dest).map(|_| ()).map_err(|e| e.to_string());
    let _ = fs::remove_file(&tmp);
    copy_res
}

fn tombstone_ts(conn: &Connection, entity_type: &str, entity_key: &str) -> i64 {
    conn.query_row(
        "SELECT deleted_at FROM sync_tombstones WHERE entity_type = ?1 AND entity_key = ?2",
        params![entity_type, entity_key],
        |r| r.get::<_, i64>(0),
    )
    .optional()
    .ok()
    .flatten()
    .unwrap_or(0)
}

fn record_tombstone(conn: &Connection, entity_type: &str, entity_key: &str, deleted_at: i64) {
    let _ = conn.execute(
        "INSERT INTO sync_tombstones (entity_type, entity_key, deleted_at)
         VALUES (?1, ?2, ?3)
         ON CONFLICT(entity_type, entity_key)
         DO UPDATE SET deleted_at = MAX(sync_tombstones.deleted_at, excluded.deleted_at)",
        params![entity_type, entity_key, deleted_at],
    );
}

fn clear_tombstone(conn: &Connection, entity_type: &str, entity_key: &str) {
    let _ = conn.execute(
        "DELETE FROM sync_tombstones WHERE entity_type = ?1 AND entity_key = ?2",
        params![entity_type, entity_key],
    );
}

fn playlist_sync_uid_conn(conn: &Connection, pid: i64) -> Option<String> {
    if pid == LIKED_PLAYLIST_ID {
        return Some(LIKED_PLAYLIST_SYNC_UID.to_string());
    }
    conn.query_row(
        "SELECT sync_uid FROM playlists WHERE id = ?1",
        params![pid],
        |r| r.get::<_, String>(0),
    )
    .optional()
    .ok()
    .flatten()
    .filter(|s| !s.trim().is_empty())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VaultSyncManifest {
    schema_version: u32,
    updated_at_ms: i64,
    #[serde(default)]
    tracks: Vec<VaultSyncTrack>,
    #[serde(default)]
    playlists: Vec<VaultSyncPlaylist>,
    #[serde(default)]
    liked_songs: Vec<VaultSyncLikedSong>,
    #[serde(default)]
    saved_albums: Vec<VaultSyncSavedAlbum>,
    #[serde(default)]
    lyrics: Vec<VaultSyncLyric>,
    #[serde(default)]
    lyrics_translations: Vec<VaultSyncLyricTranslation>,
    #[serde(default)]
    tombstones: Vec<VaultSyncTombstone>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VaultSyncTrack {
    num_id: i64,
    raw_id: String,
    name: String,
    artists_json: String,
    album_json: String,
    duration_ms: i64,
    source_type: String,
    source_url: Option<String>,
    track_no: i64,
    disc_no: String,
    play_count: i64,
    last_played_at: i64,
    created_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VaultSyncPlaylist {
    sync_uid: String,
    name: String,
    description: String,
    cover_url: String,
    source_url: Option<String>,
    owner: String,
    pinned: i64,
    sort_order: i64,
    tags: String,
    created_at: i64,
    updated_at: i64,
    last_played_at: i64,
    #[serde(default)]
    tracks: Vec<VaultSyncPlaylistTrack>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VaultSyncPlaylistTrack {
    num_id: i64,
    position: i64,
    added_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VaultSyncLikedSong {
    num_id: i64,
    added_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VaultSyncSavedAlbum {
    album_id: String,
    album_json: String,
    added_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VaultSyncLyric {
    num_id: i64,
    lrc: String,
    tlyric: String,
    updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VaultSyncLyricTranslation {
    num_id: i64,
    target_lang: String,
    source_hash: String,
    tlyric: String,
    updated_at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VaultSyncTombstone {
    entity_type: String,
    entity_key: String,
    deleted_at: i64,
}

/// Deterministically synchronize files in both directions between `local_dir` and `vault_dir`.
fn sync_directory_pair(local_dir: &Path, vault_dir: &Path) -> (usize, usize) {
    let mut pushed = 0usize;
    let mut pulled = 0usize;

    if let Ok(entries) = fs::read_dir(local_dir) {
        for entry in entries.filter_map(Result::ok) {
            let src = entry.path();
            if !src.is_file() {
                continue;
            }
            let Some(name) = src.file_name() else {
                continue;
            };
            let dst = vault_dir.join(name);
            let src_len = fs::metadata(&src).map(|m| m.len()).unwrap_or(0);
            if src_len < 16 {
                continue;
            }
            let dst_len = fs::metadata(&dst).map(|m| m.len()).unwrap_or(0);
            if dst_len != src_len {
                if fs::copy(&src, &dst).is_ok() {
                    pushed += 1;
                }
            }
        }
    }

    if let Ok(entries) = fs::read_dir(vault_dir) {
        for entry in entries.filter_map(Result::ok) {
            let src = entry.path();
            if !src.is_file() {
                continue;
            }
            let Some(name) = src.file_name() else {
                continue;
            };
            let dst = local_dir.join(name);
            let src_len = fs::metadata(&src).map(|m| m.len()).unwrap_or(0);
            if src_len < 16 {
                continue;
            }
            let dst_len = fs::metadata(&dst).map(|m| m.len()).unwrap_or(0);
            if dst_len != src_len {
                if fs::copy(&src, &dst).is_ok() {
                    pulled += 1;
                }
            }
        }
    }

    (pushed, pulled)
}

/// Deterministic positive i64 ID for any track key (preserves numeric IDs, hashes string keys into 1_000_000_000..).
pub fn to_num_id(raw_id: &str) -> i64 {
    let trimmed = raw_id.trim();
    if let Ok(n) = trimmed.parse::<i64>() {
        if n > 0 {
            return n;
        }
    }
    // FNV-1a 32-bit hash mapped into positive range [1_000_000_000, 3_147_483_647]
    let mut hash: u32 = 2166136261;
    for byte in trimmed.as_bytes() {
        hash ^= *byte as u32;
        hash = hash.wrapping_mul(16777619);
    }
    1_000_000_000_i64 + (hash as i64 & 0x7fff_ffff)
}

impl Database {
    /// Resolve Oto's data directory:
    /// 1. `OTO_DATA_DIR` environment variable if set
    /// 2. Portable `<exe_dir>/oto-data` folder if present next to the executable
    /// 3. OS-standard local data dir (`~/.local/share/oto` on Linux, `%LOCALAPPDATA%\oto` on Windows)
    pub fn resolve_base_dir() -> PathBuf {
        if let Ok(custom) = std::env::var("OTO_DATA_DIR") {
            let trimmed = custom.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed);
            }
        }
        if let Ok(exe) = std::env::current_exe() {
            if let Some(exe_dir) = exe.parent() {
                let portable = exe_dir.join("oto-data");
                if portable.is_dir() {
                    return portable;
                }
            }
        }
        let root = dirs::data_local_dir().unwrap_or_else(|| std::env::temp_dir());
        let base_dir = root.join("oto");
        let legacy_dir = root.join("cassette");
        if !base_dir.exists() && legacy_dir.exists() {
            let _ = fs::rename(&legacy_dir, &base_dir);
        }
        base_dir
    }

    pub fn init() -> Result<Self, String> {
        Self::init_at(Self::resolve_base_dir())
    }

    pub fn init_at(base_dir: PathBuf) -> Result<Self, String> {
        let library_audio_dir = base_dir.join("audio").join("library");
        let cache_audio_dir = base_dir.join("audio").join("cache");
        let covers_dir = base_dir.join("covers");

        fs::create_dir_all(&library_audio_dir).map_err(|e| e.to_string())?;
        fs::create_dir_all(&cache_audio_dir).map_err(|e| e.to_string())?;
        fs::create_dir_all(&covers_dir).map_err(|e| e.to_string())?;

        let db_path = base_dir.join("library.db");
        let conn = Connection::open(&db_path).map_err(|e| e.to_string())?;
        configure_connection(&conn, false)?;

        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS tracks (
                 num_id INTEGER PRIMARY KEY,
                 raw_id TEXT NOT NULL,
                 name TEXT NOT NULL,
                 artists_json TEXT NOT NULL,
                 album_json TEXT NOT NULL,
                 duration_ms INTEGER NOT NULL DEFAULT 0,
                 source_type TEXT NOT NULL DEFAULT 'local',
                 source_url TEXT,
                 audio_path TEXT,
                 storage_tier TEXT NOT NULL DEFAULT 'none',
                 file_size INTEGER NOT NULL DEFAULT 0,
                 track_no INTEGER NOT NULL DEFAULT 1,
                 disc_no TEXT NOT NULL DEFAULT '1',
                 play_count INTEGER NOT NULL DEFAULT 0,
                 last_played_at INTEGER NOT NULL DEFAULT 0,
                 created_at INTEGER NOT NULL DEFAULT 0,
                 search_artists TEXT NOT NULL DEFAULT '',
                 search_album TEXT NOT NULL DEFAULT '',
                 album_pic TEXT NOT NULL DEFAULT '',
                 file_mtime_ms INTEGER NOT NULL DEFAULT 0,
                 scan_aux_sig INTEGER NOT NULL DEFAULT 0
             );

             CREATE TABLE IF NOT EXISTS liked_songs (
                 num_id INTEGER PRIMARY KEY,
                 added_at INTEGER NOT NULL
             );

             CREATE TABLE IF NOT EXISTS web_liked_songs (
                 num_id INTEGER PRIMARY KEY,
                 added_at INTEGER NOT NULL
             );

             CREATE TABLE IF NOT EXISTS playlists (
                 id INTEGER PRIMARY KEY AUTOINCREMENT,
                 name TEXT NOT NULL,
                 description TEXT NOT NULL DEFAULT '',
                 cover_url TEXT NOT NULL DEFAULT '',
                 source_url TEXT,
                 owner TEXT NOT NULL DEFAULT 'me',
                 pinned INTEGER NOT NULL DEFAULT 0,
                 sort_order INTEGER NOT NULL DEFAULT 0,
                 tags TEXT NOT NULL DEFAULT '',
                 created_at INTEGER NOT NULL,
                 updated_at INTEGER NOT NULL,
                 last_played_at INTEGER NOT NULL DEFAULT 0
             );

             CREATE TABLE IF NOT EXISTS playlist_tracks (
                 playlist_id INTEGER NOT NULL,
                 num_id INTEGER NOT NULL,
                 position INTEGER NOT NULL DEFAULT 0,
                 added_at INTEGER NOT NULL,
                 PRIMARY KEY (playlist_id, num_id)
             );

             CREATE TABLE IF NOT EXISTS playlist_summary_cache (
                 playlist_id INTEGER PRIMARY KEY,
                 track_count INTEGER NOT NULL,
                 total_duration_ms INTEGER NOT NULL,
                 preview_covers_json TEXT NOT NULL,
                 preview_artists_json TEXT NOT NULL,
                 preview_tracks_json TEXT NOT NULL,
                 search_index TEXT NOT NULL
             );

             CREATE TABLE IF NOT EXISTS lyrics_cache (
                 num_id INTEGER PRIMARY KEY,
                 lrc TEXT NOT NULL DEFAULT '',
                 tlyric TEXT NOT NULL DEFAULT '',
                 updated_at INTEGER NOT NULL
             );

             CREATE TABLE IF NOT EXISTS lyrics_translations (
                 num_id INTEGER NOT NULL,
                 target_lang TEXT NOT NULL,
                 source_hash TEXT NOT NULL,
                 tlyric TEXT NOT NULL DEFAULT '',
                 updated_at INTEGER NOT NULL,
                 PRIMARY KEY (num_id, target_lang)
             );

             CREATE TABLE IF NOT EXISTS kv_store (
                 key TEXT PRIMARY KEY,
                 value TEXT NOT NULL
             );

             CREATE TABLE IF NOT EXISTS catalog_cache (
                 cache_key TEXT PRIMARY KEY,
                 payload_json TEXT NOT NULL,
                 updated_at INTEGER NOT NULL
             );

             CREATE TABLE IF NOT EXISTS local_folders (
                 path TEXT PRIMARY KEY,
                 added_at INTEGER NOT NULL
             );

             CREATE TABLE IF NOT EXISTS saved_albums (
                 album_id TEXT PRIMARY KEY,
                 album_json TEXT NOT NULL,
                 added_at INTEGER NOT NULL
             );

             CREATE TABLE IF NOT EXISTS sync_tombstones (
                 entity_type TEXT NOT NULL,
                 entity_key TEXT NOT NULL,
                 deleted_at INTEGER NOT NULL,
                 PRIMARY KEY (entity_type, entity_key)
             );",
        )
        .map_err(|e| e.to_string())?;

        // Migration safety for tracks & playlists columns
        let _ = conn.execute(
            "ALTER TABLE tracks ADD COLUMN track_no INTEGER NOT NULL DEFAULT 1",
            [],
        );
        let _ = conn.execute(
            "ALTER TABLE tracks ADD COLUMN disc_no TEXT NOT NULL DEFAULT '1'",
            [],
        );
        let _ = conn.execute(
            "ALTER TABLE tracks ADD COLUMN web_play_count INTEGER NOT NULL DEFAULT 0",
            [],
        );
        let _ = conn.execute(
            "ALTER TABLE tracks ADD COLUMN web_last_played_at INTEGER NOT NULL DEFAULT 0",
            [],
        );
        let _ = conn.execute(
            "ALTER TABLE tracks ADD COLUMN search_artists TEXT NOT NULL DEFAULT ''",
            [],
        );
        let _ = conn.execute(
            "ALTER TABLE tracks ADD COLUMN search_album TEXT NOT NULL DEFAULT ''",
            [],
        );
        let _ = conn.execute(
            "ALTER TABLE tracks ADD COLUMN album_pic TEXT NOT NULL DEFAULT ''",
            [],
        );
        let _ = conn.execute(
            "ALTER TABLE tracks ADD COLUMN file_mtime_ms INTEGER NOT NULL DEFAULT 0",
            [],
        );
        let _ = conn.execute(
            "ALTER TABLE tracks ADD COLUMN scan_aux_sig INTEGER NOT NULL DEFAULT 0",
            [],
        );
        let _ = conn.execute(
            "ALTER TABLE playlists ADD COLUMN owner TEXT NOT NULL DEFAULT 'me'",
            [],
        );
        let _ = conn.execute(
            "ALTER TABLE playlists ADD COLUMN last_played_at INTEGER NOT NULL DEFAULT 0",
            [],
        );
        let _ = conn.execute(
            "ALTER TABLE playlists ADD COLUMN pinned INTEGER NOT NULL DEFAULT 0",
            [],
        );
        let _ = conn.execute(
            "ALTER TABLE playlists ADD COLUMN sort_order INTEGER NOT NULL DEFAULT 0",
            [],
        );
        let _ = conn.execute(
            "ALTER TABLE playlists ADD COLUMN tags TEXT NOT NULL DEFAULT ''",
            [],
        );
        let _ = conn.execute(
            "ALTER TABLE playlists ADD COLUMN sync_uid TEXT NOT NULL DEFAULT ''",
            [],
        );

        // Secondary / covering / partial indexes for O(log N) lookups & zero-filesort reads
        conn.execute_batch(Self::CREATE_TRACKS_SECONDARY_INDEXES_SQL)
            .map_err(|e| e.to_string())?;
        conn.execute_batch(
            "CREATE INDEX IF NOT EXISTS idx_tracks_play_history
                 ON tracks(last_played_at DESC)
                 WHERE play_count > 0;
             CREATE INDEX IF NOT EXISTS idx_playlist_tracks_pid_pos
                 ON playlist_tracks(playlist_id, position ASC, added_at ASC, num_id);
             CREATE INDEX IF NOT EXISTS idx_playlist_tracks_pid_added
                 ON playlist_tracks(playlist_id, added_at DESC, position ASC, num_id);
             CREATE INDEX IF NOT EXISTS idx_playlist_tracks_num_id
                 ON playlist_tracks(num_id, playlist_id);
             CREATE INDEX IF NOT EXISTS idx_liked_songs_added_at
                 ON liked_songs(added_at DESC, num_id);
             CREATE INDEX IF NOT EXISTS idx_web_liked_songs_added_at
                 ON web_liked_songs(added_at DESC, num_id);
             CREATE INDEX IF NOT EXISTS idx_playlists_owner_order
                 ON playlists(owner, last_played_at DESC, updated_at DESC, id DESC);
             CREATE INDEX IF NOT EXISTS idx_playlists_sync_uid
                 ON playlists(sync_uid);",
        )
        .map_err(|e| e.to_string())?;

        // One-time backfill of playlists.sort_order preserving existing creation order
        let sort_backfilled: bool = conn
            .query_row(
                "SELECT 1 FROM kv_store WHERE key = 'playlist_sort_order_backfilled_v1'",
                [],
                |_| Ok(true),
            )
            .optional()
            .ok()
            .flatten()
            .unwrap_or(false);
        if !sort_backfilled {
            let existing_ids: Vec<i64> = conn
                .prepare(
                    "SELECT id FROM playlists WHERE id != 1 ORDER BY created_at ASC, id ASC",
                )
                .ok()
                .and_then(|mut stmt| {
                    stmt.query_map([], |r| r.get(0))
                        .ok()
                        .map(|rows| rows.filter_map(Result::ok).collect())
                })
                .unwrap_or_default();
            for (idx, pid) in existing_ids.into_iter().enumerate() {
                let _ = conn.execute(
                    "UPDATE playlists SET sort_order = ?1 WHERE id = ?2",
                    params![(idx as i64) + 1, pid],
                );
            }
            let _ = conn.execute(
                "INSERT OR REPLACE INTO kv_store (key, value) VALUES ('playlist_sort_order_backfilled_v1', '1')",
                [],
            );
        }

        // One-time backfill of playlists.last_played_at from contained tracks' play history
        let backfilled: bool = conn
            .query_row(
                "SELECT 1 FROM kv_store WHERE key = 'playlist_last_played_backfilled_v1'",
                [],
                |_| Ok(true),
            )
            .optional()
            .ok()
            .flatten()
            .unwrap_or(false);
        if !backfilled {
            let _ = conn.execute(
                "UPDATE playlists
                 SET last_played_at = COALESCE((
                     SELECT MAX(
                         CASE
                             WHEN t.last_played_at >= COALESCE(t.web_last_played_at, 0) THEN t.last_played_at
                             ELSE COALESCE(t.web_last_played_at, 0)
                         END
                     )
                     FROM playlist_tracks pt
                     JOIN tracks t ON t.num_id = pt.num_id
                     WHERE pt.playlist_id = playlists.id
                 ), 0)
                 WHERE last_played_at = 0",
                [],
            );
            let _ = conn.execute(
                "INSERT OR REPLACE INTO kv_store (key, value) VALUES ('playlist_last_played_backfilled_v1', '1')",
                [],
            );
        }

        // Ensure canonical Playlist #1 ("我喜欢的音乐") exists
        let now = now_ms();
        conn.execute(
            "INSERT OR IGNORE INTO playlists (id, name, description, cover_url, sync_uid, created_at, updated_at)
             VALUES (?1, '我喜欢的音乐', 'Liked Songs', '/img/cover-blank.svg', ?2, ?3, ?3)",
            params![LIKED_PLAYLIST_ID, LIKED_PLAYLIST_SYNC_UID, now],
        )
        .map_err(|e| e.to_string())?;
        let _ = conn.execute(
            "UPDATE playlists SET sync_uid = ?1 WHERE id = ?2 AND sync_uid != ?1",
            params![LIKED_PLAYLIST_SYNC_UID, LIKED_PLAYLIST_ID],
        );

        // Backfill deterministic sync_uid for any legacy playlists that lack one so dual-boot
        // migrations match pre-existing playlists without creating duplicates.
        let missing_uids: Vec<(i64, String, String, i64)> = conn
            .prepare(
                "SELECT id, name, COALESCE(owner, 'me'), created_at
                 FROM playlists
                 WHERE id != 1 AND (sync_uid IS NULL OR sync_uid = '')",
            )
            .ok()
            .and_then(|mut stmt| {
                stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
                    .ok()
                    .map(|rows| rows.filter_map(Result::ok).collect())
            })
            .unwrap_or_default();
        if !missing_uids.is_empty() {
            let mut used_uids: HashSet<String> = conn
                .prepare("SELECT sync_uid FROM playlists WHERE sync_uid != ''")
                .ok()
                .and_then(|mut stmt| {
                    stmt.query_map([], |r| r.get::<_, String>(0))
                        .ok()
                        .map(|rows| rows.filter_map(Result::ok).collect())
                })
                .unwrap_or_default();
            for (pid, name, owner, created_at) in missing_uids {
                let mut uid = deterministic_legacy_sync_uid(&name, &owner, created_at);
                if !used_uids.insert(uid.clone()) {
                    uid = format!("{}-{}", uid, pid);
                    used_uids.insert(uid.clone());
                }
                let _ = conn.execute(
                    "UPDATE playlists SET sync_uid = ?1 WHERE id = ?2",
                    params![uid, pid],
                );
            }
        }

        // One-time legacy cover & path migration (avoid full-table scans on every cold start)
        let legacy_cleaned: bool = conn
            .query_row(
                "SELECT 1 FROM kv_store WHERE key = 'legacy_cleanup_v1'",
                [],
                |_| Ok(true),
            )
            .optional()
            .ok()
            .flatten()
            .unwrap_or(false);
        if !legacy_cleaned {
            let _ = conn.execute(
                "UPDATE playlists SET cover_url = '/img/cover-blank.svg' WHERE cover_url LIKE '%126.net%'",
                [],
            );
            let _ = conn.execute(
                "UPDATE tracks SET album_json = REPLACE(album_json, 'https://p2.music.126.net/UeTuwE7pvjBpypWLudqukA==/3132508627578625.jpg', '/img/cover-blank.svg') WHERE album_json LIKE '%126.net%'",
                [],
            );
            let _ = conn.execute(
                "UPDATE tracks
                 SET audio_path = REPLACE(audio_path, '/cassette/audio/', '/oto/audio/')
                 WHERE audio_path LIKE '%/cassette/audio/%' AND storage_tier != 'local'",
                [],
            );
            let _ = conn.execute(
                "INSERT OR REPLACE INTO kv_store (key, value) VALUES ('legacy_cleanup_v1', '1')",
                [],
            );
        }

        // Backfill search_artists / search_album / album_pic for existing rows before attaching triggers
        Self::backfill_track_search_columns(&conn);

        // FTS5 trigram full-text search index for local tracks
        conn.execute_batch(
            "CREATE VIRTUAL TABLE IF NOT EXISTS tracks_fts USING fts5(
                 name,
                 artists,
                 album,
                 tokenize='trigram'
             );",
        )
        .map_err(|e| e.to_string())?;

        let fts_populated: bool = conn
            .query_row(
                "SELECT 1 FROM kv_store WHERE key = 'tracks_fts_v1_populated'",
                [],
                |_| Ok(true),
            )
            .optional()
            .ok()
            .flatten()
            .unwrap_or(false);
        if !fts_populated {
            let _ = conn.execute_batch(
                "BEGIN IMMEDIATE;
                 DELETE FROM tracks_fts;
                 INSERT INTO tracks_fts(rowid, name, artists, album)
                 SELECT num_id, name, search_artists, search_album
                 FROM tracks
                 WHERE storage_tier = 'local';
                 INSERT OR REPLACE INTO kv_store (key, value) VALUES ('tracks_fts_v1_populated', '1');
                 COMMIT;",
            );
        }

        // Triggers keeping FTS5 and materialized playlist_summary_cache strictly coherent across all writers
        let fts_au_upgraded: bool = conn
            .query_row(
                "SELECT 1 FROM kv_store WHERE key = 'tracks_fts_au_guard_v1'",
                [],
                |_| Ok(true),
            )
            .optional()
            .ok()
            .flatten()
            .unwrap_or(false);
        if !fts_au_upgraded {
            let _ = conn.execute("DROP TRIGGER IF EXISTS trg_tracks_fts_au", []);
            let _ = conn.execute(
                "INSERT OR REPLACE INTO kv_store (key, value) VALUES ('tracks_fts_au_guard_v1', '1')",
                [],
            );
        }

        conn.execute_batch(Self::CREATE_TRACKS_FTS_AI_AU_SQL)
            .map_err(|e| e.to_string())?;
        conn.execute_batch(
            "CREATE TRIGGER IF NOT EXISTS trg_tracks_fts_ad
             AFTER DELETE ON tracks
             WHEN OLD.storage_tier = 'local'
             BEGIN
                 DELETE FROM tracks_fts WHERE rowid = OLD.num_id;
             END;

             CREATE TRIGGER IF NOT EXISTS trg_psc_pt_ai
             AFTER INSERT ON playlist_tracks
             BEGIN
                 DELETE FROM playlist_summary_cache WHERE playlist_id = NEW.playlist_id;
             END;

             CREATE TRIGGER IF NOT EXISTS trg_psc_pt_au
             AFTER UPDATE ON playlist_tracks
             BEGIN
                 DELETE FROM playlist_summary_cache WHERE playlist_id IN (OLD.playlist_id, NEW.playlist_id);
             END;

             CREATE TRIGGER IF NOT EXISTS trg_psc_pt_ad
             AFTER DELETE ON playlist_tracks
             BEGIN
                 DELETE FROM playlist_summary_cache WHERE playlist_id = OLD.playlist_id;
             END;

             CREATE TRIGGER IF NOT EXISTS trg_psc_tracks_au
             AFTER UPDATE OF name, artists_json, album_json, search_artists, album_pic, duration_ms ON tracks
             BEGIN
                 DELETE FROM playlist_summary_cache
                 WHERE playlist_id IN (SELECT playlist_id FROM playlist_tracks WHERE num_id = NEW.num_id);
             END;

             CREATE TRIGGER IF NOT EXISTS trg_psc_tracks_ad
             AFTER DELETE ON tracks
             BEGIN
                 DELETE FROM playlist_summary_cache
                 WHERE playlist_id IN (SELECT playlist_id FROM playlist_tracks WHERE num_id = OLD.num_id);
             END;

             CREATE TRIGGER IF NOT EXISTS trg_psc_playlists_ad
             AFTER DELETE ON playlists
             BEGIN
                 DELETE FROM playlist_summary_cache WHERE playlist_id = OLD.id;
             END;",
        )
        .map_err(|e| e.to_string())?;

        let read_pool = ReadConnPool::open(&db_path, READ_POOL_SIZE)?;

        Ok(Self {
            conn: Mutex::new(conn),
            read_pool,
            base_dir,
            library_audio_dir,
            cache_audio_dir,
            covers_dir,
        })
    }

    fn backfill_track_search_columns(conn: &Connection) {
        let missing: Vec<(i64, String, String)> = conn
            .prepare(
                "SELECT num_id, artists_json, album_json
                 FROM tracks
                 WHERE search_artists = '' AND search_album = ''
                   AND (artists_json != '[]' OR album_json != '{}')",
            )
            .ok()
            .and_then(|mut stmt| {
                stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                    .ok()
                    .map(|rows| rows.filter_map(Result::ok).collect())
            })
            .unwrap_or_default();
        if missing.is_empty() {
            return;
        }
        let _ = conn.execute_batch("BEGIN IMMEDIATE;");
        if let Ok(mut upd) = conn.prepare(
            "UPDATE tracks SET search_artists = ?1, search_album = ?2, album_pic = ?3 WHERE num_id = ?4",
        ) {
            for (num_id, artists_str, album_str) in missing {
                let (sa, sal, pic) = extract_search_columns_from_json(&artists_str, &album_str);
                let _ = upd.execute(params![sa, sal, pic, num_id]);
            }
        }
        let _ = conn.execute_batch("COMMIT;");
    }

    pub fn get_kv(&self, key: &str) -> Option<String> {
        let conn = self.read_pool.get()?;
        let val = conn
            .prepare_cached("SELECT value FROM kv_store WHERE key = ?1")
            .ok()?
            .query_row(params![key], |row| row.get(0))
            .optional()
            .ok()
            .flatten();
        val
    }

    pub fn set_kv(&self, key: &str, value: &str) {
        if let Ok(conn) = self.conn.lock() {
            if let Ok(mut stmt) = conn.prepare_cached(
                "INSERT INTO kv_store (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            ) {
                let _ = stmt.execute(params![key, value]);
            }
        }
    }

    pub fn get_catalog_cache(&self, key: &str, max_age_ms: i64) -> Option<Value> {
        let conn = self.read_pool.get()?;
        let now = now_ms();
        let (json_str, updated_at): (String, i64) = conn
            .prepare_cached("SELECT payload_json, updated_at FROM catalog_cache WHERE cache_key = ?1")
            .ok()?
            .query_row(params![key], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()
            .ok()
            .flatten()?;

        if now - updated_at > max_age_ms {
            return None;
        }
        serde_json::from_str(&json_str).ok()
    }

    pub fn set_catalog_cache(&self, key: &str, payload: &Value) {
        if let Ok(conn) = self.conn.lock() {
            let now = now_ms();
            let json_str = serde_json::to_string(payload).unwrap_or_default();
            if let Ok(mut stmt) = conn.prepare_cached(
                "INSERT OR REPLACE INTO catalog_cache (cache_key, payload_json, updated_at) VALUES (?1, ?2, ?3)",
            ) {
                let _ = stmt.execute(params![key, json_str, now]);
            }
        }
    }

    fn prepare_track_upsert_params(
        input: &TrackInput,
    ) -> (
        i64,
        String,
        String,
        String,
        String,
        String,
        String,
        i64,
        String,
        String,
        i64,
    ) {
        let num_id = to_num_id(&input.id);

        let primary_artist = input
            .artists
            .first()
            .map(|a| a.name.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Unknown Artist".to_string());

        let mut search_artist_parts: Vec<String> = Vec::with_capacity(input.artists.len().max(1));
        let artists_val: Vec<Value> = if input.artists.is_empty() {
            search_artist_parts.push(primary_artist.clone());
            vec![json!({
                "id": format!("local:artist:{}", primary_artist),
                "name": primary_artist
            })]
        } else {
            input
                .artists
                .iter()
                .map(|a| {
                    let name = if a.name.trim().is_empty() {
                        "Unknown Artist"
                    } else {
                        a.name.trim()
                    };
                    search_artist_parts.push(name.to_string());
                    let id_val = if !a.id.is_null()
                        && (a.id.is_string()
                            || (a.id.is_number() && a.id.as_i64().unwrap_or(0) > 0))
                    {
                        a.id.clone()
                    } else {
                        json!(format!("local:artist:{}", name))
                    };
                    json!({ "id": id_val, "name": name })
                })
                .collect()
        };
        let search_artists = search_artist_parts.join("\n");

        let (album_val, search_album, album_pic) = match &input.album {
            Some(al) => {
                let name = if al.name.trim().is_empty() {
                    "Single"
                } else {
                    al.name.trim()
                };
                let id_val = if !al.id.is_null()
                    && (al.id.is_string()
                        || (al.id.is_number() && al.id.as_i64().unwrap_or(0) > 0))
                {
                    al.id.clone()
                } else {
                    json!(format!("local:album:{}::{}", name, primary_artist))
                };
                let pic = if al.pic_url.is_empty() || al.pic_url.contains("126.net") {
                    BLANK_COVER_URL.to_string()
                } else {
                    al.pic_url.clone()
                };
                let stored_pic = if pic == BLANK_COVER_URL {
                    String::new()
                } else {
                    pic.trim().to_string()
                };
                (
                    json!({ "id": id_val, "name": name, "picUrl": pic }),
                    name.to_string(),
                    stored_pic,
                )
            }
            None => (
                json!({
                    "id": format!("local:album:Single::{}", primary_artist),
                    "name": "Single",
                    "picUrl": BLANK_COVER_URL
                }),
                "Single".to_string(),
                String::new(),
            ),
        };

        let artists_json = serde_json::to_string(&artists_val).unwrap_or_else(|_| "[]".into());
        let album_json = serde_json::to_string(&album_val).unwrap_or_else(|_| "{}".into());
        let source_type = input
            .source_type
            .clone()
            .unwrap_or_else(|| "local".to_string());
        let track_no = input.track_no.unwrap_or(1).max(1);
        let disc_no = input
            .disc_no
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "1".to_string());
        let storage_tier = input
            .storage_tier
            .clone()
            .unwrap_or_else(|| "none".to_string());
        let file_size = input.file_size.unwrap_or(0);

        (
            num_id,
            artists_json,
            album_json,
            search_artists,
            search_album,
            album_pic,
            source_type,
            track_no,
            disc_no,
            storage_tier,
            file_size,
        )
    }

    const UPSERT_TRACK_SQL: &'static str = "INSERT INTO tracks (
                num_id, raw_id, name, artists_json, album_json, duration_ms,
                source_type, source_url, audio_path, storage_tier, file_size,
                track_no, disc_no, created_at, search_artists, search_album, album_pic
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)
             ON CONFLICT(num_id) DO UPDATE SET
                name = CASE WHEN excluded.name != '' AND excluded.name != 'Untitled' THEN excluded.name ELSE tracks.name END,
                artists_json = CASE WHEN excluded.artists_json != '[]' THEN excluded.artists_json ELSE tracks.artists_json END,
                album_json = CASE WHEN excluded.album_json != '{}' THEN excluded.album_json ELSE tracks.album_json END,
                duration_ms = CASE WHEN excluded.duration_ms > 0 THEN excluded.duration_ms ELSE tracks.duration_ms END,
                source_url = COALESCE(excluded.source_url, tracks.source_url),
                audio_path = COALESCE(excluded.audio_path, tracks.audio_path),
                storage_tier = CASE
                    WHEN tracks.storage_tier = 'local' THEN 'local'
                    WHEN excluded.storage_tier = 'local' THEN 'local'
                    ELSE CASE WHEN tracks.storage_tier != 'none' THEN tracks.storage_tier ELSE excluded.storage_tier END
                END,
                file_size = CASE WHEN excluded.file_size > 0 THEN excluded.file_size ELSE tracks.file_size END,
                track_no = CASE WHEN excluded.track_no > 0 THEN excluded.track_no ELSE tracks.track_no END,
                disc_no = CASE WHEN excluded.disc_no != '' THEN excluded.disc_no ELSE tracks.disc_no END,
                search_artists = CASE WHEN excluded.artists_json != '[]' THEN excluded.search_artists ELSE tracks.search_artists END,
                search_album = CASE WHEN excluded.album_json != '{}' THEN excluded.search_album ELSE tracks.search_album END,
                album_pic = CASE WHEN excluded.album_json != '{}' THEN excluded.album_pic ELSE tracks.album_pic END";

    /// Upsert a track metadata record preserving string artist/album IDs and local storage tier.
    pub fn upsert_track(&self, input: &TrackInput) -> Result<i64, String> {
        let (
            num_id,
            artists_json,
            album_json,
            search_artists,
            search_album,
            album_pic,
            source_type,
            track_no,
            disc_no,
            storage_tier,
            file_size,
        ) = Self::prepare_track_upsert_params(input);
        let now = now_ms();

        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let mut stmt = conn
            .prepare_cached(Self::UPSERT_TRACK_SQL)
            .map_err(|e| e.to_string())?;
        stmt.execute(params![
            num_id,
            input.id,
            input.name,
            artists_json,
            album_json,
            input.dt,
            source_type,
            input.source_url,
            input.audio_path,
            storage_tier,
            file_size,
            track_no,
            disc_no,
            now,
            search_artists,
            search_album,
            album_pic
        ])
        .map_err(|e| e.to_string())?;

        Ok(num_id)
    }

    /// Batch-upsert many tracks inside a single SQLite transaction with a cached prepared statement.
    pub fn upsert_tracks_batch(&self, inputs: &[TrackInput]) -> Result<Vec<i64>, String> {
        if inputs.is_empty() {
            return Ok(Vec::new());
        }
        let now = now_ms();
        let mut prepared = Vec::with_capacity(inputs.len());
        for input in inputs {
            prepared.push((input, Self::prepare_track_upsert_params(input)));
        }

        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        let mut ids = Vec::with_capacity(inputs.len());
        {
            let mut stmt = tx
                .prepare_cached(Self::UPSERT_TRACK_SQL)
                .map_err(|e| e.to_string())?;
            for (
                input,
                (
                    num_id,
                    artists_json,
                    album_json,
                    search_artists,
                    search_album,
                    album_pic,
                    source_type,
                    track_no,
                    disc_no,
                    storage_tier,
                    file_size,
                ),
            ) in prepared
            {
                stmt.execute(params![
                    num_id,
                    input.id,
                    input.name,
                    artists_json,
                    album_json,
                    input.dt,
                    source_type,
                    input.source_url,
                    input.audio_path,
                    storage_tier,
                    file_size,
                    track_no,
                    disc_no,
                    now,
                    search_artists,
                    search_album,
                    album_pic
                ])
                .map_err(|e| e.to_string())?;
                ids.push(num_id);
            }
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(ids)
    }

    const CREATE_TRACKS_SECONDARY_INDEXES_SQL: &'static str = "
             CREATE INDEX IF NOT EXISTS idx_tracks_tier_album_order
                 ON tracks(storage_tier, album_json, disc_no, track_no, name);
             CREATE INDEX IF NOT EXISTS idx_tracks_tier_album_nocase
                 ON tracks(storage_tier, search_album COLLATE NOCASE);
             CREATE INDEX IF NOT EXISTS idx_tracks_tier_size
                 ON tracks(storage_tier, file_size);
             CREATE INDEX IF NOT EXISTS idx_tracks_local_audio_path
                 ON tracks(audio_path)
                 WHERE storage_tier = 'local';
             CREATE INDEX IF NOT EXISTS idx_tracks_local_scan_fp
                 ON tracks(audio_path, file_mtime_ms, file_size, scan_aux_sig)
                 WHERE storage_tier = 'local';";

    const CREATE_TRACKS_FTS_AI_AU_SQL: &'static str = "
             CREATE TRIGGER IF NOT EXISTS trg_tracks_fts_ai
             AFTER INSERT ON tracks
             WHEN NEW.storage_tier = 'local'
             BEGIN
                 INSERT INTO tracks_fts(rowid, name, artists, album)
                 VALUES (NEW.num_id, NEW.name, NEW.search_artists, NEW.search_album);
             END;

             CREATE TRIGGER IF NOT EXISTS trg_tracks_fts_au
             AFTER UPDATE OF name, search_artists, search_album, storage_tier ON tracks
             WHEN (OLD.storage_tier = 'local' OR NEW.storage_tier = 'local')
              AND (OLD.name IS NOT NEW.name
                   OR OLD.search_artists IS NOT NEW.search_artists
                   OR OLD.search_album IS NOT NEW.search_album
                   OR OLD.storage_tier IS NOT NEW.storage_tier)
             BEGIN
                 DELETE FROM tracks_fts WHERE rowid = OLD.num_id;
                 INSERT INTO tracks_fts(rowid, name, artists, album)
                 SELECT NEW.num_id, NEW.name, NEW.search_artists, NEW.search_album
                 WHERE NEW.storage_tier = 'local';
             END;";

    const INSERT_LOCAL_TRACK_FAST_SQL: &'static str = "INSERT INTO tracks (
                num_id, raw_id, name, artists_json, album_json, duration_ms,
                source_type, source_url, audio_path, storage_tier, file_size,
                track_no, disc_no, created_at, search_artists, search_album, album_pic,
                file_mtime_ms, scan_aux_sig
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'local', NULL, ?7, 'local', ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)";

    const UPSERT_LOCAL_TRACK_SQL: &'static str = "INSERT INTO tracks (
                num_id, raw_id, name, artists_json, album_json, duration_ms,
                source_type, source_url, audio_path, storage_tier, file_size,
                track_no, disc_no, created_at, search_artists, search_album, album_pic,
                file_mtime_ms, scan_aux_sig
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'local', NULL, ?7, 'local', ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)
             ON CONFLICT(num_id) DO UPDATE SET
                name = CASE WHEN excluded.name != '' AND excluded.name != 'Untitled' THEN excluded.name ELSE tracks.name END,
                artists_json = CASE WHEN excluded.artists_json != '[]' THEN excluded.artists_json ELSE tracks.artists_json END,
                album_json = CASE WHEN excluded.album_json != '{}' THEN excluded.album_json ELSE tracks.album_json END,
                duration_ms = CASE WHEN excluded.duration_ms > 0 THEN excluded.duration_ms ELSE tracks.duration_ms END,
                audio_path = COALESCE(excluded.audio_path, tracks.audio_path),
                storage_tier = 'local',
                file_size = CASE WHEN excluded.file_size > 0 THEN excluded.file_size ELSE tracks.file_size END,
                track_no = CASE WHEN excluded.track_no > 0 THEN excluded.track_no ELSE tracks.track_no END,
                disc_no = CASE WHEN excluded.disc_no != '' THEN excluded.disc_no ELSE tracks.disc_no END,
                search_artists = CASE WHEN excluded.artists_json != '[]' THEN excluded.search_artists ELSE tracks.search_artists END,
                search_album = CASE WHEN excluded.album_json != '{}' THEN excluded.search_album ELSE tracks.search_album END,
                album_pic = CASE WHEN excluded.album_json != '{}' THEN excluded.album_pic ELSE tracks.album_pic END,
                file_mtime_ms = excluded.file_mtime_ms,
                scan_aux_sig = excluded.scan_aux_sig";

    /// Bulk-load persisted `(file_mtime_ms, file_size, scan_aux_sig)` fingerprints for all local tracks
    /// under `folder_prefix` using the covering partial index `idx_tracks_local_scan_fp`.
    pub fn load_local_track_fingerprints(
        &self,
        folder_prefix: &str,
    ) -> HashMap<String, LocalTrackFingerprint> {
        let Some(conn) = self.read_pool.get() else {
            return HashMap::new();
        };
        let (prefix, upper) = Self::folder_prefix_bounds(folder_prefix);
        let mut stmt = match conn.prepare_cached(
            "SELECT audio_path, file_mtime_ms, file_size, scan_aux_sig
             FROM tracks
             WHERE storage_tier = 'local'
               AND (audio_path = ?1 OR (audio_path >= ?2 AND audio_path < ?3))",
        ) {
            Ok(s) => s,
            Err(_) => return HashMap::new(),
        };
        let mut map = HashMap::with_capacity(256);
        if let Ok(mut rows) = stmt.query(params![folder_prefix, prefix, upper]) {
            while let Ok(Some(r)) = rows.next() {
                if let (Ok(Some(path)), Ok(mtime), Ok(size), Ok(aux)) = (
                    r.get::<_, Option<String>>(0),
                    r.get::<_, i64>(1),
                    r.get::<_, i64>(2),
                    r.get::<_, i64>(3),
                ) {
                    map.insert(
                        path,
                        LocalTrackFingerprint {
                            file_mtime_ms: mtime,
                            file_size: size,
                            scan_aux_sig: aux,
                        },
                    );
                }
            }
        }
        map
    }

    /// Single-transaction batch upsert for pre-formatted local scan items and their sidecar/embedded lyrics.
    /// Keeps `storage_tier = 'local'` immutable and updates FTS5/summary triggers atomically.
    /// - On cold bulk loads (`tracks` empty & `>= 256` items): builds secondary indexes bottom-up and
    ///   populates FTS5 in a single set-based statement inside the same ACID transaction.
    /// - On warm bulk loads (`>= 64` items): syncs affected FTS5 rows in a single set-based statement.
    /// - On small incremental rescans (`< 64` items): uses live triggers directly with zero DDL.
    pub fn upsert_local_tracks_batch(&self, items: &[LocalTrackBatchItem]) -> Result<usize, String> {
        if items.is_empty() {
            return Ok(0);
        }
        let now = now_ms();
        let bulk_fts = items.len() >= 64;
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;

        let (cold_bulk_indexes, fts_was_empty) = if bulk_fts {
            tx.execute_batch(
                "DROP TRIGGER IF EXISTS trg_tracks_fts_ai;
                 DROP TRIGGER IF EXISTS trg_tracks_fts_au;",
            )
            .map_err(|e| e.to_string())?;
            let tracks_has_any: bool = tx
                .query_row("SELECT 1 FROM tracks LIMIT 1", [], |_| Ok(true))
                .optional()
                .map_err(|e| e.to_string())?
                .unwrap_or(false);
            let rebuild_indexes = !tracks_has_any && items.len() >= 256;
            if rebuild_indexes {
                tx.execute_batch(
                    "DROP INDEX IF EXISTS idx_tracks_tier_album_order;
                     DROP INDEX IF EXISTS idx_tracks_tier_album_nocase;
                     DROP INDEX IF EXISTS idx_tracks_tier_size;
                     DROP INDEX IF EXISTS idx_tracks_local_audio_path;
                     DROP INDEX IF EXISTS idx_tracks_local_scan_fp;",
                )
                .map_err(|e| e.to_string())?;
            }
            let fts_has_any: bool = tx
                .query_row("SELECT 1 FROM tracks_fts LIMIT 1", [], |_| Ok(true))
                .optional()
                .map_err(|e| e.to_string())?
                .unwrap_or(false);
            if fts_has_any {
                tx.execute_batch(
                    "CREATE TEMP TABLE IF NOT EXISTS _oto_scan_fts_ids (num_id INTEGER PRIMARY KEY);
                     DELETE FROM _oto_scan_fts_ids;",
                )
                .map_err(|e| e.to_string())?;
            }
            (rebuild_indexes, !fts_has_any)
        } else {
            (false, false)
        };

        {
            let use_plain_insert = cold_bulk_indexes
                && items.windows(2).all(|w| w[0].num_id < w[1].num_id);
            let mut track_stmt = tx
                .prepare_cached(if use_plain_insert {
                    Self::INSERT_LOCAL_TRACK_FAST_SQL
                } else {
                    Self::UPSERT_LOCAL_TRACK_SQL
                })
                .map_err(|e| e.to_string())?;
            let mut lrc_stmt = tx
                .prepare_cached(
                    "INSERT OR REPLACE INTO lyrics_cache (num_id, lrc, tlyric, updated_at)
                     VALUES (?1, ?2, '', ?3)",
                )
                .map_err(|e| e.to_string())?;
            let mut fts_id_stmt = if bulk_fts && !fts_was_empty {
                Some(
                    tx.prepare_cached(
                        "INSERT OR IGNORE INTO _oto_scan_fts_ids (num_id) VALUES (?1)",
                    )
                    .map_err(|e| e.to_string())?,
                )
            } else {
                None
            };

            for item in items {
                track_stmt
                    .execute(params![
                        item.num_id,
                        item.raw_id,
                        item.name,
                        item.artists_json,
                        item.album_json,
                        item.duration_ms,
                        item.audio_path,
                        item.file_size,
                        item.track_no,
                        item.disc_no,
                        now,
                        item.search_artists,
                        item.search_album,
                        item.album_pic,
                        item.file_mtime_ms,
                        item.scan_aux_sig,
                    ])
                    .map_err(|e| e.to_string())?;

                if let Some(ref mut id_stmt) = fts_id_stmt {
                    id_stmt
                        .execute(params![item.num_id])
                        .map_err(|e| e.to_string())?;
                }

                if let Some(ref lrc) = item.lyrics {
                    lrc_stmt
                        .execute(params![item.num_id, lrc, now])
                        .map_err(|e| e.to_string())?;
                }
            }
        }

        if cold_bulk_indexes {
            tx.execute_batch(Self::CREATE_TRACKS_SECONDARY_INDEXES_SQL)
                .map_err(|e| e.to_string())?;
        }

        if bulk_fts {
            if fts_was_empty {
                tx.execute_batch(
                    "INSERT INTO tracks_fts(rowid, name, artists, album)
                     SELECT num_id, name, search_artists, search_album
                     FROM tracks
                     WHERE storage_tier = 'local';",
                )
                .map_err(|e| e.to_string())?;
            } else {
                tx.execute_batch(
                    "DELETE FROM tracks_fts WHERE rowid IN (SELECT num_id FROM _oto_scan_fts_ids);
                     INSERT INTO tracks_fts(rowid, name, artists, album)
                     SELECT t.num_id, t.name, t.search_artists, t.search_album
                     FROM _oto_scan_fts_ids s
                     JOIN tracks t ON t.num_id = s.num_id
                     WHERE t.storage_tier = 'local';
                     DELETE FROM _oto_scan_fts_ids;",
                )
                .map_err(|e| e.to_string())?;
            }
            tx.execute_batch(Self::CREATE_TRACKS_FTS_AI_AU_SQL)
                .map_err(|e| e.to_string())?;
        }

        tx.commit().map_err(|e| e.to_string())?;
        Ok(items.len())
    }

    /// Batch-save lyrics entries inside a single SQLite transaction.
    pub fn save_lyrics_batch(&self, entries: &[(i64, &str, &str)]) -> Result<usize, String> {
        if entries.is_empty() {
            return Ok(0);
        }
        let now = now_ms();
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        {
            let mut stmt = tx
                .prepare_cached(
                    "INSERT OR REPLACE INTO lyrics_cache (num_id, lrc, tlyric, updated_at)
                     VALUES (?1, ?2, ?3, ?4)",
                )
                .map_err(|e| e.to_string())?;
            for &(num_id, lrc, tlyric) in entries {
                stmt.execute(params![num_id, lrc, tlyric, now])
                    .map_err(|e| e.to_string())?;
            }
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(entries.len())
    }

    /// Returns whether a track belongs in the permanent `library` tier (liked OR in any playlist).
    pub fn should_be_in_library_tier(&self, num_id: i64) -> bool {
        let Some(conn) = self.read_pool.get() else {
            return false;
        };
        let in_liked: bool = conn
            .prepare_cached("SELECT 1 FROM liked_songs WHERE num_id = ?1 LIMIT 1")
            .ok()
            .and_then(|mut s| s.query_row(params![num_id], |_| Ok(true)).optional().ok())
            .flatten()
            .unwrap_or(false);
        if in_liked {
            return true;
        }
        conn.prepare_cached("SELECT 1 FROM playlist_tracks WHERE num_id = ?1 LIMIT 1")
            .ok()
            .and_then(|mut s| s.query_row(params![num_id], |_| Ok(true)).optional().ok())
            .flatten()
            .unwrap_or(false)
    }

    /// Synchronize a track's audio file location with its current membership (`library/` vs `cache/`).
    /// NEVER touches tracks with `storage_tier == 'local'`!
    pub fn sync_track_tier(&self, num_id: i64) {
        let row: Option<(Option<String>, String)> = {
            let Ok(conn) = self.conn.lock() else { return };
            conn.query_row(
                "SELECT audio_path, storage_tier FROM tracks WHERE num_id = ?1",
                params![num_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .ok()
            .flatten()
        };

        let Some((Some(path_str), current_tier)) = row else {
            return;
        };

        // Local files are immutable and must stay in-place on user's disk
        if current_tier == "local" {
            return;
        }

        let should_keep = self.should_be_in_library_tier(num_id);
        let target_tier = if should_keep { "library" } else { "cache" };
        if current_tier == target_tier {
            return;
        }

        let old_path = PathBuf::from(&path_str);
        if !old_path.exists() {
            return;
        }
        let Some(file_name) = old_path.file_name() else {
            return;
        };
        let new_dir = if should_keep {
            &self.library_audio_dir
        } else {
            &self.cache_audio_dir
        };
        let new_path = new_dir.join(file_name);

        if fs::rename(&old_path, &new_path).is_ok()
            || (fs::copy(&old_path, &new_path).is_ok() && fs::remove_file(&old_path).is_ok())
        {
            if let Ok(conn) = self.conn.lock() {
                let _ = conn.execute(
                    "UPDATE tracks SET audio_path = ?1, storage_tier = ?2 WHERE num_id = ?3",
                    params![new_path.to_string_lossy().to_string(), target_tier, num_id],
                );
            }
        }
    }

    /// Record a freshly downloaded audio file into `library/` or `cache/` and enforce the LRU limit.
    pub fn attach_audio_file(
        &self,
        num_id: i64,
        temp_file: &Path,
        duration_ms: Option<i64>,
        force_library: bool,
    ) -> Result<PathBuf, String> {
        let ext = temp_file
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("m4a");
        let is_library = force_library || self.should_be_in_library_tier(num_id);
        let tier = if is_library { "library" } else { "cache" };
        let target_dir = if is_library {
            &self.library_audio_dir
        } else {
            &self.cache_audio_dir
        };
        let final_path = target_dir.join(format!("{}.{}", num_id, ext));

        if temp_file != final_path {
            if fs::rename(temp_file, &final_path).is_err() {
                fs::copy(temp_file, &final_path).map_err(|e| e.to_string())?;
                let _ = fs::remove_file(temp_file);
            }
        }

        let file_size = fs::metadata(&final_path)
            .map(|m| m.len() as i64)
            .unwrap_or(0);
        let now = now_ms();

        if self.get_track_storage_tier(num_id).as_deref() == Some("local") {
            return Err("Refusing to overwrite local storage tier track with streamed audio".into());
        }

        {
            let conn = self.conn.lock().map_err(|e| e.to_string())?;
            if let Some(dur) = duration_ms.filter(|d| *d > 0) {
                conn.execute(
                    "UPDATE tracks
                     SET audio_path = ?1, storage_tier = ?2, file_size = ?3,
                         duration_ms = ?4, last_played_at = ?5
                     WHERE num_id = ?6 AND storage_tier != 'local'",
                    params![
                        final_path.to_string_lossy().to_string(),
                        tier,
                        file_size,
                        dur,
                        now,
                        num_id
                    ],
                )
                .map_err(|e| e.to_string())?;
            } else {
                conn.execute(
                    "UPDATE tracks
                     SET audio_path = ?1, storage_tier = ?2, file_size = ?3,
                         last_played_at = ?4
                     WHERE num_id = ?5 AND storage_tier != 'local'",
                    params![
                        final_path.to_string_lossy().to_string(),
                        tier,
                        file_size,
                        now,
                        num_id
                    ],
                )
                .map_err(|e| e.to_string())?;
            }
        }

        if !is_library {
            if let Some(limit_bytes) = self.get_cache_limit_bytes() {
                self.enforce_lru_limit(limit_bytes);
            }
        }

        Ok(final_path)
    }

    pub fn set_track_source_url_if_empty(&self, num_id: i64, url: &str) {
        let conn = self.conn.lock().unwrap_or_else(|p| p.into_inner());
        let _ = conn.execute(
            "UPDATE tracks SET source_url = ?2 WHERE num_id = ?1 AND (source_url IS NULL OR source_url = '')",
            params![num_id, url],
        );
    }

    pub fn get_track_storage_tier(&self, num_id: i64) -> Option<String> {
        let conn = self.read_pool.get()?;
        let val = conn
            .prepare_cached("SELECT storage_tier FROM tracks WHERE num_id = ?1")
            .ok()?
            .query_row(params![num_id], |r| r.get(0))
            .optional()
            .ok()
            .flatten();
        val
    }

    pub fn get_cache_limit_bytes(&self) -> Option<u64> {
        match self.get_kv("cache_limit_mb") {
            Some(v) if v == "none" || v == "false" || v == "0" => None,
            Some(v) => v
                .parse::<u64>()
                .ok()
                .map(|mb| mb.saturating_mul(1024 * 1024))
                .or(Some(DEFAULT_CACHE_LIMIT_MB * 1024 * 1024)),
            None => Some(DEFAULT_CACHE_LIMIT_MB * 1024 * 1024),
        }
    }

    pub fn set_cache_limit_mb(&self, limit_mb: Option<u64>) {
        match limit_mb {
            Some(mb) if mb > 0 => {
                self.set_kv("cache_limit_mb", &mb.to_string());
                self.enforce_lru_limit(mb.saturating_mul(1024 * 1024));
            }
            _ => {
                self.set_kv("cache_limit_mb", "none");
            }
        }
    }

    /// Resolve the configured or auto-discovered Cloud Vault directory (e.g., Google Drive `OtoVault`).
    pub fn resolve_vault_dir(&self) -> Option<PathBuf> {
        if let Ok(v) = std::env::var("OTO_VAULT_DIR") {
            let t = v.trim();
            if !t.is_empty() {
                return Some(PathBuf::from(t));
            }
        }
        if let Some(saved) = self.get_kv("vault_dir") {
            let t = saved.trim();
            if t.is_empty() {
                return None;
            }
            return Some(PathBuf::from(t));
        }
        // Auto-probe common Google Drive for Desktop & local Vault locations
        let mut candidates = Vec::new();
        #[cfg(windows)]
        {
            for drive in ['G', 'H', 'I', 'D', 'E', 'C'] {
                candidates.push(PathBuf::from(format!(r"{}:\My Drive\OtoVault", drive)));
                candidates.push(PathBuf::from(format!(r"{}:\我的云端硬盘\OtoVault", drive)));
                candidates.push(PathBuf::from(format!(r"{}:\OtoVault", drive)));
            }
        }
        if let Some(home) = dirs::home_dir() {
            candidates.push(home.join("CloudBridge").join("OtoVault"));
            candidates.push(home.join("OtoVault"));
            candidates.push(home.join("Google Drive").join("My Drive").join("OtoVault"));
            candidates.push(home.join("GoogleDrive").join("OtoVault"));
        }
        for cand in candidates {
            if cand.is_dir() {
                return Some(cand);
            }
        }
        None
    }

    /// Resolve a track's audio file across Linux/Windows path conventions, portable `oto-data`, and Cloud Vault.
    pub fn resolve_audio_file(&self, num_id: i64, stored_path: Option<&str>) -> Option<(PathBuf, String)> {
        if let Some(s) = stored_path.filter(|p| !p.trim().is_empty()) {
            let direct = PathBuf::from(s);
            if direct.is_file() && fs::metadata(&direct).map(|m| m.len() > 1024).unwrap_or(false) {
                return Some((direct, String::new()));
            }
        }

        let mut filenames = Vec::new();
        if let Some(s) = stored_path {
            if let Some(base) = s.rsplit(['/', '\\']).next() {
                let trimmed = base.trim();
                if !trimmed.is_empty() {
                    filenames.push(trimmed.to_string());
                }
            }
        }
        for ext in ["m4a", "opus", "mp3", "flac", "webm", "ogg", "wav", "aac"] {
            let cand = format!("{}.{}", num_id, ext);
            if !filenames.contains(&cand) {
                filenames.push(cand);
            }
        }

        let mut search_dirs: Vec<(PathBuf, &str)> = vec![
            (self.library_audio_dir.clone(), "library"),
            (self.cache_audio_dir.clone(), "cache"),
        ];
        if let Some(vault) = self.resolve_vault_dir() {
            search_dirs.push((vault.join("audio").join("library"), "library"));
            search_dirs.push((vault.join("audio").join("cache"), "cache"));
        }

        for (dir, tier) in search_dirs {
            for name in &filenames {
                let candidate = dir.join(name);
                if candidate.is_file()
                    && fs::metadata(&candidate).map(|m| m.len() > 1024).unwrap_or(false)
                {
                    return Some((candidate, tier.to_string()));
                }
            }
        }
        None
    }

    /// Check if track already has a valid local audio file on disk (cache, library, vault, or local file).
    pub fn get_cached_audio_path(&self, num_id: i64) -> Option<(PathBuf, i64)> {
        let (path_opt, dur, current_tier): (Option<String>, i64, String) = {
            let conn = self.read_pool.get()?;
            let row = conn
                .prepare_cached(
                    "SELECT audio_path, duration_ms, storage_tier FROM tracks WHERE num_id = ?1",
                )
                .ok()?
                .query_row(params![num_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .optional()
                .ok()??;
            row
        };

        let (resolved_path, new_tier) = self.resolve_audio_file(num_id, path_opt.as_deref())?;

        // Self-heal cross-platform path in SQLite if it was relocated (e.g. Linux -> Windows)
        if !new_tier.is_empty() && current_tier != "local" {
            let new_path_str = resolved_path.to_string_lossy().to_string();
            if path_opt.as_deref() != Some(new_path_str.as_str()) {
                let fsize = fs::metadata(&resolved_path).map(|m| m.len() as i64).unwrap_or(0);
                if let Ok(conn) = self.conn.lock() {
                    let _ = conn.execute(
                        "UPDATE tracks SET audio_path = ?1, storage_tier = ?2, file_size = CASE WHEN ?3 > 0 THEN ?3 ELSE file_size END WHERE num_id = ?4 AND storage_tier != 'local'",
                        params![new_path_str, new_tier, fsize, num_id],
                    );
                }
            }
        }

        Some((resolved_path, dur))
    }

    /// Remove a corrupted or undecodable cached audio file and reset the track's audio_path.
    /// NEVER removes local storage tier files from user disk!
    pub fn invalidate_cached_audio(&self, num_id: i64) {
        let row: Option<(Option<String>, String)> = {
            let Ok(conn) = self.conn.lock() else { return };
            conn.query_row(
                "SELECT audio_path, storage_tier FROM tracks WHERE num_id = ?1",
                params![num_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .ok()
            .flatten()
        };
        if let Some((Some(p), tier)) = row {
            if tier == "cache" {
                let _ = fs::remove_file(&p);
                if let Ok(conn) = self.conn.lock() {
                    let _ = conn.execute(
                        "UPDATE tracks SET audio_path = NULL, storage_tier = 'none', file_size = 0 WHERE num_id = ?1",
                        params![num_id],
                    );
                }
            }
        }
    }

    /// Evicts oldest tracks in `cache/` tier when total `cache/` bytes exceed `max_bytes`.
    /// 100% strict: NEVER deletes `library` or `local` files!
    pub fn enforce_lru_limit(&self, max_bytes: u64) {
        let Ok(conn) = self.conn.lock() else { return };
        let total_cache_bytes: i64 = conn
            .query_row(
                "SELECT COALESCE(SUM(file_size), 0) FROM tracks WHERE storage_tier = 'cache'",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);

        if (total_cache_bytes as u64) <= max_bytes {
            return;
        }

        let mut stmt = match conn.prepare(
            "SELECT num_id, audio_path, file_size
             FROM tracks
             WHERE storage_tier = 'cache' AND audio_path IS NOT NULL
             ORDER BY MAX(last_played_at, web_last_played_at, created_at) ASC",
        ) {
            Ok(s) => s,
            Err(_) => return,
        };

        let candidates: Vec<(i64, String, i64)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .ok()
            .map(|rows| rows.filter_map(Result::ok).collect())
            .unwrap_or_default();

        let mut current = total_cache_bytes as u64;
        let mut evicted_ids = Vec::new();
        for (num_id, path_str, size) in candidates {
            if current <= max_bytes {
                break;
            }
            let _ = fs::remove_file(&path_str);
            evicted_ids.push(num_id);
            current = current.saturating_sub(size.max(0) as u64);
        }
        if !evicted_ids.is_empty() {
            let _ = conn.execute_batch("BEGIN IMMEDIATE;");
            if let Ok(mut upd) = conn.prepare_cached(
                "UPDATE tracks SET audio_path = NULL, storage_tier = 'none', file_size = 0 WHERE num_id = ?1",
            ) {
                for num_id in evicted_ids {
                    let _ = upd.execute(params![num_id]);
                }
            }
            let _ = conn.execute_batch("COMMIT;");
        }
    }

    pub fn clear_lru_cache(&self) -> Result<(), String> {
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let rows: Vec<(i64, Option<String>)> = {
            let mut stmt = conn
                .prepare("SELECT num_id, audio_path FROM tracks WHERE storage_tier = 'cache'")
                .map_err(|e| e.to_string())?;
            let collected = stmt
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                .map_err(|e| e.to_string())?
                .filter_map(Result::ok)
                .collect();
            collected
        };

        for (_, path_opt) in &rows {
            if let Some(p) = path_opt {
                let _ = fs::remove_file(p);
            }
        }
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        tx.execute(
            "UPDATE tracks SET audio_path = NULL, storage_tier = 'none', file_size = 0 WHERE storage_tier = 'cache'",
            [],
        )
        .map_err(|e| e.to_string())?;
        tx.commit().map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn get_cache_stats(&self) -> Value {
        let Some(conn) = self.read_pool.get() else {
            return json!({
                "cacheBytes": 0, "cacheCount": 0,
                "libraryBytes": 0, "libraryCount": 0,
                "localBytes": 0, "localCount": 0
            });
        };
        let mut cache_bytes = 0i64;
        let mut cache_count = 0i64;
        let mut lib_bytes = 0i64;
        let mut lib_count = 0i64;
        let mut local_bytes = 0i64;
        let mut local_count = 0i64;

        if let Ok(mut stmt) = conn.prepare_cached(
            "SELECT storage_tier, COALESCE(SUM(file_size), 0), COUNT(*)
             FROM tracks
             WHERE storage_tier IN ('cache', 'library', 'local')
             GROUP BY storage_tier",
        ) {
            if let Ok(rows) = stmt.query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            }) {
                for (tier, bytes, count) in rows.filter_map(Result::ok) {
                    match tier.as_str() {
                        "cache" => {
                            cache_bytes = bytes;
                            cache_count = count;
                        }
                        "library" => {
                            lib_bytes = bytes;
                            lib_count = count;
                        }
                        "local" => {
                            local_bytes = bytes;
                            local_count = count;
                        }
                        _ => {}
                    }
                }
            }
        }

        json!({
            "cacheBytes": cache_bytes,
            "cacheCount": cache_count,
            "libraryBytes": lib_bytes,
            "libraryCount": lib_count,
            "localBytes": local_bytes,
            "localCount": local_count,
        })
    }

    /// Format a database track row into the standard Vue Track object.
    pub fn get_track_json(&self, num_id: i64) -> Option<Value> {
        let conn = self.read_pool.get()?;
        let val = conn
            .prepare_cached(
                "SELECT num_id, raw_id, name, artists_json, album_json, duration_ms,
                        source_type, source_url, storage_tier, audio_path, track_no, disc_no, play_count
                 FROM tracks WHERE num_id = ?1",
            )
            .ok()?
            .query_row(params![num_id], row_to_track_json)
            .optional()
            .ok()
            .flatten();
        val
    }

    pub fn like_track(&self, num_id: i64, like: bool) -> Result<(), String> {
        let now = now_ms();
        let num_key = num_id.to_string();
        let pt_key = format!("{}::{}", LIKED_PLAYLIST_SYNC_UID, num_id);
        {
            let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
            let tx = conn.transaction().map_err(|e| e.to_string())?;
            if like {
                let prev_tomb = tombstone_ts(&tx, "liked_song", &num_key)
                    .max(tombstone_ts(&tx, "playlist_track", &pt_key));
                let ts = now.max(prev_tomb.saturating_add(1));
                clear_tombstone(&tx, "liked_song", &num_key);
                clear_tombstone(&tx, "playlist_track", &pt_key);
                tx.execute(
                    "INSERT OR REPLACE INTO liked_songs (num_id, added_at) VALUES (?1, ?2)",
                    params![num_id, ts],
                )
                .map_err(|e| e.to_string())?;
                tx.execute(
                    "INSERT OR REPLACE INTO playlist_tracks (playlist_id, num_id, position, added_at)
                     VALUES (?1, ?2, 0, ?3)",
                    params![LIKED_PLAYLIST_ID, num_id, ts],
                )
                .map_err(|e| e.to_string())?;
                let _ = tx.execute(
                    "UPDATE playlists SET updated_at = MAX(updated_at, ?1) WHERE id = ?2",
                    params![ts, LIKED_PLAYLIST_ID],
                );
            } else {
                let prev_liked: i64 = tx
                    .query_row(
                        "SELECT added_at FROM liked_songs WHERE num_id = ?1",
                        params![num_id],
                        |r| r.get(0),
                    )
                    .optional()
                    .ok()
                    .flatten()
                    .unwrap_or(0);
                let prev_pt: i64 = tx
                    .query_row(
                        "SELECT added_at FROM playlist_tracks WHERE playlist_id = ?1 AND num_id = ?2",
                        params![LIKED_PLAYLIST_ID, num_id],
                        |r| r.get(0),
                    )
                    .optional()
                    .ok()
                    .flatten()
                    .unwrap_or(0);
                let ts = now.max(prev_liked.max(prev_pt).saturating_add(1));
                record_tombstone(&tx, "liked_song", &num_key, ts);
                record_tombstone(&tx, "playlist_track", &pt_key, ts);
                tx.execute("DELETE FROM liked_songs WHERE num_id = ?1", params![num_id])
                    .map_err(|e| e.to_string())?;
                tx.execute(
                    "DELETE FROM playlist_tracks WHERE playlist_id = ?1 AND num_id = ?2",
                    params![LIKED_PLAYLIST_ID, num_id],
                )
                .map_err(|e| e.to_string())?;
                let _ = tx.execute(
                    "UPDATE playlists SET updated_at = MAX(updated_at, ?1) WHERE id = ?2",
                    params![ts, LIKED_PLAYLIST_ID],
                );
            }
            tx.commit().map_err(|e| e.to_string())?;
        }
        self.sync_track_tier(num_id);
        Ok(())
    }

    pub fn get_liked_song_ids(&self) -> Vec<i64> {
        let Some(conn) = self.read_pool.get() else {
            return vec![];
        };
        let mut stmt = match conn.prepare_cached("SELECT num_id FROM liked_songs ORDER BY added_at DESC") {
            Ok(s) => s,
            Err(_) => return vec![],
        };
        stmt.query_map([], |r| r.get(0))
            .ok()
            .map(|rows| rows.filter_map(Result::ok).collect())
            .unwrap_or_default()
    }

    pub fn like_track_web(&self, num_id: i64, like: bool) -> Result<(), String> {
        let now = now_ms();
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        if like {
            conn.execute(
                "INSERT OR REPLACE INTO web_liked_songs (num_id, added_at) VALUES (?1, ?2)",
                params![num_id, now],
            )
            .map_err(|e| e.to_string())?;
        } else {
            conn.execute("DELETE FROM web_liked_songs WHERE num_id = ?1", params![num_id])
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub fn get_web_liked_song_ids(&self) -> Vec<i64> {
        let Some(conn) = self.read_pool.get() else {
            return vec![];
        };
        let mut stmt = match conn.prepare_cached("SELECT num_id FROM web_liked_songs ORDER BY added_at DESC") {
            Ok(s) => s,
            Err(_) => return vec![],
        };
        stmt.query_map([], |r| r.get(0))
            .ok()
            .map(|rows| rows.filter_map(Result::ok).collect())
            .unwrap_or_default()
    }

    pub fn record_play(&self, num_id: i64) {
        if let Ok(conn) = self.conn.lock() {
            if let Ok(mut stmt) = conn.prepare_cached(
                "UPDATE tracks
                 SET play_count = play_count + 1, last_played_at = ?1
                 WHERE num_id = ?2",
            ) {
                let _ = stmt.execute(params![now_ms(), num_id]);
            }
        }
    }

    pub fn record_web_play(&self, num_id: i64) {
        if let Ok(conn) = self.conn.lock() {
            if let Ok(mut stmt) = conn.prepare_cached(
                "UPDATE tracks
                 SET web_play_count = web_play_count + 1, web_last_played_at = ?1
                 WHERE num_id = ?2",
            ) {
                let _ = stmt.execute(params![now_ms(), num_id]);
            }
        }
    }

    pub fn get_play_history(&self, limit: usize) -> Vec<Value> {
        let Some(conn) = self.read_pool.get() else {
            return vec![];
        };
        let mut stmt = match conn.prepare_cached(
            "SELECT t.num_id, t.raw_id, t.name, t.artists_json, t.album_json, t.duration_ms,
                    t.source_type, t.source_url, t.storage_tier, t.audio_path, t.track_no, t.disc_no, t.play_count
             FROM tracks t
             WHERE t.play_count > 0
               AND NOT (
                   EXISTS (
                       SELECT 1 FROM playlist_tracks pt
                       JOIN playlists p ON p.id = pt.playlist_id
                       WHERE pt.num_id = t.num_id AND p.owner != 'me'
                   )
                   AND NOT EXISTS (
                       SELECT 1 FROM playlist_tracks pt
                       JOIN playlists p ON p.id = pt.playlist_id
                       WHERE pt.num_id = t.num_id AND p.owner = 'me'
                   )
                   AND NOT EXISTS (
                       SELECT 1 FROM liked_songs ls WHERE ls.num_id = t.num_id
                   )
               )
             ORDER BY t.last_played_at DESC
             LIMIT ?1",
        ) {
            Ok(s) => s,
            Err(_) => return vec![],
        };

        stmt.query_map(params![limit as i64], |r| {
            let play_count: i64 = r.get(12)?;
            let song = row_to_track_json(r)?;
            let mut item = Map::with_capacity(3);
            item.insert("playCount".into(), Value::from(play_count));
            item.insert("score".into(), Value::from((play_count * 10).min(100)));
            item.insert("song".into(), song);
            Ok(Value::Object(item))
        })
        .ok()
        .map(|rows| rows.filter_map(Result::ok).collect())
        .unwrap_or_default()
    }

    pub fn create_playlist(&self, name: &str, description: &str, cover_url: &str) -> Result<i64, String> {
        self.create_playlist_with_owner(name, description, cover_url, "me")
    }

    pub fn create_playlist_with_owner(
        &self,
        name: &str,
        description: &str,
        cover_url: &str,
        owner: &str,
    ) -> Result<i64, String> {
        let now = now_ms();
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let final_cover = if cover_url.is_empty() || cover_url.contains("126.net") {
            BLANK_COVER_URL
        } else {
            cover_url
        };
        let clean_owner = if owner.trim().is_empty() { "me" } else { owner.trim() };
        let next_sort_order: i64 = conn
            .query_row(
                "SELECT COALESCE(MAX(sort_order), 0) + 1 FROM playlists WHERE id != 1",
                [],
                |r| r.get(0),
            )
            .unwrap_or(1);
        let sync_uid = generate_sync_uid();
        conn.execute(
            "INSERT INTO playlists (name, description, cover_url, owner, sort_order, sync_uid, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
            params![name, description, final_cover, clean_owner, next_sort_order, sync_uid, now],
        )
        .map_err(|e| e.to_string())?;
        Ok(conn.last_insert_rowid())
    }

    pub fn set_playlist_owner(&self, pid: i64, owner: &str) -> Result<(), String> {
        if pid == LIKED_PLAYLIST_ID {
            return Err("Cannot change owner of Liked Songs playlist".into());
        }
        let clean_owner = if owner.trim().is_empty() { "me" } else { owner.trim() };
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let updated = conn
            .execute(
                "UPDATE playlists SET owner = ?1, updated_at = MAX(updated_at + 1, ?2) WHERE id = ?3",
                params![clean_owner, now_ms(), pid],
            )
            .map_err(|e| e.to_string())?;
        if updated == 0 {
            return Err(format!("Playlist {} not found", pid));
        }
        Ok(())
    }

    pub fn rename_playlist(&self, pid: i64, name: &str) -> Result<(), String> {
        self.update_playlist_meta(pid, Some(name), None, None, None)
    }

    pub fn update_playlist_meta(
        &self,
        pid: i64,
        name: Option<&str>,
        description: Option<&str>,
        pinned: Option<bool>,
        tags: Option<&str>,
    ) -> Result<(), String> {
        if pid == LIKED_PLAYLIST_ID {
            return Err("Cannot modify Liked Songs playlist metadata".into());
        }
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let current: Option<(String, String, i64, String, String, i64)> = conn
            .query_row(
                "SELECT name, description, COALESCE(pinned, 0), COALESCE(tags, ''),
                        COALESCE(owner, 'me'), COALESCE(sort_order, 0)
                 FROM playlists WHERE id = ?1",
                params![pid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
            )
            .optional()
            .map_err(|e| e.to_string())?;

        let Some((cur_name, cur_desc, cur_pinned, cur_tags, cur_owner, cur_sort_order)) = current else {
            return Err(format!("Playlist {} not found", pid));
        };

        let next_name = match name {
            Some(raw) => {
                let trimmed = raw.trim();
                if trimmed.is_empty() {
                    return Err("Playlist name cannot be empty".into());
                }
                trimmed.to_string()
            }
            None => cur_name,
        };
        let next_desc = match description {
            Some(raw) => raw.trim().to_string(),
            None => cur_desc,
        };
        let next_pinned: i64 = match pinned {
            Some(true) => 1,
            Some(false) => 0,
            None => cur_pinned,
        };
        let next_tags = match tags {
            Some(raw) => Self::normalize_tags_storage(raw),
            None => cur_tags,
        };
        // When toggling pin state via button/menu, slot the playlist at the top of its target section
        // (first in pinned section when pinning; first in regular section when unpinning).
        let next_sort_order: i64 = if next_pinned != cur_pinned {
            conn.query_row(
                "SELECT COALESCE(MIN(sort_order), 1) - 1
                 FROM playlists
                 WHERE id != 1 AND id != ?1 AND COALESCE(owner, 'me') = ?2 AND COALESCE(pinned, 0) = ?3",
                params![pid, cur_owner, next_pinned],
                |r| r.get(0),
            )
            .unwrap_or(cur_sort_order)
        } else {
            cur_sort_order
        };

        conn.execute(
            "UPDATE playlists
             SET name = ?1, description = ?2, pinned = ?3, tags = ?4, sort_order = ?5, updated_at = MAX(updated_at + 1, ?6)
             WHERE id = ?7",
            params![
                next_name,
                next_desc,
                next_pinned,
                next_tags,
                next_sort_order,
                now_ms(),
                pid
            ],
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn reorder_playlists(&self, entries: &[(i64, Option<bool>)]) -> Result<(), String> {
        let now = now_ms();
        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        let mut rank: i64 = 1;
        for &(pid, pinned_opt) in entries {
            if pid <= LIKED_PLAYLIST_ID {
                continue;
            }
            if let Some(is_pinned) = pinned_opt {
                tx.execute(
                    "UPDATE playlists SET sort_order = ?1, pinned = ?2, updated_at = MAX(updated_at, ?3) WHERE id = ?4",
                    params![rank, if is_pinned { 1i64 } else { 0i64 }, now, pid],
                )
                .map_err(|e| e.to_string())?;
            } else {
                tx.execute(
                    "UPDATE playlists SET sort_order = ?1, updated_at = MAX(updated_at, ?2) WHERE id = ?3",
                    params![rank, now, pid],
                )
                .map_err(|e| e.to_string())?;
            }
            rank += 1;
        }
        tx.commit().map_err(|e| e.to_string())?;
        Ok(())
    }

    fn normalize_tags_storage(raw: &str) -> String {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return String::new();
        }
        if trimmed == "-" {
            return "-".to_string();
        }
        let parsed = Self::parse_tags_list(trimmed);
        if parsed.is_empty() {
            "-".to_string()
        } else {
            parsed.join(",")
        }
    }

    fn parse_tags_list(raw: &str) -> Vec<String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed == "-" {
            return vec![];
        }
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for part in trimmed.split(|c| c == ',' || c == '，' || c == '、' || c == '/' || c == ';') {
            let clean = part.trim().trim_start_matches('#').trim();
            if clean.is_empty() {
                continue;
            }
            let upper = clean.to_uppercase();
            if upper.len() > 24 {
                continue;
            }
            if seen.insert(upper.clone()) {
                out.push(upper);
                if out.len() >= 6 {
                    break;
                }
            }
        }
        out
    }

    fn infer_playlist_tags(name: &str, description: &str, owner: &str) -> Vec<String> {
        if owner != "me" {
            return vec![];
        }
        let hay = format!("{} {}", name, description).to_lowercase();
        let mut out = Vec::new();
        let rules: [(&str, &[&str]); 4] = [
            (
                "SLEEP",
                &[
                    "lullaby",
                    "助眠",
                    "睡前",
                    "被窝",
                    "八音盒",
                    "梦境",
                    "暖牛奶",
                    "sleep",
                    "bedtime",
                    "dreamy",
                ],
            ),
            (
                "FOCUS",
                &[
                    "deep work",
                    "专注",
                    "心流",
                    "纯器乐",
                    "instrumental",
                    "lo-fi",
                    "lofi",
                    "study",
                    "coding",
                    "游戏原声",
                    "soundtrack",
                    "ost",
                    "jazzhop",
                ],
            ),
            (
                "NIGHT",
                &[
                    "after hours",
                    "midnight",
                    "late-night",
                    "late night",
                    "午夜",
                    "雨夜",
                    "深夜",
                    "迷幻",
                    "nocturne",
                ],
            ),
            (
                "GROOVE",
                &[
                    "bounce",
                    "2-step",
                    "ukg",
                    "garage",
                    "drill",
                    "afroswing",
                    "amapiano",
                    "future funk",
                    "kawaii bass",
                    "hip-hop",
                    "hip hop",
                    "pluggnb",
                    "groove",
                    "funk",
                    "afro-k",
                    "dance",
                    "club",
                ],
            ),
        ];
        let is_sleep = rules[0].1.iter().any(|kw| hay.contains(kw));
        for (tag, keywords) in rules {
            if tag == "FOCUS" && is_sleep {
                continue;
            }
            if keywords.iter().any(|kw| hay.contains(kw)) {
                out.push(tag.to_string());
                if out.len() >= 2 {
                    break;
                }
            }
        }
        out
    }

    pub fn record_playlist_play(&self, pid: i64) {
        if pid <= 0 {
            return;
        }
        if let Ok(conn) = self.conn.lock() {
            let _ = conn.execute(
                "UPDATE playlists SET last_played_at = ?1 WHERE id = ?2",
                params![now_ms(), pid],
            );
        }
    }

    pub fn delete_playlist(&self, pid: i64) -> Result<(), String> {
        if pid == LIKED_PLAYLIST_ID {
            return Err("Cannot delete Liked Songs playlist".into());
        }
        let affected_library_tracks: Vec<i64> = {
            let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
            let tx = conn.transaction().map_err(|e| e.to_string())?;
            let ids: Vec<i64> = {
                let mut stmt = tx
                    .prepare_cached(
                        "SELECT pt.num_id
                         FROM playlist_tracks pt
                         JOIN tracks t ON t.num_id = pt.num_id
                         WHERE pt.playlist_id = ?1
                           AND t.storage_tier = 'library'
                           AND t.audio_path IS NOT NULL",
                    )
                    .map_err(|e| e.to_string())?;
                let collected = stmt
                    .query_map(params![pid], |r| r.get(0))
                    .map_err(|e| e.to_string())?
                    .filter_map(Result::ok)
                    .collect();
                collected
            };
            let pl_meta: Option<(String, i64)> = tx
                .query_row(
                    "SELECT sync_uid, updated_at FROM playlists WHERE id = ?1",
                    params![pid],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .ok()
                .flatten();
            if let Some((sync_uid, prev_updated)) = pl_meta {
                if !sync_uid.trim().is_empty() {
                    let del_ts = now_ms().max(prev_updated.saturating_add(1));
                    record_tombstone(&tx, "playlist", &sync_uid, del_ts);
                }
            }
            tx.execute("DELETE FROM playlist_tracks WHERE playlist_id = ?1", params![pid])
                .map_err(|e| e.to_string())?;
            tx.execute("DELETE FROM playlists WHERE id = ?1", params![pid])
                .map_err(|e| e.to_string())?;
            tx.commit().map_err(|e| e.to_string())?;
            ids
        };
        for tid in affected_library_tracks {
            self.sync_track_tier(tid);
        }
        Ok(())
    }

    pub fn add_track_to_playlist(&self, pid: i64, num_id: i64) -> Result<bool, String> {
        let now = now_ms();
        let (inserted, needs_tier_sync) = {
            let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
            let tx = conn.transaction().map_err(|e| e.to_string())?;
            let sync_uid = playlist_sync_uid_conn(&tx, pid);
            let mut ts = now;
            if let Some(ref uid) = sync_uid {
                let pt_key = format!("{}::{}", uid, num_id);
                let prev_tomb = tombstone_ts(&tx, "playlist_track", &pt_key);
                ts = ts.max(prev_tomb.saturating_add(1));
                clear_tombstone(&tx, "playlist_track", &pt_key);
            }
            if pid == LIKED_PLAYLIST_ID {
                let num_key = num_id.to_string();
                let prev_tomb = tombstone_ts(&tx, "liked_song", &num_key);
                ts = ts.max(prev_tomb.saturating_add(1));
                clear_tombstone(&tx, "liked_song", &num_key);
            }
            let changed = tx
                .execute(
                    "INSERT OR IGNORE INTO playlist_tracks (playlist_id, num_id, position, added_at)
                     VALUES (?1, ?2, 0, ?3)",
                    params![pid, num_id, ts],
                )
                .map_err(|e| e.to_string())?;
            if changed == 0 {
                return Ok(false);
            }
            if pid == LIKED_PLAYLIST_ID {
                let _ = tx.execute(
                    "INSERT OR REPLACE INTO liked_songs (num_id, added_at) VALUES (?1, ?2)",
                    params![num_id, ts],
                );
            }
            let _ = tx.execute(
                "UPDATE playlists SET updated_at = MAX(updated_at, ?1) WHERE id = ?2",
                params![ts, pid],
            );
            let is_cache: bool = tx
                .query_row(
                    "SELECT 1 FROM tracks WHERE num_id = ?1 AND storage_tier = 'cache' AND audio_path IS NOT NULL LIMIT 1",
                    params![num_id],
                    |_| Ok(true),
                )
                .optional()
                .ok()
                .flatten()
                .unwrap_or(false);
            tx.commit().map_err(|e| e.to_string())?;
            (true, is_cache)
        };
        if needs_tier_sync {
            self.sync_track_tier(num_id);
        }
        Ok(inserted)
    }

    pub fn add_tracks_to_playlist_ordered(&self, pid: i64, num_ids: &[i64]) -> Result<usize, String> {
        if num_ids.is_empty() {
            return Ok(0);
        }
        let now = now_ms();
        let (inserted_count, cache_tier_ids) = {
            let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
            let tx = conn.transaction().map_err(|e| e.to_string())?;
            let max_pos: i64 = tx
                .query_row(
                    "SELECT COALESCE(MAX(position), -1) FROM playlist_tracks WHERE playlist_id = ?1",
                    params![pid],
                    |r| r.get(0),
                )
                .unwrap_or(-1);

            let sync_uid = playlist_sync_uid_conn(&tx, pid);
            let mut max_ts = now;
            let mut inserted_ids = Vec::with_capacity(num_ids.len());
            {
                let mut ins_pt = tx
                    .prepare_cached(
                        "INSERT OR IGNORE INTO playlist_tracks (playlist_id, num_id, position, added_at)
                         VALUES (?1, ?2, ?3, ?4)",
                    )
                    .map_err(|e| e.to_string())?;
                let mut ins_liked = if pid == LIKED_PLAYLIST_ID {
                    Some(
                        tx.prepare_cached(
                            "INSERT OR REPLACE INTO liked_songs (num_id, added_at) VALUES (?1, ?2)",
                        )
                        .map_err(|e| e.to_string())?,
                    )
                } else {
                    None
                };

                for (idx, &num_id) in num_ids.iter().enumerate() {
                    let pos = (max_pos + 1) + (idx as i64);
                    let mut item_ts = now;
                    if let Some(ref uid) = sync_uid {
                        let pt_key = format!("{}::{}", uid, num_id);
                        let prev_tomb = tombstone_ts(&tx, "playlist_track", &pt_key);
                        item_ts = item_ts.max(prev_tomb.saturating_add(1));
                        clear_tombstone(&tx, "playlist_track", &pt_key);
                    }
                    if pid == LIKED_PLAYLIST_ID {
                        let num_key = num_id.to_string();
                        let prev_tomb = tombstone_ts(&tx, "liked_song", &num_key);
                        item_ts = item_ts.max(prev_tomb.saturating_add(1));
                        clear_tombstone(&tx, "liked_song", &num_key);
                    }
                    let changed = ins_pt
                        .execute(params![pid, num_id, pos, item_ts])
                        .map_err(|e| e.to_string())?;
                    if changed > 0 {
                        if let Some(ref mut liked_stmt) = ins_liked {
                            let _ = liked_stmt.execute(params![num_id, item_ts]);
                        }
                        max_ts = max_ts.max(item_ts);
                        inserted_ids.push(num_id);
                    }
                }
            }

            if !inserted_ids.is_empty() {
                let _ = tx.execute(
                    "UPDATE playlists SET updated_at = MAX(updated_at, ?1) WHERE id = ?2",
                    params![max_ts, pid],
                );
            }

            // Only 'cache' tier tracks with an on-disk audio_path need promotion to 'library'
            let mut to_promote = Vec::new();
            if !inserted_ids.is_empty() {
                if let Ok(mut tier_stmt) = tx.prepare_cached(
                    "SELECT 1 FROM tracks WHERE num_id = ?1 AND storage_tier = 'cache' AND audio_path IS NOT NULL LIMIT 1",
                ) {
                    for &tid in &inserted_ids {
                        let is_cache = tier_stmt
                            .query_row(params![tid], |_| Ok(true))
                            .optional()
                            .ok()
                            .flatten()
                            .unwrap_or(false);
                        if is_cache {
                            to_promote.push(tid);
                        }
                    }
                }
            }

            tx.commit().map_err(|e| e.to_string())?;
            (inserted_ids.len(), to_promote)
        };
        for tid in cache_tier_ids {
            self.sync_track_tier(tid);
        }
        Ok(inserted_count)
    }

    pub fn get_latest_played_track(&self) -> Option<Value> {
        let conn = self.read_pool.get()?;
        let val = conn
            .prepare_cached(
                "SELECT t.num_id, t.raw_id, t.name, t.artists_json, t.album_json, t.duration_ms,
                        t.source_type, t.source_url, t.storage_tier, t.audio_path, t.track_no, t.disc_no, t.play_count
                 FROM tracks t
                 WHERE NOT (
                     EXISTS (
                         SELECT 1 FROM playlist_tracks pt
                         JOIN playlists p ON p.id = pt.playlist_id
                         WHERE pt.num_id = t.num_id AND p.owner != 'me'
                     )
                     AND NOT EXISTS (
                         SELECT 1 FROM playlist_tracks pt
                         JOIN playlists p ON p.id = pt.playlist_id
                         WHERE pt.num_id = t.num_id AND p.owner = 'me'
                     )
                     AND NOT EXISTS (
                         SELECT 1 FROM liked_songs ls WHERE ls.num_id = t.num_id
                     )
                 )
                 ORDER BY CASE WHEN t.last_played_at > 0 THEN t.last_played_at ELSE t.created_at END DESC
                 LIMIT 1",
            )
            .ok()?
            .query_row([], row_to_track_json)
            .optional()
            .ok()
            .flatten();
        val
    }

    pub fn remove_track_from_playlist(&self, pid: i64, num_id: i64) -> Result<(), String> {
        let now = now_ms();
        {
            let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
            let tx = conn.transaction().map_err(|e| e.to_string())?;
            let prev_added: i64 = tx
                .query_row(
                    "SELECT added_at FROM playlist_tracks WHERE playlist_id = ?1 AND num_id = ?2",
                    params![pid, num_id],
                    |r| r.get(0),
                )
                .optional()
                .ok()
                .flatten()
                .unwrap_or(0);
            let ts = now.max(prev_added.saturating_add(1));
            if let Some(uid) = playlist_sync_uid_conn(&tx, pid) {
                let pt_key = format!("{}::{}", uid, num_id);
                record_tombstone(&tx, "playlist_track", &pt_key, ts);
            }
            tx.execute(
                "DELETE FROM playlist_tracks WHERE playlist_id = ?1 AND num_id = ?2",
                params![pid, num_id],
            )
            .map_err(|e| e.to_string())?;
            if pid == LIKED_PLAYLIST_ID {
                record_tombstone(&tx, "liked_song", &num_id.to_string(), ts);
                let _ = tx.execute("DELETE FROM liked_songs WHERE num_id = ?1", params![num_id]);
            }
            let _ = tx.execute(
                "UPDATE playlists SET updated_at = MAX(updated_at, ?1) WHERE id = ?2",
                params![ts, pid],
            );
            tx.commit().map_err(|e| e.to_string())?;
        }
        self.sync_track_tier(num_id);
        Ok(())
    }

    pub fn list_playlists(&self) -> Vec<Value> {
        self.list_playlists_filtered(None)
    }

    fn compute_playlist_summaries_batch(&self, pids: &[i64]) -> HashMap<i64, PlaylistSummary> {
        let mut results: HashMap<i64, PlaylistSummary> = HashMap::with_capacity(pids.len());
        if pids.is_empty() {
            return results;
        }
        let Some(conn) = self.read_pool.get() else {
            return results;
        };

        struct SummaryAcc {
            summary: PlaylistSummary,
            seen_covers: HashSet<String>,
            seen_artists: HashSet<String>,
            seen_terms: HashSet<String>,
            search_parts: Vec<String>,
            search_len: usize,
        }

        let mut accs: HashMap<i64, SummaryAcc> = HashMap::with_capacity(pids.len());
        for &pid in pids {
            accs.insert(
                pid,
                SummaryAcc {
                    summary: PlaylistSummary::default(),
                    seen_covers: HashSet::new(),
                    seen_artists: HashSet::new(),
                    seen_terms: HashSet::new(),
                    search_parts: Vec::new(),
                    search_len: 0,
                },
            );
        }

        let process_row = |acc: &mut SummaryAcc,
                           num_id: i64,
                           track_name: String,
                           search_artists: String,
                           album_pic: String,
                           artists_json: String,
                           album_json: String,
                           dt: i64| {
            acc.summary.track_count += 1;
            acc.summary.total_duration_ms += if dt > 0 { dt } else { 0 };

            let need_artists = acc.summary.preview_artists.len() < 5;
            let need_covers = acc.summary.preview_covers.len() < 4;
            let need_tracks = acc.summary.preview_tracks.len() < 5;
            let need_search = acc.search_len < 4000;
            if !need_artists && !need_covers && !need_tracks && !need_search {
                return;
            }

            let mut first_artist = String::new();
            if need_artists || need_tracks || need_search {
                if !search_artists.is_empty() {
                    for raw_name in search_artists.split('\n') {
                        let clean = raw_name.trim();
                        if clean.is_empty()
                            || clean.eq_ignore_ascii_case("unknown")
                            || clean.eq_ignore_ascii_case("unknown artist")
                        {
                            continue;
                        }
                        if first_artist.is_empty() {
                            first_artist = clean.to_string();
                        }
                        if acc.summary.preview_artists.len() < 5 || acc.search_len < 4000 {
                            let lower = clean.to_lowercase();
                            if acc.summary.preview_artists.len() < 5
                                && acc.seen_artists.insert(lower.clone())
                            {
                                acc.summary.preview_artists.push(clean.to_string());
                            }
                            if acc.search_len < 4000 && acc.seen_terms.insert(lower.clone()) {
                                acc.search_len += lower.len() + 1;
                                acc.search_parts.push(lower);
                            }
                        } else if !need_tracks {
                            break;
                        }
                    }
                } else if artists_json != "[]" {
                    if let Ok(arr) = serde_json::from_str::<Vec<FastArtist>>(&artists_json) {
                        for a in arr {
                            if let Some(an) = a.name {
                                let clean = an.trim();
                                if clean.is_empty()
                                    || clean.eq_ignore_ascii_case("unknown")
                                    || clean.eq_ignore_ascii_case("unknown artist")
                                {
                                    continue;
                                }
                                if first_artist.is_empty() {
                                    first_artist = clean.to_string();
                                }
                                if acc.summary.preview_artists.len() < 5 || acc.search_len < 4000 {
                                    let lower = clean.to_lowercase();
                                    if acc.summary.preview_artists.len() < 5
                                        && acc.seen_artists.insert(lower.clone())
                                    {
                                        acc.summary.preview_artists.push(clean.to_string());
                                    }
                                    if acc.search_len < 4000 && acc.seen_terms.insert(lower.clone())
                                    {
                                        acc.search_len += lower.len() + 1;
                                        acc.search_parts.push(lower);
                                    }
                                }
                            }
                        }
                    }
                }
            }

            if need_covers {
                let mut candidate_pic = album_pic;
                if candidate_pic.is_empty() && !album_json.is_empty() && album_json != "{}" {
                    if let Ok(al) = serde_json::from_str::<FastAlbum>(&album_json) {
                        if let Some(p) = al.pic_url {
                            candidate_pic = p;
                        }
                    }
                }
                let clean_pic = candidate_pic.trim();
                if !clean_pic.is_empty()
                    && clean_pic != BLANK_COVER_URL
                    && !clean_pic.contains("126.net")
                    && acc.seen_covers.insert(clean_pic.to_string())
                {
                    acc.summary.preview_covers.push(clean_pic.to_string());
                }
            }

            if need_tracks {
                let mut tm = Map::new();
                tm.insert("id".into(), Value::from(num_id));
                tm.insert("name".into(), Value::String(track_name.clone()));
                tm.insert("artist".into(), Value::String(first_artist));
                tm.insert("dt".into(), Value::from(dt));
                acc.summary.preview_tracks.push(Value::Object(tm));
            }

            if acc.search_len < 4000 {
                let tn_lower = track_name.trim().to_lowercase();
                if !tn_lower.is_empty() && acc.seen_terms.insert(tn_lower.clone()) {
                    acc.search_len += tn_lower.len() + 1;
                    acc.search_parts.push(tn_lower);
                }
            }
        };

        // 1. Liked playlist uses `ORDER BY pt.added_at DESC, pt.position ASC`
        if pids.contains(&LIKED_PLAYLIST_ID) {
            if let Ok(mut stmt) = conn.prepare_cached(
                "SELECT t.num_id, t.name, t.search_artists, t.album_pic,
                        CASE WHEN t.search_artists = '' THEN t.artists_json ELSE '' END,
                        CASE WHEN t.album_pic = '' THEN t.album_json ELSE '' END,
                        t.duration_ms
                 FROM playlist_tracks pt
                 JOIN tracks t ON t.num_id = pt.num_id
                 WHERE pt.playlist_id = 1
                 ORDER BY pt.added_at DESC, pt.position ASC",
            ) {
                if let Ok(rows) = stmt.query_map([], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, String>(5)?,
                        r.get::<_, Option<i64>>(6)?.unwrap_or(0),
                    ))
                }) {
                    if let Some(acc) = accs.get_mut(&LIKED_PLAYLIST_ID) {
                        for (num_id, name, sa, pic, aj, alj, dt) in rows.filter_map(Result::ok) {
                            process_row(acc, num_id, name, sa, pic, aj, alj, dt);
                        }
                    }
                }
            }
        }

        // 2. All other missing playlists in ONE single batched query using idx_playlist_tracks_pid_pos
        let other_pids: Vec<i64> = pids
            .iter()
            .copied()
            .filter(|&pid| pid != LIKED_PLAYLIST_ID)
            .collect();
        if !other_pids.is_empty() {
            let placeholders: String = other_pids
                .iter()
                .map(|id| id.to_string())
                .collect::<Vec<_>>()
                .join(",");
            let sql = format!(
                "SELECT pt.playlist_id, t.num_id, t.name, t.search_artists, t.album_pic,
                        CASE WHEN t.search_artists = '' THEN t.artists_json ELSE '' END,
                        CASE WHEN t.album_pic = '' THEN t.album_json ELSE '' END,
                        t.duration_ms
                 FROM playlist_tracks pt
                 JOIN tracks t ON t.num_id = pt.num_id
                 WHERE pt.playlist_id IN ({})
                 ORDER BY pt.playlist_id ASC, pt.position ASC, pt.added_at ASC",
                placeholders
            );
            if let Ok(mut stmt) = conn.prepare(&sql) {
                if let Ok(rows) = stmt.query_map([], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, String>(5)?,
                        r.get::<_, String>(6)?,
                        r.get::<_, Option<i64>>(7)?.unwrap_or(0),
                    ))
                }) {
                    for (pid, num_id, name, sa, pic, aj, alj, dt) in rows.filter_map(Result::ok) {
                        if let Some(acc) = accs.get_mut(&pid) {
                            process_row(acc, num_id, name, sa, pic, aj, alj, dt);
                        }
                    }
                }
            }
        }

        for (pid, mut acc) in accs {
            acc.summary.search_index = acc.search_parts.join(" · ");
            results.insert(pid, acc.summary);
        }

        // Persist freshly computed summaries into SQLite materialized cache (trigger-invalidated on writes)
        if !results.is_empty() {
            if let Ok(mut wconn) = self.conn.lock() {
                if let Ok(tx) = wconn.transaction() {
                    if let Ok(mut ins) = tx.prepare_cached(
                        "INSERT OR REPLACE INTO playlist_summary_cache (
                            playlist_id, track_count, total_duration_ms,
                            preview_covers_json, preview_artists_json, preview_tracks_json, search_index
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    ) {
                        for (&pid, s) in &results {
                            // Store covers & artists as '\n'-delimited strings to skip JSON parsing on read
                            let covers_raw = s.preview_covers.join("\n");
                            let artists_raw = s.preview_artists.join("\n");
                            let tracks_j = serde_json::to_string(&s.preview_tracks)
                                .unwrap_or_else(|_| "[]".into());
                            let _ = ins.execute(params![
                                pid,
                                s.track_count,
                                s.total_duration_ms,
                                covers_raw,
                                artists_raw,
                                tracks_j,
                                s.search_index
                            ]);
                        }
                    }
                    let _ = tx.commit();
                }
            }
        }

        results
    }

    pub fn list_playlists_filtered(&self, owner_filter: Option<&str>) -> Vec<Value> {
        struct RawPlaylistRow {
            id: i64,
            name: String,
            desc: String,
            cover: String,
            owner: String,
            pinned: i64,
            sort_order: i64,
            tags_raw: String,
            created_at: i64,
            updated_at: i64,
            last_played_at: i64,
            cached_summary: Option<PlaylistSummary>,
        }

        let rows: Vec<RawPlaylistRow> = {
            let Some(conn) = self.read_pool.get() else {
                return vec![];
            };
            let (sql, bind_owner): (&str, Option<&str>) = match owner_filter {
                Some("me") => (
                    "SELECT p.id, p.name, p.description, p.cover_url, COALESCE(p.owner, 'me'),
                            COALESCE(p.pinned, 0), COALESCE(p.sort_order, 0), COALESCE(p.tags, ''),
                            p.created_at, p.updated_at, COALESCE(p.last_played_at, 0),
                            c.track_count, c.total_duration_ms, c.preview_covers_json,
                            c.preview_artists_json, c.preview_tracks_json, c.search_index
                     FROM playlists p
                     LEFT JOIN playlist_summary_cache c ON c.playlist_id = p.id
                     WHERE COALESCE(p.owner, 'me') = 'me'
                     ORDER BY CASE WHEN p.id = 1 THEN 0 ELSE 1 END, p.last_played_at DESC, p.updated_at DESC, p.id DESC",
                    None,
                ),
                Some("family") => (
                    "SELECT p.id, p.name, p.description, p.cover_url, COALESCE(p.owner, 'me'),
                            COALESCE(p.pinned, 0), COALESCE(p.sort_order, 0), COALESCE(p.tags, ''),
                            p.created_at, p.updated_at, COALESCE(p.last_played_at, 0),
                            c.track_count, c.total_duration_ms, c.preview_covers_json,
                            c.preview_artists_json, c.preview_tracks_json, c.search_index
                     FROM playlists p
                     LEFT JOIN playlist_summary_cache c ON c.playlist_id = p.id
                     WHERE COALESCE(p.owner, 'me') != 'me'
                     ORDER BY CASE WHEN p.id = 1 THEN 0 ELSE 1 END, p.last_played_at DESC, p.updated_at DESC, p.id DESC",
                    None,
                ),
                Some(other) => (
                    "SELECT p.id, p.name, p.description, p.cover_url, COALESCE(p.owner, 'me'),
                            COALESCE(p.pinned, 0), COALESCE(p.sort_order, 0), COALESCE(p.tags, ''),
                            p.created_at, p.updated_at, COALESCE(p.last_played_at, 0),
                            c.track_count, c.total_duration_ms, c.preview_covers_json,
                            c.preview_artists_json, c.preview_tracks_json, c.search_index
                     FROM playlists p
                     LEFT JOIN playlist_summary_cache c ON c.playlist_id = p.id
                     WHERE COALESCE(p.owner, 'me') = ?1
                     ORDER BY CASE WHEN p.id = 1 THEN 0 ELSE 1 END, p.last_played_at DESC, p.updated_at DESC, p.id DESC",
                    Some(other),
                ),
                None => (
                    "SELECT p.id, p.name, p.description, p.cover_url, COALESCE(p.owner, 'me'),
                            COALESCE(p.pinned, 0), COALESCE(p.sort_order, 0), COALESCE(p.tags, ''),
                            p.created_at, p.updated_at, COALESCE(p.last_played_at, 0),
                            c.track_count, c.total_duration_ms, c.preview_covers_json,
                            c.preview_artists_json, c.preview_tracks_json, c.search_index
                     FROM playlists p
                     LEFT JOIN playlist_summary_cache c ON c.playlist_id = p.id
                     ORDER BY CASE WHEN p.id = 1 THEN 0 ELSE 1 END, p.last_played_at DESC, p.updated_at DESC, p.id DESC",
                    None,
                ),
            };
            let mut stmt = match conn.prepare_cached(sql) {
                Ok(s) => s,
                Err(_) => return vec![],
            };
            let mapper = |r: &Row<'_>| -> rusqlite::Result<RawPlaylistRow> {
                let cached_tc: Option<i64> = r.get(11)?;
                let cached_summary = if let Some(tc) = cached_tc {
                    let td: i64 = r.get::<_, Option<i64>>(12)?.unwrap_or(0);
                    let covers_raw: String = r.get::<_, Option<String>>(13)?.unwrap_or_default();
                    let artists_raw: String = r.get::<_, Option<String>>(14)?.unwrap_or_default();
                    let tracks_j: String = r.get::<_, Option<String>>(15)?.unwrap_or_default();
                    let search_index: String = r.get::<_, Option<String>>(16)?.unwrap_or_default();
                    let preview_covers: Vec<String> = if covers_raw.starts_with('[') {
                        serde_json::from_str(&covers_raw).unwrap_or_default()
                    } else if covers_raw.is_empty() {
                        Vec::new()
                    } else {
                        covers_raw.split('\n').map(str::to_string).collect()
                    };
                    let preview_artists: Vec<String> = if artists_raw.starts_with('[') {
                        serde_json::from_str(&artists_raw).unwrap_or_default()
                    } else if artists_raw.is_empty() {
                        Vec::new()
                    } else {
                        artists_raw.split('\n').map(str::to_string).collect()
                    };
                    Some(PlaylistSummary {
                        track_count: tc,
                        total_duration_ms: td,
                        preview_covers,
                        preview_artists,
                        preview_tracks: serde_json::from_str(&tracks_j).unwrap_or_default(),
                        search_index,
                    })
                } else {
                    None
                };
                Ok(RawPlaylistRow {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    desc: r.get(2)?,
                    cover: r.get(3)?,
                    owner: r.get::<_, Option<String>>(4)?.unwrap_or_else(|| "me".to_string()),
                    pinned: r.get::<_, Option<i64>>(5)?.unwrap_or(0),
                    sort_order: r.get::<_, Option<i64>>(6)?.unwrap_or(0),
                    tags_raw: r.get::<_, Option<String>>(7)?.unwrap_or_default(),
                    created_at: r.get(8)?,
                    updated_at: r.get(9)?,
                    last_played_at: r.get::<_, Option<i64>>(10)?.unwrap_or(0),
                    cached_summary,
                })
            };
            let iter_res = match bind_owner {
                Some(o) => stmt.query_map(params![o], mapper),
                None => stmt.query_map([], mapper),
            };
            iter_res
                .ok()
                .map(|iter| iter.filter_map(Result::ok).collect())
                .unwrap_or_default()
        };

        let missing_pids: Vec<i64> = rows
            .iter()
            .filter(|r| r.cached_summary.is_none())
            .map(|r| r.id)
            .collect();
        let mut computed_map = if missing_pids.is_empty() {
            HashMap::new()
        } else {
            self.compute_playlist_summaries_batch(&missing_pids)
        };

        rows.into_iter()
            .map(|row| {
                let summary = row
                    .cached_summary
                    .or_else(|| computed_map.remove(&row.id))
                    .unwrap_or_default();
                let custom_cover = !row.cover.is_empty()
                    && row.cover != BLANK_COVER_URL
                    && !row.cover.contains("126.net");
                let final_cover = if custom_cover {
                    row.cover
                } else if let Some(first) = summary.preview_covers.first() {
                    first.clone()
                } else {
                    BLANK_COVER_URL.to_string()
                };
                let tags_custom = !row.tags_raw.trim().is_empty();
                let tags: Vec<Value> = Self::parse_tags_list(&row.tags_raw)
                    .into_iter()
                    .map(Value::String)
                    .collect();
                let inferred_tags: Vec<Value> = if tags_custom {
                    vec![]
                } else {
                    Self::infer_playlist_tags(&row.name, &row.desc, &row.owner)
                        .into_iter()
                        .map(Value::String)
                        .collect()
                };
                let nickname = if row.owner == "me" {
                    "Oto".to_string()
                } else {
                    row.owner.clone()
                };
                let creator = Map::from_iter([
                    (
                        "avatarUrl".to_string(),
                        Value::String(BLANK_COVER_URL.to_string()),
                    ),
                    ("nickname".to_string(), Value::String(nickname)),
                    ("userId".to_string(), Value::from(1)),
                ]);

                let obj = Map::from_iter([
                    ("Subscribed".to_string(), Value::Bool(true)),
                    ("coverImgUrl".to_string(), Value::String(final_cover.clone())),
                    ("createTime".to_string(), Value::from(row.created_at)),
                    ("creator".to_string(), Value::Object(creator)),
                    ("description".to_string(), Value::String(row.desc)),
                    ("id".to_string(), Value::from(row.id)),
                    ("inferredTags".to_string(), Value::Array(inferred_tags)),
                    ("lastPlayedAt".to_string(), Value::from(row.last_played_at)),
                    ("name".to_string(), Value::String(row.name)),
                    ("owner".to_string(), Value::String(row.owner)),
                    ("picUrl".to_string(), Value::String(final_cover)),
                    ("pinned".to_string(), Value::Bool(row.pinned != 0)),
                    ("playCount".to_string(), Value::from(0)),
                    (
                        "previewArtists".to_string(),
                        Value::Array(
                            summary
                                .preview_artists
                                .into_iter()
                                .map(Value::String)
                                .collect(),
                        ),
                    ),
                    (
                        "previewCovers".to_string(),
                        Value::Array(
                            summary
                                .preview_covers
                                .into_iter()
                                .map(Value::String)
                                .collect(),
                        ),
                    ),
                    (
                        "previewTracks".to_string(),
                        Value::Array(summary.preview_tracks),
                    ),
                    ("privacy".to_string(), Value::from(0)),
                    ("searchIndex".to_string(), Value::String(summary.search_index)),
                    ("sortOrder".to_string(), Value::from(row.sort_order)),
                    (
                        "specialType".to_string(),
                        Value::from(if row.id == LIKED_PLAYLIST_ID { 5 } else { 0 }),
                    ),
                    ("subscribed".to_string(), Value::Bool(false)),
                    ("tags".to_string(), Value::Array(tags)),
                    ("tagsCustom".to_string(), Value::Bool(tags_custom)),
                    (
                        "totalDurationMs".to_string(),
                        Value::from(summary.total_duration_ms),
                    ),
                    ("trackCount".to_string(), Value::from(summary.track_count)),
                    ("updateTime".to_string(), Value::from(row.updated_at)),
                ]);
                Value::Object(obj)
            })
            .collect()
    }

    pub fn get_playlist_detail(&self, pid: i64) -> Option<Value> {
        let conn = self.read_pool.get()?;
        let meta: (i64, String, String, String, String, i64, i64, String, i64, i64) = conn
            .prepare_cached(
                "SELECT id, name, description, cover_url, owner,
                        COALESCE(pinned, 0), COALESCE(sort_order, 0), COALESCE(tags, ''),
                        created_at, updated_at
                 FROM playlists WHERE id = ?1",
            )
            .ok()?
            .query_row(params![pid], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get::<_, Option<String>>(4)?.unwrap_or_else(|| "me".to_string()),
                    r.get::<_, Option<i64>>(5)?.unwrap_or(0),
                    r.get::<_, Option<i64>>(6)?.unwrap_or(0),
                    r.get::<_, Option<String>>(7)?.unwrap_or_default(),
                    r.get(8)?,
                    r.get(9)?,
                ))
            })
            .optional()
            .ok()??;

        let (id, name, desc, cover, owner, pinned, sort_order, tags_raw, created_at, updated_at) =
            meta;

        // Single batched LEFT JOIN eliminating 1+N track lookups AND duplicate playlist_summary pass
        let join_sql = if pid == LIKED_PLAYLIST_ID {
            "SELECT pt.num_id,
                    t.num_id, t.raw_id, t.name, t.artists_json, t.album_json, t.duration_ms,
                    t.source_type, t.source_url, t.storage_tier, t.audio_path, t.track_no, t.disc_no, t.play_count,
                    t.album_pic
             FROM playlist_tracks pt
             LEFT JOIN tracks t ON t.num_id = pt.num_id
             WHERE pt.playlist_id = ?1
             ORDER BY pt.added_at DESC, pt.position ASC"
        } else {
            "SELECT pt.num_id,
                    t.num_id, t.raw_id, t.name, t.artists_json, t.album_json, t.duration_ms,
                    t.source_type, t.source_url, t.storage_tier, t.audio_path, t.track_no, t.disc_no, t.play_count,
                    t.album_pic
             FROM playlist_tracks pt
             LEFT JOIN tracks t ON t.num_id = pt.num_id
             WHERE pt.playlist_id = ?1
             ORDER BY pt.position ASC, pt.added_at ASC"
        };

        let mut stmt = conn.prepare_cached(join_sql).ok()?;
        let mut tracks: Vec<Value> = Vec::new();
        let mut privileges: Vec<Value> = Vec::new();
        let mut track_id_objs: Vec<Value> = Vec::new();
        let mut total_duration_ms: i64 = 0;
        let mut first_cover: Option<String> = None;
        let need_first_cover =
            cover.is_empty() || cover == BLANK_COVER_URL || cover.contains("126.net");
        let mut json_cache = TrackJsonCache::new();

        let mut rows = stmt.query(params![pid]).ok()?;
        while let Ok(Some(r)) = rows.next() {
            let pt_num_id: i64 = match r.get(0) {
                Ok(v) => v,
                Err(_) => continue,
            };
            let mut tid_obj = Map::new();
            tid_obj.insert("id".into(), Value::from(pt_num_id));
            track_id_objs.push(Value::Object(tid_obj));

            let t_num_id: Option<i64> = r.get(1).ok().flatten();
            if let Some(tid) = t_num_id {
                let raw_id: String = r.get(2).unwrap_or_default();
                let t_name: String = r.get(3).unwrap_or_default();
                let artists_str: String = r.get(4).unwrap_or_default();
                let album_str: String = r.get(5).unwrap_or_default();
                let raw_dt: i64 = r.get(6).unwrap_or(0);
                let source_type: String = r.get(7).unwrap_or_default();
                let source_url: Option<String> = r.get(8).ok().flatten();
                let storage_tier: String = r.get(9).unwrap_or_default();
                let audio_path: Option<String> = r.get(10).ok().flatten();
                let track_no: i64 = r.get(11).unwrap_or(1);
                let disc_no: String = r.get(12).unwrap_or_else(|_| "1".to_string());
                let play_count: i64 = r.get(13).unwrap_or(0);
                let album_pic: String = r.get::<_, Option<String>>(14).ok().flatten().unwrap_or_default();

                if raw_dt > 0 {
                    total_duration_ms += raw_dt;
                }
                let (ar, al) = json_cache.parse_ar_al(&artists_str, &album_str);
                if need_first_cover && first_cover.is_none() {
                    if !album_pic.is_empty()
                        && album_pic != BLANK_COVER_URL
                        && !album_pic.contains("126.net")
                    {
                        first_cover = Some(album_pic);
                    } else if let Some(pic) = al
                        .get("picUrl")
                        .and_then(|v| v.as_str())
                        .map(str::trim)
                    {
                        if !pic.is_empty() && pic != BLANK_COVER_URL && !pic.contains("126.net") {
                            first_cover = Some(pic.to_string());
                        }
                    }
                }
                let track = assemble_track_json(
                    tid,
                    raw_id,
                    t_name,
                    ar,
                    al,
                    raw_dt,
                    source_type,
                    source_url,
                    storage_tier,
                    audio_path,
                    track_no,
                    disc_no,
                    play_count,
                );
                privileges.push(build_privilege_json(tid));
                tracks.push(track);
            }
        }

        let final_cover = if !need_first_cover {
            cover
        } else if let Some(first) = first_cover {
            first
        } else {
            BLANK_COVER_URL.to_string()
        };
        let tags_custom = !tags_raw.trim().is_empty();
        let tags: Vec<Value> = Self::parse_tags_list(&tags_raw)
            .into_iter()
            .map(Value::String)
            .collect();
        let inferred_tags: Vec<Value> = if tags_custom {
            vec![]
        } else {
            Self::infer_playlist_tags(&name, &desc, &owner)
                .into_iter()
                .map(Value::String)
                .collect()
        };
        let track_count = tracks.len();
        let nickname = if owner == "me" {
            "Oto".to_string()
        } else {
            owner.clone()
        };

        let mut creator = Map::new();
        creator.insert("userId".into(), Value::from(1));
        creator.insert("nickname".into(), Value::String(nickname));
        creator.insert("avatarUrl".into(), Value::String(BLANK_COVER_URL.to_string()));

        // Move Vec<Value> directly into Value::Array (O(1) pointer move; avoids serde_json::json! full deep-copy!)
        let mut playlist_obj = Map::new();
        playlist_obj.insert("id".into(), Value::from(id));
        playlist_obj.insert("name".into(), Value::String(name));
        playlist_obj.insert("description".into(), Value::String(desc));
        playlist_obj.insert("owner".into(), Value::String(owner));
        playlist_obj.insert("pinned".into(), Value::Bool(pinned != 0));
        playlist_obj.insert("sortOrder".into(), Value::from(sort_order));
        playlist_obj.insert("tags".into(), Value::Array(tags));
        playlist_obj.insert("inferredTags".into(), Value::Array(inferred_tags));
        playlist_obj.insert("tagsCustom".into(), Value::Bool(tags_custom));
        playlist_obj.insert("totalDurationMs".into(), Value::from(total_duration_ms));
        playlist_obj.insert("coverImgUrl".into(), Value::String(final_cover));
        playlist_obj.insert("trackCount".into(), Value::from(track_count));
        playlist_obj.insert("playCount".into(), Value::from(0));
        playlist_obj.insert("createTime".into(), Value::from(created_at));
        playlist_obj.insert("updateTime".into(), Value::from(updated_at));
        playlist_obj.insert("subscribed".into(), Value::Bool(false));
        playlist_obj.insert(
            "specialType".into(),
            Value::from(if id == LIKED_PLAYLIST_ID { 5 } else { 0 }),
        );
        playlist_obj.insert("creator".into(), Value::Object(creator));
        playlist_obj.insert("trackIds".into(), Value::Array(track_id_objs));
        playlist_obj.insert("tracks".into(), Value::Array(tracks));

        let mut root = Map::new();
        root.insert("code".into(), Value::from(200));
        root.insert("playlist".into(), Value::Object(playlist_obj));
        root.insert("privileges".into(), Value::Array(privileges));
        Some(Value::Object(root))
    }

    pub fn get_cached_lyrics(&self, num_id: i64) -> Option<(String, String)> {
        self.get_cached_lyrics_entry(num_id)
            .map(|(lrc, tlyric, _)| (lrc, tlyric))
    }

    pub fn get_cached_lyrics_entry(&self, num_id: i64) -> Option<(String, String, i64)> {
        let conn = self.read_pool.get()?;
        let val = conn
            .prepare_cached("SELECT lrc, tlyric, updated_at FROM lyrics_cache WHERE num_id = ?1")
            .ok()?
            .query_row(params![num_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .optional()
            .ok()
            .flatten();
        val
    }

    pub fn save_lyrics(&self, num_id: i64, lrc: &str, tlyric: &str) {
        if let Ok(conn) = self.conn.lock() {
            if let Ok(mut stmt) = conn.prepare_cached(
                "INSERT OR REPLACE INTO lyrics_cache (num_id, lrc, tlyric, updated_at)
                 VALUES (?1, ?2, ?3, ?4)",
            ) {
                let _ = stmt.execute(params![num_id, lrc, tlyric, now_ms()]);
            }
        }
    }

    pub fn get_cached_lyric_translation(
        &self,
        num_id: i64,
        target_lang: &str,
        expected_source_hash: &str,
    ) -> Option<String> {
        let conn = self.read_pool.get()?;
        let val = conn
            .prepare_cached(
                "SELECT tlyric FROM lyrics_translations
                 WHERE num_id = ?1 AND target_lang = ?2 AND source_hash = ?3",
            )
            .ok()?
            .query_row(params![num_id, target_lang, expected_source_hash], |r| {
                r.get(0)
            })
            .optional()
            .ok()
            .flatten();
        val
    }

    pub fn save_lyric_translation(
        &self,
        num_id: i64,
        target_lang: &str,
        source_hash: &str,
        tlyric: &str,
    ) {
        if let Ok(conn) = self.conn.lock() {
            if let Ok(mut stmt) = conn.prepare_cached(
                "INSERT OR REPLACE INTO lyrics_translations
                 (num_id, target_lang, source_hash, tlyric, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
            ) {
                let _ = stmt.execute(params![num_id, target_lang, source_hash, tlyric, now_ms()]);
            }
        }
    }

    // ------------------------------------------------------------------------
    // Local Folders & Library Management
    // ------------------------------------------------------------------------

    fn folder_prefix_bounds(path: &str) -> (String, String) {
        let prefix = if path.ends_with('/') {
            path.to_string()
        } else {
            format!("{}/", path)
        };
        // '/' is ASCII 0x2F, '0' is ASCII 0x30 -> exact B-Tree range bound for prefix match
        let mut upper = prefix[..prefix.len() - 1].to_string();
        upper.push('0');
        (prefix, upper)
    }

    pub fn list_local_folders(&self) -> Vec<Value> {
        let Some(conn) = self.read_pool.get() else {
            return vec![];
        };
        let paths: Vec<String> = {
            let mut stmt = match conn.prepare_cached("SELECT path FROM local_folders ORDER BY added_at ASC") {
                Ok(s) => s,
                Err(_) => return vec![],
            };
            let collected = stmt
                .query_map([], |r| r.get(0))
                .ok()
                .map(|rows| rows.filter_map(Result::ok).collect())
                .unwrap_or_default();
            collected
        };

        let mut out = Vec::with_capacity(paths.len());
        if let Ok(mut cnt_stmt) = conn.prepare_cached(
            "SELECT COUNT(*) FROM tracks
             WHERE storage_tier = 'local'
               AND (audio_path = ?1 OR (audio_path >= ?2 AND audio_path < ?3))",
        ) {
            for p in paths {
                let (prefix, upper) = Self::folder_prefix_bounds(&p);
                let count: i64 = cnt_stmt
                    .query_row(params![p, prefix, upper], |r| r.get(0))
                    .unwrap_or(0);
                out.push(json!({
                    "path": p,
                    "trackCount": count
                }));
            }
        }
        out
    }

    pub fn add_local_folder(&self, path: &str) {
        if let Ok(conn) = self.conn.lock() {
            let _ = conn.execute(
                "INSERT OR IGNORE INTO local_folders (path, added_at) VALUES (?1, ?2)",
                params![path, now_ms()],
            );
        }
    }

    pub fn remove_local_folder(&self, path: &str) {
        if let Ok(conn) = self.conn.lock() {
            let _ = conn.execute("DELETE FROM local_folders WHERE path = ?1", params![path]);
        }
    }

    pub fn remove_local_folder_tracks(&self, path_prefix: &str) -> usize {
        let Ok(mut conn) = self.conn.lock() else { return 0 };
        let (prefix, upper) = Self::folder_prefix_bounds(path_prefix);

        let Ok(tx) = conn.transaction() else { return 0 };
        // Single set-based cascade delete using idx_tracks_local_audio_path (zero per-row round-trips)
        let _ = tx.execute(
            "DELETE FROM liked_songs WHERE num_id IN (
                 SELECT num_id FROM tracks
                 WHERE storage_tier = 'local'
                   AND (audio_path = ?1 OR (audio_path >= ?2 AND audio_path < ?3))
             )",
            params![path_prefix, prefix, upper],
        );
        let _ = tx.execute(
            "DELETE FROM playlist_tracks WHERE num_id IN (
                 SELECT num_id FROM tracks
                 WHERE storage_tier = 'local'
                   AND (audio_path = ?1 OR (audio_path >= ?2 AND audio_path < ?3))
             )",
            params![path_prefix, prefix, upper],
        );
        let _ = tx.execute(
            "DELETE FROM lyrics_cache WHERE num_id IN (
                 SELECT num_id FROM tracks
                 WHERE storage_tier = 'local'
                   AND (audio_path = ?1 OR (audio_path >= ?2 AND audio_path < ?3))
             )",
            params![path_prefix, prefix, upper],
        );
        let _ = tx.execute(
            "DELETE FROM lyrics_translations WHERE num_id IN (
                 SELECT num_id FROM tracks
                 WHERE storage_tier = 'local'
                   AND (audio_path = ?1 OR (audio_path >= ?2 AND audio_path < ?3))
             )",
            params![path_prefix, prefix, upper],
        );
        let deleted = tx
            .execute(
                "DELETE FROM tracks
                 WHERE storage_tier = 'local'
                   AND (audio_path = ?1 OR (audio_path >= ?2 AND audio_path < ?3))",
                params![path_prefix, prefix, upper],
            )
            .unwrap_or(0);
        let _ = tx.commit();
        deleted
    }

    pub fn prune_missing_local_tracks(&self) -> usize {
        let rows: Vec<(i64, Option<String>)> = {
            let Some(conn) = self.read_pool.get() else { return 0 };
            let mut stmt = match conn
                .prepare_cached("SELECT num_id, audio_path FROM tracks WHERE storage_tier = 'local'")
            {
                Ok(s) => s,
                Err(_) => return 0,
            };
            let collected = stmt
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                .ok()
                .map(|rows| rows.filter_map(Result::ok).collect())
                .unwrap_or_default();
            collected
        };

        let mut missing = Vec::new();
        for (num_id, path_opt) in rows {
            match path_opt {
                Some(p) if Path::new(&p).exists() => {}
                _ => missing.push(num_id),
            }
        }

        if !missing.is_empty() {
            if let Ok(mut conn) = self.conn.lock() {
                if let Ok(tx) = conn.transaction() {
                    if let (
                        Ok(mut d_liked),
                        Ok(mut d_pt),
                        Ok(mut d_lrc),
                        Ok(mut d_tr),
                        Ok(mut d_track),
                    ) = (
                        tx.prepare_cached("DELETE FROM liked_songs WHERE num_id = ?1"),
                        tx.prepare_cached("DELETE FROM playlist_tracks WHERE num_id = ?1"),
                        tx.prepare_cached("DELETE FROM lyrics_cache WHERE num_id = ?1"),
                        tx.prepare_cached("DELETE FROM lyrics_translations WHERE num_id = ?1"),
                        tx.prepare_cached("DELETE FROM tracks WHERE num_id = ?1"),
                    ) {
                        for &id in &missing {
                            let _ = d_liked.execute(params![id]);
                            let _ = d_pt.execute(params![id]);
                            let _ = d_lrc.execute(params![id]);
                            let _ = d_tr.execute(params![id]);
                            let _ = d_track.execute(params![id]);
                        }
                    }
                    let _ = tx.commit();
                }
            }
        }
        missing.len()
    }

    // ------------------------------------------------------------------------
    // Cloud Vault (Google Drive 20TB / Cross-OS Dual-Boot Sync)
    // ------------------------------------------------------------------------

    /// Return all tracks in any playlist or Liked Songs that do not yet have a valid local audio file.
    pub fn list_uncached_playlist_tracks(&self) -> Vec<TrackInput> {
        let num_ids: Vec<i64> = {
            let Ok(conn) = self.conn.lock() else {
                return vec![];
            };
            let mut stmt = match conn.prepare(
                "SELECT DISTINCT num_id FROM (
                    SELECT num_id FROM playlist_tracks
                    UNION
                    SELECT num_id FROM liked_songs
                 )",
            ) {
                Ok(s) => s,
                Err(_) => return vec![],
            };
            let collected: Vec<i64> = stmt
                .query_map([], |r| r.get(0))
                .ok()
                .map(|rows| rows.filter_map(Result::ok).collect())
                .unwrap_or_default();
            collected
        };

        let mut missing = Vec::new();
        for id in num_ids {
            if self.get_cached_audio_path(id).is_some() {
                // Ensure it is promoted to 'library' tier so LRU never evicts it
                self.sync_track_tier(id);
                continue;
            }
            if let Some(t) = self.get_track_json(id) {
                let raw_id = t
                    .get("rawId")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let name = t
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Untitled")
                    .to_string();
                let dt = t.get("dt").and_then(|v| v.as_i64()).unwrap_or(0);
                let source_url = t
                    .get("sourceUrl")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
                let source_type = t
                    .get("sourceType")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
                let artists: Vec<ArtistItem> = t
                    .get("artists")
                    .and_then(|v| serde_json::from_value(v.clone()).ok())
                    .unwrap_or_default();
                let album: Option<AlbumItem> = t
                    .get("album")
                    .and_then(|v| serde_json::from_value(v.clone()).ok());
                missing.push(TrackInput {
                    id: if raw_id.is_empty() {
                        id.to_string()
                    } else {
                        raw_id
                    },
                    name,
                    dt,
                    artists,
                    album,
                    source_url,
                    source_type,
                    track_no: None,
                    disc_no: None,
                    audio_path: None,
                    storage_tier: Some("library".into()),
                    file_size: None,
                });
            }
        }
        missing
    }

    pub fn get_vault_sync_audio(&self) -> bool {
        self.get_kv("vault_sync_audio")
            .map(|v| v.trim().eq_ignore_ascii_case("true"))
            .unwrap_or(false)
    }

    pub fn set_vault_sync_audio(&self, enabled: bool) {
        self.set_kv("vault_sync_audio", if enabled { "true" } else { "false" });
    }

    pub fn clear_vault_dir(&self) {
        self.set_kv("vault_dir", "");
    }

    pub fn configured_vault_dir(&self) -> Option<PathBuf> {
        if let Ok(v) = std::env::var("OTO_VAULT_DIR") {
            let t = v.trim();
            if !t.is_empty() {
                return Some(PathBuf::from(t));
            }
        }
        self.get_kv("vault_dir")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .map(PathBuf::from)
    }

    pub fn get_vault_status(&self) -> Value {
        let vault_dir = self.resolve_vault_dir();
        let rclone_remote = self.get_kv("vault_rclone_remote").unwrap_or_default();
        let last_sync_ms = self
            .get_kv("vault_last_sync_ms")
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(0);
        let sync_audio = self.get_vault_sync_audio();
        let uncached = self.list_uncached_playlist_tracks().len();
        let has_v2 = vault_dir
            .as_ref()
            .map(|d| d.join(VAULT_SYNC_MANIFEST_FILE).is_file())
            .unwrap_or(false);
        let has_legacy = vault_dir
            .as_ref()
            .map(|d| d.join("library.snapshot.db").is_file())
            .unwrap_or(false);
        let sync_format = if has_v2 {
            json!("v2")
        } else if has_legacy {
            json!("legacy")
        } else {
            Value::Null
        };

        json!({
            "baseDir": self.base_dir.to_string_lossy().to_string(),
            "vaultDir": vault_dir.map(|d| d.to_string_lossy().to_string()),
            "rcloneRemote": if rclone_remote.is_empty() { Value::Null } else { json!(rclone_remote) },
            "snapshotExists": has_v2 || has_legacy,
            "syncFormat": sync_format,
            "syncAudio": sync_audio,
            "lastSyncMs": last_sync_ms,
            "uncachedPlaylistTracks": uncached
        })
    }

    /// Synchronize playlists, likes, albums, tracks, and lyrics bidirectionally with a Cloud Vault
    /// folder using the user's persisted `vault_sync_audio` preference (metadata-only by default).
    pub fn sync_with_vault_dir(&self, vault_dir: &Path) -> Result<Value, String> {
        self.sync_with_vault_dir_with_options(vault_dir, self.get_vault_sync_audio())
    }

    /// Bidirectional Cloud Vault sync:
    /// - Always merges and exports lightweight `vault_sync_v2.json` (playlists by stable `sync_uid`,
    ///   LWW tombstones for deletions/renames/reorders, liked songs, saved albums, track metadata,
    ///   play counts, and cached lyrics).
    /// - Optionally synchronizes `audio/library` and `covers` only when `sync_audio == true`.
    pub fn sync_with_vault_dir_with_options(
        &self,
        vault_dir: &Path,
        sync_audio: bool,
    ) -> Result<Value, String> {
        fs::create_dir_all(vault_dir).map_err(|e| e.to_string())?;
        self.set_kv("vault_dir", &vault_dir.to_string_lossy());

        let manifest_path = vault_dir.join(VAULT_SYNC_MANIFEST_FILE);
        let legacy_snapshot_path = vault_dir.join("library.snapshot.db");
        let mut merged_from_snapshot = false;

        // 1. Merge incoming state: prefer v2 JSON manifest; fall back once to legacy SQLite snapshot.
        if manifest_path.is_file() {
            let raw = fs::read_to_string(&manifest_path)
                .map_err(|e| format!("Failed to read {}: {}", VAULT_SYNC_MANIFEST_FILE, e))?;
            let remote: VaultSyncManifest = serde_json::from_str(&raw)
                .map_err(|e| format!("Failed to parse {}: {}", VAULT_SYNC_MANIFEST_FILE, e))?;
            self.merge_vault_manifest(&remote)?;
            merged_from_snapshot = true;
        } else if legacy_snapshot_path.is_file()
            && fs::metadata(&legacy_snapshot_path)
                .map(|m| m.len() > 4096)
                .unwrap_or(false)
        {
            merged_from_snapshot = self.merge_legacy_vault_snapshot(&legacy_snapshot_path)?;
        }

        // 2. Export reconciled lightweight metadata manifest atomically
        let exported_manifest = self.export_vault_manifest()?;
        let playlists_synced = exported_manifest.playlists.len();
        let tracks_synced = exported_manifest.tracks.len();
        let liked_count = exported_manifest.liked_songs.len();
        let saved_albums_count = exported_manifest.saved_albums.len();

        let serialized = serde_json::to_vec_pretty(&exported_manifest)
            .map_err(|e| format!("Failed to serialize vault manifest: {}", e))?;
        let manifest_bytes = serialized.len();
        atomic_write_bytes(&manifest_path, &serialized)?;

        // 3. Optional two-way file sync for `audio/library` and `covers` (off by default)
        let mut audio_pushed = 0usize;
        let mut audio_pulled = 0usize;
        let mut covers_pushed = 0usize;
        let mut covers_pulled = 0usize;

        if sync_audio {
            let vault_audio_lib = vault_dir.join("audio").join("library");
            let vault_covers = vault_dir.join("covers");
            fs::create_dir_all(&vault_audio_lib).map_err(|e| e.to_string())?;
            fs::create_dir_all(&vault_covers).map_err(|e| e.to_string())?;

            // Promote any cached tracks that belong to playlists/liked into `library/`
            let playlist_track_ids: Vec<i64> = {
                let Ok(conn) = self.conn.lock() else {
                    return Err("DB lock poisoned".into());
                };
                let mut stmt = conn
                    .prepare("SELECT DISTINCT num_id FROM (SELECT num_id FROM playlist_tracks UNION SELECT num_id FROM liked_songs)")
                    .map_err(|e| e.to_string())?;
                let ids = stmt
                    .query_map([], |r| r.get(0))
                    .map_err(|e| e.to_string())?
                    .filter_map(Result::ok)
                    .collect();
                ids
            };
            for id in playlist_track_ids {
                let _ = self.get_cached_audio_path(id);
                self.sync_track_tier(id);
            }

            let (ap, al) = sync_directory_pair(&self.library_audio_dir, &vault_audio_lib);
            let (cp, cl) = sync_directory_pair(&self.covers_dir, &vault_covers);
            audio_pushed = ap;
            audio_pulled = al;
            covers_pushed = cp;
            covers_pulled = cl;

            if audio_pulled > 0 {
                let all_ids: Vec<i64> = {
                    let Ok(conn) = self.conn.lock() else {
                        return Err("DB lock poisoned".into());
                    };
                    let mut stmt = conn
                        .prepare("SELECT num_id FROM tracks WHERE storage_tier != 'local'")
                        .map_err(|e| e.to_string())?;
                    let ids = stmt
                        .query_map([], |r| r.get(0))
                        .map_err(|e| e.to_string())?
                        .filter_map(Result::ok)
                        .collect();
                    ids
                };
                for id in all_ids {
                    let _ = self.get_cached_audio_path(id);
                }
            }
        }

        let sync_ts = now_ms();
        self.set_kv("vault_last_sync_ms", &sync_ts.to_string());

        let meta = json!({
            "ok": true,
            "vaultDir": vault_dir.to_string_lossy().to_string(),
            "syncFormat": "v2",
            "syncAudio": sync_audio,
            "mergedFromSnapshot": merged_from_snapshot,
            "playlistsSynced": playlists_synced,
            "tracksSynced": tracks_synced,
            "likedCount": liked_count,
            "savedAlbumsCount": saved_albums_count,
            "manifestBytes": manifest_bytes,
            "audioPushed": audio_pushed,
            "audioPulled": audio_pulled,
            "coversPushed": covers_pushed,
            "coversPulled": covers_pulled,
            "syncedAtMs": sync_ts
        });
        let meta_bytes = serde_json::to_vec_pretty(&meta).unwrap_or_default();
        let _ = atomic_write_bytes(&vault_dir.join("sync_meta.json"), &meta_bytes);

        Ok(meta)
    }

    fn merge_vault_manifest(&self, remote: &VaultSyncManifest) -> Result<(), String> {
        let now = now_ms();
        let cutoff = now.saturating_sub(TOMBSTONE_RETENTION_MS);

        let mut conn = self.conn.lock().map_err(|e| e.to_string())?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;

        // 1. Combine tombstones (LWW max timestamp per entity)
        let mut tombstones: HashMap<(String, String), i64> = HashMap::new();
        {
            let mut stmt = tx
                .prepare("SELECT entity_type, entity_key, deleted_at FROM sync_tombstones")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)?,
                    ))
                })
                .map_err(|e| e.to_string())?;
            for row in rows.filter_map(Result::ok) {
                tombstones.insert((row.0, row.1), row.2);
            }
        }
        for t in &remote.tombstones {
            let key = (t.entity_type.clone(), t.entity_key.clone());
            let entry = tombstones.entry(key).or_insert(0);
            if t.deleted_at > *entry {
                *entry = t.deleted_at;
            }
        }

        // 2. Merge portable track metadata (never overwrite local OS audio_path or storage_tier)
        {
            let mut ins_track = tx
                .prepare_cached(
                    "INSERT OR IGNORE INTO tracks (
                         num_id, raw_id, name, artists_json, album_json, duration_ms,
                         source_type, source_url, audio_path, storage_tier, file_size,
                         track_no, disc_no, play_count, last_played_at, created_at,
                         search_artists, search_album, album_pic
                     ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, NULL, 'none', 0, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
                )
                .map_err(|e| e.to_string())?;
            let mut upd_track = tx
                .prepare_cached(
                    "UPDATE tracks
                     SET play_count = MAX(play_count, ?1),
                         last_played_at = MAX(last_played_at, ?2),
                         source_url = CASE
                             WHEN (source_url IS NULL OR source_url = '') AND ?3 IS NOT NULL AND ?3 != '' THEN ?3
                             ELSE source_url
                         END,
                         album_json = CASE
                             WHEN (album_pic = '' OR album_pic = '/img/cover-blank.svg') AND ?4 != '' THEN ?5
                             ELSE album_json
                         END,
                         album_pic = CASE
                             WHEN (album_pic = '' OR album_pic = '/img/cover-blank.svg') AND ?4 != '' THEN ?4
                             ELSE album_pic
                         END,
                         search_artists = CASE
                             WHEN search_artists = '' AND ?6 != '' THEN ?6
                             ELSE search_artists
                         END,
                         search_album = CASE
                             WHEN search_album = '' AND ?7 != '' THEN ?7
                             ELSE search_album
                         END
                     WHERE num_id = ?8",
                )
                .map_err(|e| e.to_string())?;

            for tr in &remote.tracks {
                let (search_artists, search_album, album_pic) =
                    extract_search_columns_from_json(&tr.artists_json, &tr.album_json);
                let inserted = ins_track
                    .execute(params![
                        tr.num_id,
                        tr.raw_id,
                        tr.name,
                        tr.artists_json,
                        tr.album_json,
                        tr.duration_ms,
                        tr.source_type,
                        tr.source_url,
                        tr.track_no,
                        tr.disc_no,
                        tr.play_count,
                        tr.last_played_at,
                        tr.created_at,
                        search_artists,
                        search_album,
                        album_pic,
                    ])
                    .map_err(|e| e.to_string())?;
                if inserted == 0 {
                    upd_track
                        .execute(params![
                            tr.play_count,
                            tr.last_played_at,
                            tr.source_url,
                            album_pic,
                            tr.album_json,
                            search_artists,
                            search_album,
                            tr.num_id,
                        ])
                        .map_err(|e| e.to_string())?;
                }
            }
        }

        // 3. Merge liked_songs + canonical Playlist #1 (LWW-Element-Set)
        {
            let mut local_liked: HashMap<i64, i64> = HashMap::new();
            {
                let mut stmt = tx
                    .prepare("SELECT num_id, added_at FROM liked_songs")
                    .map_err(|e| e.to_string())?;
                let rows = stmt
                    .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))
                    .map_err(|e| e.to_string())?;
                for (nid, ts) in rows.filter_map(Result::ok) {
                    local_liked.insert(nid, ts);
                }
            }
            let mut remote_liked: HashMap<i64, i64> = HashMap::new();
            for item in &remote.liked_songs {
                remote_liked
                    .entry(item.num_id)
                    .and_modify(|ts| *ts = (*ts).max(item.added_at))
                    .or_insert(item.added_at);
            }
            // Also include any Playlist #1 tracks from remote manifest for completeness
            if let Some(remote_liked_pl) = remote
                .playlists
                .iter()
                .find(|p| p.sync_uid == LIKED_PLAYLIST_SYNC_UID)
            {
                for pt in &remote_liked_pl.tracks {
                    remote_liked
                        .entry(pt.num_id)
                        .and_modify(|ts| *ts = (*ts).max(pt.added_at))
                        .or_insert(pt.added_at);
                }
                let _ = tx.execute(
                    "UPDATE playlists
                     SET last_played_at = MAX(last_played_at, ?1),
                         updated_at = MAX(updated_at, ?2)
                     WHERE id = ?3",
                    params![
                        remote_liked_pl.last_played_at,
                        remote_liked_pl.updated_at,
                        LIKED_PLAYLIST_ID
                    ],
                );
            }

            let mut all_liked_ids: HashSet<i64> = HashSet::new();
            all_liked_ids.extend(local_liked.keys().copied());
            all_liked_ids.extend(remote_liked.keys().copied());

            for nid in all_liked_ids {
                let best_added = local_liked
                    .get(&nid)
                    .copied()
                    .unwrap_or(0)
                    .max(remote_liked.get(&nid).copied().unwrap_or(0));
                let k_liked = ("liked_song".to_string(), nid.to_string());
                let k_pt = (
                    "playlist_track".to_string(),
                    format!("{}::{}", LIKED_PLAYLIST_SYNC_UID, nid),
                );
                let tomb = tombstones
                    .get(&k_liked)
                    .copied()
                    .unwrap_or(0)
                    .max(tombstones.get(&k_pt).copied().unwrap_or(0));

                if tomb >= best_added {
                    let _ = tx.execute("DELETE FROM liked_songs WHERE num_id = ?1", params![nid]);
                    let _ = tx.execute(
                        "DELETE FROM playlist_tracks WHERE playlist_id = ?1 AND num_id = ?2",
                        params![LIKED_PLAYLIST_ID, nid],
                    );
                    tombstones.insert(k_liked, tomb);
                    tombstones.insert(k_pt, tomb);
                } else {
                    let _ = tx.execute(
                        "INSERT OR REPLACE INTO liked_songs (num_id, added_at) VALUES (?1, ?2)",
                        params![nid, best_added],
                    );
                    let _ = tx.execute(
                        "INSERT OR REPLACE INTO playlist_tracks (playlist_id, num_id, position, added_at)
                         VALUES (?1, ?2, 0, ?3)",
                        params![LIKED_PLAYLIST_ID, nid, best_added],
                    );
                    tombstones.remove(&k_liked);
                    tombstones.remove(&k_pt);
                }
            }
        }

        // 4. Merge user playlists by stable `sync_uid` (handles renames, edits, reorders, deletes & tracks)
        {
            struct LocalPlMeta {
                id: i64,
                created_at: i64,
                updated_at: i64,
                last_played_at: i64,
            }
            let mut local_playlists: HashMap<String, LocalPlMeta> = HashMap::new();
            {
                let mut stmt = tx
                    .prepare(
                        "SELECT id, sync_uid, created_at, updated_at, COALESCE(last_played_at, 0)
                         FROM playlists WHERE id != 1 AND sync_uid != ''",
                    )
                    .map_err(|e| e.to_string())?;
                let rows = stmt
                    .query_map([], |r| {
                        Ok((
                            r.get::<_, String>(1)?,
                            LocalPlMeta {
                                id: r.get(0)?,
                                created_at: r.get(2)?,
                                updated_at: r.get(3)?,
                                last_played_at: r.get(4)?,
                            },
                        ))
                    })
                    .map_err(|e| e.to_string())?;
                for (uid, meta) in rows.filter_map(Result::ok) {
                    local_playlists.insert(uid, meta);
                }
            }

            let mut remote_playlists: HashMap<String, &VaultSyncPlaylist> = HashMap::new();
            for pl in &remote.playlists {
                if pl.sync_uid == LIKED_PLAYLIST_SYNC_UID || pl.sync_uid.trim().is_empty() {
                    continue;
                }
                remote_playlists.insert(pl.sync_uid.clone(), pl);
            }

            let mut all_uids: HashSet<String> = HashSet::new();
            all_uids.extend(local_playlists.keys().cloned());
            all_uids.extend(remote_playlists.keys().cloned());

            for uid in all_uids {
                let local_opt = local_playlists.get(&uid);
                let remote_opt = remote_playlists.get(&uid).copied();
                let local_updated = local_opt.map(|l| l.updated_at).unwrap_or(0);
                let remote_updated = remote_opt.map(|r| r.updated_at).unwrap_or(0);
                let best_updated = local_updated.max(remote_updated);

                let pl_tomb_key = ("playlist".to_string(), uid.clone());
                let pl_tomb = tombstones.get(&pl_tomb_key).copied().unwrap_or(0);

                if pl_tomb >= best_updated {
                    // Playlist was deleted more recently than any edit on either side
                    if let Some(l) = local_opt {
                        let _ = tx.execute(
                            "DELETE FROM playlist_tracks WHERE playlist_id = ?1",
                            params![l.id],
                        );
                        let _ = tx.execute("DELETE FROM playlists WHERE id = ?1", params![l.id]);
                    }
                    continue;
                }

                // Alive: drop stale playlist tombstone if any
                tombstones.remove(&pl_tomb_key);

                let (local_pid, remote_newer) = match (local_opt, remote_opt) {
                    (Some(l), Some(r)) => {
                        let r_newer = r.updated_at > l.updated_at;
                        let merged_created = match (l.created_at > 0, r.created_at > 0) {
                            (true, true) => l.created_at.min(r.created_at),
                            (true, false) => l.created_at,
                            _ => r.created_at,
                        };
                        let merged_last_played = l.last_played_at.max(r.last_played_at);
                        if r_newer {
                            tx.execute(
                                "UPDATE playlists
                                 SET name = ?1, description = ?2, cover_url = ?3, source_url = ?4,
                                     owner = ?5, pinned = ?6, sort_order = ?7, tags = ?8,
                                     created_at = ?9, updated_at = ?10, last_played_at = ?11
                                 WHERE id = ?12",
                                params![
                                    r.name,
                                    r.description,
                                    r.cover_url,
                                    r.source_url,
                                    r.owner,
                                    r.pinned,
                                    r.sort_order,
                                    r.tags,
                                    merged_created,
                                    r.updated_at,
                                    merged_last_played,
                                    l.id,
                                ],
                            )
                            .map_err(|e| e.to_string())?;
                        } else {
                            let _ = tx.execute(
                                "UPDATE playlists SET created_at = ?1, last_played_at = ?2 WHERE id = ?3",
                                params![merged_created, merged_last_played, l.id],
                            );
                        }
                        (l.id, r_newer)
                    }
                    (None, Some(r)) => {
                        tx.execute(
                            "INSERT INTO playlists (
                                 name, description, cover_url, source_url, owner,
                                 pinned, sort_order, tags, sync_uid,
                                 created_at, updated_at, last_played_at
                             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                            params![
                                r.name,
                                r.description,
                                r.cover_url,
                                r.source_url,
                                r.owner,
                                r.pinned,
                                r.sort_order,
                                r.tags,
                                r.sync_uid,
                                r.created_at,
                                r.updated_at,
                                r.last_played_at,
                            ],
                        )
                        .map_err(|e| e.to_string())?;
                        (tx.last_insert_rowid(), true)
                    }
                    (Some(l), None) => (l.id, false),
                    (None, None) => continue,
                };

                // Merge playlist tracks via LWW-Element-Set
                let mut local_tracks: HashMap<i64, (i64, i64)> = HashMap::new();
                {
                    let mut stmt = tx
                        .prepare(
                            "SELECT num_id, position, added_at FROM playlist_tracks WHERE playlist_id = ?1",
                        )
                        .map_err(|e| e.to_string())?;
                    let rows = stmt
                        .query_map(params![local_pid], |r| {
                            Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?))
                        })
                        .map_err(|e| e.to_string())?;
                    for (nid, pos, ts) in rows.filter_map(Result::ok) {
                        local_tracks.insert(nid, (pos, ts));
                    }
                }
                let mut remote_tracks: HashMap<i64, (i64, i64)> = HashMap::new();
                if let Some(r) = remote_opt {
                    for pt in &r.tracks {
                        remote_tracks.insert(pt.num_id, (pt.position, pt.added_at));
                    }
                }

                let mut all_tids: HashSet<i64> = HashSet::new();
                all_tids.extend(local_tracks.keys().copied());
                all_tids.extend(remote_tracks.keys().copied());

                for nid in all_tids {
                    let pt_tomb_key = (
                        "playlist_track".to_string(),
                        format!("{}::{}", uid, nid),
                    );
                    let pt_tomb = tombstones.get(&pt_tomb_key).copied().unwrap_or(0);
                    let l_entry = local_tracks.get(&nid).copied();
                    let r_entry = remote_tracks.get(&nid).copied();
                    let best_added = l_entry
                        .map(|e| e.1)
                        .unwrap_or(0)
                        .max(r_entry.map(|e| e.1).unwrap_or(0));

                    if pt_tomb >= best_added {
                        let _ = tx.execute(
                            "DELETE FROM playlist_tracks WHERE playlist_id = ?1 AND num_id = ?2",
                            params![local_pid, nid],
                        );
                    } else {
                        let pos = match (l_entry, r_entry) {
                            (Some((lp, lt)), Some((rp, rt))) => {
                                if rt > lt || (rt == lt && remote_newer) {
                                    rp
                                } else {
                                    lp
                                }
                            }
                            (None, Some((rp, _))) => rp,
                            (Some((lp, _)), None) => lp,
                            (None, None) => 0,
                        };
                        let _ = tx.execute(
                            "INSERT OR REPLACE INTO playlist_tracks (playlist_id, num_id, position, added_at)
                             VALUES (?1, ?2, ?3, ?4)",
                            params![local_pid, nid, pos, best_added],
                        );
                        tombstones.remove(&pt_tomb_key);
                    }
                }
            }
        }

        // 5. Merge saved_albums (LWW-Element-Set)
        {
            let mut local_albums: HashMap<String, (String, i64)> = HashMap::new();
            {
                let mut stmt = tx
                    .prepare("SELECT album_id, album_json, added_at FROM saved_albums")
                    .map_err(|e| e.to_string())?;
                let rows = stmt
                    .query_map([], |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, i64>(2)?,
                        ))
                    })
                    .map_err(|e| e.to_string())?;
                for (aid, ajson, ts) in rows.filter_map(Result::ok) {
                    local_albums.insert(aid, (ajson, ts));
                }
            }
            let mut remote_albums: HashMap<String, &VaultSyncSavedAlbum> = HashMap::new();
            for al in &remote.saved_albums {
                remote_albums.insert(al.album_id.clone(), al);
            }

            let mut all_aids: HashSet<String> = HashSet::new();
            all_aids.extend(local_albums.keys().cloned());
            all_aids.extend(remote_albums.keys().cloned());

            for aid in all_aids {
                let tomb_key = ("saved_album".to_string(), aid.clone());
                let tomb = tombstones.get(&tomb_key).copied().unwrap_or(0);
                let l_opt = local_albums.get(&aid);
                let r_opt = remote_albums.get(&aid).copied();
                let best_added = l_opt
                    .map(|l| l.1)
                    .unwrap_or(0)
                    .max(r_opt.map(|r| r.added_at).unwrap_or(0));

                if tomb >= best_added {
                    let _ = tx.execute("DELETE FROM saved_albums WHERE album_id = ?1", params![aid]);
                } else {
                    let chosen_json = match (l_opt, r_opt) {
                        (Some((lj, lt)), Some(r)) => {
                            if r.added_at > *lt {
                                r.album_json.as_str()
                            } else {
                                lj.as_str()
                            }
                        }
                        (None, Some(r)) => r.album_json.as_str(),
                        (Some((lj, _)), None) => lj.as_str(),
                        (None, None) => continue,
                    };
                    let _ = tx.execute(
                        "INSERT OR REPLACE INTO saved_albums (album_id, album_json, added_at)
                         VALUES (?1, ?2, ?3)",
                        params![aid, chosen_json, best_added],
                    );
                    tombstones.remove(&tomb_key);
                }
            }
        }

        // 6. Merge lyrics_cache & lyrics_translations (newest non-empty wins)
        {
            let mut upsert_lrc = tx
                .prepare_cached(
                    "INSERT INTO lyrics_cache (num_id, lrc, tlyric, updated_at)
                     VALUES (?1, ?2, ?3, ?4)
                     ON CONFLICT(num_id) DO UPDATE SET
                         lrc = CASE WHEN excluded.lrc != '' AND (lyrics_cache.lrc = '' OR excluded.updated_at > lyrics_cache.updated_at) THEN excluded.lrc ELSE lyrics_cache.lrc END,
                         tlyric = CASE WHEN excluded.tlyric != '' AND (lyrics_cache.tlyric = '' OR excluded.updated_at > lyrics_cache.updated_at) THEN excluded.tlyric ELSE lyrics_cache.tlyric END,
                         updated_at = MAX(lyrics_cache.updated_at, excluded.updated_at)",
                )
                .map_err(|e| e.to_string())?;
            for item in &remote.lyrics {
                let _ = upsert_lrc.execute(params![
                    item.num_id,
                    item.lrc,
                    item.tlyric,
                    item.updated_at
                ]);
            }

            let mut upsert_tr = tx
                .prepare_cached(
                    "INSERT INTO lyrics_translations (num_id, target_lang, source_hash, tlyric, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT(num_id, target_lang) DO UPDATE SET
                         source_hash = CASE WHEN excluded.updated_at > lyrics_translations.updated_at THEN excluded.source_hash ELSE lyrics_translations.source_hash END,
                         tlyric = CASE WHEN excluded.updated_at > lyrics_translations.updated_at THEN excluded.tlyric ELSE lyrics_translations.tlyric END,
                         updated_at = MAX(lyrics_translations.updated_at, excluded.updated_at)",
                )
                .map_err(|e| e.to_string())?;
            for item in &remote.lyrics_translations {
                let _ = upsert_tr.execute(params![
                    item.num_id,
                    item.target_lang,
                    item.source_hash,
                    item.tlyric,
                    item.updated_at
                ]);
            }
        }

        // 7. Persist reconciled tombstones (pruning ancient entries older than 365 days)
        tx.execute("DELETE FROM sync_tombstones", [])
            .map_err(|e| e.to_string())?;
        {
            let mut ins_tomb = tx
                .prepare_cached(
                    "INSERT INTO sync_tombstones (entity_type, entity_key, deleted_at)
                     VALUES (?1, ?2, ?3)",
                )
                .map_err(|e| e.to_string())?;
            for ((etype, ekey), ts) in tombstones {
                if ts >= cutoff {
                    let _ = ins_tomb.execute(params![etype, ekey, ts]);
                }
            }
        }

        // 8. Invalidate materialized playlist summary cache so UI sees fresh merged state
        let _ = tx.execute("DELETE FROM playlist_summary_cache", []);

        tx.commit().map_err(|e| e.to_string())?;
        Self::backfill_track_search_columns(&conn);
        Ok(())
    }

    fn export_vault_manifest(&self) -> Result<VaultSyncManifest, String> {
        let now = now_ms();
        let cutoff = now.saturating_sub(TOMBSTONE_RETENTION_MS);
        let conn = self.conn.lock().map_err(|e| e.to_string())?;

        // Collect all playlists and their tracks
        let mut playlists: Vec<VaultSyncPlaylist> = Vec::new();
        {
            let mut stmt = conn
                .prepare(
                    "SELECT id, sync_uid, name, description, cover_url, source_url,
                            COALESCE(owner, 'me'), COALESCE(pinned, 0), COALESCE(sort_order, 0),
                            COALESCE(tags, ''), created_at, updated_at, COALESCE(last_played_at, 0)
                     FROM playlists
                     ORDER BY id ASC",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, Option<String>>(5)?,
                        r.get::<_, String>(6)?,
                        r.get::<_, i64>(7)?,
                        r.get::<_, i64>(8)?,
                        r.get::<_, String>(9)?,
                        r.get::<_, i64>(10)?,
                        r.get::<_, i64>(11)?,
                        r.get::<_, i64>(12)?,
                    ))
                })
                .map_err(|e| e.to_string())?;

            let mut pt_stmt = conn
                .prepare(
                    "SELECT num_id, position, added_at
                     FROM playlist_tracks
                     WHERE playlist_id = ?1
                     ORDER BY position ASC, added_at ASC, num_id ASC",
                )
                .map_err(|e| e.to_string())?;

            for row in rows.filter_map(Result::ok) {
                let (
                    pid,
                    raw_uid,
                    name,
                    description,
                    cover_url,
                    source_url,
                    owner,
                    pinned,
                    sort_order,
                    tags,
                    created_at,
                    updated_at,
                    last_played_at,
                ) = row;
                let sync_uid = if pid == LIKED_PLAYLIST_ID {
                    LIKED_PLAYLIST_SYNC_UID.to_string()
                } else if raw_uid.trim().is_empty() {
                    deterministic_legacy_sync_uid(&name, &owner, created_at)
                } else {
                    raw_uid
                };
                let tracks: Vec<VaultSyncPlaylistTrack> = pt_stmt
                    .query_map(params![pid], |r| {
                        Ok(VaultSyncPlaylistTrack {
                            num_id: r.get(0)?,
                            position: r.get(1)?,
                            added_at: r.get(2)?,
                        })
                    })
                    .map_err(|e| e.to_string())?
                    .filter_map(Result::ok)
                    .collect();

                playlists.push(VaultSyncPlaylist {
                    sync_uid,
                    name,
                    description,
                    cover_url,
                    source_url,
                    owner,
                    pinned,
                    sort_order,
                    tags,
                    created_at,
                    updated_at,
                    last_played_at,
                    tracks,
                });
            }
        }

        // Liked songs
        let liked_songs: Vec<VaultSyncLikedSong> = {
            let mut stmt = conn
                .prepare("SELECT num_id, added_at FROM liked_songs ORDER BY added_at DESC, num_id ASC")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |r| {
                    Ok(VaultSyncLikedSong {
                        num_id: r.get(0)?,
                        added_at: r.get(1)?,
                    })
                })
                .map_err(|e| e.to_string())?;
            rows.filter_map(Result::ok).collect()
        };

        // Saved albums
        let saved_albums: Vec<VaultSyncSavedAlbum> = {
            let mut stmt = conn
                .prepare("SELECT album_id, album_json, added_at FROM saved_albums ORDER BY added_at DESC, album_id ASC")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |r| {
                    Ok(VaultSyncSavedAlbum {
                        album_id: r.get(0)?,
                        album_json: r.get(1)?,
                        added_at: r.get(2)?,
                    })
                })
                .map_err(|e| e.to_string())?;
            rows.filter_map(Result::ok).collect()
        };

        // Export only tracks referenced by playlists, liked_songs, or play history
        let tracks: Vec<VaultSyncTrack> = {
            let mut stmt = conn
                .prepare(
                    "SELECT num_id, raw_id, name, artists_json, album_json, duration_ms,
                            source_type, source_url, track_no, disc_no,
                            play_count, last_played_at, created_at
                     FROM tracks
                     WHERE num_id IN (
                         SELECT num_id FROM playlist_tracks
                         UNION
                         SELECT num_id FROM liked_songs
                     ) OR play_count > 0
                     ORDER BY num_id ASC",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |r| {
                    Ok(VaultSyncTrack {
                        num_id: r.get(0)?,
                        raw_id: r.get(1)?,
                        name: r.get(2)?,
                        artists_json: r.get(3)?,
                        album_json: r.get(4)?,
                        duration_ms: r.get(5)?,
                        source_type: r.get(6)?,
                        source_url: r.get(7)?,
                        track_no: r.get(8)?,
                        disc_no: r.get(9)?,
                        play_count: r.get(10)?,
                        last_played_at: r.get(11)?,
                        created_at: r.get(12)?,
                    })
                })
                .map_err(|e| e.to_string())?;
            rows.filter_map(Result::ok).collect()
        };

        let exported_track_ids: HashSet<i64> = tracks.iter().map(|t| t.num_id).collect();

        // Lyrics for exported tracks
        let lyrics: Vec<VaultSyncLyric> = {
            let mut stmt = conn
                .prepare("SELECT num_id, lrc, tlyric, updated_at FROM lyrics_cache ORDER BY num_id ASC")
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |r| {
                    Ok(VaultSyncLyric {
                        num_id: r.get(0)?,
                        lrc: r.get(1)?,
                        tlyric: r.get(2)?,
                        updated_at: r.get(3)?,
                    })
                })
                .map_err(|e| e.to_string())?;
            rows.filter_map(Result::ok)
                .filter(|item| exported_track_ids.contains(&item.num_id))
                .collect()
        };

        let lyrics_translations: Vec<VaultSyncLyricTranslation> = {
            let mut stmt = conn
                .prepare(
                    "SELECT num_id, target_lang, source_hash, tlyric, updated_at
                     FROM lyrics_translations
                     ORDER BY num_id ASC, target_lang ASC",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map([], |r| {
                    Ok(VaultSyncLyricTranslation {
                        num_id: r.get(0)?,
                        target_lang: r.get(1)?,
                        source_hash: r.get(2)?,
                        tlyric: r.get(3)?,
                        updated_at: r.get(4)?,
                    })
                })
                .map_err(|e| e.to_string())?;
            rows.filter_map(Result::ok)
                .filter(|item| exported_track_ids.contains(&item.num_id))
                .collect()
        };

        // Tombstones
        let tombstones: Vec<VaultSyncTombstone> = {
            let mut stmt = conn
                .prepare(
                    "SELECT entity_type, entity_key, deleted_at
                     FROM sync_tombstones
                     WHERE deleted_at >= ?1
                     ORDER BY entity_type ASC, entity_key ASC",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(params![cutoff], |r| {
                    Ok(VaultSyncTombstone {
                        entity_type: r.get(0)?,
                        entity_key: r.get(1)?,
                        deleted_at: r.get(2)?,
                    })
                })
                .map_err(|e| e.to_string())?;
            rows.filter_map(Result::ok).collect()
        };

        Ok(VaultSyncManifest {
            schema_version: 2,
            updated_at_ms: now,
            tracks,
            playlists,
            liked_songs,
            saved_albums,
            lyrics,
            lyrics_translations,
            tombstones,
        })
    }

    /// One-time migration fallback for legacy `library.snapshot.db` vaults (before `vault_sync_v2.json`).
    fn merge_legacy_vault_snapshot(&self, snapshot_path: &Path) -> Result<bool, String> {
        let temp_attach = std::env::temp_dir().join(format!("oto-vault-attach-{}.db", now_ms()));
        if fs::copy(snapshot_path, &temp_attach).is_err() {
            return Ok(false);
        }
        let mut merged = false;
        if let Ok(conn) = self.conn.lock() {
            let attach_str = temp_attach.to_string_lossy().to_string();
            if conn
                .execute("ATTACH DATABASE ?1 AS vault_db", params![attach_str])
                .is_ok()
            {
                // Merge tracks (portable fields only; never clobber local audio_path/storage_tier)
                let _ = conn.execute(
                    "INSERT OR IGNORE INTO main.tracks (
                         num_id, raw_id, name, artists_json, album_json, duration_ms,
                         source_type, source_url, audio_path, storage_tier, file_size,
                         track_no, disc_no, play_count, last_played_at, created_at
                     )
                     SELECT num_id, raw_id, name, artists_json, album_json, duration_ms,
                            source_type, source_url, NULL, 'none', 0,
                            track_no, disc_no, play_count, last_played_at, created_at
                     FROM vault_db.tracks",
                    [],
                );
                let _ = conn.execute(
                    "UPDATE main.tracks
                     SET play_count = MAX(main.tracks.play_count, COALESCE((SELECT v.play_count FROM vault_db.tracks v WHERE v.num_id = main.tracks.num_id), 0)),
                         last_played_at = MAX(main.tracks.last_played_at, COALESCE((SELECT v.last_played_at FROM vault_db.tracks v WHERE v.num_id = main.tracks.num_id), 0))
                     WHERE EXISTS (SELECT 1 FROM vault_db.tracks v WHERE v.num_id = main.tracks.num_id)",
                    [],
                );
                let _ = conn.execute(
                    "INSERT OR IGNORE INTO main.liked_songs (num_id, added_at)
                     SELECT num_id, added_at FROM vault_db.liked_songs",
                    [],
                );
                // Fixed: lyrics_cache has (num_id, lrc, tlyric, updated_at) — no `plain` column!
                let _ = conn.execute(
                    "INSERT OR IGNORE INTO main.lyrics_cache (num_id, lrc, tlyric, updated_at)
                     SELECT num_id, lrc, tlyric, updated_at FROM vault_db.lyrics_cache",
                    [],
                );
                let _ = conn.execute(
                    "INSERT OR IGNORE INTO main.playlists (id, name, description, cover_url, source_url, owner, created_at, updated_at, last_played_at)
                     SELECT id, name, description, cover_url, source_url, owner, created_at, updated_at, COALESCE(last_played_at, 0)
                     FROM vault_db.playlists",
                    [],
                );
                let _ = conn.execute(
                    "INSERT OR IGNORE INTO main.playlist_tracks (playlist_id, position, num_id, added_at)
                     SELECT playlist_id, position, num_id, added_at FROM vault_db.playlist_tracks",
                    [],
                );
                let has_vault_tr: bool = conn
                    .query_row(
                        "SELECT 1 FROM vault_db.sqlite_master WHERE type = 'table' AND name = 'lyrics_translations' LIMIT 1",
                        [],
                        |_| Ok(true),
                    )
                    .unwrap_or(false);
                if has_vault_tr {
                    let _ = conn.execute(
                        "INSERT OR IGNORE INTO main.lyrics_translations (num_id, target_lang, source_hash, tlyric, updated_at)
                         SELECT num_id, target_lang, source_hash, tlyric, updated_at FROM vault_db.lyrics_translations",
                        [],
                    );
                }
                let has_vault_albums: bool = conn
                    .query_row(
                        "SELECT 1 FROM vault_db.sqlite_master WHERE type = 'table' AND name = 'saved_albums' LIMIT 1",
                        [],
                        |_| Ok(true),
                    )
                    .unwrap_or(false);
                if has_vault_albums {
                    let _ = conn.execute(
                        "INSERT OR IGNORE INTO main.saved_albums (album_id, album_json, added_at)
                         SELECT album_id, album_json, added_at FROM vault_db.saved_albums",
                        [],
                    );
                }
                let _ = conn.execute("DETACH DATABASE vault_db", []);

                // Ensure any newly imported legacy playlists receive deterministic sync_uid
                let missing_uids: Vec<(i64, String, String, i64)> = conn
                    .prepare(
                        "SELECT id, name, COALESCE(owner, 'me'), created_at
                         FROM playlists
                         WHERE id != 1 AND (sync_uid IS NULL OR sync_uid = '')",
                    )
                    .ok()
                    .and_then(|mut stmt| {
                        stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
                            .ok()
                            .map(|rows| rows.filter_map(Result::ok).collect())
                    })
                    .unwrap_or_default();
                for (pid, name, owner, created_at) in missing_uids {
                    let uid = deterministic_legacy_sync_uid(&name, &owner, created_at);
                    let _ = conn.execute(
                        "UPDATE playlists SET sync_uid = ?1 WHERE id = ?2",
                        params![uid, pid],
                    );
                }
                let _ = conn.execute("DELETE FROM playlist_summary_cache", []);
                Self::backfill_track_search_columns(&conn);
                merged = true;
            }
        }
        let _ = fs::remove_file(&temp_attach);
        Ok(merged)
    }


    // ------------------------------------------------------------------------
    // Library Aggregation Endpoints (`/album/sublist`, `/artist/sublist`, etc.)
    // ------------------------------------------------------------------------

    fn has_non_ascii_cased_char(s: &str) -> bool {
        s.chars().any(|c| {
            !c.is_ascii()
                && (c.to_lowercase().ne(std::iter::once(c))
                    || c.to_uppercase().ne(std::iter::once(c)))
        })
    }

    /// Returns all local library tracks ordered by album, disc, track_no, title.
    pub fn list_local_tracks(&self) -> Vec<Value> {
        let Some(conn) = self.read_pool.get() else {
            return vec![];
        };
        let mut stmt = match conn.prepare_cached(
            "SELECT num_id, raw_id, name, artists_json, album_json, duration_ms,
                    source_type, source_url, storage_tier, audio_path, track_no, disc_no, play_count
             FROM tracks
             WHERE storage_tier = 'local'
             ORDER BY album_json, disc_no, track_no, name",
        ) {
            Ok(s) => s,
            Err(_) => return vec![],
        };
        let mut cache = TrackJsonCache::new();
        let mut out = Vec::new();
        if let Ok(mut rows) = stmt.query([]) {
            while let Ok(Some(r)) = rows.next() {
                if let Ok(v) = cache.row_to_track_json(r) {
                    out.push(v);
                }
            }
        }
        out
    }

    pub fn save_album(&self, album_id: &str, album_json: &Value, save: bool) {
        let trimmed = album_id.trim();
        if trimmed.is_empty() {
            return;
        }
        let now = now_ms();
        let Ok(conn) = self.conn.lock() else { return };
        if save {
            let prev_tomb = tombstone_ts(&conn, "saved_album", trimmed);
            let ts = now.max(prev_tomb.saturating_add(1));
            clear_tombstone(&conn, "saved_album", trimmed);
            let serialized = serde_json::to_string(album_json).unwrap_or_else(|_| "{}".into());
            let _ = conn.execute(
                "INSERT OR REPLACE INTO saved_albums (album_id, album_json, added_at)
                 VALUES (?1, ?2, ?3)",
                params![trimmed, serialized, ts],
            );
        } else {
            let prev_added: i64 = conn
                .query_row(
                    "SELECT added_at FROM saved_albums WHERE album_id = ?1",
                    params![trimmed],
                    |r| r.get(0),
                )
                .optional()
                .ok()
                .flatten()
                .unwrap_or(0);
            let ts = now.max(prev_added.saturating_add(1));
            record_tombstone(&conn, "saved_album", trimmed, ts);
            let _ = conn.execute(
                "DELETE FROM saved_albums WHERE album_id = ?1",
                params![trimmed],
            );
        }
    }

    pub fn is_album_saved(&self, album_id: &str) -> bool {
        let trimmed = album_id.trim();
        if trimmed.is_empty() {
            return false;
        }
        let Some(conn) = self.read_pool.get() else {
            return false;
        };
        conn.prepare_cached("SELECT 1 FROM saved_albums WHERE album_id = ?1 LIMIT 1")
            .ok()
            .and_then(|mut s| s.query_row(params![trimmed], |_| Ok(true)).optional().ok())
            .flatten()
            .unwrap_or(false)
    }

    /// Aggregates all owned/saved tracks (`local`, `library`, `liked_songs`, `playlist_tracks`) and explicitly `saved_albums` into unique albums.
    pub fn list_library_albums(&self) -> Vec<Value> {
        let Some(conn) = self.read_pool.get() else { return vec![] };
        let mut stmt = match conn.prepare_cached(
            "SELECT t.search_album, t.album_pic, t.album_json, t.artists_json
             FROM tracks t
             WHERE t.num_id IN (
                 SELECT num_id FROM tracks WHERE storage_tier = 'local'
                 UNION
                 SELECT num_id FROM liked_songs
                 UNION
                 SELECT pt.num_id FROM playlist_tracks pt
                 JOIN playlists p ON p.id = pt.playlist_id
                 WHERE p.owner = 'me'
             )
             ORDER BY t.num_id ASC",
        ) {
            Ok(s) => s,
            Err(_) => return vec![],
        };

        struct AlbumAgg {
            id: Value,
            name: String,
            pic_url: String,
            artist_id: Value,
            artist_name: String,
            track_count: usize,
        }

        let mut map: HashMap<String, AlbumAgg> = HashMap::with_capacity(256);
        // Low-cardinality cache for first artist (typically tens of unique artist combinations)
        let mut ar_first_cache: HashMap<String, (String, Option<Value>)> =
            HashMap::with_capacity(64);
        let mut key_buf = String::with_capacity(96);

        if let Ok(mut rows) = stmt.query([]) {
            while let Ok(Some(r)) = rows.next() {
                let search_album: String = r.get(0).unwrap_or_default();
                let album_pic: String = r.get(1).unwrap_or_default();
                let ar_str: String = match r.get(3) {
                    Ok(v) => v,
                    Err(_) => continue,
                };

                let (artist_name, artist_id_opt) = match ar_first_cache.get(&ar_str) {
                    Some(v) => v,
                    None => {
                        let parsed = serde_json::from_str::<Vec<FastArtist>>(&ar_str)
                            .ok()
                            .and_then(|mut arr| {
                                if arr.is_empty() {
                                    None
                                } else {
                                    Some(arr.swap_remove(0))
                                }
                            });
                        let a_name = parsed
                            .as_ref()
                            .and_then(|a| a.name.as_deref())
                            .unwrap_or("Unknown Artist")
                            .trim()
                            .to_string();
                        let a_id = parsed.and_then(|a| a.id);
                        ar_first_cache.entry(ar_str).or_insert((a_name, a_id))
                    }
                };

                // Fast path: when search_album is populated and the album key already exists,
                // skip reading & parsing `album_json` completely!
                if !search_album.is_empty() {
                    key_buf.clear();
                    key_buf.push_str(&search_album);
                    key_buf.push_str("::");
                    key_buf.push_str(artist_name);
                    if let Some(agg) = map.get_mut(&key_buf) {
                        agg.track_count += 1;
                        if agg.pic_url == BLANK_COVER_URL
                            && !album_pic.is_empty()
                            && !album_pic.contains("126.net")
                        {
                            agg.pic_url = album_pic;
                        }
                        continue;
                    }
                }

                let al_str: String = r.get(2).unwrap_or_default();
                let al_parsed = serde_json::from_str::<FastAlbum>(&al_str).ok();
                let al_name = if !search_album.is_empty() {
                    search_album
                } else {
                    al_parsed
                        .as_ref()
                        .and_then(|a| a.name.as_deref())
                        .unwrap_or("Single")
                        .trim()
                        .to_string()
                };
                let pic_url = if !album_pic.is_empty() && !album_pic.contains("126.net") {
                    album_pic
                } else {
                    al_parsed
                        .as_ref()
                        .and_then(|a| a.pic_url.as_deref())
                        .filter(|s| !s.contains("126.net") && !s.is_empty())
                        .unwrap_or(BLANK_COVER_URL)
                        .to_string()
                };

                key_buf.clear();
                key_buf.push_str(&al_name);
                key_buf.push_str("::");
                key_buf.push_str(artist_name);

                if let Some(agg) = map.get_mut(&key_buf) {
                    agg.track_count += 1;
                    if agg.pic_url == BLANK_COVER_URL && pic_url != BLANK_COVER_URL {
                        agg.pic_url = pic_url;
                    }
                } else {
                    let album_id = al_parsed
                        .and_then(|a| a.id)
                        .unwrap_or_else(|| {
                            Value::String(format!("local:album:{}::{}", al_name, artist_name))
                        });
                    let artist_id = artist_id_opt
                        .clone()
                        .unwrap_or_else(|| Value::String(format!("local:artist:{}", artist_name)));
                    map.insert(
                        key_buf.clone(),
                        AlbumAgg {
                            id: album_id,
                            name: al_name,
                            pic_url,
                            artist_id,
                            artist_name: artist_name.clone(),
                            track_count: 1,
                        },
                    );
                }
            }
        }

        // Merge explicitly saved albums (`saved_albums`)
        if let Ok(mut saved_stmt) =
            conn.prepare_cached("SELECT album_id, album_json FROM saved_albums ORDER BY added_at DESC")
        {
            if let Ok(saved_rows) = saved_stmt.query_map([], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            }) {
                for (aid, json_str) in saved_rows.filter_map(Result::ok) {
                    if let Ok(al_val) = serde_json::from_str::<Value>(&json_str) {
                        let al_name = al_val
                            .get("name")
                            .and_then(|v| v.as_str())
                            .unwrap_or("Album")
                            .trim()
                            .to_string();
                        let artist_name = al_val
                            .pointer("/artist/name")
                            .or_else(|| al_val.pointer("/artists/0/name"))
                            .and_then(|v| v.as_str())
                            .unwrap_or("Unknown Artist")
                            .trim()
                            .to_string();
                        let artist_id = al_val
                            .pointer("/artist/id")
                            .or_else(|| al_val.pointer("/artists/0/id"))
                            .cloned()
                            .unwrap_or_else(|| json!(format!("local:artist:{}", artist_name)));
                        let pic_url = al_val
                            .get("picUrl")
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.contains("126.net") && !s.is_empty())
                            .unwrap_or(BLANK_COVER_URL)
                            .to_string();
                        let size = al_val
                            .get("size")
                            .and_then(|v| v.as_u64())
                            .unwrap_or(0) as usize;
                        let key = format!("{}::{}", al_name, artist_name);
                        map.entry(key).or_insert(AlbumAgg {
                            id: json!(aid),
                            name: al_name,
                            pic_url,
                            artist_id,
                            artist_name,
                            track_count: size,
                        });
                    }
                }
            }
        }

        let mut aggs: Vec<AlbumAgg> = map.into_values().collect();
        aggs.sort_by(|a, b| {
            a.name
                .cmp(&b.name)
                .then_with(|| a.artist_name.cmp(&b.artist_name))
        });

        aggs.into_iter()
            .map(|a| {
                let artist_obj = Value::Object(Map::from_iter([
                    ("id".to_string(), a.artist_id),
                    ("name".to_string(), Value::String(a.artist_name)),
                ]));
                let obj = Map::from_iter([
                    ("artist".to_string(), artist_obj.clone()),
                    ("artists".to_string(), Value::Array(vec![artist_obj])),
                    ("id".to_string(), a.id),
                    ("name".to_string(), Value::String(a.name)),
                    ("picUrl".to_string(), Value::String(a.pic_url)),
                    ("publishTime".to_string(), Value::from(0)),
                    ("releaseYear".to_string(), Value::String(String::new())),
                    ("size".to_string(), Value::from(a.track_count)),
                    ("type".to_string(), Value::String("Album".to_string())),
                ]);
                Value::Object(obj)
            })
            .collect()
    }

    /// Aggregates all owned/saved tracks (`local`, `library`, `liked_songs`, `playlist_tracks`) into unique artists.
    pub fn list_library_artists(&self) -> Vec<Value> {
        let Some(conn) = self.read_pool.get() else { return vec![] };
        let mut stmt = match conn.prepare_cached(
            "SELECT t.artists_json, t.search_album, t.album_pic,
                    CASE WHEN t.search_album = '' THEN t.album_json ELSE '' END
             FROM tracks t
             WHERE t.num_id IN (
                 SELECT num_id FROM tracks WHERE storage_tier = 'local'
                 UNION
                 SELECT num_id FROM liked_songs
                 UNION
                 SELECT pt.num_id FROM playlist_tracks pt
                 JOIN playlists p ON p.id = pt.playlist_id
                 WHERE p.owner = 'me'
             )
             ORDER BY t.num_id ASC",
        ) {
            Ok(s) => s,
            Err(_) => return vec![],
        };

        struct ArtistAgg {
            id: Value,
            name: String,
            pic_url: String,
            track_count: usize,
            albums: HashSet<String>,
        }

        let mut map: HashMap<String, ArtistAgg> = HashMap::with_capacity(128);
        // Cache parsed artists_json -> Vec<(name, id)> so repeated artist combinations parse only once
        let mut ar_parse_cache: HashMap<String, Vec<(String, Value)>> = HashMap::with_capacity(128);

        if let Ok(mut rows) = stmt.query([]) {
            while let Ok(Some(r)) = rows.next() {
                let ar_str: String = match r.get(0) {
                    Ok(v) => v,
                    Err(_) => continue,
                };
                let search_album: String = r.get(1).unwrap_or_default();
                let album_pic: String = r.get(2).unwrap_or_default();
                let fallback_al_json: String = r.get(3).unwrap_or_default();

                let (al_name, al_pic) = if !search_album.is_empty() {
                    let pic = if album_pic.is_empty() || album_pic.contains("126.net") {
                        BLANK_COVER_URL.to_string()
                    } else {
                        album_pic
                    };
                    (search_album, pic)
                } else {
                    let al_parsed = serde_json::from_str::<FastAlbum>(&fallback_al_json).ok();
                    let name = al_parsed
                        .as_ref()
                        .and_then(|a| a.name.as_deref())
                        .unwrap_or("Single")
                        .trim()
                        .to_string();
                    let pic = al_parsed
                        .and_then(|a| a.pic_url)
                        .filter(|s| !s.contains("126.net") && !s.is_empty())
                        .unwrap_or_else(|| BLANK_COVER_URL.to_string());
                    (name, pic)
                };

                if !ar_parse_cache.contains_key(&ar_str) {
                    let mut parsed_list = Vec::new();
                    if let Ok(arr) = serde_json::from_str::<Vec<FastArtist>>(&ar_str) {
                        for item in arr {
                            let a_name = item
                                .name
                                .as_deref()
                                .unwrap_or("Unknown Artist")
                                .trim()
                                .to_string();
                            if a_name.is_empty() {
                                continue;
                            }
                            let a_id = item
                                .id
                                .unwrap_or_else(|| json!(format!("local:artist:{}", a_name)));
                            parsed_list.push((a_name, a_id));
                        }
                    }
                    ar_parse_cache.insert(ar_str.clone(), parsed_list);
                }

                if let Some(parsed_artists) = ar_parse_cache.get(&ar_str) {
                    for (a_name, a_id) in parsed_artists {
                        let entry = map.entry(a_name.clone()).or_insert_with(|| ArtistAgg {
                            id: a_id.clone(),
                            name: a_name.clone(),
                            pic_url: al_pic.clone(),
                            track_count: 0,
                            albums: HashSet::new(),
                        });
                        entry.track_count += 1;
                        entry.albums.insert(al_name.clone());
                        if entry.pic_url == BLANK_COVER_URL && al_pic != BLANK_COVER_URL {
                            entry.pic_url = al_pic.clone();
                        }
                    }
                }
            }
        }

        let mut aggs: Vec<ArtistAgg> = map.into_values().collect();
        aggs.sort_by(|a, b| a.name.cmp(&b.name));

        aggs.into_iter()
            .map(|a| {
                let obj = Map::from_iter([
                    ("albumSize".to_string(), Value::from(a.albums.len())),
                    ("id".to_string(), a.id),
                    ("img1v1Url".to_string(), Value::String(a.pic_url.clone())),
                    ("musicSize".to_string(), Value::from(a.track_count)),
                    ("name".to_string(), Value::String(a.name)),
                    ("picUrl".to_string(), Value::String(a.pic_url)),
                ]);
                Value::Object(obj)
            })
            .collect()
    }

    /// Search local tracks, albums, and artists matching `keywords`.
    /// Uses FTS5 trigram index for >=3-char queries and indexed SQL pre-filtering for 1-2 char queries.
    pub fn search_local(&self, keywords: &str) -> (Vec<Value>, Vec<Value>, Vec<Value>) {
        let kw = keywords.trim().to_lowercase();
        if kw.is_empty() {
            return (vec![], vec![], vec![]);
        }

        let candidates: Vec<Value> = {
            let Some(conn) = self.read_pool.get() else {
                return (vec![], vec![], vec![]);
            };
            let char_len = kw.chars().count();
            let non_ascii_cased = Self::has_non_ascii_cased_char(&kw);

            if char_len >= 3 && !non_ascii_cased {
                let fts_query = format!("\"{}\"", kw.replace('"', "\"\""));
                // CROSS JOIN forces SQLite to drive from FTS5 index first (1 FTS lookup + PK point lookups)
                let mut stmt = match conn.prepare_cached(
                    "SELECT t.num_id, t.raw_id, t.name, t.artists_json, t.album_json, t.duration_ms,
                            t.source_type, t.source_url, t.storage_tier, t.audio_path, t.track_no, t.disc_no, t.play_count
                     FROM tracks_fts f
                     CROSS JOIN tracks t ON t.num_id = f.rowid
                     WHERE tracks_fts MATCH ?1 AND t.storage_tier = 'local'
                     ORDER BY t.album_json, t.disc_no, t.track_no, t.name",
                ) {
                    Ok(s) => s,
                    Err(_) => return (vec![], vec![], vec![]),
                };
                let mut cache = TrackJsonCache::new();
                let mut out = Vec::new();
                if let Ok(mut rows) = stmt.query(params![fts_query]) {
                    while let Ok(Some(r)) = rows.next() {
                        if let Ok(v) = cache.row_to_track_json(r) {
                            out.push(v);
                        }
                    }
                }
                out
            } else if !non_ascii_cased {
                let mut stmt = match conn.prepare_cached(
                    "SELECT num_id, raw_id, name, artists_json, album_json, duration_ms,
                            source_type, source_url, storage_tier, audio_path, track_no, disc_no, play_count
                     FROM tracks
                     WHERE storage_tier = 'local'
                       AND (instr(lower(name), ?1) > 0
                            OR instr(lower(search_artists), ?1) > 0
                            OR instr(lower(search_album), ?1) > 0)
                     ORDER BY +album_json, disc_no, track_no, name",
                ) {
                    Ok(s) => s,
                    Err(_) => return (vec![], vec![], vec![]),
                };
                let mut cache = TrackJsonCache::new();
                let mut out = Vec::new();
                if let Ok(mut rows) = stmt.query(params![kw]) {
                    while let Ok(Some(r)) = rows.next() {
                        if let Ok(v) = cache.row_to_track_json(r) {
                            out.push(v);
                        }
                    }
                }
                out
            } else {
                // Rare non-ASCII cased scripts (e.g. accented Latin / Cyrillic): filter on lightweight text columns first
                let mut stmt = match conn.prepare_cached(
                    "SELECT num_id, raw_id, name, artists_json, album_json, duration_ms,
                            source_type, source_url, storage_tier, audio_path, track_no, disc_no, play_count,
                            search_artists, search_album
                     FROM tracks
                     WHERE storage_tier = 'local'
                     ORDER BY album_json, disc_no, track_no, name",
                ) {
                    Ok(s) => s,
                    Err(_) => return (vec![], vec![], vec![]),
                };
                stmt.query_map([], |r| {
                    let name: String = r.get(2)?;
                    let sa: String = r.get(13)?;
                    let sal: String = r.get(14)?;
                    if name.to_lowercase().contains(&kw)
                        || sa.to_lowercase().contains(&kw)
                        || sal.to_lowercase().contains(&kw)
                    {
                        Ok(Some(row_to_track_json(r)?))
                    } else {
                        Ok(None)
                    }
                })
                .ok()
                .map(|rows| rows.filter_map(Result::ok).flatten().collect())
                .unwrap_or_default()
            }
        };

        let mut matched_songs = Vec::with_capacity(candidates.len());
        let mut matched_albums_map: HashMap<String, Value> = HashMap::new();
        let mut matched_artists_map: HashMap<String, Value> = HashMap::new();

        for song in candidates {
            let title = song
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_lowercase();
            let ar_arr = song.get("ar").and_then(|v| v.as_array());
            let al_obj = song.get("al");
            let al_name = al_obj
                .and_then(|a| a.get("name"))
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let al_id = al_obj
                .and_then(|a| a.get("id"))
                .cloned()
                .unwrap_or(Value::Null);
            let al_pic = al_obj
                .and_then(|a| a.get("picUrl"))
                .and_then(|v| v.as_str())
                .unwrap_or(BLANK_COVER_URL);

            let mut artist_match = false;
            if let Some(artists) = ar_arr {
                for a in artists {
                    let a_name = a.get("name").and_then(|v| v.as_str()).unwrap_or("");
                    if a_name.to_lowercase().contains(&kw) {
                        artist_match = true;
                        matched_artists_map.entry(a_name.to_string()).or_insert_with(|| {
                            json!({
                                "id": a.get("id").cloned().unwrap_or_else(|| json!(format!("local:artist:{}", a_name))),
                                "name": a_name,
                                "picUrl": al_pic,
                                "img1v1Url": al_pic,
                                "musicSize": 0,
                                "albumSize": 0,
                                "subText": "Local Artist"
                            })
                        });
                    }
                }
            }

            let album_match = al_name.to_lowercase().contains(&kw);
            if album_match {
                let first_artist = ar_arr
                    .and_then(|arr| arr.first())
                    .cloned()
                    .unwrap_or_else(|| json!({ "name": "Unknown" }));
                matched_albums_map.entry(al_name.to_string()).or_insert_with(|| {
                    json!({
                        "id": al_id,
                        "name": al_name,
                        "picUrl": al_pic,
                        "type": "Album",
                        "releaseYear": "",
                        "publishTime": 0,
                        "size": 0,
                        "artist": first_artist.clone(),
                        "artists": [first_artist]
                    })
                });
            }

            if title.contains(&kw) || artist_match || album_match {
                matched_songs.push(song);
            }
        }

        let albums: Vec<Value> = matched_albums_map.into_values().collect();
        let artists: Vec<Value> = matched_artists_map.into_values().collect();

        (matched_songs, albums, artists)
    }

    /// Retrieve local songs and aggregated albums for a local artist name.
    pub fn get_local_artist_songs_and_albums(&self, artist_name: &str) -> (Vec<Value>, Vec<Value>) {
        let name_lower = artist_name.trim().to_lowercase();
        if name_lower.is_empty() {
            return (vec![], vec![]);
        }

        let candidates: Vec<Value> = {
            let Some(conn) = self.read_pool.get() else {
                return (vec![], vec![]);
            };
            let char_len = name_lower.chars().count();
            let non_ascii_cased = Self::has_non_ascii_cased_char(&name_lower);
            if char_len >= 3 && !non_ascii_cased {
                let fts_query = format!("artists:\"{}\"", name_lower.replace('"', "\"\""));
                let mut stmt = match conn.prepare_cached(
                    "SELECT t.num_id, t.raw_id, t.name, t.artists_json, t.album_json, t.duration_ms,
                            t.source_type, t.source_url, t.storage_tier, t.audio_path, t.track_no, t.disc_no, t.play_count
                     FROM tracks_fts f
                     CROSS JOIN tracks t ON t.num_id = f.rowid
                     WHERE tracks_fts MATCH ?1 AND t.storage_tier = 'local'
                     ORDER BY t.album_json, t.disc_no, t.track_no, t.name",
                ) {
                    Ok(s) => s,
                    Err(_) => return (vec![], vec![]),
                };
                let mut cache = TrackJsonCache::new();
                let mut out = Vec::new();
                if let Ok(mut rows) = stmt.query(params![fts_query]) {
                    while let Ok(Some(r)) = rows.next() {
                        if let Ok(v) = cache.row_to_track_json(r) {
                            out.push(v);
                        }
                    }
                }
                out
            } else if !non_ascii_cased {
                let mut stmt = match conn.prepare_cached(
                    "SELECT num_id, raw_id, name, artists_json, album_json, duration_ms,
                            source_type, source_url, storage_tier, audio_path, track_no, disc_no, play_count
                     FROM tracks
                     WHERE storage_tier = 'local' AND instr(lower(search_artists), ?1) > 0
                     ORDER BY album_json, disc_no, track_no, name",
                ) {
                    Ok(s) => s,
                    Err(_) => return (vec![], vec![]),
                };
                stmt.query_map(params![name_lower], row_to_track_json)
                    .ok()
                    .map(|rows| rows.filter_map(Result::ok).collect())
                    .unwrap_or_default()
            } else {
                self.list_local_tracks()
            }
        };

        let mut songs = Vec::with_capacity(candidates.len());
        let mut albums_map: HashMap<String, Value> = HashMap::new();

        for s in candidates {
            let matches_artist = s
                .get("ar")
                .and_then(|v| v.as_array())
                .map(|arr| {
                    arr.iter().any(|a| {
                        a.get("name")
                            .and_then(|n| n.as_str())
                            .map(|s| s.trim().to_lowercase() == name_lower)
                            .unwrap_or(false)
                    })
                })
                .unwrap_or(false);

            if matches_artist {
                if let Some(al) = s.get("al") {
                    let al_name = al.get("name").and_then(|v| v.as_str()).unwrap_or("");
                    let al_id = al.get("id").cloned().unwrap_or(Value::Null);
                    let al_pic = al.get("picUrl").and_then(|v| v.as_str()).unwrap_or(BLANK_COVER_URL);
                    albums_map.entry(al_name.to_string()).or_insert_with(|| {
                        json!({
                            "id": al_id,
                            "name": al_name,
                            "picUrl": al_pic,
                            "type": "Album",
                            "releaseYear": "",
                            "publishTime": 0,
                            "size": 0,
                            "artist": { "id": format!("local:artist:{}", artist_name), "name": artist_name }
                        })
                    });
                }
                songs.push(s);
            }
        }

        let albums = albums_map.into_values().collect();
        (songs, albums)
    }

    /// Retrieve a local album and all its tracks.
    pub fn get_local_album_detail(
        &self,
        album_name: &str,
        artist_name: Option<&str>,
    ) -> Option<(Value, Vec<Value>)> {
        let al_trimmed = album_name.trim();
        let al_lower = al_trimmed.to_lowercase();
        let ar_lower = artist_name.map(|s| s.trim().to_lowercase());

        let candidates: Vec<Value> = {
            let conn = self.read_pool.get()?;
            if !Self::has_non_ascii_cased_char(al_trimmed) {
                let mut stmt = conn
                    .prepare_cached(
                        "SELECT num_id, raw_id, name, artists_json, album_json, duration_ms,
                                source_type, source_url, storage_tier, audio_path, track_no, disc_no, play_count
                         FROM tracks
                         WHERE storage_tier = 'local' AND search_album COLLATE NOCASE = ?1
                         ORDER BY +album_json, disc_no, track_no, name",
                    )
                    .ok()?;
                let mut cache = TrackJsonCache::new();
                let mut out = Vec::new();
                if let Ok(mut rows) = stmt.query(params![al_trimmed]) {
                    while let Ok(Some(r)) = rows.next() {
                        if let Ok(v) = cache.row_to_track_json(r) {
                            out.push(v);
                        }
                    }
                }
                out
            } else {
                self.list_local_tracks()
            }
        };

        let mut songs = Vec::with_capacity(candidates.len());
        let mut found_album_meta = None;

        for s in candidates {
            let cur_al_name = s
                .get("al")
                .and_then(|a| a.get("name"))
                .and_then(|v| v.as_str())
                .unwrap_or("");

            if cur_al_name.trim().to_lowercase() == al_lower {
                if let Some(ref req_ar) = ar_lower {
                    let matches_artist = s
                        .get("ar")
                        .and_then(|v| v.as_array())
                        .map(|arr| {
                            arr.iter().any(|a| {
                                a.get("name")
                                    .and_then(|n| n.as_str())
                                    .map(|s| s.trim().to_lowercase() == *req_ar)
                                    .unwrap_or(false)
                            })
                        })
                        .unwrap_or(false);
                    if !matches_artist {
                        continue;
                    }
                }
                if found_album_meta.is_none() {
                    found_album_meta = s.get("al").cloned();
                }
                songs.push(s);
            }
        }

        if songs.is_empty() {
            return None;
        }

        let first_artist = songs
            .first()
            .and_then(|s| s.get("ar"))
            .and_then(|v| v.as_array())
            .and_then(|arr| arr.first())
            .cloned()
            .unwrap_or_else(|| json!({ "id": format!("local:artist:Unknown"), "name": "Unknown" }));

        let album_meta = found_album_meta.unwrap_or_else(|| {
            json!({
                "id": format!("local:album:{}::{}", album_name, artist_name.unwrap_or("Unknown")),
                "name": album_name,
                "picUrl": BLANK_COVER_URL,
                "type": "Album",
                "artist": first_artist.clone(),
                "artists": [first_artist]
            })
        });

        Some((album_meta, songs))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_to_num_id_preserves_numeric_and_hashes_strings() {
        assert_eq!(to_num_id("186016"), 186016);
        let yt_id = to_num_id("yt:dQw4w9WgXcQ");
        assert!(yt_id >= 1_000_000_000);
        assert_eq!(yt_id, to_num_id("yt:dQw4w9WgXcQ"));
    }

    struct TempTestDb {
        db: Database,
        dir: PathBuf,
    }

    impl TempTestDb {
        fn new(tag: &str) -> Self {
            use std::sync::atomic::{AtomicU64, Ordering};
            static NEXT_ID: AtomicU64 = AtomicU64::new(1);
            let seq = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "oto-db-ut-{}-{}-{}-{}",
                tag,
                std::process::id(),
                now_ms(),
                seq
            ));
            let _ = std::fs::remove_dir_all(&dir);
            let db = Database::init_at(dir.clone()).expect("init temp test db");
            Self { db, dir }
        }
    }

    impl std::ops::Deref for TempTestDb {
        type Target = Database;
        fn deref(&self) -> &Self::Target {
            &self.db
        }
    }

    impl Drop for TempTestDb {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn test_string_ids_preserved_in_upsert_and_json() {
        let db = TempTestDb::new("string_ids");
        let track = TrackInput {
            id: "yt:test_string_ids".into(),
            name: "String ID Song".into(),
            dt: 240_000,
            artists: vec![ArtistItem {
                id: json!("ytm:UCprAFmT0C6O4X0ToEXpeFTQ"),
                name: "Kendrick Lamar".into(),
            }],
            album: Some(AlbumItem {
                id: json!("ytm:MPREb_TESTALBUM"),
                name: "GNX".into(),
                pic_url: "https://example.com/cover.jpg".into(),
            }),
            source_url: Some("https://music.youtube.com/watch?v=test".into()),
            source_type: Some("yt".into()),
            track_no: Some(3),
            disc_no: Some("2".into()),
            audio_path: None,
            storage_tier: None,
            file_size: None,
        };

        let num_id = db.upsert_track(&track).expect("upsert");
        let json_val = db.get_track_json(num_id).expect("get json");

        let artist_id = json_val
            .pointer("/ar/0/id")
            .and_then(|v| v.as_str())
            .expect("artist id str");
        assert_eq!(artist_id, "ytm:UCprAFmT0C6O4X0ToEXpeFTQ");

        let album_id = json_val
            .pointer("/al/id")
            .and_then(|v| v.as_str())
            .expect("album id str");
        assert_eq!(album_id, "ytm:MPREb_TESTALBUM");

        assert_eq!(json_val.get("no").and_then(|v| v.as_i64()), Some(3));
        assert_eq!(json_val.get("cd").and_then(|v| v.as_str()), Some("2"));

        // Cleanup
        let Ok(conn) = db.conn.lock() else { return };
        let _ = conn.execute("DELETE FROM tracks WHERE num_id = ?1", params![num_id]);
    }

    #[test]
    fn test_two_tier_storage_promotion_and_demotion() {
        let db = TempTestDb::new("two_tier");
        let num_id = db
            .upsert_track(&TrackInput {
                id: "yt:test_tier_song".into(),
                name: "Tier Test Song".into(),
                dt: 180_000,
                artists: vec![ArtistItem {
                    id: json!(0),
                    name: "Tester".into(),
                }],
                album: None,
                source_url: Some("https://www.youtube.com/watch?v=test".into()),
                source_type: Some("yt".into()),
                track_no: None,
                disc_no: None,
                audio_path: None,
                storage_tier: None,
                file_size: None,
            })
            .expect("upsert");

        let _ = db.like_track(num_id, false);
        assert!(!db.should_be_in_library_tier(num_id));

        let tmp = db.dir.join("oto_tier_test.m4a");
        std::fs::write(&tmp, vec![0u8; 2048]).expect("write dummy audio");
        let cached_path = db
            .attach_audio_file(num_id, &tmp, Some(180_000), false)
            .expect("attach to cache");
        assert!(cached_path.to_string_lossy().contains("/audio/cache/"));

        db.like_track(num_id, true).expect("like track");
        let (promoted_path, _) = db.get_cached_audio_path(num_id).expect("promoted path");
        assert!(promoted_path.to_string_lossy().contains("/audio/library/"));

        db.like_track(num_id, false).expect("unlike track");
        let (demoted_path, _) = db.get_cached_audio_path(num_id).expect("demoted path");
        assert!(demoted_path.to_string_lossy().contains("/audio/cache/"));

        let _ = std::fs::remove_file(demoted_path);
        let Ok(conn) = db.conn.lock() else { return };
        let _ = conn.execute("DELETE FROM tracks WHERE num_id = ?1", params![num_id]);
    }

    #[test]
    fn test_saved_albums_persisted_and_listed() {
        let db = TempTestDb::new("saved_albums");
        let test_id = "ytm:MPREb_UNIT_TEST_GNX";
        let album_obj = json!({
            "id": test_id,
            "name": "GNX (Unit Test)",
            "picUrl": "/img/cover-blank.svg",
            "size": 12,
            "artist": { "id": "ytm:UC_KENDRICK", "name": "Kendrick Lamar" }
        });

        db.save_album(test_id, &album_obj, true);
        assert!(db.is_album_saved(test_id));
        let albums = db.list_library_albums();
        assert!(albums
            .iter()
            .any(|a| a.get("id").and_then(|v| v.as_str()) == Some(test_id)));

        db.save_album(test_id, &Value::Null, false);
        assert!(!db.is_album_saved(test_id));
    }

    #[test]
    fn test_family_playlist_and_web_play_isolation() {
        let db = TempTestDb::new("family_isolation");
        let fam_pid = db
            .create_playlist_with_owner("UnitTest Family Playlist", "Mom/Aunt", "", "family")
            .expect("create family playlist");

        let fam_track_id = db
            .upsert_track(&TrackInput {
                id: "yt:unit_test_family_only_track".into(),
                name: "Family Song Only".into(),
                dt: 200_000,
                artists: vec![],
                album: None,
                source_url: None,
                source_type: Some("yt".into()),
                track_no: None,
                disc_no: None,
                audio_path: None,
                storage_tier: None,
                file_size: None,
            })
            .expect("upsert family track");

        let _ = db.add_track_to_playlist(fam_pid, fam_track_id);
        db.record_web_play(fam_track_id);

        // Personal playlist list (`Some("me")`) must NOT contain the family playlist
        let my_lists = db.list_playlists_filtered(Some("me"));
        assert!(!my_lists
            .iter()
            .any(|p| p.get("id").and_then(|v| v.as_i64()) == Some(fam_pid)));

        // Family playlist list (`Some("family")`) MUST contain it
        let fam_lists = db.list_playlists_filtered(Some("family"));
        assert!(fam_lists
            .iter()
            .any(|p| p.get("id").and_then(|v| v.as_i64()) == Some(fam_pid)));

        // Personal play history must NOT include web-played or family-only track
        let history = db.get_play_history(50);
        assert!(!history.iter().any(|item| {
            item.pointer("/song/id").and_then(|v| v.as_i64()) == Some(fam_track_id)
        }));

        // Cleanup
        let _ = db.delete_playlist(fam_pid);
        if let Ok(conn) = db.conn.lock() {
            let _ = conn.execute("DELETE FROM tracks WHERE num_id = ?1", params![fam_track_id]);
        };
    }

    #[test]
    fn test_playlist_rename_and_play_history_ordering() {
        let db = TempTestDb::new("playlist_order");
        let pid_a = db
            .create_playlist("UnitTest Order A", "", "")
            .expect("create A");
        let pid_b = db
            .create_playlist("UnitTest Order B", "", "")
            .expect("create B");

        // Test rename_playlist
        db.rename_playlist(pid_a, "  UnitTest Order A Renamed  ")
            .expect("rename A");
        let detail_a = db.get_playlist_detail(pid_a).expect("detail A");
        assert_eq!(
            detail_a.pointer("/playlist/name").and_then(|v| v.as_str()),
            Some("UnitTest Order A Renamed")
        );

        // Record play on pid_a so its last_played_at is newer than pid_b
        db.record_playlist_play(pid_a);
        let lists = db.list_playlists();
        let pos_a = lists
            .iter()
            .position(|p| p.get("id").and_then(|v| v.as_i64()) == Some(pid_a))
            .expect("find A");
        let pos_b = lists
            .iter()
            .position(|p| p.get("id").and_then(|v| v.as_i64()) == Some(pid_b))
            .expect("find B");
        assert!(pos_a < pos_b, "Recently played playlist A should appear before B");

        // Cleanup
        let _ = db.delete_playlist(pid_a);
        let _ = db.delete_playlist(pid_b);
    }

    #[test]
    fn test_playlist_meta_tags_pinned_and_preview_summary() {
        let db = TempTestDb::new("playlist_meta");
        let pid = db
            .create_playlist(
                "UnitTest Deep Work · 专注心流纯器乐 Set",
                "Nujabes 与游戏原声陪伴深度专注",
                "",
            )
            .expect("create playlist");

        let t1 = db
            .upsert_track(&TrackInput {
                id: "unittest-rack-track-1".into(),
                name: "Feather".into(),
                dt: 175_000,
                artists: vec![ArtistItem {
                    id: json!("local:artist:Nujabes"),
                    name: "Nujabes".into(),
                }],
                album: Some(AlbumItem {
                    id: json!("local:album:ModalSoul"),
                    name: "Modal Soul".into(),
                    pic_url: "https://example.com/cover1.jpg".into(),
                }),
                source_url: None,
                source_type: Some("yt".into()),
                track_no: None,
                disc_no: None,
                audio_path: None,
                storage_tier: None,
                file_size: None,
            })
            .expect("upsert t1");
        let t2 = db
            .upsert_track(&TrackInput {
                id: "unittest-rack-track-2".into(),
                name: "Aruarian Dance".into(),
                dt: 250_000,
                artists: vec![
                    ArtistItem {
                        id: json!("local:artist:nujabes"),
                        name: "nujabes".into(),
                    },
                    ArtistItem {
                        id: json!("local:artist:Uyama"),
                        name: "Uyama Hiroto".into(),
                    },
                ],
                album: Some(AlbumItem {
                    id: json!("local:album:Samurai"),
                    name: "Departure".into(),
                    pic_url: "https://example.com/cover2.jpg".into(),
                }),
                source_url: None,
                source_type: Some("yt".into()),
                track_no: None,
                disc_no: None,
                audio_path: None,
                storage_tier: None,
                file_size: None,
            })
            .expect("upsert t2");

        let _ = db.add_tracks_to_playlist_ordered(pid, &[t1, t2]);

        // Verify inferred tags, deduplicated artists, non-blank cover, and search index
        let lists = db.list_playlists();
        let entry = lists
            .iter()
            .find(|p| p.get("id").and_then(|v| v.as_i64()) == Some(pid))
            .expect("playlist in list");
        assert_eq!(entry.get("pinned").and_then(|v| v.as_bool()), Some(false));
        assert_eq!(
            entry.get("coverImgUrl").and_then(|v| v.as_str()),
            Some("https://example.com/cover1.jpg")
        );
        let inferred: Vec<&str> = entry
            .get("inferredTags")
            .and_then(|v| v.as_array())
            .map(|arr| arr.iter().filter_map(|v| v.as_str()).collect())
            .unwrap_or_default();
        assert!(inferred.contains(&"FOCUS"));
        let artists: Vec<&str> = entry
            .get("previewArtists")
            .and_then(|v| v.as_array())
            .map(|arr| arr.iter().filter_map(|v| v.as_str()).collect())
            .unwrap_or_default();
        assert_eq!(artists, vec!["Nujabes", "Uyama Hiroto"]);
        assert_eq!(
            entry.get("totalDurationMs").and_then(|v| v.as_i64()),
            Some(425_000)
        );
        assert!(entry
            .get("searchIndex")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .contains("aruarian dance"));

        // Update pinned + custom tags + description
        db.update_playlist_meta(
            pid,
            None,
            Some("Updated liner notes"),
            Some(true),
            Some("coding, night"),
        )
        .expect("update meta");
        let detail = db.get_playlist_detail(pid).expect("detail");
        assert_eq!(
            detail.pointer("/playlist/pinned").and_then(|v| v.as_bool()),
            Some(true)
        );
        assert_eq!(
            detail.pointer("/playlist/description").and_then(|v| v.as_str()),
            Some("Updated liner notes")
        );
        let custom_tags: Vec<&str> = detail
            .pointer("/playlist/tags")
            .and_then(|v| v.as_array())
            .map(|arr| arr.iter().filter_map(|v| v.as_str()).collect())
            .unwrap_or_default();
        assert_eq!(custom_tags, vec!["CODING", "NIGHT"]);

        // Cleanup
        let _ = db.delete_playlist(pid);
        if let Ok(conn) = db.conn.lock() {
            let _ = conn.execute("DELETE FROM tracks WHERE num_id IN (?1, ?2)", params![t1, t2]);
        };
    }

    #[test]
    fn test_playlist_sort_order_pin_and_reorder() {
        let db = TempTestDb::new("playlist_reorder");
        let owner = "unittest_reorder_owner";
        let p1 = db
            .create_playlist_with_owner("UT Reorder 1", "", "", owner)
            .expect("create p1");
        let p2 = db
            .create_playlist_with_owner("UT Reorder 2", "", "", owner)
            .expect("create p2");
        let p3 = db
            .create_playlist_with_owner("UT Reorder 3", "", "", owner)
            .expect("create p3");

        let get_pair = |pid: i64| -> (bool, i64) {
            let list = db.list_playlists_filtered(Some(owner));
            let row = list
                .iter()
                .find(|v| v.get("id").and_then(|x| x.as_i64()) == Some(pid))
                .expect("playlist found");
            (
                row.get("pinned").and_then(|x| x.as_bool()).unwrap_or(false),
                row.get("sortOrder").and_then(|x| x.as_i64()).unwrap_or(0),
            )
        };

        // Newly created playlists get strictly increasing sort_order
        let (_, s1) = get_pair(p1);
        let (_, s2) = get_pair(p2);
        let (_, s3) = get_pair(p3);
        assert!(s1 < s2 && s2 < s3, "expected s1 < s2 < s3, got {s1}, {s2}, {s3}");

        // Pinning p3 places it ahead of other pinned items; pinning p2 places p2 ahead of p3
        db.update_playlist_meta(p3, None, None, Some(true), None)
            .expect("pin p3");
        db.update_playlist_meta(p2, None, None, Some(true), None)
            .expect("pin p2");
        let (pin2, s2_pinned) = get_pair(p2);
        let (pin3, s3_pinned) = get_pair(p3);
        assert!(pin2 && pin3);
        assert!(
            s2_pinned < s3_pinned,
            "newly pinned p2 ({s2_pinned}) should slot before p3 ({s3_pinned})"
        );

        // Cross-section drag reorder: move p1 into pinned slot 1, demote p2 to unpinned slot 3
        db.reorder_playlists(&[(p1, Some(true)), (p3, Some(true)), (p2, Some(false))])
            .expect("reorder");
        assert_eq!(get_pair(p1), (true, 1));
        assert_eq!(get_pair(p3), (true, 2));
        assert_eq!(get_pair(p2), (false, 3));

        // Unpinning p3 slots it before existing unpinned p2
        db.update_playlist_meta(p3, None, None, Some(false), None)
            .expect("unpin p3");
        let (pin3_after, s3_after) = get_pair(p3);
        let (pin2_after, s2_after) = get_pair(p2);
        assert!(!pin3_after && !pin2_after);
        assert!(
            s3_after < s2_after,
            "unpinned p3 ({s3_after}) should slot before p2 ({s2_after})"
        );

        // Cleanup
        let _ = db.delete_playlist(p1);
        let _ = db.delete_playlist(p2);
        let _ = db.delete_playlist(p3);
    }

    fn make_remote_track(raw_id: &str, name: &str) -> TrackInput {
        TrackInput {
            id: raw_id.to_string(),
            name: name.to_string(),
            dt: 210_000,
            artists: vec![ArtistItem {
                id: json!(format!("ytm:artist_{}", raw_id)),
                name: format!("Artist {}", raw_id),
            }],
            album: Some(AlbumItem {
                id: json!(format!("ytm:album_{}", raw_id)),
                name: format!("Album {}", raw_id),
                pic_url: format!("https://example.com/{}.jpg", raw_id),
            }),
            source_url: Some(format!("https://music.youtube.com/watch?v={}", raw_id)),
            source_type: Some("yt".to_string()),
            track_no: Some(1),
            disc_no: Some("1".to_string()),
            audio_path: None,
            storage_tier: None,
            file_size: None,
        }
    }

    #[test]
    fn test_vault_v2_bidirectional_sync_no_id_collision_and_tombstones() {
        let linux_db = TempTestDb::new("vault_linux");
        let win_db = TempTestDb::new("vault_win");
        let vault_dir = std::env::temp_dir().join(format!(
            "oto-vault-ut-shared-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let _ = fs::remove_dir_all(&vault_dir);

        // 1. Linux creates playlists, tracks (including one cached on Linux), likes, albums, lyrics
        let t1 = linux_db.upsert_track(&make_remote_track("yt:song_1", "Song One")).unwrap();
        let t2 = linux_db.upsert_track(&make_remote_track("yt:song_2", "Song Two")).unwrap();
        let t3 = linux_db.upsert_track(&make_remote_track("yt:song_3", "Song Three")).unwrap();
        // Simulate local cached audio file on Linux only
        let linux_audio_tmp = linux_db.dir.join(format!("{}.m4a", t1));
        fs::write(&linux_audio_tmp, vec![7u8; 4096]).unwrap();
        linux_db
            .attach_audio_file(t1, &linux_audio_tmp, Some(210_000), true)
            .unwrap();

        let l_pl_a = linux_db.create_playlist("Linux Night Drive", "Late night", "").unwrap();
        linux_db
            .update_playlist_meta(l_pl_a, None, None, Some(true), Some("NIGHT,GROOVE"))
            .unwrap();
        linux_db.add_tracks_to_playlist_ordered(l_pl_a, &[t1, t2]).unwrap();
        linux_db.like_track(t1, true).unwrap();
        linux_db.like_track(t3, true).unwrap();
        linux_db.save_album("ytm:album_keep", &json!({"id": "ytm:album_keep", "name": "Keep"}), true);
        linux_db.save_lyrics(t1, "[00:01.00]Hello Linux", "[00:01.00]你好 Linux");

        // 2. Simultaneously, Windows creates its own playlist (which also gets local SQLite id = 2!)
        let t4 = win_db.upsert_track(&make_remote_track("yt:song_4", "Windows Song")).unwrap();
        let w_pl_b = win_db.create_playlist("Windows Chill", "Gaming bgm", "").unwrap();
        assert_eq!(l_pl_a, w_pl_b, "both fresh DBs assign local id=2; sync_uid must prevent collision");
        win_db.add_track_to_playlist(w_pl_b, t4).unwrap();

        // 3. Linux syncs metadata-only to shared vault, then Windows syncs, then Linux syncs back
        let res_l1 = linux_db.sync_with_vault_dir(&vault_dir).expect("linux sync 1");
        assert_eq!(res_l1["syncAudio"], json!(false));
        assert!(vault_dir.join(VAULT_SYNC_MANIFEST_FILE).is_file());
        assert!(!vault_dir.join("audio").exists(), "metadata-only sync must not create audio dir");

        let res_w1 = win_db.sync_with_vault_dir(&vault_dir).expect("win sync 1");
        assert_eq!(res_w1["mergedFromSnapshot"], json!(true));

        let _res_l2 = linux_db.sync_with_vault_dir(&vault_dir).expect("linux sync 2");

        // Both sides must now have BOTH playlists intact (plus Liked Songs = 3 total)
        let l_pls = linux_db.list_playlists();
        let w_pls = win_db.list_playlists();
        assert_eq!(l_pls.len(), 3);
        assert_eq!(w_pls.len(), 3);

        // Verify Windows received Linux playlist metadata, tags, pin, tracks, likes, album, lyrics
        let w_night = w_pls
            .iter()
            .find(|p| p["name"].as_str() == Some("Linux Night Drive"))
            .expect("Windows should have Linux Night Drive");
        assert_eq!(w_night["pinned"].as_bool(), Some(true));
        let w_night_id = w_night["id"].as_i64().unwrap();
        let w_night_detail = win_db.get_playlist_detail(w_night_id).unwrap();
        let w_night_tids: Vec<i64> = w_night_detail["playlist"]["tracks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["id"].as_i64().unwrap())
            .collect();
        assert_eq!(w_night_tids, vec![t1, t2]);
        assert!(win_db.get_liked_song_ids().contains(&t1));
        assert!(win_db.get_liked_song_ids().contains(&t3));
        assert!(win_db.is_album_saved("ytm:album_keep"));
        assert!(win_db.get_cached_lyrics(t1).is_some());

        // Verify OS audio_path isolation: Windows must NOT inherit Linux's /tmp/... path
        let w_t1 = win_db.get_track_json(t1).unwrap();
        assert_eq!(w_t1["storageTier"].as_str(), Some("none"));
        assert!(w_t1["audioPath"].is_null());
        // And Linux must STILL keep its own local library file intact
        assert!(linux_db.get_cached_audio_path(t1).is_some());

        // 4. Windows removes t2 from Linux Night Drive, renames it, unlikes t3, and deletes Windows Chill
        win_db.remove_track_from_playlist(w_night_id, t2).unwrap();
        win_db
            .update_playlist_meta(w_night_id, Some("Night Drive (Edited on Win)"), None, None, None)
            .unwrap();
        win_db.like_track(t3, false).unwrap();
        win_db.delete_playlist(w_pl_b).unwrap();

        win_db.sync_with_vault_dir(&vault_dir).expect("win sync 2");
        linux_db.sync_with_vault_dir(&vault_dir).expect("linux sync 3");

        // Linux must reflect Windows' deletion, rename, unlike, and playlist deletion without resurrection
        let l_pls_after = linux_db.list_playlists();
        assert_eq!(l_pls_after.len(), 2, "Windows Chill should be deleted on Linux too");
        let l_night_after = l_pls_after
            .iter()
            .find(|p| p["id"].as_i64() == Some(l_pl_a))
            .unwrap();
        assert_eq!(l_night_after["name"].as_str(), Some("Night Drive (Edited on Win)"));
        let l_night_detail = linux_db.get_playlist_detail(l_pl_a).unwrap();
        let l_night_tids: Vec<i64> = l_night_detail["playlist"]["tracks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["id"].as_i64().unwrap())
            .collect();
        assert_eq!(l_night_tids, vec![t1], "t2 must stay removed on Linux");
        assert!(!linux_db.get_liked_song_ids().contains(&t3), "t3 unlike must propagate");

        // 5. Linux re-adds t2 later; Windows must receive t2 back cleanly (tombstone cleared by newer add)
        linux_db.add_track_to_playlist(l_pl_a, t2).unwrap();
        linux_db.sync_with_vault_dir(&vault_dir).expect("linux sync 4");
        win_db.sync_with_vault_dir(&vault_dir).expect("win sync 3");

        let w_night_readded = win_db.get_playlist_detail(w_night_id).unwrap();
        let w_tids_readded: Vec<i64> = w_night_readded["playlist"]["tracks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["id"].as_i64().unwrap())
            .collect();
        assert!(w_tids_readded.contains(&t1) && w_tids_readded.contains(&t2));

        let _ = fs::remove_dir_all(&vault_dir);
    }

    #[test]
    fn test_vault_legacy_snapshot_fallback_merges_playlists_and_lyrics() {
        let src_db = TempTestDb::new("vault_legacy_src");
        let dst_db = TempTestDb::new("vault_legacy_dst");
        let vault_dir = std::env::temp_dir().join(format!(
            "oto-vault-ut-legacy-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let _ = fs::remove_dir_all(&vault_dir);
        fs::create_dir_all(&vault_dir).unwrap();

        let t1 = src_db.upsert_track(&make_remote_track("yt:legacy_1", "Legacy Track")).unwrap();
        let pid = src_db.create_playlist("Legacy Mix", "From old snapshot", "").unwrap();
        src_db.add_track_to_playlist(pid, t1).unwrap();
        src_db.save_lyrics(t1, "[00:00.00]Legacy lyrics", "");

        // Export an old-style library.snapshot.db (without vault_sync_v2.json)
        let snap_path = vault_dir.join("library.snapshot.db");
        {
            let conn = src_db.conn.lock().unwrap();
            let snap_str = snap_path.to_string_lossy().to_string();
            conn.execute("VACUUM INTO ?1", params![snap_str]).unwrap();
        }
        assert!(!vault_dir.join(VAULT_SYNC_MANIFEST_FILE).exists());

        // Destination DB syncs and must import BOTH lyrics and playlists (fixing the old `plain` bug!)
        let res = dst_db.sync_with_vault_dir(&vault_dir).expect("legacy fallback sync");
        assert_eq!(res["mergedFromSnapshot"], json!(true));
        assert!(vault_dir.join(VAULT_SYNC_MANIFEST_FILE).is_file());

        let dst_pls = dst_db.list_playlists();
        let imported = dst_pls
            .iter()
            .find(|p| p["name"].as_str() == Some("Legacy Mix"))
            .expect("Legacy Mix playlist must be merged from legacy snapshot");
        let detail = dst_db.get_playlist_detail(imported["id"].as_i64().unwrap()).unwrap();
        assert_eq!(detail["playlist"]["tracks"].as_array().unwrap().len(), 1);
        assert!(dst_db.get_cached_lyrics(t1).is_some());

        let _ = fs::remove_dir_all(&vault_dir);
    }
}
