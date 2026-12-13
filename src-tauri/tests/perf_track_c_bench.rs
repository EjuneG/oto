use oto_lib::audio::SymphoniaSource;
use oto_lib::db::{AlbumItem, ArtistItem, Database, TrackInput};
use oto_lib::{providers, ytdlp};
use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

static ENV_LOCK: Mutex<()> = Mutex::new(());

fn percentile(sorted: &[f64], pct: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len() - 1) as f64 * pct).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

fn summarize_ms(label: &str, mut samples_ms: Vec<f64>) {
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
        "[BENCH] {:<40} n={:<3} mean={:>8.3}ms  p50={:>8.3}ms  p95={:>8.3}ms  total={:>9.2}ms",
        label,
        samples_ms.len(),
        mean,
        p50,
        p95,
        total
    );
}

fn collect_real_m4a_samples(max_count: usize) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Some(base) = dirs::data_local_dir() else {
        return out;
    };
    for sub in ["oto/audio/cache", "oto/audio/library"] {
        let dir = base.join(sub);
        if let Ok(entries) = fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) == Some("m4a") {
                    if let Ok(meta) = fs::metadata(&path) {
                        if meta.len() >= 50_000 {
                            out.push(path);
                            if out.len() >= max_count {
                                return out;
                            }
                        }
                    }
                }
            }
        }
    }
    out
}

fn with_temp_db<F, R>(tag: &str, f: F) -> R
where
    F: FnOnce(Database, PathBuf) -> R,
{
    let _guard = ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let temp_dir = std::env::temp_dir().join(format!(
        "oto-bench-{}-{}-{}",
        tag,
        std::process::id(),
        oto_lib::db::now_ms()
    ));
    let _ = fs::create_dir_all(&temp_dir);
    let prev = std::env::var_os("OTO_DATA_DIR");
    std::env::set_var("OTO_DATA_DIR", &temp_dir);
    let db = Database::init_at(temp_dir.clone()).expect("init temp bench db");
    let result = f(db, temp_dir.clone());
    match prev {
        Some(v) => std::env::set_var("OTO_DATA_DIR", v),
        None => std::env::remove_var("OTO_DATA_DIR"),
    }
    let _ = fs::remove_dir_all(&temp_dir);
    result
}

fn make_track(
    id: &str,
    name: &str,
    artist: &str,
    source_type: &str,
    source_url: Option<&str>,
    dt: i64,
    audio_path: Option<&Path>,
    storage_tier: Option<&str>,
) -> TrackInput {
    TrackInput {
        id: id.to_string(),
        name: name.to_string(),
        dt,
        artists: vec![ArtistItem {
            id: json!(0),
            name: artist.to_string(),
        }],
        album: Some(AlbumItem {
            id: json!(0),
            name: "Bench Album".to_string(),
            pic_url: "/img/cover-blank.svg".to_string(),
        }),
        source_url: source_url.map(|s| s.to_string()),
        source_type: Some(source_type.to_string()),
        track_no: None,
        disc_no: None,
        audio_path: audio_path.map(|p| p.to_string_lossy().to_string()),
        storage_tier: storage_tier.map(|s| s.to_string()),
        file_size: audio_path.and_then(|p| fs::metadata(p).ok().map(|m| m.len() as i64)),
    }
}

/// C0/C1 Offline Benchmark: probe + proxy + reqwest client creation overhead
#[test]
fn bench_c1_probe_and_client() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();

    rt.block_on(async {
        let mut samples = Vec::with_capacity(20);
        for _ in 0..20 {
            let t0 = Instant::now();
            let _ytdlp = ytdlp::find_ytdlp(None).await;
            let _ffmpeg = ytdlp::find_ffmpeg().await;
            let proxy = ytdlp::resolve_proxy(None).await;
            let _client = providers::build_client(proxy.as_deref());
            samples.push(t0.elapsed().as_secs_f64() * 1000.0);
        }
        summarize_ms("C1 probe(ytdlp+ffmpeg+proxy)+client x20", samples);
    });
}

