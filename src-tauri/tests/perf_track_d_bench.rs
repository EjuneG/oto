use image::GenericImageView;
use oto_lib::audio::SymphoniaSource;
use oto_lib::covers::{generate_thumbnail_bytes, sniff_image_mime, CoverFetcher};
use oto_lib::db::Database;
use oto_lib::scanner::fnv1a64;
use oto_lib::PlayerStatePersister;
use serde_json::{json, Value};
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn percentile(sorted: &[f64], pct: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len() - 1) as f64 * pct).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

fn summarize_ms(label: &str, mut samples_ms: Vec<f64>) -> (f64, f64, f64, f64) {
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
        "[BENCH-D] {:<44} n={:<3} mean={:>8.3}ms  p50={:>8.3}ms  p95={:>8.3}ms  total={:>9.2}ms",
        label,
        samples_ms.len(),
        mean,
        p50,
        p95,
        total
    );
    (mean, p50, p95, total)
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc: u32 = 0xffff_ffff;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    const MOD_ADLER: u32 = 65521;
    let mut s1: u32 = 1;
    let mut s2: u32 = 0;
    for &b in data {
        s1 = (s1 + b as u32) % MOD_ADLER;
        s2 = (s2 + s1) % MOD_ADLER;
    }
    (s2 << 16) | s1
}

