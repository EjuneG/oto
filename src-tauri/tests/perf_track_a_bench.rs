use oto_lib::db::{AlbumItem, ArtistItem, Database, TrackInput, LIKED_PLAYLIST_ID};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

fn percentile(sorted: &[f64], pct: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len() - 1) as f64 * pct).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

fn summarize_ms(label: &str, mut samples_ms: Vec<f64>) -> (f64, f64, f64) {
    samples_ms.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let total: f64 = samples_ms.iter().sum();
    let mean = if samples_ms.is_empty() {
        0.0
    } else {
        total / samples_ms.len() as f64
    };
    let p50 = percentile(&samples_ms, 0.50);
    let p95 = percentile(&samples_ms, 0.95);
    println!(
        "[BENCH-A] {:<44} n={:<3} mean={:>8.3}ms  p50={:>8.3}ms  p95={:>8.3}ms  total={:>9.2}ms",
        label,
        samples_ms.len(),
        mean,
        p50,
        p95,
        total
    );
    (mean, p50, p95)
}

fn canonicalize_value(v: &Value) -> Value {
    match v {
        Value::Object(map) => {
            let mut out = serde_json::Map::new();
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            for k in keys {
                out.insert(k.clone(), canonicalize_value(&map[k]));
            }
            Value::Object(out)
        }
        Value::Array(arr) => Value::Array(arr.iter().map(canonicalize_value).collect()),
        other => other.clone(),
    }
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

fn hash_json(v: &Value) -> String {
    let canon = canonicalize_value(v);
    let s = serde_json::to_string(&canon).unwrap_or_default();
    format!("{:016x}", fnv1a64(s.as_bytes()))
}

struct BenchFixture {
    db: Arc<Database>,
    temp_dir: PathBuf,
    big_playlist_id: i64,
    family_playlist_ids: Vec<i64>,
    me_playlist_ids: Vec<i64>,
    all_track_ids: Vec<i64>,
    extra_track_ids: Vec<i64>,
}

impl Drop for BenchFixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.temp_dir);
    }
}

const ARTISTS_POOL: &[&str] = &[
    "Nujabes",
    "Uyama Hiroto",
    "周杰伦",
    "陈奕迅",
    "宇多田ヒカル",
    "Kendrick Lamar",
    "Daft Punk",
    "坂本龍一",
    "Radiohead",
    "米津玄師",
    "Frank Ocean",
    "方大同",
    "久石譲",
    "Fred again..",
    "Tame Impala",
    "落日飛車",
    "Madvillain",
    "山下達郎",
    "Khruangbin",
    "窦唯",
    "Bill Evans",
    "椎名林檎",
    "Flying Lotus",
    "林忆莲",
    "Autechre",
    "张国荣",
    "Thundercat",
    "青葉市子",
    "Four Tet",
    "草東沒有派對",
];

const ALBUMS_POOL: &[&str] = &[
    "Modal Soul",
    "Metaphorical Music",
    "叶惠美",
    "七里香",
    "First Love",
    "GNX",
    "Discovery",
    "1996",
    "In Rainbows",
    "STRAY SHEEP",
    "Blonde",
    "橙月",
    "Spirited Away OST",
    "Actual Life 3",
    "Currents",
    "Jinji Kikko",
    "Madvillainy",
    "For You",
    "The Universe Smiles Upon You",
    "黑梦",
    "Sunday at the Village Vanguard",
    "無罪モラトリアム",
    "Cosmogramma",
    "盖亚",
    "Amber",
    "宠爱",
    "Drunk",
    "Windswept Adan",
    "There Is Love in You",
    "醜奴兒",
];

const TITLE_PREFIXES: &[&str] = &[
    "Midnight",
    "Feather",
    "晴天",
    "夜曲",
    "Rainy Tokyo",
    "雨夜东京",
    "Velvet Groove",
    "Luv(sic)",
    "Autumn Drift",
    "星尘回响",
    "Deep Work",
    "Aruarian Dance",
    "青花瓷",
    "Solaris",
    "Neon Tape",
    "雾都漫步",
    "Blue Cassette",
    "After Hours",
    "梦境碎片",
    "Analog Heart",
];

