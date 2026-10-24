use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

pub const LIKED_PLAYLIST_ID: i64 = 1;
pub const DEFAULT_CACHE_LIMIT_MB: u64 = 2048;
pub const BLANK_COVER_URL: &str = "/img/cover-blank.svg";

pub struct Database {
    pub conn: Mutex<Connection>,
    pub base_dir: PathBuf,
    pub library_audio_dir: PathBuf,
    pub cache_audio_dir: PathBuf,
    pub covers_dir: PathBuf,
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

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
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
        let base_dir = Self::resolve_base_dir();
        let library_audio_dir = base_dir.join("audio").join("library");
        let cache_audio_dir = base_dir.join("audio").join("cache");
        let covers_dir = base_dir.join("covers");

        fs::create_dir_all(&library_audio_dir).map_err(|e| e.to_string())?;
        fs::create_dir_all(&cache_audio_dir).map_err(|e| e.to_string())?;
        fs::create_dir_all(&covers_dir).map_err(|e| e.to_string())?;

        let db_path = base_dir.join("library.db");
        let conn = Connection::open(&db_path).map_err(|e| e.to_string())?;

        conn.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = NORMAL;

             CREATE TABLE IF NOT EXISTS tracks (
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
                 created_at INTEGER NOT NULL DEFAULT 0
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

             CREATE TABLE IF NOT EXISTS lyrics_cache (
                 num_id INTEGER PRIMARY KEY,
                 lrc TEXT NOT NULL DEFAULT '',
                 tlyric TEXT NOT NULL DEFAULT '',
                 updated_at INTEGER NOT NULL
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
            "ALTER TABLE playlists ADD COLUMN owner TEXT NOT NULL DEFAULT 'me'",
            [],
        );
        let _ = conn.execute(
            "ALTER TABLE playlists ADD COLUMN last_played_at INTEGER NOT NULL DEFAULT 0",
            [],
        );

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
            "INSERT OR IGNORE INTO playlists (id, name, description, cover_url, created_at, updated_at)
             VALUES (?1, '我喜欢的音乐', 'Liked Songs', '/img/cover-blank.svg', ?2, ?2)",
            params![LIKED_PLAYLIST_ID, now],
        )
        .map_err(|e| e.to_string())?;

        // Clean any legacy 126.net covers in existing database rows
        let _ = conn.execute(
            "UPDATE playlists SET cover_url = '/img/cover-blank.svg' WHERE cover_url LIKE '%126.net%'",
            [],
        );
        let _ = conn.execute(
            "UPDATE tracks SET album_json = REPLACE(album_json, 'https://p2.music.126.net/UeTuwE7pvjBpypWLudqukA==/3132508627578625.jpg', '/img/cover-blank.svg') WHERE album_json LIKE '%126.net%'",
            [],
        );

        // Migrate any legacy `/cassette/audio/` paths to `/oto/audio/` (never touch 'local' tier)
        let _ = conn.execute(
            "UPDATE tracks
             SET audio_path = REPLACE(audio_path, '/cassette/audio/', '/oto/audio/')
             WHERE audio_path LIKE '%/cassette/audio/%' AND storage_tier != 'local'",
            [],
        );