fn write_png_chunk(out: &mut Vec<u8>, chunk_type: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let crc_start = out.len();
    out.extend_from_slice(chunk_type);
    out.extend_from_slice(data);
    let crc = crc32(&out[crc_start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

fn zlib_stored(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(raw.len() + (raw.len() / 65535 + 1) * 5 + 6);
    out.push(0x78);
    out.push(0x01);
    let mut offset = 0usize;
    while offset < raw.len() {
        let remain = raw.len() - offset;
        let block_len = remain.min(65535);
        let is_last = offset + block_len >= raw.len();
        out.push(if is_last { 0x01 } else { 0x00 });
        let len_u16 = block_len as u16;
        let nlen_u16 = !len_u16;
        out.extend_from_slice(&len_u16.to_le_bytes());
        out.extend_from_slice(&nlen_u16.to_le_bytes());
        out.extend_from_slice(&raw[offset..offset + block_len]);
        offset += block_len;
    }
    out.extend_from_slice(&adler32(raw).to_be_bytes());
    out
}

/// Generate a valid 1200x1200 4-bit indexed-color PNG (~704 KB) with unique pixel patterns per seed.
fn generate_synthetic_indexed_png(width: u32, height: u32, seed: u32) -> Vec<u8> {
    let mut png = Vec::with_capacity((width as usize * height as usize) / 2 + 2048);
    png.extend_from_slice(b"\x89PNG\r\n\x1a\n");

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.push(4); // 4-bit depth
    ihdr.push(3); // indexed-color
    ihdr.push(0); // deflate
    ihdr.push(0); // adaptive filter
    ihdr.push(0); // no interlace
    write_png_chunk(&mut png, b"IHDR", &ihdr);

    let mut plte = Vec::with_capacity(16 * 3);
    for i in 0..16u32 {
        let r = ((seed.wrapping_mul(37) + i * 17) & 0xff) as u8;
        let g = ((seed.wrapping_mul(53) + i * 29 + 64) & 0xff) as u8;
        let b = ((seed.wrapping_mul(97) + i * 43 + 128) & 0xff) as u8;
        plte.push(r);
        plte.push(g);
        plte.push(b);
    }
    write_png_chunk(&mut png, b"PLTE", &plte);

    let row_bytes = (width as usize).div_ceil(2);
    let mut raw = Vec::with_capacity(height as usize * (1 + row_bytes));
    for y in 0..height {
        raw.push(0); // filter type 0 (None)
        for x_pair in 0..row_bytes {
            let x0 = (x_pair * 2) as u32;
            let x1 = x0 + 1;
            let c0 = (((x0 / 16) + (y / 16) + seed) & 0x0f) as u8;
            let c1 = (((x1 / 16) + (y / 16) + seed) & 0x0f) as u8;
            raw.push((c0 << 4) | c1);
        }
    }

    let idat = zlib_stored(&raw);
    write_png_chunk(&mut png, b"IDAT", &idat);
    write_png_chunk(&mut png, b"IEND", &[]);
    png
}

/// Generate a valid RGBA PNG with real transparent regions (alpha = 0 border + opaque center).
fn generate_synthetic_alpha_png(width: u32, height: u32) -> Vec<u8> {
    let mut png = Vec::with_capacity(width as usize * height as usize * 4 + 2048);
    png.extend_from_slice(b"\x89PNG\r\n\x1a\n");

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.push(8); // 8-bit depth
    ihdr.push(6); // RGBA
    ihdr.push(0);
    ihdr.push(0);
    ihdr.push(0);
    write_png_chunk(&mut png, b"IHDR", &ihdr);

    let mut raw = Vec::with_capacity(height as usize * (1 + width as usize * 4));
    for y in 0..height {
        raw.push(0);
        for x in 0..width {
            let border = x < width / 8 || y < height / 8;
            if border {
                raw.extend_from_slice(&[255, 100, 30, 0]);
            } else {
                raw.extend_from_slice(&[(x & 0xff) as u8, (y & 0xff) as u8, 200, 255]);
            }
        }
    }

    let idat = zlib_stored(&raw);
    write_png_chunk(&mut png, b"IDAT", &idat);
    write_png_chunk(&mut png, b"IEND", &[]);
    png
}

/// Generate a valid 16-bit stereo 44.1kHz PCM WAV file for Symphonia decode benchmarking.
fn generate_synthetic_wav(duration_secs: u32) -> Vec<u8> {
    let sample_rate: u32 = 44_100;
    let channels: u16 = 2;
    let bits_per_sample: u16 = 16;
    let num_frames = sample_rate * duration_secs;
    let data_bytes = num_frames * channels as u32 * (bits_per_sample as u32 / 8);

    let mut out = Vec::with_capacity(44 + data_bytes as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_bytes).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&channels.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    let byte_rate = sample_rate * channels as u32 * (bits_per_sample as u32 / 8);
    out.extend_from_slice(&byte_rate.to_le_bytes());
    let block_align = channels * (bits_per_sample / 8);
    out.extend_from_slice(&block_align.to_le_bytes());
    out.extend_from_slice(&bits_per_sample.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_bytes.to_le_bytes());

    let two_pi = std::f32::consts::TAU;
    for i in 0..num_frames {
        let t = i as f32 / sample_rate as f32;
        let l = (t * 440.0 * two_pi).sin() * 0.45 + (t * 880.0 * two_pi).sin() * 0.15;
        let r = (t * 554.37 * two_pi).sin() * 0.45 + (t * 659.25 * two_pi).sin() * 0.15;
        out.extend_from_slice(&((l * 32767.0) as i16).to_le_bytes());
        out.extend_from_slice(&((r * 32767.0) as i16).to_le_bytes());
    }
    out
}

fn make_player_state_payload(track_id: &str, progress: f64, playing: bool) -> Value {
    json!({
        "playing": playing,
        "progress": progress,
        "duration": 245.0,
        "repeatMode": "off",
        "shuffle": false,
        "volume": 0.85,
        "track": {
            "id": track_id,
            "name": format!("Synthetic Track {}", track_id),
            "album": "Studio Cassette Vol. 1",
            "artists": "Nujabes / Uyama Hiroto",
            "picUrl": format!("otocover://localhost/cover_{}.png", track_id),
        }
    })
}

fn make_temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "oto-track-d-{}-{}-{}",
        tag,
        std::process::id(),
        oto_lib::db::now_ms()
    ));
    let _ = fs::create_dir_all(&dir);
    dir
}