/// C0/C1/C3 Offline Benchmark: cached resolve_track_audio + Symphonia load + Seek
#[test]
fn bench_c2_cached_resolve_and_seek() {
    let samples_files = collect_real_m4a_samples(10);
    if samples_files.is_empty() {
        println!("[BENCH] skipped bench_c2_cached_resolve_and_seek: no local m4a samples");
        return;
    }

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();

    with_temp_db("c2", |db, _| {
        let tracks: Vec<TrackInput> = samples_files
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let t = make_track(
                    &format!("local:bench:{}", i),
                    &format!("Bench Track {}", i),
                    "Bench Artist",
                    "local",
                    None,
                    180_000,
                    Some(p),
                    Some("local"),
                );
                let _ = db.upsert_track(&t).unwrap();
                t
            })
            .collect();

        // 1. resolve_track_audio (cached / local hit) x20
        rt.block_on(async {
            let mut resolve_ms = Vec::with_capacity(20);
            for i in 0..20 {
                let t = tracks[i % tracks.len()].clone();
                let t0 = Instant::now();
                let res = ytdlp::resolve_track_audio(&db, t, None, None, false)
                    .await
                    .expect("cached resolve must succeed");
                assert_eq!(res.get("cached").and_then(|v| v.as_bool()), Some(true));
                resolve_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
            }
            summarize_ms("C2 resolve_track_audio(cached hit) x20", resolve_ms);
        });

        // 2. SymphoniaSource::try_from_path x20
        let mut load_ms = Vec::with_capacity(20);
        for i in 0..20 {
            let p = &samples_files[i % samples_files.len()];
            let t0 = Instant::now();
            let mut src = SymphoniaSource::try_from_path(p).expect("load m4a");
            let first: Vec<f32> = (&mut src).take(1024).collect();
            assert_eq!(first.len(), 1024);
            load_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
        }
        summarize_ms("C2 Symphonia try_from_path+1024f x20", load_ms);

        // 3. Reopen Seek (baseline pattern) x50
        let seek_file = &samples_files[0];
        let mut reopen_seek_ms = Vec::with_capacity(50);
        for i in 0..50 {
            let target = Duration::from_secs(5 + (i % 60) as u64);
            let t0 = Instant::now();
            let mut src = SymphoniaSource::try_from_path(seek_file).expect("reopen m4a");
            src.seek_to(target).expect("reopen seek");
            let pcm: Vec<f32> = (&mut src).take(1024).collect();
            assert_eq!(pcm.len(), 1024);
            reopen_seek_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
        }
        summarize_ms("C2 Seek(reopen+seek+1024f) x50", reopen_seek_ms);

        // 4. In-place Seek (C3 target pattern) x50
        let mut inplace_src = SymphoniaSource::try_from_path(seek_file).expect("open m4a");
        let mut inplace_seek_ms = Vec::with_capacity(50);
        for i in 0..50 {
            let target = Duration::from_secs(5 + (i % 60) as u64);
            let t0 = Instant::now();
            inplace_src.seek_to(target).expect("in-place seek");
            let pcm: Vec<f32> = (&mut inplace_src).take(1024).collect();
            assert_eq!(pcm.len(), 1024);
            inplace_seek_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
        }
        summarize_ms("C2 Seek(in-place+1024f) x50", inplace_seek_ms);
    });
}