fn build_synthetic_fixture(tag: &str) -> BenchFixture {
    let temp_dir = std::env::temp_dir().join(format!(
        "oto-bench-a-{}-{}-{}",
        tag,
        std::process::id(),
        oto_lib::db::now_ms()
    ));
    let _ = fs::create_dir_all(&temp_dir);
    let db = Arc::new(Database::init_at(temp_dir.clone()).expect("init bench db"));

    // Seed 10 local folders
    for f in 0..10 {
        db.add_local_folder(&format!("/music/vault_folder_{}", f));
    }

    let mut all_track_ids = Vec::with_capacity(5000);
    let mut extra_track_ids = Vec::with_capacity(600);

    // Seed 5,000 tracks deterministically using direct SQL in a transaction so fixture setup is fast & deterministic,
    // while keeping exact schema produced by upsert_track.
    // Wait: we use upsert_track semantics via helper inputs for exact fidelity, wrapped in one helper or direct?
    // To guarantee 100% identical schema/triggers/FTS state across baseline and optimized code,
    // let's insert 5,000 tracks via a single transaction OR upsert_track?
    // Calling upsert_track 5,000 times on baseline without batch takes ~10-20s in WAL NORMAL (each is a tx).
    // Let's test! Actually in WAL + synchronous=NORMAL on Linux tmpfs/ext4, 5,000 single-row commits is ~0.2-1.5s!
    // Using real public APIs guarantees triggers & side effects always fire identically.
    let setup_start = Instant::now();
    for i in 0..5000usize {
        let artist_idx = i % ARTISTS_POOL.len();
        let artist2_idx = (i * 7 + 3) % ARTISTS_POOL.len();
        let album_idx = (i / 10) % ALBUMS_POOL.len();
        let prefix = TITLE_PREFIXES[i % TITLE_PREFIXES.len()];
        let folder_idx = i % 10;

        let (storage_tier, source_type, audio_path, file_size) = if i < 3000 {
            (
                "local",
                "local",
                Some(format!(
                    "/music/vault_folder_{}/album_{:03}/track_{:04}.flac",
                    folder_idx, album_idx, i
                )),
                Some(25_000_000 + (i as i64 % 5_000_000)),
            )
        } else if i < 4500 {
            (
                "library",
                "yt",
                Some(format!("/fake/library/{}.m4a", 100_000 + i)),
                Some(3_500_000 + (i as i64 % 1_000_000)),
            )
        } else {
            (
                "cache",
                "yt",
                Some(format!("/fake/cache/{}.m4a", 100_000 + i)),
                Some(3_200_000 + (i as i64 % 800_000)),
            )
        };

        let mut artists = vec![ArtistItem {
            id: json!(format!("local:artist:{}", ARTISTS_POOL[artist_idx])),
            name: ARTISTS_POOL[artist_idx].to_string(),
        }];
        if i % 4 == 0 && artist2_idx != artist_idx {
            artists.push(ArtistItem {
                id: json!(format!("local:artist:{}", ARTISTS_POOL[artist2_idx])),
                name: ARTISTS_POOL[artist2_idx].to_string(),
            });
        }

        // Inject a few very specific unique titles for high-precision search assertions
        let name = match i {
            42 => "Starlight Express 特别版".to_string(),
            123 => "Nujabes Tribute: Feather Remix".to_string(),
            777 => "雨夜东京漫步 2026".to_string(),
            1234 => "晴天 (Live at Tokyo)".to_string(),
            2048 => "Quantum Cassette Tape".to_string(),
            _ => format!("{} Pt.{} #{:04}", prefix, (i % 12) + 1, i),
        };

        let album_name = format!("{} Vol.{}", ALBUMS_POOL[album_idx], (i / 300) + 1);
        let pic_url = format!("otocover://localhost/cover_{:03}.jpg", album_idx);

        let track = TrackInput {
            id: format!("{}", 100_000 + i),
            name,
            dt: 165_000 + ((i as i64 % 180) * 1000),
            artists,
            album: Some(AlbumItem {
                id: json!(format!("local:album:{}::{}", album_name, ARTISTS_POOL[artist_idx])),
                name: album_name,
                pic_url,
            }),
            source_url: if source_type == "yt" {
                Some(format!("https://music.youtube.com/watch?v=vid{:06}", i))
            } else {
                None
            },
            source_type: Some(source_type.to_string()),
            track_no: Some(((i % 15) + 1) as i64),
            disc_no: Some(format!("{}", (i % 2) + 1)),
            audio_path,
            storage_tier: Some(storage_tier.to_string()),
            file_size,
        };

        let nid = db.upsert_track(&track).expect("upsert fixture track");
        all_track_ids.push(nid);
    }

    // Extra 500 tracks for batch playlist-add benchmarks (indices 4500..5000 reused or new ids)
    for i in 0..500usize {
        let track = TrackInput {
            id: format!("{}", 200_000 + i),
            name: format!("Batch Track {:03}", i),
            dt: 200_000,
            artists: vec![ArtistItem {
                id: json!("local:artist:BatchArtist"),
                name: "BatchArtist".into(),
            }],
            album: Some(AlbumItem {
                id: json!("local:album:BatchAlbum::BatchArtist"),
                name: "BatchAlbum".into(),
                pic_url: "otocover://localhost/batch.jpg".into(),
            }),
            source_url: None,
            source_type: Some("yt".into()),
            track_no: Some((i % 20 + 1) as i64),
            disc_no: Some("1".into()),
            audio_path: None,
            storage_tier: Some("none".into()),
            file_size: None,
        };
        extra_track_ids.push(db.upsert_track(&track).expect("upsert extra track"));
    }

    // Seed play counts & timestamps deterministically via SQL so timestamps are reproducible
    {
        let mut conn = db.conn.lock().expect("lock conn");
        let tx = conn.transaction().expect("begin seed tx");
        for (idx, &tid) in all_track_ids.iter().enumerate() {
            if idx % 5 == 0 {
                let plays = (idx % 25 + 1) as i64;
                let last_played = 1_700_000_000_000i64 + (idx as i64) * 1000;
                tx.execute(
                    "UPDATE tracks SET play_count = ?1, last_played_at = ?2 WHERE num_id = ?3",
                    rusqlite::params![plays, last_played, tid],
                )
                .unwrap();
            }
        }

        // Seed Liked Songs (Playlist #1) with 300 tracks
        for (idx, &tid) in all_track_ids[0..300].iter().enumerate() {
            let ts = 1_700_000_000_000i64 + (idx as i64) * 100;
            tx.execute(
                "INSERT OR REPLACE INTO liked_songs (num_id, added_at) VALUES (?1, ?2)",
                rusqlite::params![tid, ts],
            )
            .unwrap();
            tx.execute(
                "INSERT OR REPLACE INTO playlist_tracks (playlist_id, num_id, position, added_at) VALUES (?1, ?2, 0, ?3)",
                rusqlite::params![LIKED_PLAYLIST_ID, tid, ts],
            )
            .unwrap();
        }
        tx.commit().unwrap();
    }

    // Seed 29 more playlists (total 30 including Liked #1):
    // - 1 big playlist with 1,000 tracks
    // - 24 regular "me" playlists (60..160 tracks each)
    // - 4 "family" playlists (80 tracks each)
    let big_playlist_id = db
        .create_playlist_with_owner(
            "Deep Work · 专注千首大合集",
            "千首纯器乐与深夜电子集合",
            "",
            "me",
        )
        .expect("create big playlist");

    let mut me_playlist_ids = vec![LIKED_PLAYLIST_ID, big_playlist_id];
    let mut family_playlist_ids = Vec::new();

    {
        let mut conn = db.conn.lock().expect("lock conn");
        let tx = conn.transaction().expect("tx big playlist");
        for (pos, &tid) in all_track_ids[0..1000].iter().enumerate() {
            let ts = 1_700_010_000_000i64 + (pos as i64);
            tx.execute(
                "INSERT OR IGNORE INTO playlist_tracks (playlist_id, num_id, position, added_at) VALUES (?1, ?2, ?3, ?4)",
                rusqlite::params![big_playlist_id, tid, pos as i64, ts],
            )
            .unwrap();
        }
        tx.commit().unwrap();
    }

    let playlist_themes = [
        ("After Hours 午夜漫游", "深夜雨夜迷幻氛围"),
        ("Lullaby 睡前八音盒", "助眠梦境暖牛奶"),
        ("UKG Bounce Club", "groove funk dance 2-step"),
        ("Coding Flow 专注心流", "lo-fi instrumental soundtrack"),
        ("City Pop Drive", "山下達郎 东京夜景"),
        ("Jazz Hop Archive", "Nujabes Uyama Hiroto"),
    ];

    for p in 0..24usize {
        let (title_base, desc) = playlist_themes[p % playlist_themes.len()];
        let pid = db
            .create_playlist_with_owner(&format!("{} #{}", title_base, p + 1), desc, "", "me")
            .expect("create me playlist");
        me_playlist_ids.push(pid);
        let start = (p * 137) % 3500;
        let len = 60 + (p % 6) * 20;
        let mut conn = db.conn.lock().expect("lock");
        let tx = conn.transaction().expect("tx");
        for pos in 0..len {
            let tid = all_track_ids[(start + pos) % 4500];
            let ts = 1_700_020_000_000i64 + (p as i64) * 1000 + (pos as i64);
            tx.execute(
                "INSERT OR IGNORE INTO playlist_tracks (playlist_id, num_id, position, added_at) VALUES (?1, ?2, ?3, ?4)",
                rusqlite::params![pid, tid, pos as i64, ts],
            )
            .unwrap();
        }
        tx.commit().unwrap();
    }

    for f in 0..4usize {
        let pid = db
            .create_playlist_with_owner(&format!("Family Tape #{}", f + 1), "客厅公放", "", "family")
            .expect("create family playlist");
        family_playlist_ids.push(pid);
        let start = 4000 + f * 100;
        let mut conn = db.conn.lock().expect("lock");
        let tx = conn.transaction().expect("tx");
        for pos in 0..80usize {
            let tid = all_track_ids[(start + pos) % all_track_ids.len()];
            let ts = 1_700_030_000_000i64 + (f as i64) * 1000 + (pos as i64);
            tx.execute(
                "INSERT OR IGNORE INTO playlist_tracks (playlist_id, num_id, position, added_at) VALUES (?1, ?2, ?3, ?4)",
                rusqlite::params![pid, tid, pos as i64, ts],
            )
            .unwrap();
        }
        tx.commit().unwrap();
    }

    // Normalize deterministic timestamps on playlists so snapshot hashes are stable across runs
    {
        let mut conn = db.conn.lock().expect("lock");
        let tx = conn.transaction().expect("tx");
        tx.execute(
            "UPDATE playlists SET created_at = 1700000000000 + id * 1000, updated_at = 1700000000000 + id * 1000, last_played_at = 1700050000000 + id * 500",
            [],
        )
        .unwrap();
        tx.commit().unwrap();
    }

    // Seed 20 saved albums
    for a in 0..20usize {
        let aid = format!("ytm:MPREb_SAVED_{:02}", a);
        let album_obj = json!({
            "id": aid,
            "name": format!("Saved Album {:02}", a),
            "picUrl": format!("otocover://localhost/saved_{:02}.jpg", a),
            "size": 10 + a,
            "artist": {
                "id": format!("ytm:UC_SAVED_{:02}", a),
                "name": ARTISTS_POOL[a % ARTISTS_POOL.len()]
            }
        });
        db.save_album(&aid, &album_obj, true);
    }

    println!(
        "[SETUP-A] Built 5,000 tracks + 30 playlists fixture in {:.2}ms",
        setup_start.elapsed().as_secs_f64() * 1000.0
    );

    BenchFixture {
        db,
        temp_dir,
        big_playlist_id,
        family_playlist_ids,
        me_playlist_ids,
        all_track_ids,
        extra_track_ids,
    }
}