#[tokio::test]
#[ignore = "heavy perf benchmark; run with `cargo test --release --test perf_track_d_bench --config 'profile.release.panic=\"unwind\"' -- --ignored --nocapture --test-threads=1`"]
async fn bench_d1_100_large_covers_load() {
    let dir = make_temp_dir("covers");
    let covers_dir = dir.join("covers");
    fs::create_dir_all(&covers_dir).unwrap();

    const COVER_COUNT: usize = 100;
    let mut original_total_bytes: usize = 0;
    for i in 0..COVER_COUNT {
        let png = generate_synthetic_indexed_png(1200, 1200, i as u32 + 1);
        original_total_bytes += png.len();
        fs::write(covers_dir.join(format!("cover_{:03}.png", i)), &png).unwrap();
    }

    let fetcher = Arc::new(CoverFetcher::with_dir(covers_dir.clone()));

    // 1. Cold pass (generate 100x 160x160 thumbs + persist to thumbs/ + populate RAM LRU)
    let mut cold_samples = Vec::with_capacity(COVER_COUNT);
    let mut cold_bytes_total: usize = 0;
    let mut cold_peak_single: usize = 0;
    let cold_start = Instant::now();
    for i in 0..COVER_COUNT {
        let uri = format!("otocover://localhost/cover_{:03}.png?w=160", i)
            .parse()
            .unwrap();
        let t0 = Instant::now();
        let resp = fetcher.resolve_http_request(&uri).await;
        cold_samples.push(t0.elapsed().as_secs_f64() * 1000.0);
        let body = resp.body();
        assert_eq!(sniff_image_mime(body, ""), Some("image/jpeg"));
        if i == 0 || i == COVER_COUNT - 1 {
            let decoded = image::load_from_memory(body).expect("valid thumbnail jpeg");
            assert_eq!(decoded.dimensions(), (160, 160));
        }
        cold_bytes_total += body.len();
        cold_peak_single = cold_peak_single.max(body.len());
    }
    let cold_wall_ms = cold_start.elapsed().as_secs_f64() * 1000.0;

    // 2. Warm RAM LRU pass: 3 full sweeps (300 requests)
    const WARM_SWEEPS: usize = 3;
    let mut warm_ram_samples = Vec::with_capacity(COVER_COUNT * WARM_SWEEPS);
    let mut warm_ram_bytes_total: usize = 0;
    let warm_ram_start = Instant::now();
    for _ in 0..WARM_SWEEPS {
        for i in 0..COVER_COUNT {
            let uri = format!("otocover://localhost/cover_{:03}.png?w=160", i)
                .parse()
                .unwrap();
            let t0 = Instant::now();
            let resp = fetcher.resolve_http_request(&uri).await;
            warm_ram_samples.push(t0.elapsed().as_secs_f64() * 1000.0);
            warm_ram_bytes_total += resp.body().len();
        }
    }
    let warm_ram_wall_ms = warm_ram_start.elapsed().as_secs_f64() * 1000.0;
    let (lru_entries, lru_used, lru_max) = fetcher.memory_cache_stats();

    // 3. Restart-warm disk thumbnail pass: fresh CoverFetcher with empty RAM, warm thumbs/ on disk
    let restarted_fetcher = Arc::new(CoverFetcher::with_dir(covers_dir));
    let mut warm_disk_samples = Vec::with_capacity(COVER_COUNT);
    let warm_disk_start = Instant::now();
    for i in 0..COVER_COUNT {
        let uri = format!("otocover://localhost/cover_{:03}.png?w=160", i)
            .parse()
            .unwrap();
        let t0 = Instant::now();
        let resp = restarted_fetcher.resolve_http_request(&uri).await;
        warm_disk_samples.push(t0.elapsed().as_secs_f64() * 1000.0);
        assert_eq!(sniff_image_mime(resp.body(), ""), Some("image/jpeg"));
    }
    let warm_disk_wall_ms = warm_disk_start.elapsed().as_secs_f64() * 1000.0;

    println!("\n=== BENCH D1: 100x 1200x1200 Covers via CoverFetcher::resolve_http_request (?w=160) ===");
    println!(
        "[BENCH-D] Source originals: {} files, {:.2} MB total ({:.1} KB/cover, decoded RGBA={:.1} MB)",
        COVER_COUNT,
        original_total_bytes as f64 / (1024.0 * 1024.0),
        (original_total_bytes as f64 / COVER_COUNT as f64) / 1024.0,
        (COVER_COUNT as f64 * 1200.0 * 1200.0 * 4.0) / (1024.0 * 1024.0)
    );
    summarize_ms("covers_100_cold_thumbgen (?w=160)", cold_samples);
    println!(
        "[BENCH-D] Cold thumbgen wall={:.2}ms | transferred={:.2} MB ({:.1}x smaller) | avg={:.1} KB | peak_single={:.1} KB | decoded RGBA={:.2} MB (56.25x smaller)",
        cold_wall_ms,
        cold_bytes_total as f64 / (1024.0 * 1024.0),
        original_total_bytes as f64 / cold_bytes_total.max(1) as f64,
        (cold_bytes_total as f64 / COVER_COUNT as f64) / 1024.0,
        cold_peak_single as f64 / 1024.0,
        (COVER_COUNT as f64 * 160.0 * 160.0 * 4.0) / (1024.0 * 1024.0)
    );
    summarize_ms("covers_100_disk_thumb_hit (?w=160)", warm_disk_samples);
    println!(
        "[BENCH-D] Restart disk-thumb wall(100)={:.2}ms",
        warm_disk_wall_ms
    );
    summarize_ms("covers_300_ram_lru_hit (?w=160, 3x100)", warm_ram_samples);
    println!(
        "[BENCH-D] Warm RAM-LRU wall(300)={:.2}ms ({:.2}ms per 100) | transferred_per_100={:.2} MB | LRU entries={} used={:.1} KB / {:.1} MB",
        warm_ram_wall_ms,
        warm_ram_wall_ms / WARM_SWEEPS as f64,
        (warm_ram_bytes_total as f64 / WARM_SWEEPS as f64) / (1024.0 * 1024.0),
        lru_entries,
        lru_used as f64 / 1024.0,
        lru_max as f64 / (1024.0 * 1024.0)
    );

    assert_eq!(lru_entries, COVER_COUNT);
    assert!(lru_used <= lru_max);
    assert!(cold_bytes_total * 20 < original_total_bytes, "thumbnails should slash transfer >=20x");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn bench_d2_60s_player_state_sqlite_writes() {
    let dir = make_temp_dir("kv");
    let db = Database::init_at(dir.clone()).expect("init temp db");

    // 1. Baseline: sync set_kv on every 1Hz tick
    let mut base_samples = Vec::with_capacity(60);
    let mut base_writes = 0usize;
    let base_start = Instant::now();
    for sec in 0..60 {
        let payload = make_player_state_payload("track-001", sec as f64, true);
        let t0 = Instant::now();
        if let Ok(serialized) = serde_json::to_string(&payload) {
            db.set_kv("last_player_state", &serialized);
            base_writes += 1;
        }
        base_samples.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    let base_total_ms = base_start.elapsed().as_secs_f64() * 1000.0;

    // 2. Optimized: PlayerStatePersister over 60s continuous playback (t=0..59s)
    let persister = PlayerStatePersister::default();
    let t_origin = Instant::now();
    let mut opt_samples = Vec::with_capacity(60);
    let opt_start = Instant::now();
    for sec in 0..60u64 {
        let payload = make_player_state_payload("track-001", sec as f64, true);
        let t0 = Instant::now();
        let _ = persister.on_player_state_at(&db, &payload, t_origin + Duration::from_secs(sec));
        opt_samples.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    let opt_total_ms = opt_start.elapsed().as_secs_f64() * 1000.0;
    let opt_writes_during_playback = persister.write_count();

    // Verify graceful exit flush writes the exact final second (59.0)
    let flushed = persister.flush(&db);
    assert!(flushed);
    let saved: Value = serde_json::from_str(&db.get_kv("last_player_state").unwrap()).unwrap();
    assert_eq!(saved["progress"].as_f64(), Some(59.0));

    println!("\n=== BENCH D2: 60s Simulated mini:player-state SQLite kv_store Writes ===");
    summarize_ms("kv_store_write_per_tick (baseline)", base_samples);
    summarize_ms("player_state_persister (optimized)", opt_samples);
    println!(
        "[BENCH-D] 60s playback: baseline_writes={} ({:.3}ms) -> optimized_writes={} ({:.3}ms, {:.1}x fewer writes) | exit_flush_ok={}",
        base_writes,
        base_total_ms,
        opt_writes_during_playback,
        opt_total_ms,
        base_writes as f64 / opt_writes_during_playback.max(1) as f64,
        flushed
    );

    assert_eq!(base_writes, 60);
    assert_eq!(opt_writes_during_playback, 2);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
#[ignore = "heavy perf benchmark; run with `cargo test --release --test perf_track_d_bench --config 'profile.release.panic=\"unwind\"' -- --ignored --nocapture --test-threads=1`"]
fn bench_d3_release_decode_and_parse_throughput() {
    let dir = make_temp_dir("throughput");
    let wav_path = dir.join("bench_20s_44k1_stereo.wav");
    let wav_bytes = generate_synthetic_wav(20);
    fs::write(&wav_path, &wav_bytes).unwrap();

    // 1. Symphonia full audio decode throughput (3 passes of 20s stereo 44.1kHz = 60s audio = 5.292M samples)
    let mut decode_samples_ms = Vec::new();
    let mut total_pcm_samples: u64 = 0;
    let mut rms_acc: f64 = 0.0;
    for _ in 0..3 {
        let t0 = Instant::now();
        let src = SymphoniaSource::try_from_path(&wav_path).expect("open synthetic wav");
        let mut local_count: u64 = 0;
        let mut local_energy: f64 = 0.0;
        for sample in src {
            local_energy += (sample as f64) * (sample as f64);
            local_count += 1;
        }
        decode_samples_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
        total_pcm_samples += local_count;
        rms_acc += (local_energy / local_count.max(1) as f64).sqrt();
    }

    // 2. Image decode + box downscale + JPEG encode throughput (20x 1200x1200 -> 160x160)
    let sample_pngs: Vec<Vec<u8>> = (0..20)
        .map(|i| generate_synthetic_indexed_png(1200, 1200, i + 100))
        .collect();
    let mut thumb_samples_ms = Vec::with_capacity(sample_pngs.len());
    let mut thumb_out_bytes = 0usize;
    for png in &sample_pngs {
        let t0 = Instant::now();
        let (bytes, mime, _ext) = generate_thumbnail_bytes(png, 160).expect("generate thumb");
        thumb_samples_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
        assert_eq!(mime, "image/jpeg");
        thumb_out_bytes += bytes.len();
    }

    // 3. serde_json serialize + deserialize 1,000-track playlist payload (10 iterations)
    let tracks: Vec<Value> = (0..1000)
        .map(|i| {
            json!({
                "id": 1_000_000 + i,
                "rawId": format!("ytm:track_{:04}", i),
                "name": format!("Cassette Deck Track #{} (Remastered)", i),
                "dt": 180_000 + (i % 90) * 1000,
                "ar": [{"id": format!("ytm:UC{:04}", i % 50), "name": format!("Artist {}", i % 50)}],
                "al": {
                    "id": format!("ytm:MPREb_{:04}", i % 100),
                    "name": format!("Album {}", i % 100),
                    "picUrl": format!("otocover://localhost/cover_{:03}.png", i % 100)
                },
                "sourceType": "local",
                "audioPath": format!("/music/album_{:03}/track_{:04}.flac", i % 100, i),
            })
        })
        .collect();
    let playlist_val = json!({
        "code": 200,
        "playlist": {
            "id": 42,
            "name": "Bench 1000 Tracks",
            "tracks": tracks,
        }
    });

    let mut json_roundtrip_ms = Vec::new();
    let mut json_bytes_total: usize = 0;
    for _ in 0..10 {
        let t0 = Instant::now();
        let s = serde_json::to_string(&playlist_val).unwrap();
        let parsed: Value = serde_json::from_str(&s).unwrap();
        let h = fnv1a64(s.as_bytes());
        assert_eq!(parsed["playlist"]["tracks"].as_array().unwrap().len(), 1000);
        assert_ne!(h, 0);
        json_bytes_total += s.len();
        json_roundtrip_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
    }

    println!("\n=== BENCH D3: Release Decode, Thumbnail & Parse Throughput ===");
    let (_, _, _, decode_total_ms) = summarize_ms("symphonia_decode_20s_wav (x3)", decode_samples_ms);
    let msamples_per_sec = (total_pcm_samples as f64 / 1_000_000.0) / (decode_total_ms / 1000.0);
    println!(
        "[BENCH-D] Symphonia throughput: {:.2} MSamples/s (samples={}, rms_sum={:.4})",
        msamples_per_sec, total_pcm_samples, rms_acc
    );

    let (_, _, _, thumb_total_ms) =
        summarize_ms("image_thumb_1200_to_160 (x20)", thumb_samples_ms);
    let thumbs_per_sec = 20.0 / (thumb_total_ms / 1000.0);
    println!(
        "[BENCH-D] Thumbnail throughput: {:.2} covers/s (20 thumbs = {:.1} KB)",
        thumbs_per_sec,
        thumb_out_bytes as f64 / 1024.0
    );

    let (_, _, _, json_total_ms) = summarize_ms("serde_json_1000_tracks_rt (x10)", json_roundtrip_ms);
    let mb_per_sec = (json_bytes_total as f64 / (1024.0 * 1024.0)) / (json_total_ms / 1000.0);
    println!(
        "[BENCH-D] JSON roundtrip throughput: {:.2} MB/s (total={:.2} MB)",
        mb_per_sec,
        json_bytes_total as f64 / (1024.0 * 1024.0)
    );

    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn test_cover_thumbnail_buckets_alpha_no_upscale_and_lru_bounds() {
    let dir = make_temp_dir("regress");
    let covers_dir = dir.join("covers");
    fs::create_dir_all(&covers_dir).unwrap();

    // 1. Write 1200x1200 opaque PNG, 400x400 alpha PNG, and 80x80 small PNG
    let big_png = generate_synthetic_indexed_png(1200, 1200, 7);
    let alpha_png = generate_synthetic_alpha_png(400, 400);
    let small_png = generate_synthetic_indexed_png(80, 80, 11);

    fs::write(covers_dir.join("big.png"), &big_png).unwrap();
    fs::write(covers_dir.join("alpha.png"), &alpha_png).unwrap();
    fs::write(covers_dir.join("small.png"), &small_png).unwrap();

    let fetcher = Arc::new(CoverFetcher::with_dir(covers_dir.clone()));

    // Check discrete buckets + size alias + >512 original passthrough + web_server URI format
    let cases = [
        ("otocover://localhost/big.png?w=64", (96, 96), "image/jpeg"),
        ("otocover://localhost/big.png?w=128", (160, 160), "image/jpeg"),
        ("http://otocover.localhost/big.png?size=200", (256, 256), "image/jpeg"),
        ("otocover://localhost/big.png?w=400", (512, 512), "image/jpeg"),
        ("otocover://localhost/big.png?w=800", (1200, 1200), "image/png"),
        ("otocover://localhost/big.png", (1200, 1200), "image/png"),
    ];
    for (url, expected_dims, expected_mime) in cases {
        let uri = url.parse().unwrap();
        let resp = fetcher.resolve_http_request(&uri).await;
        let ct = resp
            .headers()
            .get("content-type")
            .unwrap()
            .to_str()
            .unwrap();
        assert_eq!(ct, expected_mime, "mime mismatch for {}", url);
        let img = image::load_from_memory(resp.body()).expect("valid image");
        assert_eq!(img.dimensions(), expected_dims, "dims mismatch for {}", url);
    }

    // Alpha PNG must preserve PNG format & transparency when downscaled
    let alpha_uri = "otocover://localhost/alpha.png?w=160".parse().unwrap();
    let alpha_resp = fetcher.resolve_http_request(&alpha_uri).await;
    assert_eq!(
        alpha_resp.headers().get("content-type").unwrap().to_str().unwrap(),
        "image/png"
    );
    let alpha_img = image::load_from_memory(alpha_resp.body()).unwrap();
    assert_eq!(alpha_img.dimensions(), (160, 160));
    assert!(
        alpha_img.to_rgba8().pixels().any(|p| p[3] == 0),
        "transparent pixels must be preserved"
    );

    // Small 80x80 PNG requested at ?w=160 must NOT be upscaled
    let small_uri = "otocover://localhost/small.png?w=160".parse().unwrap();
    let small_resp = fetcher.resolve_http_request(&small_uri).await;
    let small_img = image::load_from_memory(small_resp.body()).unwrap();
    assert_eq!(small_img.dimensions(), (80, 80));

    // MPRIS compatibility with ?w= query strings
    assert_eq!(
        fetcher.find_cached_cover_path("otocover://localhost/big.png?w=160"),
        Some(covers_dir.join("big.png"))
    );
    assert_eq!(
        fetcher.find_cached_cover_path("/__oto/cover/big.png?size=256"),
        Some(covers_dir.join("big.png"))
    );

    // Strict bounded RAM LRU check (64 KB cap across 30 distinct covers)
    let bounded_dir = dir.join("bounded");
    fs::create_dir_all(&bounded_dir).unwrap();
    for i in 0..30 {
        let png = generate_synthetic_indexed_png(600, 600, i + 50);
        fs::write(bounded_dir.join(format!("b_{:02}.png", i)), &png).unwrap();
    }
    let max_budget = 64 * 1024;
    let bounded = Arc::new(CoverFetcher::with_dir_and_cache_bytes(
        bounded_dir,
        max_budget,
    ));
    for i in 0..30 {
        let uri = format!("otocover://localhost/b_{:02}.png?w=160", i)
            .parse()
            .unwrap();
        let resp = bounded.resolve_http_request(&uri).await;
        assert_eq!(sniff_image_mime(resp.body(), ""), Some("image/jpeg"));
        let (_entries, used, cap) = bounded.memory_cache_stats();
        assert_eq!(cap, max_budget);
        assert!(
            used <= cap,
            "LRU memory exceeded budget: {} > {}",
            used,
            cap
        );
    }
    let (entries, used, cap) = bounded.memory_cache_stats();
    assert!(entries > 0 && entries < 30, "expected partial eviction under 64KB cap, got {} entries", entries);
    assert!(used <= cap);

    let _ = fs::remove_dir_all(&dir);
}