/// C0/C2 Offline Benchmark: rapid 5-track switch cancellation stress test
#[test]
fn bench_c3_rapid_switch_cancel() {
    let samples = collect_real_m4a_samples(1);
    if samples.is_empty() {
        println!("[BENCH] skipped bench_c3_rapid_switch_cancel: no local m4a sample");
        return;
    }
    let sample_m4a = samples[0].clone();

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();

    with_temp_db("c3cancel", |db, temp_dir| {
        let db = std::sync::Arc::new(db);
        let started_log = temp_dir.join("started.log");
        let completed_log = temp_dir.join("completed.log");
        let fake_ytdlp = temp_dir.join("fake-yt-dlp.sh");

        let script = format!(
            r#"#!/usr/bin/env bash
for arg in "$@"; do
  if [ "$arg" = "--version" ]; then
    echo "2026.12.06"
    exit 0
  fi
done
echo "start $$" >> "{started}"
out_tpl=""
prev=""
for arg in "$@"; do
  if [ "$prev" = "-o" ]; then
    out_tpl="$arg"
  fi
  prev="$arg"
done
sleep 0.65
out_file="${{out_tpl//%(ext)s/m4a}}"
if [ -n "$out_file" ]; then
  cp "{sample}" "$out_file"
fi
echo '{{"duration": 180.0, "title": "Mock"}}'
if [ -n "$out_file" ]; then
  echo "CASSETTE_FILE|$out_file"
fi
echo "done $$" >> "{completed}"
"#,
            started = started_log.display(),
            completed = completed_log.display(),
            sample = sample_m4a.display()
        );
        fs::write(&fake_ytdlp, script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&fake_ytdlp, fs::Permissions::from_mode(0o755)).unwrap();
        }

        rt.block_on(async {
            let t_all = Instant::now();
            let mut handles = Vec::new();
            for i in 0..5 {
                let db_c = db.clone();
                let exe = fake_ytdlp.to_string_lossy().to_string();
                let track = make_track(
                    &format!("bench:rapid:{}", i),
                    &format!("Rapid Track {}", i),
                    "Bench",
                    "other",
                    Some(&format!("https://bench.invalid/track-{}", i)),
                    180_000,
                    None,
                    None,
                );
                handles.push(tokio::spawn(async move {
                    let t0 = Instant::now();
                    let res = ytdlp::resolve_track_audio(&db_c, track, None, Some(exe), false).await;
                    (i, t0.elapsed().as_secs_f64() * 1000.0, res)
                }));
                if i < 4 {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            }

            let mut ok_count = 0usize;
            let mut err_count = 0usize;
            for h in handles {
                let (idx, elapsed_ms, res) = h.await.unwrap();
                match res {
                    Ok(_) => {
                        ok_count += 1;
                        println!("[BENCH] rapid[{}] OK in {:.1}ms", idx, elapsed_ms);
                    }
                    Err(e) => {
                        err_count += 1;
                        println!("[BENCH] rapid[{}] ERR({}) in {:.1}ms", idx, e, elapsed_ms);
                    }
                }
            }
            // Wait long enough to detect any leaked orphan fake-yt-dlp processes
            tokio::time::sleep(Duration::from_millis(750)).await;

            let started_n = fs::read_to_string(&started_log)
                .map(|s| s.lines().count())
                .unwrap_or(0);
            let completed_n = fs::read_to_string(&completed_log)
                .map(|s| s.lines().count())
                .unwrap_or(0);

            println!(
                "[BENCH] C3 rapid_switch(5 tracks, 50ms apart) total={:.1}ms  ok={}  err={}  fake_ytdlp_started={}  fake_ytdlp_completed={}",
                t_all.elapsed().as_secs_f64() * 1000.0,
                ok_count,
                err_count,
                started_n,
                completed_n
            );
        });
    });
}