#[test]
#[ignore = "heavy perf benchmark; run with `cargo test --release --test perf_track_a_bench -- --ignored --nocapture`"]
fn bench_track_a_suite() {
    let fixture = build_synthetic_fixture("suite");
    let db = &fixture.db;

    println!("================================================================================");
    println!("  Oto Track A Benchmark Suite (5,000 tracks / 3,000 local / 30 playlists / 1k big)");
    println!("================================================================================");

    // -------------------------------------------------------------------------
    // 1. get_playlist_detail(1,000-track big playlist)
    // -------------------------------------------------------------------------
    let detail_first = db
        .get_playlist_detail(fixture.big_playlist_id)
        .expect("big playlist detail");
    assert_eq!(
        detail_first
            .pointer("/playlist/trackCount")
            .and_then(|v| v.as_u64()),
        Some(1000)
    );
    assert_eq!(
        detail_first
            .pointer("/playlist/tracks")
            .and_then(|v| v.as_array())
            .map(|a| a.len()),
        Some(1000)
    );
    assert_eq!(
        detail_first
            .pointer("/playlist/trackIds")
            .and_then(|v| v.as_array())
            .map(|a| a.len()),
        Some(1000)
    );
    assert_eq!(
        detail_first
            .pointer("/privileges")
            .and_then(|v| v.as_array())
            .map(|a| a.len()),
        Some(1000)
    );
    let detail_hash = hash_json(&detail_first);

    let mut samples = Vec::with_capacity(20);
    for _ in 0..20 {
        let t0 = Instant::now();
        let d = db.get_playlist_detail(fixture.big_playlist_id).unwrap();
        samples.push(t0.elapsed().as_secs_f64() * 1000.0);
        assert_eq!(
            d.pointer("/playlist/trackCount").and_then(|v| v.as_u64()),
            Some(1000)
        );
    }
    summarize_ms("A1: get_playlist_detail (1,000 tracks)", samples);

    // -------------------------------------------------------------------------
    // 2. list_playlists_filtered(Some("me")) — cold & warm
    // -------------------------------------------------------------------------
    let t_cold = Instant::now();
    let lists_cold = db.list_playlists_filtered(Some("me"));
    let cold_ms = t_cold.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(lists_cold.len(), fixture.me_playlist_ids.len());
    let lists_hash = hash_json(&Value::Array(lists_cold.clone()));
    println!(
        "[BENCH-A] {:<44} n=1   cold={:>8.3}ms",
        "A2a: list_playlists_filtered (cold)", cold_ms
    );

    let mut samples = Vec::with_capacity(20);
    for _ in 0..20 {
        let t0 = Instant::now();
        let l = db.list_playlists_filtered(Some("me"));
        samples.push(t0.elapsed().as_secs_f64() * 1000.0);
        assert_eq!(l.len(), fixture.me_playlist_ids.len());
    }
    summarize_ms("A2b: list_playlists_filtered (warm)", samples);

    // -------------------------------------------------------------------------
    // 3. search_local (English >=3, Chinese >=3, Short 1-2 chars)
    // -------------------------------------------------------------------------
    let en_queries = ["nujabes", "quantum", "starlight", "feather", "radiohead"];
    let mut en_counts = BTreeMap::new();
    let mut samples = Vec::with_capacity(30);
    for i in 0..30 {
        let q = en_queries[i % en_queries.len()];
        let t0 = Instant::now();
        let (songs, albums, artists) = db.search_local(q);
        samples.push(t0.elapsed().as_secs_f64() * 1000.0);
        en_counts.insert(q, (songs.len(), albums.len(), artists.len()));
    }
    summarize_ms("A3a: search_local (EN >=3 chars)", samples);

    let zh_queries = ["周杰伦", "雨夜东京", "陈奕迅", "青花瓷", "坂本龍一"];
    let mut zh_counts = BTreeMap::new();
    let mut samples = Vec::with_capacity(30);
    for i in 0..30 {
        let q = zh_queries[i % zh_queries.len()];
        let t0 = Instant::now();
        let (songs, albums, artists) = db.search_local(q);
        samples.push(t0.elapsed().as_secs_f64() * 1000.0);
        zh_counts.insert(q, (songs.len(), albums.len(), artists.len()));
    }
    summarize_ms("A3b: search_local (ZH >=3 chars)", samples);

    let short_queries = ["晴天", "夜", "gn", "方"];
    let mut short_counts = BTreeMap::new();
    let mut samples = Vec::with_capacity(20);
    for i in 0..20 {
        let q = short_queries[i % short_queries.len()];
        let t0 = Instant::now();
        let (songs, albums, artists) = db.search_local(q);
        samples.push(t0.elapsed().as_secs_f64() * 1000.0);
        short_counts.insert(q, (songs.len(), albums.len(), artists.len()));
    }
    summarize_ms("A3c: search_local (short 1-2 chars)", samples);

    let selective_queries = ["starlight", "quantum", "特别版", "极光", "tribute"];
    let mut samples = Vec::with_capacity(30);
    for i in 0..30 {
        let q = selective_queries[i % selective_queries.len()];
        let t0 = Instant::now();
        let (_songs, _albums, _artists) = db.search_local(q);
        samples.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    summarize_ms("A3d: search_local (selective 0-2 hits)", samples);

    // -------------------------------------------------------------------------
    // 4. Other hot library queries
    // -------------------------------------------------------------------------
    let mut samples = Vec::with_capacity(10);
    let mut local_count = 0usize;
    for _ in 0..10 {
        let t0 = Instant::now();
        let list = db.list_local_tracks();
        samples.push(t0.elapsed().as_secs_f64() * 1000.0);
        local_count = list.len();
    }
    assert_eq!(local_count, 3000);
    summarize_ms("A4a: list_local_tracks (3,000 tracks)", samples);

    let mut samples = Vec::with_capacity(20);
    let mut hist_hash = String::new();
    for _ in 0..20 {
        let t0 = Instant::now();
        let h = db.get_play_history(100);
        samples.push(t0.elapsed().as_secs_f64() * 1000.0);
        assert_eq!(h.len(), 100);
        if hist_hash.is_empty() {
            hist_hash = hash_json(&Value::Array(h));
        }
    }
    summarize_ms("A4b: get_play_history (limit 100)", samples);

    let mut samples = Vec::with_capacity(10);
    let mut albums_hash = String::new();
    for _ in 0..10 {
        let t0 = Instant::now();
        let a = db.list_library_albums();
        samples.push(t0.elapsed().as_secs_f64() * 1000.0);
        if albums_hash.is_empty() {
            albums_hash = hash_json(&Value::Array(a));
        }
    }
    summarize_ms("A4c: list_library_albums", samples);

    let mut samples = Vec::with_capacity(10);
    let mut artists_hash = String::new();
    for _ in 0..10 {
        let t0 = Instant::now();
        let a = db.list_library_artists();
        samples.push(t0.elapsed().as_secs_f64() * 1000.0);
        if artists_hash.is_empty() {
            artists_hash = hash_json(&Value::Array(a));
        }
    }
    summarize_ms("A4d: list_library_artists", samples);

    let mut samples = Vec::with_capacity(20);
    for _ in 0..20 {
        let t0 = Instant::now();
        let (songs, albums) = db.get_local_artist_songs_and_albums("Nujabes");
        samples.push(t0.elapsed().as_secs_f64() * 1000.0);
        assert!(!songs.is_empty() && !albums.is_empty());
    }
    summarize_ms("A4e: get_local_artist_songs_and_albums", samples);

    let mut samples = Vec::with_capacity(20);
    for _ in 0..20 {
        let t0 = Instant::now();
        let res = db.get_local_album_detail("Modal Soul Vol.1", Some("Nujabes"));
        samples.push(t0.elapsed().as_secs_f64() * 1000.0);
        assert!(res.is_some());
    }
    summarize_ms("A4f: get_local_album_detail", samples);

    let mut samples = Vec::with_capacity(50);
    let mut stats_hash = String::new();
    for _ in 0..50 {
        let t0 = Instant::now();
        let st = db.get_cache_stats();
        samples.push(t0.elapsed().as_secs_f64() * 1000.0);
        if stats_hash.is_empty() {
            stats_hash = hash_json(&st);
        }
    }
    summarize_ms("A4g: get_cache_stats", samples);

    // -------------------------------------------------------------------------
    // 5. Concurrent reads (4 threads x 10 iterations) — run BEFORE destructive A5b
    // -------------------------------------------------------------------------
    let t0 = Instant::now();
    let mut handles = Vec::new();
    for worker in 0..4usize {
        let db_c = Arc::clone(db);
        let big_pid = fixture.big_playlist_id;
        handles.push(std::thread::spawn(move || {
            for i in 0..10 {
                match (worker + i) % 4 {
                    0 => {
                        let d = db_c.get_playlist_detail(big_pid).unwrap();
                        assert_eq!(
                            d.pointer("/playlist/trackCount").and_then(|v| v.as_u64()),
                            Some(1000)
                        );
                    }
                    1 => {
                        let l = db_c.list_playlists_filtered(Some("me"));
                        assert!(!l.is_empty());
                    }
                    2 => {
                        let (s, _, _) = db_c.search_local("nujabes");
                        assert!(!s.is_empty());
                    }
                    _ => {
                        let h = db_c.get_play_history(50);
                        assert_eq!(h.len(), 50);
                    }
                }
            }
        }));
    }
    for h in handles {
        h.join().expect("worker join");
    }
    let conc_ms = t0.elapsed().as_secs_f64() * 1000.0;
    println!(
        "[BENCH-A] {:<44} n=4x10 wall={:>8.3}ms",
        "A6: concurrent mixed reads (4 threads)", conc_ms
    );

    // -------------------------------------------------------------------------
    // 6. Batch write operations (500 tracks)
    // -------------------------------------------------------------------------
    let mut samples = Vec::with_capacity(5);
    for round in 0..5 {
        let pid = db
            .create_playlist(&format!("Batch Add Bench {}", round), "", "")
            .unwrap();
        let t0 = Instant::now();
        let added = db
            .add_tracks_to_playlist_ordered(pid, &fixture.extra_track_ids)
            .unwrap();
        samples.push(t0.elapsed().as_secs_f64() * 1000.0);
        assert_eq!(added, 500);
        let _ = db.delete_playlist(pid);
    }
    summarize_ms("A5a: add_tracks_to_playlist_ordered (500)", samples);

    // Batch upsert 500 new local tracks
    let import_batch: Vec<TrackInput> = (0..500usize)
        .map(|i| TrackInput {
            id: format!("{}", 300_000 + i),
            name: format!("Imported Track {:03}", i),
            dt: 195_000,
            artists: vec![ArtistItem {
                id: json!(format!("local:artist:Importer{}", i % 10)),
                name: format!("Importer{}", i % 10),
            }],
            album: Some(AlbumItem {
                id: json!(format!("local:album:ImportVol{}::Importer{}", i % 5, i % 10)),
                name: format!("ImportVol{}", i % 5),
                pic_url: "otocover://localhost/import.jpg".into(),
            }),
            source_url: None,
            source_type: Some("local".into()),
            track_no: Some((i % 20 + 1) as i64),
            disc_no: Some("1".into()),
            audio_path: Some(format!("/music/import_batch/t_{:03}.flac", i)),
            storage_tier: Some("local".into()),
            file_size: Some(20_000_000),
        })
        .collect();
    let t0 = Instant::now();
    let batch_ids = db.upsert_tracks_batch(&import_batch).unwrap();
    let import_batch_ms = t0.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(batch_ids.len(), 500);
    println!(
        "[BENCH-A] {:<44} n=1   elapsed={:>8.3}ms",
        "A5c: import 500 tracks (upsert_tracks_batch)", import_batch_ms
    );

    // Remove 1 local folder (300 local tracks)
    let t0 = Instant::now();
    let removed = db.remove_local_folder_tracks("/music/vault_folder_9");
    let remove_ms = t0.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(removed, 300);
    println!(
        "[BENCH-A] {:<44} n=1   elapsed={:>8.3}ms  removed={}",
        "A5b: remove_local_folder_tracks (300)", remove_ms, removed
    );

    println!("--------------------------------------------------------------------------------");
    println!("[SNAPSHOT] detail_hash  = {}", detail_hash);
    println!("[SNAPSHOT] lists_hash   = {}", lists_hash);
    println!("[SNAPSHOT] hist_hash    = {}", hist_hash);
    println!("[SNAPSHOT] albums_hash  = {}", albums_hash);
    println!("[SNAPSHOT] artists_hash = {}", artists_hash);
    println!("[SNAPSHOT] stats_hash   = {}", stats_hash);
    println!("[SNAPSHOT] en_counts    = {:?}", en_counts);
    println!("[SNAPSHOT] zh_counts    = {:?}", zh_counts);
    println!("[SNAPSHOT] short_counts = {:?}", short_counts);
    println!("================================================================================");

    // Suppress unused field warnings
    assert!(!fixture.family_playlist_ids.is_empty());
    assert_eq!(fixture.all_track_ids.len(), 5000);
}

#[test]
fn test_track_a_semantic_correctness() {
    let fixture = build_synthetic_fixture("semantic");
    let db = &fixture.db;

    // 1. Verify search_local exact match counts against brute-force reference on list_local_tracks
    let all_local = db.list_local_tracks();
    assert_eq!(all_local.len(), 3000);

    for kw in [
        "nujabes",
        "starlight",
        "quantum",
        "周杰伦",
        "雨夜东京",
        "晴天",
        "夜",
        "gn",
        "vol.2",
        "特别版",
        "NON_EXISTENT_XYZ_999",
    ] {
        let kw_lower = kw.trim().to_lowercase();
        let (songs, albums, artists) = db.search_local(kw);

        let mut expected_song_ids = Vec::new();
        let mut expected_albums = BTreeSet::new();
        let mut expected_artists = BTreeSet::new();
        for s in &all_local {
            let title = s.get("name").and_then(|v| v.as_str()).unwrap_or("").to_lowercase();
            let al_name = s.pointer("/al/name").and_then(|v| v.as_str()).unwrap_or("");
            let mut ar_hit = false;
            if let Some(arr) = s.get("ar").and_then(|v| v.as_array()) {
                for a in arr {
                    let an = a.get("name").and_then(|v| v.as_str()).unwrap_or("");
                    if an.to_lowercase().contains(&kw_lower) {
                        ar_hit = true;
                        expected_artists.insert(an.to_string());
                    }
                }
            }
            let al_hit = al_name.to_lowercase().contains(&kw_lower);
            if al_hit {
                expected_albums.insert(al_name.to_string());
            }
            if title.contains(&kw_lower) || ar_hit || al_hit {
                expected_song_ids.push(s.get("id").and_then(|v| v.as_i64()).unwrap());
            }
        }

        let got_song_ids: Vec<i64> = songs
            .iter()
            .map(|s| s.get("id").and_then(|v| v.as_i64()).unwrap())
            .collect();
        let got_albums: BTreeSet<String> = albums
            .iter()
            .map(|a| a.get("name").and_then(|v| v.as_str()).unwrap().to_string())
            .collect();
        let got_artists: BTreeSet<String> = artists
            .iter()
            .map(|a| a.get("name").and_then(|v| v.as_str()).unwrap().to_string())
            .collect();

        assert_eq!(
            got_song_ids, expected_song_ids,
            "search_local song IDs/order mismatch for kw={:?}",
            kw
        );
        assert_eq!(
            got_albums, expected_albums,
            "search_local albums mismatch for kw={:?}",
            kw
        );
        assert_eq!(
            got_artists, expected_artists,
            "search_local artists mismatch for kw={:?}",
            kw
        );
    }

    // 2. Verify live mutation updates FTS & playlist summaries immediately (including direct SQL writes!)
    let fresh_id = db
        .upsert_track(&TrackInput {
            id: "999991".into(),
            name: "Ephemeral Horizon 极光测试".into(),
            dt: 215_000,
            artists: vec![ArtistItem {
                id: json!("local:artist:AuroraTest"),
                name: "AuroraTest".into(),
            }],
            album: Some(AlbumItem {
                id: json!("local:album:PolarNight::AuroraTest"),
                name: "PolarNight".into(),
                pic_url: "otocover://localhost/polar.jpg".into(),
            }),
            source_url: None,
            source_type: Some("local".into()),
            track_no: Some(1),
            disc_no: Some("1".into()),
            audio_path: Some("/music/vault_folder_0/polar.flac".into()),
            storage_tier: Some("local".into()),
            file_size: Some(12_345_678),
        })
        .unwrap();

    let (hits, _, _) = db.search_local("极光测试");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].get("id").and_then(|v| v.as_i64()), Some(fresh_id));

    let (hits_en, _, _) = db.search_local("auroratest");
    assert_eq!(hits_en.len(), 1);

    // Add to playlist and ensure list_playlists_filtered reflects it immediately
    let target_pid = fixture.me_playlist_ids[2];
    let before_count = db
        .list_playlists_filtered(Some("me"))
        .into_iter()
        .find(|p| p.get("id").and_then(|v| v.as_i64()) == Some(target_pid))
        .and_then(|p| p.get("trackCount").and_then(|v| v.as_i64()))
        .unwrap();

    db.add_track_to_playlist(target_pid, fresh_id).unwrap();
    let after_entry = db
        .list_playlists_filtered(Some("me"))
        .into_iter()
        .find(|p| p.get("id").and_then(|v| v.as_i64()) == Some(target_pid))
        .unwrap();
    assert_eq!(
        after_entry.get("trackCount").and_then(|v| v.as_i64()),
        Some(before_count + 1)
    );
    assert!(after_entry
        .get("searchIndex")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .contains("ephemeral horizon 极光测试"));

    // Delete via direct SQL (simulating external process / legacy tests) -> triggers must keep FTS & summaries coherent
    {
        let conn = db.conn.lock().unwrap();
        conn.execute(
            "DELETE FROM tracks WHERE num_id = ?1",
            rusqlite::params![fresh_id],
        )
        .unwrap();
    }
    let (hits_after_del, _, _) = db.search_local("极光测试");
    assert!(hits_after_del.is_empty(), "FTS must reflect direct DELETE");

    let after_del_count = db
        .list_playlists_filtered(Some("me"))
        .into_iter()
        .find(|p| p.get("id").and_then(|v| v.as_i64()) == Some(target_pid))
        .and_then(|p| p.get("trackCount").and_then(|v| v.as_i64()))
        .unwrap();
    assert_eq!(
        after_del_count, before_count,
        "Playlist summary must reflect direct track DELETE"
    );
}

