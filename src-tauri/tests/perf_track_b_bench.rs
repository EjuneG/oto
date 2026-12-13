use lofty::config::WriteOptions;
use lofty::id3::v2::Id3v2Tag;
use lofty::picture::{MimeType, Picture, PictureType};
use lofty::tag::{Accessor, ItemKey, Tag, TagExt, TagType};
use oto_lib::db::{to_num_id, Database};
use oto_lib::scanner::{fnv1a64, scan_directory};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

const NUM_ARTISTS: usize = 20;
const ALBUMS_PER_ARTIST: usize = 5;
const NUM_ALBUMS: usize = NUM_ARTISTS * ALBUMS_PER_ARTIST; // 100 album folders
const TRACKS_PER_ALBUM: usize = 20;
const TOTAL_TRACKS: usize = NUM_ALBUMS * TRACKS_PER_ALBUM; // 2,000 tracks

struct TempDirGuard {
    path: PathBuf,
}

impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        let unique = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!("{}_{}_{}", prefix, std::process::id(), unique));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp bench dir");
        Self { path }
    }
}

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// 4 valid silent MPEG-1 Layer 3 frames (128 kbps, 44.1 kHz, stereo, 417 bytes/frame ≈ 104 ms).
fn silent_mp3_frames() -> Vec<u8> {
    const FRAME_SIZE: usize = 417;
    const NUM_FRAMES: usize = 4;
    let mut frames = vec![0u8; FRAME_SIZE * NUM_FRAMES];
    for i in 0..NUM_FRAMES {
        let off = i * FRAME_SIZE;
        frames[off] = 0xFF;
        frames[off + 1] = 0xFB;
        frames[off + 2] = 0x90;
        frames[off + 3] = 0x00;
    }
    frames
}

/// Deterministic synthetic JPEG payload (~size bytes) with valid SOI/APP0/EOI markers.
fn make_synthetic_jpeg(seed: u64, size: usize) -> Vec<u8> {
    let len = size.max(64);
    let mut buf = Vec::with_capacity(len);
    buf.extend_from_slice(&[
        0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, b'J', b'F', b'I', b'F', 0x00, 0x01, 0x01, 0x00, 0x00,
        0x01, 0x00, 0x01, 0x00, 0x00,
    ]);
    let mut state = seed ^ 0x9e37_79b9_7f4a_7c15;
    while buf.len() + 2 < len {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        buf.push((state & 0xFF) as u8);
    }
    buf.extend_from_slice(&[0xFF, 0xD9]);
    buf
}

/// Deterministic synthetic PNG payload (~size bytes) with valid PNG signature + IHDR chunk.
fn make_synthetic_png(seed: u64, size: usize) -> Vec<u8> {
    let len = size.max(64);
    let mut buf = Vec::with_capacity(len);
    buf.extend_from_slice(&[
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44,
        0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x02, 0x00, 0x00, 0x00, 0x90,
        0x77, 0x53, 0xDE,
    ]);
    let mut state = seed ^ 0x517c_c1b7_2722_0a95;
    while buf.len() < len {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        buf.push((state & 0xFF) as u8);
    }
    buf
}

fn write_tagged_mp3(
    path: &Path,
    title: &str,
    artist: &str,
    album: &str,
    track_no: u32,
    disc_no: u32,
    embedded_lyrics: Option<&str>,
    embedded_cover: Option<(&[u8], MimeType)>,
    mp3_frames: &[u8],
) {
    let mut tag = Tag::new(TagType::Id3v2);
    tag.set_title(title.to_string());
    tag.set_artist(artist.to_string());
    tag.set_album(album.to_string());
    tag.set_track(track_no);
    tag.set_disk(disc_no);
    if let Some(lrc) = embedded_lyrics {
        tag.insert_text(ItemKey::Lyrics, lrc.to_string());
    }
    if let Some((pic_bytes, mime)) = embedded_cover {
        let pic = Picture::new_unchecked(
            PictureType::CoverFront,
            Some(mime),
            None,
            pic_bytes.to_vec(),
        );
        tag.push_picture(pic);
    }

    let id3_tag: Id3v2Tag = tag.into();
    let mut out = Vec::with_capacity(2048 + mp3_frames.len());
    id3_tag
        .dump_to(&mut out, WriteOptions::default())
        .expect("dump id3v2 tag");
    out.extend_from_slice(mp3_frames);
    fs::write(path, &out).expect("write mp3");
}