/// Live Network Benchmark (ignored by default): search + singleflight + lyrics
#[test]
#[ignore]
fn bench_c4_live_search_and_lyrics() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();

    with_temp_db("c4live", |db, _| {
        let db = std::sync::Arc::new(db);
        rt.block_on(async {
            // 1. Cold search
            let t0 = Instant::now();
            let r1 = providers::search_all(&db, "周杰伦 晴天", 1018, 20, 0, "catalog").await;
            let cold_ms = t0.elapsed().as_secs_f64() * 1000.0;
            let song_count = r1["result"]["songs"].as_array().map(|a| a.len()).unwrap_or(0);
            println!(
                "[BENCH] C4 live search cold: {:.1}ms (songs={})",
                cold_ms, song_count
            );

            // 2. Concurrent 3x identical fresh keyword search (singleflight test)
            let t1 = Instant::now();
            let kw = "宇多田光 First Love";
            let (a, b, c) = tokio::join!(
                providers::search_all(&db, kw, 1018, 20, 0, "catalog"),
                providers::search_all(&db, kw, 1018, 20, 0, "catalog"),
                providers::search_all(&db, kw, 1018, 20, 0, "catalog"),
            );
            let sf_ms = t1.elapsed().as_secs_f64() * 1000.0;
            println!(
                "[BENCH] C4 live search 3x concurrent same kw: {:.1}ms (counts={}/{}/{})",
                sf_ms,
                a["result"]["songs"].as_array().map(|x| x.len()).unwrap_or(0),
                b["result"]["songs"].as_array().map(|x| x.len()).unwrap_or(0),
                c["result"]["songs"].as_array().map(|x| x.len()).unwrap_or(0),
            );

            // 3. Hot repeat search
            let t2 = Instant::now();
            let _ = providers::search_all(&db, kw, 1018, 20, 0, "catalog").await;
            println!(
                "[BENCH] C4 live search hot repeat: {:.2}ms",
                t2.elapsed().as_secs_f64() * 1000.0
            );

            // 4. Lyrics fetch for first song
            if let Some(id) = r1["result"]["songs"]
                .as_array()
                .and_then(|arr| arr.first())
                .and_then(|s| s.get("id"))
                .and_then(|v| v.as_i64())
            {
                let t3 = Instant::now();
                let lrc = providers::fetch_lyrics(&db, id).await;
                let has_lrc = !lrc["lrc"]["lyric"].as_str().unwrap_or("").is_empty();
                println!(
                    "[BENCH] C4 live fetch_lyrics(id={}): {:.1}ms (has_lrc={})",
                    id,
                    t3.elapsed().as_secs_f64() * 1000.0,
                    has_lrc
                );
            }
        });
    });
}

/// Live Network Benchmark (ignored by default): uncached YTM & Bilibili click-to-first-PCM TTFB
#[test]
#[ignore]
fn bench_c5_live_uncached_ttfb() {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();

    with_temp_db("c5live", |db, _| {
        let db = std::sync::Arc::new(db);
        rt.block_on(async {
            // Pre-warm YouTube visitorData once (mirrors App setup() startup prewarm)
            let proxy = ytdlp::resolve_proxy(None).await;
            let warm_client = providers::build_client_with_timeout(proxy.as_deref(), 10);
            let _ = oto_lib::stream_resolver::get_visitor_data(
                &warm_client,
                &ytdlp::CancelToken::new(),
            )
            .await;

            let cases = vec![
                make_track(
                    "yt:h-ABOSYsOSY",
                    "冲撞",
                    "YTM Bench",
                    "yt",
                    Some("https://music.youtube.com/watch?v=h-ABOSYsOSY"),
                    166_000,
                    None,
                    None,
                ),
                make_track(
                    "yt:R4Td1hb6_Ho",
                    "would you ever?",
                    "YTM Bench",
                    "yt",
                    Some("https://music.youtube.com/watch?v=R4Td1hb6_Ho"),
                    157_000,
                    None,
                    None,
                ),
                make_track(
                    "bili:BV177E66ZEks",
                    "Parado No Bailão",
                    "Bili Bench",
                    "bili",
                    Some("https://www.bilibili.com/video/BV177E66ZEks"),
                    191_000,
                    None,
                    None,
                ),
            ];

            for track in cases {
                let label = format!("{} ({})", track.id, track.name);
                let num_id = oto_lib::db::to_num_id(&track.id);
                let t0 = Instant::now();
                match ytdlp::resolve_track_audio_arc(
                    db.clone(),
                    track,
                    None,
                    None,
                    false,
                    false,
                )
                .await
                {
                    Ok(res) => {
                        let resolve_ms = t0.elapsed().as_secs_f64() * 1000.0;
                        let path_str = res["path"].as_str().unwrap_or("");
                        let streaming = res
                            .get("streaming")
                            .and_then(|v| v.as_bool())
                            .unwrap_or(false);
                        let (mut src, _local, active_sess) =
                            SymphoniaSource::try_from_path_or_stream(Path::new(path_str))
                                .expect("decode resolved/streamed audio");
                        let pcm: Vec<f32> = (&mut src).take(1024).collect();
                        let ttfb_ms = t0.elapsed().as_secs_f64() * 1000.0;
                        assert_eq!(pcm.len(), 1024);
                        assert!(pcm.iter().all(|s| s.is_finite()));
                        // Drop progressive reader and wait briefly for background archival verification
                        drop(src);
                        let mut archived_ms = ttfb_ms;
                        if let Some(sess) = active_sess {
                            if let Ok((archived_path, _)) = oto_lib::streaming::await_session_ready(
                                &sess,
                                true,
                                &ytdlp::CancelToken::new(),
                            )
                            .await
                            {
                                archived_ms = t0.elapsed().as_secs_f64() * 1000.0;
                                assert!(Path::new(&archived_path).exists());
                                assert!(db.get_cached_audio_path(num_id).is_some());
                            }
                        }
                        println!(
                            "[BENCH] C5 live uncached {:<30} streaming={:<5} resolve={:>6.1}ms  TTFB(first 1024 PCM)={:>6.1}ms  bg_archive={:>6.1}ms  path={}",
                            label, streaming, resolve_ms, ttfb_ms, archived_ms, path_str
                        );
                    }
                    Err(e) => {
                        println!("[BENCH] C5 live uncached {:<30} FAILED: {}", label, e);
                    }
                }
            }
        });
    });
}