        Ok(Self {
            conn: Mutex::new(conn),
            base_dir,
            library_audio_dir,
            cache_audio_dir,
            covers_dir,
        })
    }

    pub fn get_kv(&self, key: &str) -> Option<String> {
        let conn = self.conn.lock().ok()?;
        conn.query_row(
            "SELECT value FROM kv_store WHERE key = ?1",
            params![key],
            |row| row.get(0),
        )
        .optional()
        .ok()
        .flatten()
    }

    pub fn set_kv(&self, key: &str, value: &str) {
        if let Ok(conn) = self.conn.lock() {
            let _ = conn.execute(
                "INSERT INTO kv_store (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![key, value],
            );
        }
    }

    pub fn get_catalog_cache(&self, key: &str, max_age_ms: i64) -> Option<Value> {
        let conn = self.conn.lock().ok()?;
        let now = now_ms();
        let (json_str, updated_at): (String, i64) = conn
            .query_row(
                "SELECT payload_json, updated_at FROM catalog_cache WHERE cache_key = ?1",
                params![key],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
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
            let _ = conn.execute(
                "INSERT OR REPLACE INTO catalog_cache (cache_key, payload_json, updated_at) VALUES (?1, ?2, ?3)",
                params![key, json_str, now],
            );
        }
    }

    /// Upsert a track metadata record preserving string artist/album IDs and local storage tier.
    pub fn upsert_track(&self, input: &TrackInput) -> Result<i64, String> {
        let num_id = to_num_id(&input.id);

        let primary_artist = input
            .artists
            .first()
            .map(|a| a.name.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Unknown Artist".to_string());

        let artists_val: Vec<Value> = if input.artists.is_empty() {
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

        let album_val = match &input.album {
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
                json!({ "id": id_val, "name": name, "picUrl": pic })
            }
            None => json!({
                "id": format!("local:album:Single::{}", primary_artist),
                "name": "Single",
                "picUrl": BLANK_COVER_URL
            }),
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
        let now = now_ms();

        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        conn.execute(
            "INSERT INTO tracks (
                num_id, raw_id, name, artists_json, album_json, duration_ms,
                source_type, source_url, audio_path, storage_tier, file_size,
                track_no, disc_no, created_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14)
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
                disc_no = CASE WHEN excluded.disc_no != '' THEN excluded.disc_no ELSE tracks.disc_no END",
            params![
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
                now
            ],
        )
        .map_err(|e| e.to_string())?;

        Ok(num_id)
    }

    /// Returns whether a track belongs in the permanent `library` tier (liked OR in any playlist).
    pub fn should_be_in_library_tier(&self, num_id: i64) -> bool {
        let Ok(conn) = self.conn.lock() else {
            return false;
        };
        let in_liked: bool = conn
            .query_row(
                "SELECT 1 FROM liked_songs WHERE num_id = ?1 LIMIT 1",
                params![num_id],
                |_| Ok(true),
            )
            .optional()
            .unwrap_or(None)
            .unwrap_or(false);
        if in_liked {
            return true;
        }
        let in_playlist: bool = conn
            .query_row(
                "SELECT 1 FROM playlist_tracks WHERE num_id = ?1 LIMIT 1",
                params![num_id],
                |_| Ok(true),
            )
            .optional()
            .unwrap_or(None)
            .unwrap_or(false);
        in_playlist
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

    pub fn get_track_storage_tier(&self, num_id: i64) -> Option<String> {
        let conn = self.conn.lock().ok()?;
        conn.query_row(
            "SELECT storage_tier FROM tracks WHERE num_id = ?1",
            params![num_id],
            |r| r.get(0),
        )
        .optional()
        .ok()
        .flatten()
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
            if !t.is_empty() {
                return Some(PathBuf::from(t));
            }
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
            let conn = self.conn.lock().ok()?;
            conn.query_row(
                "SELECT audio_path, duration_ms, storage_tier FROM tracks WHERE num_id = ?1",
                params![num_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .ok()??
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
        for (num_id, path_str, size) in candidates {
            if current <= max_bytes {
                break;
            }
            let _ = fs::remove_file(&path_str);
            let _ = conn.execute(
                "UPDATE tracks SET audio_path = NULL, storage_tier = 'none', file_size = 0 WHERE num_id = ?1",
                params![num_id],
            );
            current = current.saturating_sub(size.max(0) as u64);
        }
    }

    pub fn clear_lru_cache(&self) -> Result<(), String> {
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let mut stmt = conn
            .prepare("SELECT num_id, audio_path FROM tracks WHERE storage_tier = 'cache'")
            .map_err(|e| e.to_string())?;
        let rows: Vec<(i64, Option<String>)> = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .map_err(|e| e.to_string())?
            .filter_map(Result::ok)
            .collect();

        for (num_id, path_opt) in rows {
            if let Some(p) = path_opt {
                let _ = fs::remove_file(p);
            }
            let _ = conn.execute(
                "UPDATE tracks SET audio_path = NULL, storage_tier = 'none', file_size = 0 WHERE num_id = ?1",
                params![num_id],
            );
        }
        Ok(())
    }

    pub fn get_cache_stats(&self) -> Value {
        let Ok(conn) = self.conn.lock() else {
            return json!({
                "cacheBytes": 0, "cacheCount": 0,
                "libraryBytes": 0, "libraryCount": 0,
                "localBytes": 0, "localCount": 0
            });
        };
        let (cache_bytes, cache_count): (i64, i64) = conn
            .query_row(
                "SELECT COALESCE(SUM(file_size), 0), COUNT(*) FROM tracks WHERE storage_tier = 'cache'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap_or((0, 0));
        let (lib_bytes, lib_count): (i64, i64) = conn
            .query_row(
                "SELECT COALESCE(SUM(file_size), 0), COUNT(*) FROM tracks WHERE storage_tier = 'library'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap_or((0, 0));
        let (local_bytes, local_count): (i64, i64) = conn
            .query_row(
                "SELECT COALESCE(SUM(file_size), 0), COUNT(*) FROM tracks WHERE storage_tier = 'local'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap_or((0, 0));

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
        let conn = self.conn.lock().ok()?;
        conn.query_row(
            "SELECT num_id, raw_id, name, artists_json, album_json, duration_ms,
                    source_type, source_url, storage_tier, audio_path, track_no, disc_no, play_count
             FROM tracks WHERE num_id = ?1",
            params![num_id],
            |r| {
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

                let mut ar: Value = serde_json::from_str(&artists_str)
                    .unwrap_or_else(|_| json!([{ "id": format!("local:artist:Unknown"), "name": "Unknown" }]));

                // Ensure artist IDs are preserved strings or valid numbers
                if let Some(arr) = ar.as_array_mut() {
                    for item in arr.iter_mut() {
                        let a_name = item.get("name").and_then(|v| v.as_str()).unwrap_or("Unknown").to_string();
                        let needs_synthesize = match item.get("id") {
                            None => true,
                            Some(Value::Null) => true,
                            Some(Value::Number(n)) => n.as_i64().unwrap_or(0) == 0,
                            Some(Value::String(s)) => s.is_empty() || s == "0",
                            _ => false,
                        };
                        if needs_synthesize {
                            if let Some(obj) = item.as_object_mut() {
                                obj.insert("id".into(), json!(format!("local:artist:{}", a_name)));
                            }
                        }
                    }
                }

                let first_artist = ar.as_array()
                    .and_then(|arr| arr.first())
                    .and_then(|a| a.get("name"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("Unknown");

                let mut al: Value = serde_json::from_str(&album_str).unwrap_or_else(|_| {
                    json!({
                        "id": format!("local:album:Single::{}", first_artist),
                        "name": "Single",
                        "picUrl": BLANK_COVER_URL
                    })
                });

                if let Some(obj) = al.as_object_mut() {
                    let al_name = obj.get("name").and_then(|v| v.as_str()).unwrap_or("Single").to_string();
                    let needs_album_id = match obj.get("id") {
                        None => true,
                        Some(Value::Null) => true,
                        Some(Value::Number(n)) => n.as_i64().unwrap_or(0) == 0,
                        Some(Value::String(s)) => s.is_empty() || s == "0",
                        _ => false,
                    };
                    if needs_album_id {
                        obj.insert("id".into(), json!(format!("local:album:{}::{}", al_name, first_artist)));
                    }
                    let pic = obj.get("picUrl").and_then(|v| v.as_str()).unwrap_or("");
                    if pic.is_empty() || pic.contains("126.net") {
                        obj.insert("picUrl".into(), json!(BLANK_COVER_URL));
                    }
                }

                Ok(json!({
                    "id": id,
                    "rawId": raw_id,
                    "name": name,
                    "dt": if dt > 0 { dt } else { 210_000 },
                    "ar": ar,
                    "artists": ar,
                    "al": al,
                    "album": al,
                    "playable": true,
                    "reason": "",
                    "no": track_no,
                    "cd": disc_no,
                    "trackNo": track_no,
                    "discNo": disc_no,
                    "sourceType": source_type,
                    "sourceUrl": source_url,
                    "storageTier": storage_tier,
                    "audioPath": audio_path,
                    "playCount": play_count,
                    "privilege": {
                        "id": id,
                        "pl": 320000,
                        "maxbr": 320000,
                        "fee": 0,
                        "st": 0,
                        "cs": true
                    }
                }))
            },
        )
        .optional()
        .ok()
        .flatten()
    }

    pub fn like_track(&self, num_id: i64, like: bool) -> Result<(), String> {
        let now = now_ms();
        {
            let conn = self.conn.lock().map_err(|e| e.to_string())?;
            if like {
                conn.execute(
                    "INSERT OR REPLACE INTO liked_songs (num_id, added_at) VALUES (?1, ?2)",
                    params![num_id, now],
                )
                .map_err(|e| e.to_string())?;
                conn.execute(
                    "INSERT OR REPLACE INTO playlist_tracks (playlist_id, num_id, position, added_at)
                     VALUES (?1, ?2, 0, ?3)",
                    params![LIKED_PLAYLIST_ID, num_id, now],
                )
                .map_err(|e| e.to_string())?;
            } else {
                conn.execute("DELETE FROM liked_songs WHERE num_id = ?1", params![num_id])
                    .map_err(|e| e.to_string())?;
                conn.execute(
                    "DELETE FROM playlist_tracks WHERE playlist_id = ?1 AND num_id = ?2",
                    params![LIKED_PLAYLIST_ID, num_id],
                )
                .map_err(|e| e.to_string())?;
            }
            let _ = conn.execute(
                "UPDATE playlists SET updated_at = ?1 WHERE id = ?2",
                params![now, LIKED_PLAYLIST_ID],
            );
        }
        self.sync_track_tier(num_id);
        Ok(())
    }

    pub fn get_liked_song_ids(&self) -> Vec<i64> {
        let Ok(conn) = self.conn.lock() else {
            return vec![];
        };
        let mut stmt = match conn.prepare("SELECT num_id FROM liked_songs ORDER BY added_at DESC") {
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
        let Ok(conn) = self.conn.lock() else {
            return vec![];
        };
        let mut stmt = match conn.prepare("SELECT num_id FROM web_liked_songs ORDER BY added_at DESC") {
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
            let _ = conn.execute(
                "UPDATE tracks
                 SET play_count = play_count + 1, last_played_at = ?1
                 WHERE num_id = ?2",
                params![now_ms(), num_id],
            );
        }
    }

    pub fn record_web_play(&self, num_id: i64) {
        if let Ok(conn) = self.conn.lock() {
            let _ = conn.execute(
                "UPDATE tracks
                 SET web_play_count = web_play_count + 1, web_last_played_at = ?1
                 WHERE num_id = ?2",
                params![now_ms(), num_id],
            );
        }
    }

    pub fn get_play_history(&self, limit: usize) -> Vec<Value> {
        let ids: Vec<i64> = {
            let Ok(conn) = self.conn.lock() else {
                return vec![];
            };
            let mut stmt = match conn.prepare(
                "SELECT num_id FROM tracks
                 WHERE play_count > 0
                   AND NOT (
                       num_id IN (
                           SELECT pt.num_id FROM playlist_tracks pt
                           JOIN playlists p ON p.id = pt.playlist_id
                           WHERE p.owner != 'me'
                       )
                       AND num_id NOT IN (
                           SELECT pt.num_id FROM playlist_tracks pt
                           JOIN playlists p ON p.id = pt.playlist_id
                           WHERE p.owner = 'me'
                       )
                       AND num_id NOT IN (SELECT num_id FROM liked_songs)
                   )
                 ORDER BY last_played_at DESC LIMIT ?1",
            ) {
                Ok(s) => s,
                Err(_) => return vec![],
            };
            stmt.query_map(params![limit as i64], |r| r.get(0))
                .ok()
                .map(|rows| rows.filter_map(Result::ok).collect())
                .unwrap_or_default()
        };

        ids.into_iter()
            .filter_map(|id| {
                let song = self.get_track_json(id)?;
                let play_count = song.get("playCount").and_then(|v| v.as_i64()).unwrap_or(1);
                Some(json!({
                    "playCount": play_count,
                    "score": (play_count * 10).min(100),
                    "song": song
                }))
            })
            .collect()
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
        conn.execute(
            "INSERT INTO playlists (name, description, cover_url, owner, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
            params![name, description, final_cover, clean_owner, now],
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
                "UPDATE playlists SET owner = ?1, updated_at = ?2 WHERE id = ?3",
                params![clean_owner, now_ms(), pid],
            )
            .map_err(|e| e.to_string())?;
        if updated == 0 {
            return Err(format!("Playlist {} not found", pid));
        }
        Ok(())
    }

    pub fn rename_playlist(&self, pid: i64, name: &str) -> Result<(), String> {
        if pid == LIKED_PLAYLIST_ID {
            return Err("Cannot rename Liked Songs playlist".into());
        }
        let clean_name = name.trim();
        if clean_name.is_empty() {
            return Err("Playlist name cannot be empty".into());
        }
        let conn = self.conn.lock().map_err(|e| e.to_string())?;
        let updated = conn
            .execute(
                "UPDATE playlists SET name = ?1, updated_at = ?2 WHERE id = ?3",
                params![clean_name, now_ms(), pid],
            )
            .map_err(|e| e.to_string())?;
        if updated == 0 {
            return Err(format!("Playlist {} not found", pid));
        }
        Ok(())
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
        let affected_tracks: Vec<i64> = {
            let conn = self.conn.lock().map_err(|e| e.to_string())?;
            let mut stmt = conn
                .prepare("SELECT num_id FROM playlist_tracks WHERE playlist_id = ?1")
                .map_err(|e| e.to_string())?;
            let ids: Vec<i64> = stmt
                .query_map(params![pid], |r| r.get(0))
                .map_err(|e| e.to_string())?
                .filter_map(Result::ok)
                .collect();
            conn.execute("DELETE FROM playlist_tracks WHERE playlist_id = ?1", params![pid])
                .map_err(|e| e.to_string())?;
            conn.execute("DELETE FROM playlists WHERE id = ?1", params![pid])
                .map_err(|e| e.to_string())?;
            ids
        };
        for tid in affected_tracks {
            self.sync_track_tier(tid);
        }
        Ok(())
    }

    pub fn add_track_to_playlist(&self, pid: i64, num_id: i64) -> Result<bool, String> {
        let now = now_ms();
        let inserted = {
            let conn = self.conn.lock().map_err(|e| e.to_string())?;
            let exists: bool = conn
                .query_row(
                    "SELECT 1 FROM playlist_tracks WHERE playlist_id = ?1 AND num_id = ?2",
                    params![pid, num_id],
                    |_| Ok(true),
                )
                .optional()
                .map_err(|e| e.to_string())?
                .unwrap_or(false);
            if exists {
                return Ok(false);
            }
            conn.execute(
                "INSERT INTO playlist_tracks (playlist_id, num_id, position, added_at)
                 VALUES (?1, ?2, 0, ?3)",
                params![pid, num_id, now],
            )
            .map_err(|e| e.to_string())?;
            if pid == LIKED_PLAYLIST_ID {
                let _ = conn.execute(
                    "INSERT OR REPLACE INTO liked_songs (num_id, added_at) VALUES (?1, ?2)",
                    params![num_id, now],
                );
            }
            let _ = conn.execute(
                "UPDATE playlists SET updated_at = ?1 WHERE id = ?2",
                params![now, pid],
            );
            true
        };
        self.sync_track_tier(num_id);
        Ok(inserted)
    }

    pub fn add_tracks_to_playlist_ordered(&self, pid: i64, num_ids: &[i64]) -> Result<usize, String> {
        let now = now_ms();
        let mut inserted_ids = Vec::new();
        {
            let conn = self.conn.lock().map_err(|e| e.to_string())?;
            let max_pos: i64 = conn
                .query_row(
                    "SELECT COALESCE(MAX(position), -1) FROM playlist_tracks WHERE playlist_id = ?1",
                    params![pid],
                    |r| r.get(0),
                )
                .unwrap_or(-1);

            for (idx, &num_id) in num_ids.iter().enumerate() {
                let exists: bool = conn
                    .query_row(
                        "SELECT 1 FROM playlist_tracks WHERE playlist_id = ?1 AND num_id = ?2",
                        params![pid, num_id],
                        |_| Ok(true),
                    )
                    .optional()
                    .map_err(|e| e.to_string())?
                    .unwrap_or(false);
                if exists {
                    continue;
                }
                let pos = (max_pos + 1) + (idx as i64);
                conn.execute(
                    "INSERT INTO playlist_tracks (playlist_id, num_id, position, added_at)
                     VALUES (?1, ?2, ?3, ?4)",
                    params![pid, num_id, pos, now],
                )
                .map_err(|e| e.to_string())?;
                if pid == LIKED_PLAYLIST_ID {
                    let _ = conn.execute(
                        "INSERT OR REPLACE INTO liked_songs (num_id, added_at) VALUES (?1, ?2)",
                        params![num_id, now],
                    );
                }
                inserted_ids.push(num_id);
            }
            if !inserted_ids.is_empty() {
                let _ = conn.execute(
                    "UPDATE playlists SET updated_at = ?1 WHERE id = ?2",
                    params![now, pid],
                );
            }
        }
        for &tid in &inserted_ids {
            self.sync_track_tier(tid);
        }
        Ok(inserted_ids.len())
    }

    pub fn get_latest_played_track(&self) -> Option<Value> {
        let num_id: i64 = {
            let conn = self.conn.lock().ok()?;
            conn.query_row(
                "SELECT num_id FROM tracks
                 WHERE NOT (
                     num_id IN (
                         SELECT pt.num_id FROM playlist_tracks pt
                         JOIN playlists p ON p.id = pt.playlist_id
                         WHERE p.owner != 'me'
                     )
                     AND num_id NOT IN (
                         SELECT pt.num_id FROM playlist_tracks pt
                         JOIN playlists p ON p.id = pt.playlist_id
                         WHERE p.owner = 'me'
                     )
                     AND num_id NOT IN (SELECT num_id FROM liked_songs)
                 )
                 ORDER BY CASE WHEN last_played_at > 0 THEN last_played_at ELSE created_at END DESC
                 LIMIT 1",
                [],
                |r| r.get(0),
            )
            .optional()
            .ok()??
        };
        self.get_track_json(num_id)
    }

    pub fn remove_track_from_playlist(&self, pid: i64, num_id: i64) -> Result<(), String> {
        let now = now_ms();
        {
            let conn = self.conn.lock().map_err(|e| e.to_string())?;
            conn.execute(
                "DELETE FROM playlist_tracks WHERE playlist_id = ?1 AND num_id = ?2",
                params![pid, num_id],
            )
            .map_err(|e| e.to_string())?;
            if pid == LIKED_PLAYLIST_ID {
                let _ = conn.execute("DELETE FROM liked_songs WHERE num_id = ?1", params![num_id]);
            }
            let _ = conn.execute(
                "UPDATE playlists SET updated_at = ?1 WHERE id = ?2",
                params![now, pid],
            );
        }
        self.sync_track_tier(num_id);
        Ok(())
    }

    pub fn list_playlists(&self) -> Vec<Value> {
        self.list_playlists_filtered(None)
    }

    pub fn list_playlists_filtered(&self, owner_filter: Option<&str>) -> Vec<Value> {
        let rows: Vec<(i64, String, String, String, String, i64, i64, i64)> = {
            let Ok(conn) = self.conn.lock() else {
                return vec![];
            };
            let mut stmt = match conn.prepare(
                "SELECT id, name, description, cover_url, owner, created_at, updated_at, last_played_at
                 FROM playlists
                 ORDER BY CASE WHEN id = 1 THEN 0 ELSE 1 END, last_played_at DESC, updated_at DESC, id DESC",
            ) {
                Ok(s) => s,
                Err(_) => return vec![],
            };
            stmt.query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get::<_, Option<String>>(4)?.unwrap_or_else(|| "me".to_string()),
                    r.get(5)?,
                    r.get(6)?,
                    r.get::<_, Option<i64>>(7)?.unwrap_or(0),
                ))
            })
            .ok()
            .map(|iter| iter.filter_map(Result::ok).collect())
            .unwrap_or_default()
        };

        rows.into_iter()
            .filter(|(_, _, _, _, owner, _, _, _)| match owner_filter {
                Some("me") => owner == "me",
                Some("family") => owner != "me",
                Some(other) => owner == other,
                None => true,
            })
            .map(|(id, name, desc, cover, owner, created_at, updated_at, last_played_at)| {
                let (track_count, first_cover) = self.playlist_stats_and_cover(id);
                let final_cover = if !cover.is_empty() && !cover.contains("126.net") {
                    cover
                } else if !first_cover.is_empty() {
                    first_cover
                } else {
                    BLANK_COVER_URL.to_string()
                };
                json!({
                    "id": id,
                    "name": name,
                    "description": desc,
                    "owner": owner,
                    "coverImgUrl": final_cover,
                    "picUrl": final_cover,
                    "trackCount": track_count,
                    "playCount": 0,
                    "createTime": created_at,
                    "updateTime": updated_at,
                    "lastPlayedAt": last_played_at,
                    "Subscribed": true,
                    "subscribed": false,
                    "privacy": 0,
                    "specialType": if id == LIKED_PLAYLIST_ID { 5 } else { 0 },
                    "creator": {
                        "userId": 1,
                        "nickname": if owner == "me" { "Oto" } else { &owner },
                        "avatarUrl": BLANK_COVER_URL
                    }
                })
            })
            .collect()
    }

    fn playlist_stats_and_cover(&self, pid: i64) -> (i64, String) {
        let Ok(conn) = self.conn.lock() else {
            return (0, String::new());
        };
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM playlist_tracks WHERE playlist_id = ?1",
                params![pid],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let album_str: Option<String> = conn
            .query_row(
                if pid == LIKED_PLAYLIST_ID {
                    "SELECT t.album_json
                     FROM playlist_tracks pt
                     JOIN tracks t ON t.num_id = pt.num_id
                     WHERE pt.playlist_id = ?1
                     ORDER BY pt.added_at DESC, pt.position ASC LIMIT 1"
                } else {
                    "SELECT t.album_json
                     FROM playlist_tracks pt
                     JOIN tracks t ON t.num_id = pt.num_id
                     WHERE pt.playlist_id = ?1
                     ORDER BY pt.position ASC, pt.added_at ASC LIMIT 1"
                },
                params![pid],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten();

        let cover = album_str
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
            .and_then(|v| {
                v.get("picUrl")
                    .and_then(|p| p.as_str())
                    .map(|s| s.to_string())
            })
            .filter(|s| !s.contains("126.net"))
            .unwrap_or_default();
        (count, cover)
    }

    pub fn get_playlist_detail(&self, pid: i64) -> Option<Value> {
        let meta: Option<(i64, String, String, String, String, i64, i64)> = {
            let conn = self.conn.lock().ok()?;
            conn.query_row(
                "SELECT id, name, description, cover_url, owner, created_at, updated_at
                 FROM playlists WHERE id = ?1",
                params![pid],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get::<_, Option<String>>(4)?.unwrap_or_else(|| "me".to_string()),
                        r.get(5)?,
                        r.get(6)?,
                    ))
                },
            )
            .optional()
            .ok()
            .flatten()
        };

        let (id, name, desc, cover, owner, created_at, updated_at) = meta?;
        let track_ids: Vec<i64> = {
            let conn = self.conn.lock().ok()?;
            let mut stmt = conn
                .prepare(if pid == LIKED_PLAYLIST_ID {
                    "SELECT num_id FROM playlist_tracks
                     WHERE playlist_id = ?1
                     ORDER BY added_at DESC, position ASC"
                } else {
                    "SELECT num_id FROM playlist_tracks
                     WHERE playlist_id = ?1
                     ORDER BY position ASC, added_at ASC"
                })
                .ok()?;
            let rows = stmt
                .query_map(params![pid], |r| r.get(0))
                .ok()?
                .filter_map(Result::ok)
                .collect();
            rows
        };

        let tracks: Vec<Value> = track_ids
            .iter()
            .filter_map(|tid| self.get_track_json(*tid))
            .collect();
        let privileges: Vec<Value> = tracks
            .iter()
            .filter_map(|t| t.get("privilege").cloned())
            .collect();
        let track_id_objs: Vec<Value> = track_ids.iter().map(|tid| json!({ "id": tid })).collect();

        let (_, first_cover) = self.playlist_stats_and_cover(pid);
        let final_cover = if !cover.is_empty() && !cover.contains("126.net") {
            cover
        } else if !first_cover.is_empty() {
            first_cover
        } else {
            BLANK_COVER_URL.to_string()
        };

        Some(json!({
            "code": 200,
            "playlist": {
                "id": id,
                "name": name,
                "description": desc,
                "owner": owner,
                "coverImgUrl": final_cover,
                "trackCount": tracks.len(),
                "playCount": 0,
                "createTime": created_at,
                "updateTime": updated_at,
                "subscribed": false,
                "specialType": if id == LIKED_PLAYLIST_ID { 5 } else { 0 },
                "creator": {
                    "userId": 1,
                    "nickname": if owner == "me" { "Oto" } else { &owner },
                    "avatarUrl": BLANK_COVER_URL
                },
                "trackIds": track_id_objs,
                "tracks": tracks
            },
            "privileges": privileges
        }))
    }

    pub fn get_cached_lyrics(&self, num_id: i64) -> Option<(String, String)> {
        self.get_cached_lyrics_entry(num_id)
            .map(|(lrc, tlyric, _)| (lrc, tlyric))
    }

    pub fn get_cached_lyrics_entry(&self, num_id: i64) -> Option<(String, String, i64)> {
        let conn = self.conn.lock().ok()?;
        conn.query_row(
            "SELECT lrc, tlyric, updated_at FROM lyrics_cache WHERE num_id = ?1",
            params![num_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()
        .ok()
        .flatten()
    }

    pub fn save_lyrics(&self, num_id: i64, lrc: &str, tlyric: &str) {
        if let Ok(conn) = self.conn.lock() {
            let _ = conn.execute(
                "INSERT OR REPLACE INTO lyrics_cache (num_id, lrc, tlyric, updated_at)
                 VALUES (?1, ?2, ?3, ?4)",
                params![num_id, lrc, tlyric, now_ms()],
            );
        }
    }

    // ------------------------------------------------------------------------
    // Local Folders & Library Management
    // ------------------------------------------------------------------------

    pub fn list_local_folders(&self) -> Vec<Value> {
        let conn = match self.conn.lock() {
            Ok(c) => c,
            Err(_) => return vec![],
        };
        let mut stmt = match conn.prepare("SELECT path FROM local_folders ORDER BY added_at ASC") {
            Ok(s) => s,
            Err(_) => return vec![],
        };
        let paths: Vec<String> = stmt
            .query_map([], |r| r.get(0))
            .ok()
            .map(|rows| rows.filter_map(Result::ok).collect())
            .unwrap_or_default();

        let mut out = Vec::new();
        for p in paths {
            let prefix = if p.ends_with('/') {
                p.clone()
            } else {
                format!("{}/", p)
            };
            let count: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM tracks WHERE storage_tier = 'local' AND (audio_path = ?1 OR substr(audio_path, 1, length(?2)) = ?2)",
                    params![p, prefix],
                    |r| r.get(0),
                )
                .unwrap_or(0);
            out.push(json!({
                "path": p,
                "trackCount": count
            }));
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
        let Ok(conn) = self.conn.lock() else { return 0 };
        let prefix = if path_prefix.ends_with('/') {
            path_prefix.to_string()
        } else {
            format!("{}/", path_prefix)
        };

        let num_ids: Vec<i64> = {
            let mut stmt = match conn.prepare(
                "SELECT num_id FROM tracks WHERE storage_tier = 'local' AND (audio_path = ?1 OR substr(audio_path, 1, length(?2)) = ?2)",
            ) {
                Ok(s) => s,
                Err(_) => return 0,
            };
            stmt.query_map(params![path_prefix, prefix], |r| r.get(0))
                .ok()
                .map(|rows| rows.filter_map(Result::ok).collect())
                .unwrap_or_default()
        };

        for id in &num_ids {
            let _ = conn.execute("DELETE FROM liked_songs WHERE num_id = ?1", params![id]);
            let _ = conn.execute(
                "DELETE FROM playlist_tracks WHERE num_id = ?1",
                params![id],
            );
            let _ = conn.execute("DELETE FROM lyrics_cache WHERE num_id = ?1", params![id]);
            let _ = conn.execute("DELETE FROM tracks WHERE num_id = ?1", params![id]);
        }
        num_ids.len()
    }

    pub fn prune_missing_local_tracks(&self) -> usize {
        let Ok(conn) = self.conn.lock() else { return 0 };
        let rows: Vec<(i64, Option<String>)> = {
            let mut stmt = match conn
                .prepare("SELECT num_id, audio_path FROM tracks WHERE storage_tier = 'local'")
            {
                Ok(s) => s,
                Err(_) => return 0,
            };
            stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
                .ok()
                .map(|rows| rows.filter_map(Result::ok).collect())
                .unwrap_or_default()
        };

        let mut missing = Vec::new();
        for (num_id, path_opt) in rows {
            match path_opt {
                Some(p) if Path::new(&p).exists() => {}
                _ => missing.push(num_id),
            }
        }

        for id in &missing {
            let _ = conn.execute("DELETE FROM liked_songs WHERE num_id = ?1", params![id]);
            let _ = conn.execute(
                "DELETE FROM playlist_tracks WHERE num_id = ?1",
                params![id],
            );
            let _ = conn.execute("DELETE FROM lyrics_cache WHERE num_id = ?1", params![id]);
            let _ = conn.execute("DELETE FROM tracks WHERE num_id = ?1", params![id]);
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

    pub fn get_vault_status(&self) -> Value {
        let vault_dir = self.resolve_vault_dir();
        let rclone_remote = self.get_kv("vault_rclone_remote").unwrap_or_default();
        let last_sync_ms = self
            .get_kv("vault_last_sync_ms")
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(0);
        let uncached = self.list_uncached_playlist_tracks().len();
        let snapshot_exists = vault_dir
            .as_ref()
            .map(|d| d.join("library.snapshot.db").is_file())
            .unwrap_or(false);

        json!({
            "baseDir": self.base_dir.to_string_lossy().to_string(),
            "vaultDir": vault_dir.map(|d| d.to_string_lossy().to_string()),
            "rcloneRemote": if rclone_remote.is_empty() { Value::Null } else { json!(rclone_remote) },
            "snapshotExists": snapshot_exists,
            "lastSyncMs": last_sync_ms,
            "uncachedPlaylistTracks": uncached
        })
    }

    /// Synchronize local SQLite database, library audio, and covers with a Cloud Vault folder
    /// (and optional `rclone` remote such as `gdrive:OtoVault`).
    pub fn sync_with_vault_dir(&self, vault_dir: &Path) -> Result<Value, String> {
        let vault_audio_lib = vault_dir.join("audio").join("library");
        let vault_covers = vault_dir.join("covers");
        fs::create_dir_all(&vault_audio_lib).map_err(|e| e.to_string())?;
        fs::create_dir_all(&vault_covers).map_err(|e| e.to_string())?;

        self.set_kv("vault_dir", &vault_dir.to_string_lossy());

        let snapshot_path = vault_dir.join("library.snapshot.db");
        let mut merged_from_snapshot = false;

        // 1. If a remote snapshot exists in the Vault, safely copy it to temp and merge via ATTACH DATABASE
        if snapshot_path.is_file()
            && fs::metadata(&snapshot_path)
                .map(|m| m.len() > 4096)
                .unwrap_or(false)
        {
            let temp_attach = std::env::temp_dir().join(format!("oto-vault-attach-{}.db", now_ms()));
            if fs::copy(&snapshot_path, &temp_attach).is_ok() {
                if let Ok(conn) = self.conn.lock() {
                    let attach_str = temp_attach.to_string_lossy().to_string();
                    if conn
                        .execute("ATTACH DATABASE ?1 AS vault_db", params![attach_str])
                        .is_ok()
                    {
                        // Merge tracks
                        let _ = conn.execute_batch(
                            "INSERT OR IGNORE INTO main.tracks (
                                num_id, raw_id, name, artists_json, album_json, duration_ms,
                                source_type, source_url, audio_path, storage_tier, file_size,
                                track_no, disc_no, play_count, last_played_at, created_at
                             )
                             SELECT num_id, raw_id, name, artists_json, album_json, duration_ms,
                                    source_type, source_url, audio_path, storage_tier, file_size,
                                    track_no, disc_no, play_count, last_played_at, created_at
                             FROM vault_db.tracks;

                             UPDATE main.tracks
                             SET play_count = MAX(main.tracks.play_count, COALESCE((SELECT v.play_count FROM vault_db.tracks v WHERE v.num_id = main.tracks.num_id), 0)),
                                 last_played_at = MAX(main.tracks.last_played_at, COALESCE((SELECT v.last_played_at FROM vault_db.tracks v WHERE v.num_id = main.tracks.num_id), 0)),
                                 storage_tier = CASE
                                     WHEN main.tracks.storage_tier = 'none' AND COALESCE((SELECT v.storage_tier FROM vault_db.tracks v WHERE v.num_id = main.tracks.num_id), 'none') != 'none'
                                     THEN (SELECT v.storage_tier FROM vault_db.tracks v WHERE v.num_id = main.tracks.num_id)
                                     ELSE main.tracks.storage_tier
                                 END,
                                 audio_path = CASE
                                     WHEN main.tracks.audio_path IS NULL THEN (SELECT v.audio_path FROM vault_db.tracks v WHERE v.num_id = main.tracks.num_id)
                                     ELSE main.tracks.audio_path
                                 END,
                                 file_size = CASE
                                     WHEN main.tracks.file_size = 0 THEN COALESCE((SELECT v.file_size FROM vault_db.tracks v WHERE v.num_id = main.tracks.num_id), 0)
                                     ELSE main.tracks.file_size
                                 END
                             WHERE EXISTS (SELECT 1 FROM vault_db.tracks v WHERE v.num_id = main.tracks.num_id);

                             INSERT OR IGNORE INTO main.liked_songs (num_id, added_at)
                             SELECT num_id, added_at FROM vault_db.liked_songs;

                             INSERT OR IGNORE INTO main.lyrics_cache (num_id, lrc, tlyric, plain, updated_at)
                             SELECT num_id, lrc, tlyric, plain, updated_at FROM vault_db.lyrics_cache;

                             INSERT OR IGNORE INTO main.playlists (id, name, description, cover_url, source_url, owner, created_at, updated_at, last_played_at)
                             SELECT id, name, description, cover_url, source_url, owner, created_at, updated_at, COALESCE(last_played_at, 0)
                             FROM vault_db.playlists;

                             INSERT OR IGNORE INTO main.playlist_tracks (playlist_id, position, num_id, added_at)
                             SELECT playlist_id, position, num_id, added_at FROM vault_db.playlist_tracks;",
                        );
                        let _ = conn.execute("DETACH DATABASE vault_db", []);
                        merged_from_snapshot = true;
                    }
                }
                let _ = fs::remove_file(&temp_attach);
            }
        }

        // 2. Promote any cached tracks that belong to playlists/liked into `library/`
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

        // 3. Two-way file sync for `audio/library` and `covers`
        let (audio_pushed, audio_pulled) =
            sync_directory_pair(&self.library_audio_dir, &vault_audio_lib);
        let (covers_pushed, covers_pulled) = sync_directory_pair(&self.covers_dir, &vault_covers);

        // Relink any tracks whose audio files were just pulled into `self.library_audio_dir`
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

        // 4. Export a clean, single-file, lock-free SQLite snapshot via `VACUUM INTO`
        let temp_export = std::env::temp_dir().join(format!("oto-vault-export-{}.db", now_ms()));
        {
            let conn = self.conn.lock().map_err(|e| e.to_string())?;
            let _ = conn.execute_batch("PRAGMA wal_checkpoint(PASSIVE);");
            let export_str = temp_export.to_string_lossy().to_string();
            conn.execute("VACUUM INTO ?1", params![export_str])
                .map_err(|e| format!("VACUUM INTO failed: {}", e))?;
        }
        fs::copy(&temp_export, &snapshot_path).map_err(|e| e.to_string())?;
        let _ = fs::remove_file(&temp_export);

        let sync_ts = now_ms();
        self.set_kv("vault_last_sync_ms", &sync_ts.to_string());

        let meta = json!({
            "ok": true,
            "vaultDir": vault_dir.to_string_lossy().to_string(),
            "mergedFromSnapshot": merged_from_snapshot,
            "audioPushed": audio_pushed,
            "audioPulled": audio_pulled,
            "coversPushed": covers_pushed,
            "coversPulled": covers_pulled,
            "syncedAtMs": sync_ts
        });
        let _ = fs::write(
            vault_dir.join("sync_meta.json"),
            serde_json::to_string_pretty(&meta).unwrap_or_default(),
        );

        Ok(meta)
    }


    // ------------------------------------------------------------------------
    // Library Aggregation Endpoints (`/album/sublist`, `/artist/sublist`, etc.)
    // ------------------------------------------------------------------------

    /// Returns all local library tracks ordered by album, disc, track_no, title.
    pub fn list_local_tracks(&self) -> Vec<Value> {
        let ids: Vec<i64> = {
            let Ok(conn) = self.conn.lock() else {
                return vec![];
            };
            let mut stmt = match conn.prepare(
                "SELECT num_id FROM tracks
                 WHERE storage_tier = 'local'
                 ORDER BY album_json, disc_no, track_no, name",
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

        ids.into_iter()
            .filter_map(|id| self.get_track_json(id))
            .collect()
    }

    pub fn save_album(&self, album_id: &str, album_json: &Value, save: bool) {
        let trimmed = album_id.trim();
        if trimmed.is_empty() {
            return;
        }
        let Ok(conn) = self.conn.lock() else { return };
        if save {
            let serialized = serde_json::to_string(album_json).unwrap_or_else(|_| "{}".into());
            let _ = conn.execute(
                "INSERT OR REPLACE INTO saved_albums (album_id, album_json, added_at)
                 VALUES (?1, ?2, ?3)",
                params![trimmed, serialized, now_ms()],
            );
        } else {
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
        let Ok(conn) = self.conn.lock() else {
            return false;
        };
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM saved_albums WHERE album_id = ?1",
                params![trimmed],
                |r| r.get(0),
            )
            .unwrap_or(0);
        count > 0
    }

    /// Aggregates all owned/saved tracks (`local`, `library`, `liked_songs`, `playlist_tracks`) and explicitly `saved_albums` into unique albums.
    pub fn list_library_albums(&self) -> Vec<Value> {
        let Ok(conn) = self.conn.lock() else { return vec![] };
        let mut stmt = match conn.prepare(
            "SELECT num_id, album_json, artists_json
             FROM tracks
             WHERE storage_tier = 'local'
                OR num_id IN (SELECT num_id FROM liked_songs)
                OR num_id IN (
                    SELECT pt.num_id FROM playlist_tracks pt
                    JOIN playlists p ON p.id = pt.playlist_id
                    WHERE p.owner = 'me'
                )",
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

        let mut map: HashMap<String, AlbumAgg> = HashMap::new();

        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        });

        if let Ok(iter) = rows {
            for row in iter.filter_map(Result::ok) {
                let (_, al_str, ar_str) = row;
                let al_val: Value = serde_json::from_str(&al_str).unwrap_or(Value::Null);
                let ar_val: Value = serde_json::from_str(&ar_str).unwrap_or(Value::Null);

                let al_name = al_val
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Single")
                    .trim()
                    .to_string();

                let first_artist = ar_val
                    .as_array()
                    .and_then(|arr| arr.first())
                    .cloned()
                    .unwrap_or_else(|| json!({ "name": "Unknown Artist" }));

                let artist_name = first_artist
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Unknown Artist")
                    .trim()
                    .to_string();

                let album_id = al_val.get("id").cloned().unwrap_or_else(
                    || json!(format!("local:album:{}::{}", al_name, artist_name)),
                );

                let artist_id = first_artist
                    .get("id")
                    .cloned()
                    .unwrap_or_else(|| json!(format!("local:artist:{}", artist_name)));

                let pic_url = al_val
                    .get("picUrl")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.contains("126.net") && !s.is_empty())
                    .unwrap_or(BLANK_COVER_URL)
                    .to_string();

                let key = format!("{}::{}", al_name, artist_name);
                map.entry(key)
                    .and_modify(|agg| {
                        agg.track_count += 1;
                        if agg.pic_url == BLANK_COVER_URL && pic_url != BLANK_COVER_URL {
                            agg.pic_url = pic_url.clone();
                        }
                    })
                    .or_insert(AlbumAgg {
                        id: album_id,
                        name: al_name,
                        pic_url,
                        artist_id,
                        artist_name,
                        track_count: 1,
                    });
            }
        }

        // Merge explicitly saved albums (`saved_albums`)
        if let Ok(mut saved_stmt) =
            conn.prepare("SELECT album_id, album_json FROM saved_albums ORDER BY added_at DESC")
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

        let mut list: Vec<Value> = map
            .into_values()
            .map(|a| {
                json!({
                    "id": a.id,
                    "name": a.name,
                    "picUrl": a.pic_url,
                    "size": a.track_count,
                    "type": "Album",
                    "releaseYear": "",
                    "publishTime": 0,
                    "artist": {
                        "id": a.artist_id,
                        "name": a.artist_name
                    },
                    "artists": [{
                        "id": a.artist_id,
                        "name": a.artist_name
                    }]
                })
            })
            .collect();

        list.sort_by(|a, b| {
            let na = a.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let nb = b.get("name").and_then(|v| v.as_str()).unwrap_or("");
            na.cmp(nb)
        });

        list
    }

    /// Aggregates all owned/saved tracks (`local`, `library`, `liked_songs`, `playlist_tracks`) into unique artists.
    pub fn list_library_artists(&self) -> Vec<Value> {
        let Ok(conn) = self.conn.lock() else { return vec![] };
        let mut stmt = match conn.prepare(
            "SELECT num_id, artists_json, album_json
             FROM tracks
             WHERE storage_tier = 'local'
                OR num_id IN (SELECT num_id FROM liked_songs)
                OR num_id IN (
                    SELECT pt.num_id FROM playlist_tracks pt
                    JOIN playlists p ON p.id = pt.playlist_id
                    WHERE p.owner = 'me'
                )",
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

        let mut map: HashMap<String, ArtistAgg> = HashMap::new();

        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        });

        if let Ok(iter) = rows {
            for row in iter.filter_map(Result::ok) {
                let (_, ar_str, al_str) = row;
                let ar_val: Value = serde_json::from_str(&ar_str).unwrap_or(Value::Null);
                let al_val: Value = serde_json::from_str(&al_str).unwrap_or(Value::Null);

                let al_name = al_val
                    .get("name")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Single")
                    .trim()
                    .to_string();

                let al_pic = al_val
                    .get("picUrl")
                    .and_then(|v| v.as_str())
                    .filter(|s| !s.contains("126.net") && !s.is_empty())
                    .unwrap_or(BLANK_COVER_URL)
                    .to_string();

                if let Some(arr) = ar_val.as_array() {
                    for item in arr {
                        let a_name = item
                            .get("name")
                            .and_then(|v| v.as_str())
                            .unwrap_or("Unknown Artist")
                            .trim()
                            .to_string();
                        if a_name.is_empty() {
                            continue;
                        }
                        let a_id = item
                            .get("id")
                            .cloned()
                            .unwrap_or_else(|| json!(format!("local:artist:{}", a_name)));

                        let entry = map.entry(a_name.clone()).or_insert_with(|| ArtistAgg {
                            id: a_id,
                            name: a_name,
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

        let mut list: Vec<Value> = map
            .into_values()
            .map(|a| {
                json!({
                    "id": a.id,
                    "name": a.name,
                    "picUrl": a.pic_url,
                    "img1v1Url": a.pic_url,
                    "musicSize": a.track_count,
                    "albumSize": a.albums.len()
                })
            })
            .collect();

        list.sort_by(|a, b| {
            let na = a.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let nb = b.get("name").and_then(|v| v.as_str()).unwrap_or("");
            na.cmp(nb)
        });

        list
    }

    /// Search local tracks, albums, and artists matching `keywords`.
    pub fn search_local(&self, keywords: &str) -> (Vec<Value>, Vec<Value>, Vec<Value>) {
        let kw = keywords.trim().to_lowercase();
        if kw.is_empty() {
            return (vec![], vec![], vec![]);
        }

        let all_local = self.list_local_tracks();
        let mut matched_songs = Vec::new();
        let mut matched_albums_map: HashMap<String, Value> = HashMap::new();
        let mut matched_artists_map: HashMap<String, Value> = HashMap::new();

        for song in all_local {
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
        let all_local = self.list_local_tracks();
        let mut songs = Vec::new();
        let mut albums_map: HashMap<String, Value> = HashMap::new();

        for s in all_local {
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
        let al_lower = album_name.trim().to_lowercase();
        let ar_lower = artist_name.map(|s| s.trim().to_lowercase());

        let all_local = self.list_local_tracks();
        let mut songs = Vec::new();
        let mut found_album_meta = None;

        for s in all_local {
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

    #[test]
    fn test_string_ids_preserved_in_upsert_and_json() {
        let db = Database::init().expect("db init");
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
        let db = Database::init().expect("db init");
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

        let tmp = std::env::temp_dir().join("oto_tier_test.m4a");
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
        let db = Database::init().expect("db init");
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
        let db = Database::init().expect("db init");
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
        let db = Database::init().expect("db init");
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
}