fn write_minimal_wav(path: &Path, sample_bytes: usize) {
    let data_len = sample_bytes as u32;
    let riff_len = 36 + data_len;
    let mut buf = Vec::with_capacity(44 + sample_bytes);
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
    buf.resize(44 + sample_bytes, 0);
    fs::write(path, &buf).expect("write wav");
}

fn bump_mtime(path: &Path, delta_secs: u64) {
    let cur = fs::metadata(path)
        .and_then(|m| m.modified())
        .unwrap_or_else(|_| SystemTime::now());
    let next = cur + Duration::from_secs(delta_secs);
    let file = File::options()
        .write(true)
        .open(path)
        .expect("open for set_modified");
    file.set_modified(next).expect("set_modified");
}

struct ScanMeasurement {
    elapsed_ms: f64,
    returned_count: usize,
    sqlite_commits: usize,
    wal_frames: usize,
    sqlite_row_changes: i64,
}

fn count_wal_commits(wal_path: &Path) -> (usize, usize) {
    let Ok(bytes) = fs::read(wal_path) else {
        return (0, 0);
    };
    if bytes.len() < 32 {
        return (0, 0);
    }
    let page_size = u32::from_be_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
    if page_size < 512 {
        return (0, 0);
    }
    let frame_size = 24 + page_size;
    let mut offset = 32;
    let mut commits = 0usize;
    let mut frames = 0usize;
    while offset + frame_size <= bytes.len() {
        let db_size_pages = u32::from_be_bytes([
            bytes[offset + 4],
            bytes[offset + 5],
            bytes[offset + 6],
            bytes[offset + 7],
        ]);
        frames += 1;
        if db_size_pages > 0 {
            commits += 1;
        }
        offset += frame_size;
    }
    (commits, frames)
}

fn measure_scan(db: &Database, folder: &Path) -> ScanMeasurement {
    let wal_path = db.base_dir.join("library.db-wal");
    let changes_before: i64 = {
        let conn = db.conn.lock().expect("lock db");
        let _ = conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE); PRAGMA wal_autocheckpoint = 0;");
        conn.query_row("SELECT total_changes()", [], |r| r.get(0))
            .unwrap_or(0)
    };

    let t0 = Instant::now();
    let returned_count = scan_directory(db, folder).expect("scan_directory");
    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;

    let (sqlite_commits, wal_frames) = count_wal_commits(&wal_path);
    let changes_after: i64 = {
        let conn = db.conn.lock().expect("lock db");
        let c: i64 = conn
            .query_row("SELECT total_changes()", [], |r| r.get(0))
            .unwrap_or(0);
        let _ = conn.execute_batch("PRAGMA wal_autocheckpoint = 1000;");
        c
    };

    ScanMeasurement {
        elapsed_ms,
        returned_count,
        sqlite_commits,
        wal_frames,
        sqlite_row_changes: changes_after - changes_before,
    }
}

struct CorpusInfo {
    corpus_root: PathBuf,
    /// Map album_idx (0..100) -> album directory path
    album_dirs: Vec<PathBuf>,
    /// Map album_idx -> expected external cover filename (if any) + cover bytes
    album_ext_covers: BTreeMap<usize, (String, Vec<u8>)>,
    /// Map album_idx -> expected embedded cover bytes (if any)
    album_emb_covers: BTreeMap<usize, Vec<u8>>,
    /// All generated audio file paths
    track_paths: Vec<PathBuf>,
    /// Track indices that have sibling .lrc files -> expected lrc text
    sidecar_lrcs: BTreeMap<usize, (PathBuf, String)>,
    /// Track indices that have embedded lyrics -> expected lrc text
    embedded_lrcs: BTreeMap<usize, String>,
}