#[test]
fn test_track_a_query_plans() {
    let fixture = build_synthetic_fixture("plans");
    let db = &fixture.db;
    let pid = fixture.big_playlist_id;
    let conn = db.conn.lock().unwrap();

    let explain = |sql: &str, bind_pid: bool| -> Vec<String> {
        let mut stmt = conn.prepare(sql).unwrap();
        if bind_pid {
            stmt.query_map(rusqlite::params![pid], |r| r.get::<_, String>(3))
                .unwrap()
                .filter_map(Result::ok)
                .collect()
        } else {
            stmt.query_map([], |r| r.get::<_, String>(3))
                .unwrap()
                .filter_map(Result::ok)
                .collect()
        }
    };

    let detail_plan = explain(
        "EXPLAIN QUERY PLAN SELECT pt.num_id, t.num_id FROM playlist_tracks pt LEFT JOIN tracks t ON t.num_id = pt.num_id WHERE pt.playlist_id = ?1 ORDER BY pt.position ASC, pt.added_at ASC",
        true,
    );
    assert!(
        detail_plan.iter().any(|l| l.contains("idx_playlist_tracks_pid_pos")),
        "get_playlist_detail must use idx_playlist_tracks_pid_pos: {:?}",
        detail_plan
    );
    assert!(
        !detail_plan.iter().any(|l| l.contains("TEMP B-TREE")),
        "get_playlist_detail must avoid temp B-tree sort: {:?}",
        detail_plan
    );

    let fts_plan = explain(
        "EXPLAIN QUERY PLAN SELECT t.num_id FROM tracks_fts f CROSS JOIN tracks t ON t.num_id = f.rowid WHERE tracks_fts MATCH '\"nujabes\"' AND t.storage_tier = 'local' ORDER BY t.album_json, t.disc_no, t.track_no, t.name",
        false,
    );
    assert!(
        fts_plan.first().map(|l| l.contains("VIRTUAL TABLE")).unwrap_or(false),
        "search_local FTS5 must drive from virtual table first: {:?}",
        fts_plan
    );

    let album_plan = explain(
        "EXPLAIN QUERY PLAN SELECT num_id FROM tracks WHERE storage_tier = 'local' AND search_album COLLATE NOCASE = 'Modal Soul Vol.1' ORDER BY +album_json, disc_no, track_no, name",
        false,
    );
    assert!(
        album_plan.iter().any(|l| l.contains("idx_tracks_tier_album_nocase")),
        "get_local_album_detail must use idx_tracks_tier_album_nocase: {:?}",
        album_plan
    );

    let stats_plan = explain(
        "EXPLAIN QUERY PLAN SELECT storage_tier, COALESCE(SUM(file_size), 0), COUNT(*) FROM tracks WHERE storage_tier IN ('cache', 'library', 'local') GROUP BY storage_tier",
        false,
    );
    assert!(
        stats_plan.iter().any(|l| l.contains("COVERING INDEX idx_tracks_tier_size")),
        "get_cache_stats must use covering index idx_tracks_tier_size: {:?}",
        stats_plan
    );
}
