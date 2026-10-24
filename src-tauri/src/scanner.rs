use crate::db::{AlbumItem, ArtistItem, Database, TrackInput};
use lofty::file::{AudioFile, TaggedFileExt};
use lofty::probe::Probe;
use lofty::tag::{Accessor, ItemKey};
use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::process::Command;

const SUPPORTED_EXTS: &[&str] = &["flac", "mp3", "m4a", "aac", "ogg", "wav"];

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

/// Scans a directory recursively and indexes audio tracks into SQLite.
pub fn scan_directory(db: &Database, folder_path: &Path) -> Result<usize, String> {
    let canonical_root = folder_path
        .canonicalize()
        .map_err(|e| format!("Invalid folder path {:?}: {}", folder_path, e))?;

    if !canonical_root.is_dir() {
        return Err(format!("{:?} is not a directory", canonical_root));
    }

    let mut scanned_count = 0;
    let mut visited_dirs = HashSet::new();

    scan_dir_recursive(db, &canonical_root, &mut visited_dirs, &mut scanned_count)?;

    Ok(scanned_count)
}

fn scan_dir_recursive(
    db: &Database,
    dir: &Path,
    visited: &mut HashSet<PathBuf>,
    scanned_count: &mut usize,
) -> Result<(), String> {
    if !visited.insert(dir.to_path_buf()) {
        return Ok(());
    }

    let entries = match fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return Ok(()),
    };

    for entry_res in entries {
        let entry = match entry_res {
            Ok(e) => e,
            Err(_) => continue,
        };

        let path = entry.path();
        let file_name = entry.file_name();
        let name_str = file_name.to_string_lossy();

        // Skip hidden files/directories
        if name_str.starts_with('.') {
            continue;
        }

        let file_type = match entry.file_type() {
            Ok(ft) => ft,
            Err(_) => continue,
        };

        if file_type.is_dir() {
            let _ = scan_dir_recursive(db, &path, visited, scanned_count);
            continue;
        }

        if !file_type.is_file() {
            continue;
        }

        let ext = match path.extension().and_then(|s| s.to_str()) {
            Some(e) => e.to_lowercase(),
            None => continue,
        };

        if !SUPPORTED_EXTS.contains(&ext.as_str()) {
            continue;
        }

        if let Ok(inserted) = index_single_audio_file(db, &path) {
            if inserted {
                *scanned_count += 1;
            }
        }
    }

    Ok(())
}

fn index_single_audio_file(db: &Database, path: &Path) -> Result<bool, String> {
    let canonical = path
        .canonicalize()
        .map_err(|e| format!("Cannot resolve path {:?}: {}", path, e))?;
    let canonical_str = canonical.to_string_lossy().to_string();

    let metadata = fs::metadata(&canonical).map_err(|e| e.to_string())?;
    let file_size = metadata.len() as i64;
    let stem_name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Untitled")
        .to_string();

    // Probe audio file metadata using lofty
    let probed = Probe::open(&canonical)
        .map_err(|e| e.to_string())?
        .read()
        .map_err(|e| e.to_string())?;

    let tag = probed.primary_tag().or_else(|| probed.first_tag());
    let duration_ms = probed.properties().duration().as_millis() as i64;

    let (title, artist, album, track_no, disc_no, mut embedded_lyrics) = if let Some(t) = tag {
        let title = t
            .title()
            .as_deref()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| stem_name.clone());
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
        let track_no = t.track().unwrap_or(1) as i64;
        let disc_no = t.disk().unwrap_or(1).to_string();
        let lyrics = t.get_string(&ItemKey::Lyrics).map(|s| s.to_string());
        (title, artist, album, track_no, disc_no, lyrics)
    } else {
        (
            stem_name.clone(),
            "Unknown Artist".to_string(),
            "Local Audio".to_string(),
            1,
            "1".to_string(),
            None,
        )
    };

    // Extract cover artwork
    let mut cover_url = String::new();
    if let Some(t) = tag {
        if let Some(pic) = t.pictures().first() {
            let pic_data = pic.data();
            if !pic_data.is_empty() {
                let hash = fnv1a64(pic_data);
                let ext = if pic.mime_type().map(|m| m.as_str().contains("png")).unwrap_or(false)
                    || pic_data.starts_with(&[0x89, 0x50, 0x4e, 0x47])
                {
                    "png"
                } else {
                    "jpg"
                };
                let filename = format!("{:016x}.{}", hash, ext);
                let target = db.covers_dir.join(&filename);
                if !target.exists() {
                    let _ = fs::write(&target, pic_data);
                }
                cover_url = format!("otocover://localhost/{}", filename);
            }
        }
    }

    // Fallback to directory cover if tag had no embedded image
    if cover_url.is_empty() {
        if let Some(parent) = path.parent() {
            for cand in ["cover.jpg", "cover.png", "folder.jpg", "folder.png"] {
                let cand_path = parent.join(cand);
                if cand_path.is_file() {
                    if let Ok(bytes) = fs::read(&cand_path) {
                        if !bytes.is_empty() {
                            let hash = fnv1a64(&bytes);
                            let ext = cand_path
                                .extension()
                                .and_then(|s| s.to_str())
                                .unwrap_or("jpg");
                            let filename = format!("{:016x}.{}", hash, ext);
                            let target = db.covers_dir.join(&filename);
                            if !target.exists() {
                                let _ = fs::write(&target, &bytes);
                            }
                            cover_url = format!("otocover://localhost/{}", filename);
                            break;
                        }
                    }
                }
            }
        }
    }

    if cover_url.is_empty() {
        cover_url = "/img/cover-blank.svg".to_string();
    }

    // Check for sidecar .lrc file if no embedded lyrics
    if embedded_lyrics.is_none() {
        let lrc_path = path.with_extension("lrc");
        if lrc_path.is_file() {
            if let Ok(content) = fs::read_to_string(&lrc_path) {
                if !content.trim().is_empty() {
                    embedded_lyrics = Some(content);
                }
            }
        }
    }

    let raw_id = format!("local:{}", canonical_str);
    let artist_id = format!("local:artist:{}", artist);
    let album_id = format!("local:album:{}::{}", album, artist);

    let track_input = TrackInput {
        id: raw_id,
        name: title,
        dt: if duration_ms > 0 { duration_ms } else { 210_000 },
        artists: vec![ArtistItem {
            id: serde_json::Value::String(artist_id),
            name: artist,
        }],
        album: Some(AlbumItem {
            id: serde_json::Value::String(album_id),
            name: album,
            pic_url: cover_url,
        }),
        source_url: None,
        source_type: Some("local".into()),
        track_no: Some(track_no),
        disc_no: Some(disc_no),
        audio_path: Some(canonical_str),
        storage_tier: Some("local".into()),
        file_size: Some(file_size),
    };

    let upserted_id = db.upsert_track(&track_input)?;

    // Cache lyrics if found
    if let Some(lrc) = embedded_lyrics {
        db.save_lyrics(upserted_id, &lrc, "");
    }

    Ok(true)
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
        let db = Database::init().expect("db init");
        let tmp_dir = std::env::temp_dir().join("oto_scanner_unit_test");
        let _ = fs::remove_dir_all(&tmp_dir);
        fs::create_dir_all(&tmp_dir).expect("mkdir");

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
        let _ = fs::remove_dir_all(&tmp_dir);
    }
}