fn build_2000_track_corpus(root: &Path) -> CorpusInfo {
    let corpus_root = root.join("music_library");
    fs::create_dir_all(&corpus_root).expect("mkdir corpus_root");

    let mp3_frames = silent_mp3_frames();
    let mut album_dirs = Vec::with_capacity(NUM_ALBUMS);
    let mut album_ext_covers = BTreeMap::new();
    let mut album_emb_covers = BTreeMap::new();
    let mut track_paths = Vec::with_capacity(TOTAL_TRACKS);
    let mut sidecar_lrcs = BTreeMap::new();
    let mut embedded_lrcs = BTreeMap::new();

    // Hidden directory with an audio file that MUST be ignored
    let hidden_dir = corpus_root.join(".hidden_drafts");
    fs::create_dir_all(&hidden_dir).expect("mkdir hidden");
    write_minimal_wav(&hidden_dir.join("ignored.wav"), 4_410);

    for album_idx in 0..NUM_ALBUMS {
        let artist_idx = album_idx / ALBUMS_PER_ARTIST;
        let artist_name = format!("Studio Artist {:02}", artist_idx + 1);
        let album_name = format!("Cassette Session {:03}", album_idx + 1);
        let album_dir = corpus_root
            .join(format!("artist_{:02}", artist_idx))
            .join(format!("album_{:03}", album_idx));
        fs::create_dir_all(&album_dir).expect("mkdir album_dir");

        // Non-audio file that MUST be ignored
        let mut readme = File::create(album_dir.join("notes.txt")).expect("create notes");
        let _ = writeln!(readme, "Album {:03} liner notes", album_idx);

        // Cover distribution across 100 albums:
        // 0..40  : shared cover.jpg (64 KB)
        // 40..65 : shared cover.png (64 KB)
        // 65..80 : shared folder.jpg (48 KB)
        // 80..95 : embedded JPEG cover inside MP3 tags (32 KB)
        // 95..100: no cover (fallback to /img/cover-blank.svg)
        let emb_cover_bytes: Option<Vec<u8>> = if album_idx < 40 {
            let bytes = make_synthetic_jpeg(1000 + album_idx as u64, 64 * 1024);
            fs::write(album_dir.join("cover.jpg"), &bytes).expect("write cover.jpg");
            album_ext_covers.insert(album_idx, ("cover.jpg".to_string(), bytes));
            None
        } else if album_idx < 65 {
            let bytes = make_synthetic_png(2000 + album_idx as u64, 64 * 1024);
            fs::write(album_dir.join("cover.png"), &bytes).expect("write cover.png");
            album_ext_covers.insert(album_idx, ("cover.png".to_string(), bytes));
            None
        } else if album_idx < 80 {
            let bytes = make_synthetic_jpeg(3000 + album_idx as u64, 48 * 1024);
            fs::write(album_dir.join("folder.jpg"), &bytes).expect("write folder.jpg");
            album_ext_covers.insert(album_idx, ("folder.jpg".to_string(), bytes));
            None
        } else if album_idx < 95 {
            let bytes = make_synthetic_jpeg(4000 + album_idx as u64, 32 * 1024);
            album_emb_covers.insert(album_idx, bytes.clone());
            Some(bytes)
        } else {
            None
        };

        for t_in_album in 0..TRACKS_PER_ALBUM {
            let global_idx = album_idx * TRACKS_PER_ALBUM + t_in_album;
            let track_no = (t_in_album + 1) as u32;
            let disc_no = if t_in_album < 10 { 1 } else { 2 };

            // 80% MP3 (t_in_album 0..16), 20% WAV (t_in_album 16..20)
            // For embedded-cover albums (80..95), make all 20 MP3 so every track has the embedded cover
            let is_wav = t_in_album >= 16 && emb_cover_bytes.is_none();

            if is_wav {
                let stem = format!("{:02} - Ambient Tape {:04}", track_no, global_idx);
                let wav_path = album_dir.join(format!("{}.wav", stem));
                write_minimal_wav(&wav_path, 8_820); // 0.1s PCM
                if global_idx % 7 == 0 {
                    let lrc_path = wav_path.with_extension("lrc");
                    let lrc_text = format!("[00:01.00] Sidecar WAV Lyrics #{:04}\n", global_idx);
                    fs::write(&lrc_path, &lrc_text).expect("write wav lrc");
                    sidecar_lrcs.insert(global_idx, (lrc_path, lrc_text));
                }
                track_paths.push(wav_path);
            } else {
                let title = format!("Track {:02} Signal {:04}", track_no, global_idx);
                let mp3_path = album_dir.join(format!("{:02}_track_{:04}.mp3", track_no, global_idx));
                let emb_lrc = if global_idx % 10 == 0 {
                    let txt = format!("[00:02.00] Embedded MP3 Lyrics #{:04}\n", global_idx);
                    embedded_lrcs.insert(global_idx, txt.clone());
                    Some(txt)
                } else {
                    None
                };

                write_tagged_mp3(
                    &mp3_path,
                    &title,
                    &artist_name,
                    &album_name,
                    track_no,
                    disc_no,
                    emb_lrc.as_deref(),
                    emb_cover_bytes.as_deref().map(|b| (b, MimeType::Jpeg)),
                    &mp3_frames,
                );

                // Sidecar .lrc on ~15% of non-embedded-lyric tracks
                if emb_lrc.is_none() && global_idx % 7 == 0 {
                    let lrc_path = mp3_path.with_extension("lrc");
                    let lrc_text = format!("[00:01.50] Sidecar MP3 Lyrics #{:04}\n", global_idx);
                    fs::write(&lrc_path, &lrc_text).expect("write mp3 lrc");
                    sidecar_lrcs.insert(global_idx, (lrc_path, lrc_text));
                }

                track_paths.push(mp3_path);
            }
        }

        album_dirs.push(album_dir);
    }

    CorpusInfo {
        corpus_root,
        album_dirs,
        album_ext_covers,
        album_emb_covers,
        track_paths,
        sidecar_lrcs,
        embedded_lrcs,
    }
}