/// C3 Offline Deterministic Benchmark: Mock throttled HTTP Range server -> 32 KiB progressive TTFB + background archival + Seek
#[test]
fn bench_c6_mock_http_range_stream_ttfb() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let samples = collect_real_m4a_samples(1);
    if samples.is_empty() {
        println!("[BENCH] skipped bench_c6_mock_http_range_stream_ttfb: no local m4a sample");
        return;
    }
    let audio_bytes = std::sync::Arc::new(fs::read(&samples[0]).expect("read sample m4a"));
    let total_bytes = audio_bytes.len();

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();

    with_temp_db("c6mock", |db, _| {
        let db = std::sync::Arc::new(db);
        rt.block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let payload = audio_bytes.clone();

            // Mock HTTP Range server dripping 64 KiB every 15ms (~4 MB/s throttled, ~750ms full download)
            let server_task = tokio::spawn(async move {
                while let Ok((mut sock, _)) = listener.accept().await {
                    let data = payload.clone();
                    tokio::spawn(async move {
                        let mut req_buf = [0u8; 4096];
                        let n = sock.read(&mut req_buf).await.unwrap_or(0);
                        let req_str = String::from_utf8_lossy(&req_buf[..n]);
                        let mut start: usize = 0;
                        let mut end: usize = data.len().saturating_sub(1);
                        let mut is_range = false;
                        for line in req_str.lines() {
                            if let Some(rest) = line
                                .strip_prefix("Range: bytes=")
                                .or_else(|| line.strip_prefix("range: bytes="))
                            {
                                is_range = true;
                                let mut parts = rest.trim().split('-');
                                if let Some(s) = parts.next().and_then(|x| x.parse::<usize>().ok()) {
                                    start = s;
                                }
                                if let Some(e) = parts.next().and_then(|x| x.parse::<usize>().ok()) {
                                    end = e.min(data.len().saturating_sub(1));
                                }
                            }
                        }
                        if start >= data.len() {
                            let _ = sock.write_all(b"HTTP/1.1 416 Range Not Satisfiable\r\nContent-Length: 0\r\n\r\n").await;
                            return;
                        }
                        let slice = &data[start..=end];
                        let header = if is_range {
                            format!(
                                "HTTP/1.1 206 Partial Content\r\nContent-Type: audio/mp4\r\nAccept-Ranges: bytes\r\nContent-Range: bytes {}-{}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                start, end, data.len(), slice.len()
                            )
                        } else {
                            format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: audio/mp4\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                slice.len()
                            )
                        };
                        if sock.write_all(header.as_bytes()).await.is_err() {
                            return;
                        }
                        for chunk in slice.chunks(64 * 1024) {
                            if sock.write_all(chunk).await.is_err() {
                                break;
                            }
                            tokio::time::sleep(Duration::from_millis(15)).await;
                        }
                    });
                }
            });

            let track = make_track(
                "mock:stream:1",
                "Mock Range Stream",
                "Mock Artist",
                "yt",
                Some(&format!("http://{}/audio.m4a", addr)),
                180_000,
                None,
                None,
            );
            let num_id = db.upsert_track(&track).unwrap();
            let resolved = oto_lib::stream_resolver::ResolvedStream {
                url: format!("http://{}/audio.m4a", addr),
                headers: Vec::new(),
                backup_urls: Vec::new(),
                content_length: Some(total_bytes as u64),
                duration_ms: Some(180_000),
                ext: "m4a".into(),
                is_dash_fmp4: true,
                range_chunk_bytes: 10 * 1024 * 1024,
                prefer_no_proxy: true,
                source_tag: "mock_range",
                resolved_source_url: None,
            };
            let cancel = ytdlp::CancelToken::new();
            let t0 = Instant::now();
            let session = oto_lib::streaming::start_stream_session(
                db.clone(),
                num_id,
                resolved,
                oto_lib::streaming::ArchiveMeta {
                    title: "Mock Range Stream".into(),
                    artist: "Mock Artist".into(),
                    album: "Mock Album".into(),
                },
                None,
                cancel.clone(),
            )
            .expect("start mock stream session");

            let (uri, is_streaming) =
                oto_lib::streaming::await_session_ready(&session, false, &cancel)
                    .await
                    .expect("streamable ready");
            assert!(is_streaming);
            assert!(uri.starts_with(oto_lib::streaming::STREAM_URI_PREFIX));

            let (mut src, _, active_sess) =
                SymphoniaSource::try_from_path_or_stream(Path::new(&uri))
                    .expect("open progressive stream");
            let pcm: Vec<f32> = (&mut src).take(1024).collect();
            let ttfb_ms = t0.elapsed().as_secs_f64() * 1000.0;
            assert_eq!(pcm.len(), 1024);
            assert!(pcm.iter().all(|s| s.is_finite()));

            // Drop progressive reader, wait for background archival & verify archived file is seekable + .part cleaned
            let part_path = session.part_path.clone();
            drop(src);
            assert!(active_sess.is_some());
            let (archived_path, _) =
                oto_lib::streaming::await_session_ready(&session, true, &cancel)
                    .await
                    .expect("archived ready");
            let full_ms = t0.elapsed().as_secs_f64() * 1000.0;
            assert!(Path::new(&archived_path).exists());
            assert!(!part_path.exists(), "part file should be cleaned after reader drop + archive");

            let mut archived_src = SymphoniaSource::try_from_path(Path::new(&archived_path))
                .expect("open archived m4a");
            archived_src
                .seek_to(Duration::from_secs(10))
                .expect("seek archived m4a");
            let after_seek: Vec<f32> = (&mut archived_src).take(1024).collect();
            assert_eq!(after_seek.len(), 1024);

            server_task.abort();
            println!(
                "[BENCH] C6 mock_http_range_stream ({} KiB)  TTFB(32KB->first 1024 PCM)={:>6.1}ms  full_download+bg_archive={:>6.1}ms  speedup={:.1}x",
                total_bytes / 1024,
                ttfb_ms,
                full_ms,
                full_ms / ttfb_ms.max(0.1)
            );
        });
    });
}