fn canonical_num_id(path: &Path) -> i64 {
    let canonical = path.canonicalize().expect("canonicalize track");
    to_num_id(&format!("local:{}", canonical.to_string_lossy()))
}

fn snapshot_local_tracks(db: &Database) -> String {
    let tracks = db.list_local_tracks();
    let json = serde_json::to_string(&tracks).expect("serialize local tracks");
    format!("{:016x}", fnv1a64(json.as_bytes()))
}

#[test]
fn bench_track_b_2000_corpus_and_semantic_correctness() {
    let guard = TempDirGuard::new("oto_perf_track_b");
    let db_dir = guard.path.join("oto_data");
    let db = Database::init_at(db_dir).expect("Database::init_at");

    let build_t0 = Instant::now();
    let corpus = build_2000_track_corpus(&guard.path);
    let build_ms = build_t0.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(corpus.track_paths.len(), TOTAL_TRACKS);

    let canonical_root = corpus.corpus_root.canonicalize().expect("canon root");
    db.add_local_folder(&canonical_root.to_string_lossy());

    println!("\n================ TRACK B BENCHMARK (2,000 TRACKS / 100 ALBUMS) ================");
    println!(
        "[BENCH-B] Corpus setup: {} tracks ({} album dirs, {} ext covers, {} emb covers, {} sidecar .lrc, {} emb lrc) in {:.1}ms",
        TOTAL_TRACKS,
        NUM_ALBUMS,
        corpus.album_ext_covers.len(),
        corpus.album_emb_covers.len(),
        corpus.sidecar_lrcs.len(),
        corpus.embedded_lrcs.len(),
        build_ms
    );

    // -------------------------------------------------------------------------
    // 1. Cold scan (2,000 tracks)
    // -------------------------------------------------------------------------
    let cold = measure_scan(&db, &corpus.corpus_root);
    println!(
        "[BENCH-B] {:<42} {:>8.2}ms | count={:<4} | commits={:<5} | wal_frames={:<6} | row_changes={}",
        "1) Cold scan (2,000 tracks)",
        cold.elapsed_ms,
        cold.returned_count,
        cold.sqlite_commits,
        cold.wal_frames,
        cold.sqlite_row_changes
    );

    assert_eq!(cold.returned_count, TOTAL_TRACKS, "cold scan returned count");
    let local_tracks = db.list_local_tracks();
    assert_eq!(local_tracks.len(), TOTAL_TRACKS, "db local track count");
    assert_eq!(
        db.get_cache_stats()
            .get("localCount")
            .and_then(|v| v.as_i64()),
        Some(TOTAL_TRACKS as i64)
    );

    // Verify semantic correctness across every track type
    for t in &local_tracks {
        assert_eq!(
            t.get("storageTier").and_then(|v| v.as_str()),
            Some("local"),
            "storage_tier == 'local' invariant"
        );
        assert_eq!(
            t.get("sourceType").and_then(|v| v.as_str()),
            Some("local")
        );
        let ap = t.get("audioPath").and_then(|v| v.as_str()).unwrap_or("");
        assert!(Path::new(ap).is_file(), "original local file untouched: {}", ap);
        assert!(
            !ap.contains(".hidden_drafts"),
            "hidden directory must be ignored"
        );
    }

    // Verify tagged MP3 with external cover.jpg (album 0, track 0)
    {
        let id0 = canonical_num_id(&corpus.track_paths[0]);
        let t0 = db.get_track_json(id0).expect("track 0 present");
        assert_eq!(t0.get("name").and_then(|v| v.as_str()), Some("Track 01 Signal 0000"));
        assert_eq!(
            t0.pointer("/ar/0/name").and_then(|v| v.as_str()),
            Some("Studio Artist 01")
        );
        assert_eq!(
            t0.pointer("/al/name").and_then(|v| v.as_str()),
            Some("Cassette Session 001")
        );
        assert_eq!(t0.get("trackNo").and_then(|v| v.as_i64()), Some(1));
        assert_eq!(t0.get("discNo").and_then(|v| v.as_str()), Some("1"));
        assert!(t0.get("dt").and_then(|v| v.as_i64()).unwrap_or(0) > 0);
        let (_, cover_bytes) = &corpus.album_ext_covers[&0];
        let expected_pic = format!("otocover://localhost/{:016x}.jpg", fnv1a64(cover_bytes));
        assert_eq!(
            t0.pointer("/al/picUrl").and_then(|v| v.as_str()),
            Some(expected_pic.as_str())
        );
        assert!(db
            .covers_dir
            .join(format!("{:016x}.jpg", fnv1a64(cover_bytes)))
            .is_file());
    }

    // Verify external cover.png (album 40) and folder.jpg (album 65)
    {
        let id40 = canonical_num_id(&corpus.track_paths[40 * TRACKS_PER_ALBUM]);
        let t40 = db.get_track_json(id40).expect("album 40 track");
        let (_, cover_bytes) = &corpus.album_ext_covers[&40];
        let expected_pic = format!("otocover://localhost/{:016x}.png", fnv1a64(cover_bytes));
        assert_eq!(
            t40.pointer("/al/picUrl").and_then(|v| v.as_str()),
            Some(expected_pic.as_str())
        );

        let id65 = canonical_num_id(&corpus.track_paths[65 * TRACKS_PER_ALBUM]);
        let t65 = db.get_track_json(id65).expect("album 65 track");
        let (_, cover_bytes65) = &corpus.album_ext_covers[&65];
        let expected_pic65 = format!("otocover://localhost/{:016x}.jpg", fnv1a64(cover_bytes65));
        assert_eq!(
            t65.pointer("/al/picUrl").and_then(|v| v.as_str()),
            Some(expected_pic65.as_str())
        );
    }

    // Verify embedded cover album (album 80)
    {
        let id80 = canonical_num_id(&corpus.track_paths[80 * TRACKS_PER_ALBUM]);
        let t80 = db.get_track_json(id80).expect("album 80 track");
        let emb_bytes = &corpus.album_emb_covers[&80];
        let expected_pic = format!("otocover://localhost/{:016x}.jpg", fnv1a64(emb_bytes));
        assert_eq!(
            t80.pointer("/al/picUrl").and_then(|v| v.as_str()),
            Some(expected_pic.as_str())
        );
    }

    // Verify coverless album (album 95) falls back to blank cover
    {
        let id95 = canonical_num_id(&corpus.track_paths[95 * TRACKS_PER_ALBUM]);
        let t95 = db.get_track_json(id95).expect("album 95 track");
        assert_eq!(
            t95.pointer("/al/picUrl").and_then(|v| v.as_str()),
            Some("/img/cover-blank.svg")
        );
    }

    // Verify untagged WAV fallback (album 0, track 16)
    {
        let wav_idx = 16;
        let id_wav = canonical_num_id(&corpus.track_paths[wav_idx]);
        let tw = db.get_track_json(id_wav).expect("wav track");
        assert_eq!(
            tw.get("name").and_then(|v| v.as_str()),
            Some("17 - Ambient Tape 0016")
        );
        assert_eq!(
            tw.pointer("/ar/0/name").and_then(|v| v.as_str()),
            Some("Unknown Artist")
        );
        assert_eq!(
            tw.pointer("/al/name").and_then(|v| v.as_str()),
            Some("Local Audio")
        );
    }

    // Verify both sidecar .lrc and embedded lyrics loaded in SQLite
    for (&idx, (_, expected_lrc)) in corpus.sidecar_lrcs.iter().take(20) {
        let tid = canonical_num_id(&corpus.track_paths[idx]);
        let cached = db.get_cached_lyrics(tid).expect("sidecar lrc cached");
        assert_eq!(cached.0, *expected_lrc);
    }
    for (&idx, expected_lrc) in corpus.embedded_lrcs.iter().take(20) {
        let tid = canonical_num_id(&corpus.track_paths[idx]);
        let cached = db.get_cached_lyrics(tid).expect("embedded lrc cached");
        assert_eq!(cached.0, *expected_lrc);
    }

    // Verify FTS5 trigram index & triggers are intact after cold scan
    {
        let (fts_songs, _, _) = db.search_local("Cassette Session 001");
        assert_eq!(
            fts_songs.len(),
            16,
            "FTS5 search after cold scan must find all 16 tagged MP3s in Cassette Session 001"
        );
        let (trigger_count, index_count): (i64, i64) = {
            let conn = db.conn.lock().expect("lock db");
            let tc: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'trigger' AND name IN ('trg_tracks_fts_ai', 'trg_tracks_fts_au', 'trg_tracks_fts_ad')",
                    [],
                    |r| r.get(0),
                )
                .expect("query sqlite_master triggers");
            let ic: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name IN (
                        'idx_tracks_tier_album_order',
                        'idx_tracks_tier_album_nocase',
                        'idx_tracks_tier_size',
                        'idx_tracks_local_audio_path',
                        'idx_tracks_local_scan_fp',
                        'idx_tracks_play_history'
                    )",
                    [],
                    |r| r.get(0),
                )
                .expect("query sqlite_master indexes");
            (tc, ic)
        };
        assert_eq!(trigger_count, 3, "all 3 FTS5 triggers must remain intact after bulk scan");
        assert_eq!(index_count, 6, "all 6 tracks indexes must remain intact after bulk scan");
    }

    let cold_snapshot = snapshot_local_tracks(&db);

    // -------------------------------------------------------------------------
    // 2. Hot rescan (0 changes) — 3 runs to get reliable timing
    // -------------------------------------------------------------------------
    let mut hot0_samples = Vec::new();
    let mut last_hot0: Option<ScanMeasurement> = None;
    for _ in 0..3 {
        let m = measure_scan(&db, &corpus.corpus_root);
        assert_eq!(m.returned_count, TOTAL_TRACKS, "hot rescan 0-change count");
        hot0_samples.push(m.elapsed_ms);
        last_hot0 = Some(m);
    }
    hot0_samples.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let hot0_p50 = hot0_samples[hot0_samples.len() / 2];
    let hot0_last = last_hot0.unwrap();
    println!(
        "[BENCH-B] {:<42} {:>8.2}ms | count={:<4} | commits={:<5} | wal_frames={:<6} | row_changes={} (runs: {:.2}, {:.2}, {:.2}ms)",
        "2) Hot rescan (0 changes, p50)",
        hot0_p50,
        hot0_last.returned_count,
        hot0_last.sqlite_commits,
        hot0_last.wal_frames,
        hot0_last.sqlite_row_changes,
        hot0_samples[0],
        hot0_samples[1],
        hot0_samples[2],
    );
    assert_eq!(
        snapshot_local_tracks(&db),
        cold_snapshot,
        "0-change hot rescan must preserve identical DB state"
    );

    // -------------------------------------------------------------------------
    // 3. Hot rescan (5 modified audio + 2 new files + 1 modified cover.jpg + 1 modified .lrc)
    // -------------------------------------------------------------------------
    let mp3_frames = silent_mp3_frames();

    // 3a. Modify 5 audio files (in albums 1, 2, 3, 4, 5)
    let modified_indices = [20usize, 41, 62, 83, 104];
    for (i, &idx) in modified_indices.iter().enumerate() {
        let p = &corpus.track_paths[idx];
        let new_title = format!("REMASTERED Signal Delta {} #{:04}", i + 1, idx);
        let new_artist = format!("Remaster Engineer {}", i + 1);
        let new_album = format!("Remastered Tape {}", i + 1);
        write_tagged_mp3(
            p,
            &new_title,
            &new_artist,
            &new_album,
            (i + 1) as u32,
            1,
            None,
            None,
            &mp3_frames,
        );
        bump_mtime(p, 5);
    }

    // 3b. Add 2 brand-new audio files (1 MP3 + 1 WAV with sibling .lrc)
    let new_mp3_path = corpus.album_dirs[10].join("99_brand_new_bonus.mp3");
    write_tagged_mp3(
        &new_mp3_path,
        "Brand New Bonus Cut",
        "Fresh Session Artist",
        "Cassette Session 011",
        99,
        1,
        None,
        None,
        &mp3_frames,
    );
    let new_wav_path = corpus.album_dirs[11].join("99 - Brand New Field Recording.wav");
    write_minimal_wav(&new_wav_path, 8_820);
    let new_wav_lrc = new_wav_path.with_extension("lrc");
    fs::write(&new_wav_lrc, "[00:00.50] Brand New Field Lyrics\n").expect("write new wav lrc");

    // 3c. Modify 1 album's shared cover.jpg (album 15 -> affects all 20 tracks in album 15!)
    let cover_mod_album = 15usize;
    let new_cover_bytes = make_synthetic_jpeg(999_999, 72 * 1024);
    let cover_mod_path = corpus.album_dirs[cover_mod_album].join("cover.jpg");
    fs::write(&cover_mod_path, &new_cover_bytes).expect("rewrite cover.jpg");
    bump_mtime(&cover_mod_path, 5);
    let expected_new_cover_url = format!(
        "otocover://localhost/{:016x}.jpg",
        fnv1a64(&new_cover_bytes)
    );

    // 3d. Modify 1 track's sibling .lrc file (pick a sidecar lrc track not in modified_indices or album 15)
    let (&lrc_mod_idx, (lrc_mod_path, _)) = corpus
        .sidecar_lrcs
        .iter()
        .find(|(&idx, _)| !modified_indices.contains(&idx) && idx / TRACKS_PER_ALBUM != cover_mod_album)
        .expect("find sidecar lrc to edit");
    let updated_lrc_text = "[00:03.14] Updated Sidecar Lyric Line After Edit!\n";
    fs::write(lrc_mod_path, updated_lrc_text).expect("rewrite sidecar lrc");
    bump_mtime(lrc_mod_path, 5);

    let hot_delta = measure_scan(&db, &corpus.corpus_root);
    println!(
        "[BENCH-B] {:<42} {:>8.2}ms | count={:<4} | commits={:<5} | wal_frames={:<6} | row_changes={}",
        "3) Hot rescan (5 audio+2 new+1 cov+1 lrc)",
        hot_delta.elapsed_ms,
        hot_delta.returned_count,
        hot_delta.sqlite_commits,
        hot_delta.wal_frames,
        hot_delta.sqlite_row_changes
    );

    assert_eq!(hot_delta.returned_count, TOTAL_TRACKS + 2);
    assert_eq!(db.list_local_tracks().len(), TOTAL_TRACKS + 2);

    // Assert all 5 modified audio files updated in DB AND FTS5
    for (i, &idx) in modified_indices.iter().enumerate() {
        let tid = canonical_num_id(&corpus.track_paths[idx]);
        let tj = db.get_track_json(tid).expect("modified track in db");
        let expected_title = format!("REMASTERED Signal Delta {} #{:04}", i + 1, idx);
        let expected_artist = format!("Remaster Engineer {}", i + 1);
        assert_eq!(
            tj.get("name").and_then(|v| v.as_str()),
            Some(expected_title.as_str()),
            "modified audio title must not be stale"
        );
        assert_eq!(
            tj.pointer("/ar/0/name").and_then(|v| v.as_str()),
            Some(expected_artist.as_str()),
            "modified audio artist must not be stale"
        );
        assert_eq!(
            tj.get("storageTier").and_then(|v| v.as_str()),
            Some("local")
        );
        let (fts_songs, _, _) = db.search_local(&expected_title);
        assert!(
            fts_songs.iter().any(|s| s.get("id").and_then(|v| v.as_i64()) == Some(tid)),
            "FTS5 index must reflect modified local track title"
        );
    }

    // Assert 2 brand-new files indexed properly
    {
        let new_mp3_id = canonical_num_id(&new_mp3_path);
        let tj = db.get_track_json(new_mp3_id).expect("new mp3 indexed");
        assert_eq!(tj.get("name").and_then(|v| v.as_str()), Some("Brand New Bonus Cut"));
        assert_eq!(tj.get("storageTier").and_then(|v| v.as_str()), Some("local"));

        let new_wav_id = canonical_num_id(&new_wav_path);
        let tw = db.get_track_json(new_wav_id).expect("new wav indexed");
        assert_eq!(
            tw.get("name").and_then(|v| v.as_str()),
            Some("99 - Brand New Field Recording")
        );
        let cached = db.get_cached_lyrics(new_wav_id).expect("new wav lrc cached");
        assert!(cached.0.contains("Brand New Field Lyrics"));
    }

    // Assert ALL 20 tracks in album 15 picked up the modified cover.jpg!
    for t_in_album in 0..TRACKS_PER_ALBUM {
        let idx = cover_mod_album * TRACKS_PER_ALBUM + t_in_album;
        let tid = canonical_num_id(&corpus.track_paths[idx]);
        let tj = db.get_track_json(tid).expect("album 15 track");
        assert_eq!(
            tj.pointer("/al/picUrl").and_then(|v| v.as_str()),
            Some(expected_new_cover_url.as_str()),
            "track {} in album {} must reflect modified cover.jpg",
            t_in_album,
            cover_mod_album
        );
    }
    assert!(db
        .covers_dir
        .join(format!("{:016x}.jpg", fnv1a64(&new_cover_bytes)))
        .is_file());

    // Assert unmodified album 0 kept its original cover
    {
        let id0 = canonical_num_id(&corpus.track_paths[0]);
        let t0 = db.get_track_json(id0).expect("album 0 track");
        let (_, orig_bytes) = &corpus.album_ext_covers[&0];
        let orig_url = format!("otocover://localhost/{:016x}.jpg", fnv1a64(orig_bytes));
        assert_eq!(
            t0.pointer("/al/picUrl").and_then(|v| v.as_str()),
            Some(orig_url.as_str())
        );
    }

    // Assert modified sibling .lrc updated in DB
    {
        let tid = canonical_num_id(&corpus.track_paths[lrc_mod_idx]);
        let cached = db.get_cached_lyrics(tid).expect("updated sidecar lrc");
        assert_eq!(
            cached.0, updated_lrc_text,
            "modified sibling .lrc must not be stale"
        );
    }

    // -------------------------------------------------------------------------
    // 4. Edge-case correctness: deleted tracks prune, added/removed cover & added .lrc
    // -------------------------------------------------------------------------
    // 4a. Delete 3 audio files and verify prune_missing_local_tracks + rescan
    for del_idx in [1990usize, 1991, 1992] {
        fs::remove_file(&corpus.track_paths[del_idx]).expect("delete track");
    }
    let pruned = db.prune_missing_local_tracks();
    assert_eq!(pruned, 3, "prune_missing_local_tracks must remove 3 deleted files");

    // 4b. Add a brand-new cover.jpg to coverless album 96
    let added_cover_bytes = make_synthetic_jpeg(777_777, 40 * 1024);
    let added_cover_path = corpus.album_dirs[96].join("cover.jpg");
    fs::write(&added_cover_path, &added_cover_bytes).expect("add cover to album 96");
    let expected_added_cover = format!(
        "otocover://localhost/{:016x}.jpg",
        fnv1a64(&added_cover_bytes)
    );

    // 4c. Remove cover.jpg from album 16 -> tracks must revert to blank cover
    fs::remove_file(corpus.album_dirs[16].join("cover.jpg")).expect("remove cover from album 16");

    // 4d. Add brand-new sidecar .lrc to a track that previously had none (album 20, track 1 -> global 401)
    let added_lrc_idx = 401usize;
    assert!(!corpus.sidecar_lrcs.contains_key(&added_lrc_idx));
    assert!(!corpus.embedded_lrcs.contains_key(&added_lrc_idx));
    let added_lrc_path = corpus.track_paths[added_lrc_idx].with_extension("lrc");
    let added_lrc_text = "[00:05.00] Newly Created Sidecar Lyrics!\n";
    fs::write(&added_lrc_path, added_lrc_text).expect("add new lrc");

    let edge_rescan = measure_scan(&db, &corpus.corpus_root);
    println!(
        "[BENCH-B] {:<42} {:>8.2}ms | count={:<4} | commits={:<5} | wal_frames={:<6} | row_changes={}",
        "4) Edge rescan (prune3+add/rm cov+add lrc)",
        edge_rescan.elapsed_ms,
        edge_rescan.returned_count,
        edge_rescan.sqlite_commits,
        edge_rescan.wal_frames,
        edge_rescan.sqlite_row_changes
    );
    assert_eq!(edge_rescan.returned_count, TOTAL_TRACKS + 2 - 3);
    assert_eq!(db.list_local_tracks().len(), TOTAL_TRACKS + 2 - 3);

    // Check album 96 picked up newly added cover
    let t96 = db
        .get_track_json(canonical_num_id(&corpus.track_paths[96 * TRACKS_PER_ALBUM]))
        .expect("album 96 track");
    assert_eq!(
        t96.pointer("/al/picUrl").and_then(|v| v.as_str()),
        Some(expected_added_cover.as_str()),
        "newly added cover.jpg must be picked up on hot rescan"
    );

    // Check album 16 reverted to blank cover after cover.jpg removal
    let t16 = db
        .get_track_json(canonical_num_id(&corpus.track_paths[16 * TRACKS_PER_ALBUM]))
        .expect("album 16 track");
    assert_eq!(
        t16.pointer("/al/picUrl").and_then(|v| v.as_str()),
        Some("/img/cover-blank.svg"),
        "removed cover.jpg must fall back to blank cover on hot rescan"
    );

    // Check newly added sidecar .lrc picked up
    let cached_added = db
        .get_cached_lyrics(canonical_num_id(&corpus.track_paths[added_lrc_idx]))
        .expect("newly added sidecar .lrc must be picked up");
    assert_eq!(cached_added.0, added_lrc_text);

    println!("===============================================================================\n");
}