/// C2+C3+C4 Offline Benchmark: Desktop foreground seamlessly adopts an in-flight preload StreamSession (<10ms)
#[test]
fn bench_c7_preload_handover() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let samples = collect_real_m4a_samples(1);
    if samples.is_empty() {
        println!("[BENCH] skipped bench_c7_preload_handover: no local m4a sample");
        return;
    }
    let audio_bytes = std::sync::Arc::new(fs::read(&samples[0]).expect("read sample m4a"));
    let total_bytes = audio_bytes.len();

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();

    with_temp_db("c7handover", |db, _| {
        let db = std::sync::Arc::new(db);
        rt.block_on(async {
            let http_hits = std::sync::Arc::new(AtomicUsize::new(0));
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let payload = audio_bytes.clone();
            let hits_srv = http_hits.clone();

            let server_task = tokio::spawn(async move {
                while let Ok((mut sock, _)) = listener.accept().await {
                    let data = payload.clone();
                    let hits = hits_srv.clone();
                    tokio::spawn(async move {
                        hits.fetch_add(1, Ordering::AcqRel);
                        let mut req_buf = [0u8; 4096];
                        let _ = sock.read(&mut req_buf).await;
                        let header = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: audio/mp4\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            data.len()
                        );
                        if sock.write_all(header.as_bytes()).await.is_err() {
                            return;
                        }
                        for chunk in data.chunks(64 * 1024) {
                            if sock.write_all(chunk).await.is_err() {
                                break;
                            }
                            tokio::time::sleep(Duration::from_millis(12)).await;
                        }
                    });
                }
            });

            let track = make_track(
                "mock:handover:1",
                "Preload Handover Track",
                "Mock Artist",
                "yt",
                Some(&format!("http://{}/handover.m4a", addr)),
                180_000,
                None,
                None,
            );
            let num_id = db.upsert_track(&track).unwrap();
            let resolved = oto_lib::stream_resolver::ResolvedStream {
                url: format!("http://{}/handover.m4a", addr),
                headers: Vec::new(),
                backup_urls: Vec::new(),
                content_length: Some(total_bytes as u64),
                duration_ms: Some(180_000),
                ext: "m4a".into(),
                is_dash_fmp4: true,
                range_chunk_bytes: 10 * 1024 * 1024,
                prefer_no_proxy: true,
                source_tag: "mock_handover",
                resolved_source_url: None,
            };

            // 1. Low-priority preload starts streaming in background (waiting for full archive)
            let preload_cancel = ytdlp::CancelToken::new();
            let session = oto_lib::streaming::start_stream_session(
                db.clone(),
                num_id,
                resolved,
                oto_lib::streaming::ArchiveMeta {
                    title: "Preload Handover Track".into(),
                    artist: "Mock Artist".into(),
                    album: "Mock Album".into(),
                },
                None,
                preload_cancel.clone(),
            )
            .unwrap();
            let preload_sess = session.clone();
            let preload_task = tokio::spawn(async move {
                oto_lib::streaming::await_session_ready(&preload_sess, true, &preload_cancel).await
            });

            // Let preload pull ~256KB (100ms), still far from complete (~700ms remaining)
            tokio::time::sleep(Duration::from_millis(100)).await;

            // 2. User manually clicks "Next" -> foreground seamlessly adopts active StreamSession!
            let t_switch = Instant::now();
            let fg_res = ytdlp::resolve_track_audio_arc(
                db.clone(),
                track,
                None,
                None,
                false,
                false,
            )
            .await
            .expect("foreground handover must succeed");
            let uri = fg_res["path"].as_str().unwrap();
            let (mut src, _, _) = SymphoniaSource::try_from_path_or_stream(Path::new(uri))
                .expect("decode handed-over stream");
            let pcm: Vec<f32> = (&mut src).take(1024).collect();
            let handover_ms = t_switch.elapsed().as_secs_f64() * 1000.0;
            assert_eq!(pcm.len(), 1024);
            drop(src);

            let (archived_path, _) = preload_task.await.unwrap().expect("preload finishes archive");
            assert!(Path::new(&archived_path).exists());
            assert_eq!(
                http_hits.load(Ordering::Acquire),
                1,
                "preload + foreground handover must issue exactly 1 HTTP request"
            );

            server_task.abort();
            println!(
                "[BENCH] C7 preload_handover (manual next during preload)  handover_to_1024_PCM={:>5.2}ms  http_requests={}",
                handover_ms,
                http_hits.load(Ordering::Acquire)
            );
        });
    });
}
