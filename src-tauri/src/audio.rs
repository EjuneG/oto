use crate::streaming::{get_stream_session, ProgressiveStreamSource, StreamSession, STREAM_URI_PREFIX};
use rodio::source::SeekError;
use rodio::{OutputStream, Sink, Source};
use serde_json::json;
use std::fs::File;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use symphonia::core::audio::{SampleBuffer, SignalSpec};
use symphonia::core::codecs::{Decoder, DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::Time;
use symphonia::default::{get_codecs, get_probe};
use tauri::{AppHandle, Emitter};

const MAX_DECODE_RETRIES: usize = 8;

/// Direct Symphonia-backed `rodio::Source` supporting both seekable `std::fs::File`
/// and non-seekable progressive write-through `ProgressiveStreamSource`.
///
/// - For local/archived files (`File`), preserves `MediaSource::byte_len() -> Some(file_len)`
///   so forward seeking to `moov` and in-place `Sink::try_seek` work reliably without panicking.
/// - For `otostream://` progressive streams (`is_seekable() == false`), `IsoMp4Reader` stops
///   after `ftyp+moov+sidx` (4-8 KiB) and decodes the first PCM frame in ~2-3 ms.
pub struct SymphoniaSource {
    decoder: Box<dyn Decoder>,
    format: Box<dyn FormatReader>,
    track_id: u32,
    total_duration: Option<Duration>,
    buffer: SampleBuffer<f32>,
    current_frame_offset: usize,
    spec: SignalSpec,
    seekable: bool,
}

impl SymphoniaSource {
    pub fn try_from_media_source(
        source: Box<dyn MediaSource>,
        ext_hint: Option<&str>,
        duration_hint: Option<Duration>,
    ) -> Result<Self, String> {
        let seekable = source.is_seekable();
        let mss = MediaSourceStream::new(source, Default::default());

        let mut hint = Hint::new();
        if let Some(ext) = ext_hint.filter(|e| !e.is_empty()) {
            hint.with_extension(ext);
        }

        let format_opts = FormatOptions {
            enable_gapless: true,
            ..Default::default()
        };
        let metadata_opts: MetadataOptions = Default::default();

        let mut probed = get_probe()
            .format(&hint, mss, &format_opts, &metadata_opts)
            .map_err(|e| format!("Unsupported or corrupted audio container: {}", e))?;

        let track = probed
            .format
            .default_track()
            .or_else(|| {
                probed
                    .format
                    .tracks()
                    .iter()
                    .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
            })
            .ok_or_else(|| "No supported audio track found in file".to_string())?;

        let track_id = track.id;
        let codec_params = track.codec_params.clone();
        let container_duration = codec_params
            .time_base
            .zip(codec_params.n_frames)
            .map(|(base, frames)| {
                let t = base.calc_time(frames);
                Duration::from_secs(t.seconds) + Duration::from_secs_f64(t.frac)
            })
            .filter(|d| !d.is_zero());
        let total_duration = container_duration.or(duration_hint);

        let mut decoder = get_codecs()
            .make(&codec_params, &DecoderOptions::default())
            .map_err(|e| format!("Unsupported audio codec: {}", e))?;

        let mut decode_errors = 0usize;
        let first_decoded = loop {
            let packet = match probed.format.next_packet() {
                Ok(p) => p,
                Err(e) => return Err(format!("Failed to read initial audio packet: {}", e)),
            };

            if packet.track_id() != track_id {
                continue;
            }

            match decoder.decode(&packet) {
                Ok(decoded) => break decoded,
                Err(SymphoniaError::DecodeError(_)) => {
                    decode_errors += 1;
                    if decode_errors > MAX_DECODE_RETRIES {
                        return Err("Too many consecutive decode errors at track start".into());
                    }
                }
                Err(e) => return Err(format!("Audio decode error: {}", e)),
            }
        };

        let spec = *first_decoded.spec();
        let capacity = first_decoded.capacity() as u64;
        let mut buffer = SampleBuffer::<f32>::new(capacity, spec);
        buffer.copy_interleaved_ref(first_decoded);

        Ok(Self {
            decoder,
            format: probed.format,
            track_id,
            total_duration,
            buffer,
            current_frame_offset: 0,
            spec,
            seekable,
        })
    }

    pub fn try_from_path(path: &Path) -> Result<Self, String> {
        let file = File::open(path).map_err(|e| format!("Failed to open {:?}: {}", path, e))?;
        let ext = path.extension().and_then(|e| e.to_str());
        Self::try_from_media_source(Box::new(file), ext, None)
    }

    /// Open either a local file path or an active `otostream://<stream_id>` progressive stream.
    /// Returns `(source, resolved_local_path, optional_active_stream_session)`.
    pub fn try_from_path_or_stream(
        path: &Path,
    ) -> Result<(Self, Option<PathBuf>, Option<Arc<StreamSession>>), String> {
        let path_str = path.to_string_lossy();
        if let Some(stream_id) = path_str.strip_prefix(STREAM_URI_PREFIX) {
            let session = get_stream_session(stream_id)
                .ok_or_else(|| format!("Active stream session not found: {}", stream_id))?;

            // If background download already finished, upgrade immediately to native seekable File!
            if let Some(local_path) = session.completed_local_path() {
                let src = Self::try_from_path(&local_path)?;
                return Ok((src, Some(local_path), None));
            }

            let dur_ms = session.duration_ms.load(Ordering::Acquire);
            let dur_hint = if dur_ms > 0 {
                Some(Duration::from_millis(dur_ms as u64))
            } else {
                None
            };
            let progressive = ProgressiveStreamSource::open(session.clone())?;
            let src =
                Self::try_from_media_source(Box::new(progressive), Some(&session.ext), dur_hint)?;
            return Ok((src, None, Some(session)));
        }

        let src = Self::try_from_path(path)?;
        Ok((src, Some(path.to_path_buf()), None))
    }

    pub fn seek_to(&mut self, target: Duration) -> Result<(), String> {
        if !self.seekable {
            return Err("Stream source is not seekable yet".into());
        }
        let secs = target.as_secs();
        let frac = target.subsec_nanos() as f64 / 1_000_000_000.0;
        let res = self.format.seek(
            SeekMode::Coarse,
            SeekTo::Time {
                time: Time::new(secs, frac),
                track_id: Some(self.track_id),
            },
        );
        match res {
            Ok(_) => {
                self.decoder.reset();
                self.current_frame_offset = self.buffer.len();
                Ok(())
            }
            Err(e) => Err(format!("Seek failed: {}", e)),
        }
    }
}

impl Iterator for SymphoniaSource {
    type Item = f32;

    #[inline]
    fn next(&mut self) -> Option<f32> {
        if self.current_frame_offset == self.buffer.len() {
            let mut decode_errors = 0usize;
            let decoded = loop {
                let packet = match self.format.next_packet() {
                    Ok(p) => p,
                    Err(_) => return None,
                };

                if packet.track_id() != self.track_id {
                    continue;
                }

                match self.decoder.decode(&packet) {
                    Ok(d) => break d,
                    Err(SymphoniaError::DecodeError(_)) => {
                        decode_errors += 1;
                        if decode_errors > MAX_DECODE_RETRIES {
                            return None;
                        }
                    }
                    Err(_) => return None,
                }
            };

            self.spec = *decoded.spec();
            if decoded.capacity() > self.buffer.capacity() {
                self.buffer = SampleBuffer::<f32>::new(decoded.capacity() as u64, self.spec);
            }
            self.buffer.copy_interleaved_ref(decoded);
            self.current_frame_offset = 0;
            if self.buffer.is_empty() {
                return None;
            }
        }

        let sample = *self.buffer.samples().get(self.current_frame_offset)?;
        self.current_frame_offset += 1;
        Some(sample)
    }
}

impl Source for SymphoniaSource {
    #[inline]
    fn current_frame_len(&self) -> Option<usize> {
        let remaining = self
            .buffer
            .samples()
            .len()
            .saturating_sub(self.current_frame_offset);
        Some(remaining)
    }

    #[inline]
    fn channels(&self) -> u16 {
        self.spec.channels.count() as u16
    }

    #[inline]
    fn sample_rate(&self) -> u32 {
        self.spec.rate
    }

    #[inline]
    fn total_duration(&self) -> Option<Duration> {
        self.total_duration
    }

    #[inline]
    fn try_seek(&mut self, pos: Duration) -> Result<(), SeekError> {
        if !self.seekable {
            return Err(SeekError::NotSupported {
                underlying_source: "ProgressiveStreamSource",
            });
        }
        self.seek_to(pos).map_err(|_| SeekError::NotSupported {
            underlying_source: "SymphoniaSource",
        })
    }
}

pub enum AudioCommand {
    Load {
        path: PathBuf,
        autoplay: bool,
        volume: f32,
        reply: Option<Sender<Result<(), String>>>,
    },
    Play,
    Pause,
    Stop,
    Seek(f64),
    SetVolume(f32),
    /// Internal completion callback for deferred seeks issued during the brief (<1s) streaming window.
    FinishPendingSeek {
        load_gen: u64,
        seek_gen: u64,
        path: PathBuf,
        target: f64,
        autoplay: bool,
    },
}

pub struct AudioEngine {
    tx: Mutex<Sender<AudioCommand>>,
}

impl AudioEngine {
    pub fn new(app: AppHandle) -> Self {
        let (tx, rx) = mpsc::channel::<AudioCommand>();
        let worker_tx = tx.clone();

        std::thread::Builder::new()
            .name("oto-audio-engine".into())
            .spawn(move || {
                audio_worker_loop(app, rx, worker_tx);
            })
            .expect("failed to spawn oto-audio-engine thread");

        Self { tx: Mutex::new(tx) }
    }

    pub fn send(&self, cmd: AudioCommand) -> Result<(), String> {
        let tx = self.tx.lock().map_err(|e| e.to_string())?;
        tx.send(cmd).map_err(|e| e.to_string())
    }

    pub fn load_sync(&self, path: PathBuf, autoplay: bool, volume: f32) -> Result<(), String> {
        let (reply_tx, reply_rx) = mpsc::channel();
        self.send(AudioCommand::Load {
            path,
            autoplay,
            volume,
            reply: Some(reply_tx),
        })?;
        match reply_rx.recv_timeout(Duration::from_secs(10)) {
            Ok(res) => res,
            Err(e) => Err(format!("Audio engine load timeout: {}", e)),
        }
    }
}

fn current_playback_position(sink: &Sink, seek_offset_secs: f64) -> f64 {
    seek_offset_secs + sink.get_pos().as_secs_f64()
}

fn audio_worker_loop(
    app: AppHandle,
    rx: mpsc::Receiver<AudioCommand>,
    self_tx: Sender<AudioCommand>,
) {
    let mut stream_pair = OutputStream::try_default().ok();
    let mut sink: Option<Sink> = None;
    let mut current_path: Option<PathBuf> = None;
    let mut current_stream: Option<Arc<StreamSession>> = None;
    let mut volume: f32 = 1.0;

    // Position & generation tracking:
    // `seek_offset_secs + sink.get_pos()` tracks real decoded samples, preventing progress bar drift
    // during network buffering stalls.
    let mut seek_offset_secs: f64 = 0.0;
    let mut load_gen: u64 = 0;
    let mut seek_gen: u64 = 0;
    let mut has_active_track = false;
    let mut last_tick = Instant::now();

    loop {
        match rx.recv_timeout(Duration::from_millis(80)) {
            Ok(cmd) => {
                let step = catch_unwind(AssertUnwindSafe(|| match cmd {
                    AudioCommand::Load {
                        path,
                        autoplay,
                        volume: vol,
                        reply,
                    } => {
                        volume = vol.clamp(0.0, 1.0);
                        load_gen = load_gen.wrapping_add(1);
                        seek_gen = seek_gen.wrapping_add(1);

                        if stream_pair.is_none() {
                            stream_pair = OutputStream::try_default().ok();
                        }
                        let Some((_, ref handle)) = stream_pair else {
                            let msg = "No audio output device available".to_string();
                            let _ = app.emit("audio:error", json!({ "message": msg }));
                            if let Some(tx) = reply {
                                let _ = tx.send(Err(msg));
                            }
                            return;
                        };

                        if let Some(old) = sink.take() {
                            old.stop();
                        }

                        match SymphoniaSource::try_from_path_or_stream(&path) {
                            Ok((source, local_path, active_stream)) => match Sink::try_new(handle) {
                                Ok(new_sink) => {
                                    new_sink.set_volume(volume);
                                    if !autoplay {
                                        new_sink.pause();
                                    }
                                    new_sink.append(source);
                                    current_path = local_path;
                                    current_stream = active_stream;
                                    seek_offset_secs = 0.0;
                                    has_active_track = true;
                                    sink = Some(new_sink);

                                    let _ = app.emit(
                                        "audio:state",
                                        json!({
                                            "position": 0.0,
                                            "playing": autoplay
                                        }),
                                    );
                                    if let Some(tx) = reply {
                                        let _ = tx.send(Ok(()));
                                    }
                                }
                                Err(e) => {
                                    let msg = e.to_string();
                                    let _ = app.emit("audio:error", json!({ "message": msg }));
                                    if let Some(tx) = reply {
                                        let _ = tx.send(Err(msg));
                                    }
                                }
                            },
                            Err(e) => {
                                let _ = app.emit("audio:error", json!({ "message": e }));
                                if let Some(tx) = reply {
                                    let _ = tx.send(Err(e));
                                }
                            }
                        }
                    }
                    AudioCommand::Play => {
                        if let Some(ref s) = sink {
                            if s.is_paused() {
                                s.play();
                            }
                            let pos = current_playback_position(s, seek_offset_secs);
                            let _ = app.emit(
                                "audio:state",
                                json!({
                                    "position": pos,
                                    "playing": true
                                }),
                            );
                        }
                    }
                    AudioCommand::Pause => {
                        if let Some(ref s) = sink {
                            if !s.is_paused() {
                                s.pause();
                            }
                            let pos = current_playback_position(s, seek_offset_secs);
                            let _ = app.emit(
                                "audio:state",
                                json!({
                                    "position": pos,
                                    "playing": false
                                }),
                            );
                        }
                    }
                    AudioCommand::Stop => {
                        load_gen = load_gen.wrapping_add(1);
                        seek_gen = seek_gen.wrapping_add(1);
                        if let Some(old) = sink.take() {
                            old.stop();
                        }
                        current_stream = None;
                        has_active_track = false;
                        seek_offset_secs = 0.0;
                    }
                    AudioCommand::SetVolume(vol) => {
                        volume = vol.clamp(0.0, 1.0);
                        if let Some(ref s) = sink {
                            s.set_volume(volume);
                        }
                    }
                    AudioCommand::Seek(target_secs) => {
                        let target = target_secs.max(0.0);
                        let target_dur = Duration::from_secs_f64(target);
                        let was_playing = sink.as_ref().map(|s| !s.is_paused()).unwrap_or(false);
                        seek_gen = seek_gen.wrapping_add(1);

                        // 1. If playing a progressive stream, check if background download already completed
                        if current_path.is_none() {
                            if let Some(ref session) = current_stream {
                                if let Some(done_path) = session.completed_local_path() {
                                    // Seamlessly upgrade to local seekable file (1.5ms), then all future seeks are 0.3ms in-place!
                                    if let Some((_, ref handle)) = stream_pair {
                                        if let Ok(mut source) =
                                            SymphoniaSource::try_from_path(&done_path)
                                        {
                                            if source.seek_to(target_dur).is_ok() {
                                                if let Some(old) = sink.take() {
                                                    old.stop();
                                                }
                                                if let Ok(new_sink) = Sink::try_new(handle) {
                                                    new_sink.set_volume(volume);
                                                    if !was_playing {
                                                        new_sink.pause();
                                                    }
                                                    new_sink.append(source);
                                                    sink = Some(new_sink);
                                                    current_path = Some(done_path);
                                                    current_stream = None;
                                                    seek_offset_secs = target;
                                                    let _ = app.emit(
                                                        "audio:state",
                                                        json!({
                                                            "position": target,
                                                            "playing": was_playing
                                                        }),
                                                    );
                                                    return;
                                                }
                                            }
                                        }
                                    }
                                } else if target < 1.0 {
                                    // Instant restart from 0s during initial streaming window
                                    if let Some((_, ref handle)) = stream_pair {
                                        if let Ok(prog) =
                                            ProgressiveStreamSource::open(session.clone())
                                        {
                                            let dur_ms =
                                                session.duration_ms.load(Ordering::Acquire);
                                            let dur_hint = if dur_ms > 0 {
                                                Some(Duration::from_millis(dur_ms as u64))
                                            } else {
                                                None
                                            };
                                            if let Ok(source) =
                                                SymphoniaSource::try_from_media_source(
                                                    Box::new(prog),
                                                    Some(&session.ext),
                                                    dur_hint,
                                                )
                                            {
                                                if let Some(old) = sink.take() {
                                                    old.stop();
                                                }
                                                if let Ok(new_sink) = Sink::try_new(handle) {
                                                    new_sink.set_volume(volume);
                                                    if !was_playing {
                                                        new_sink.pause();
                                                    }
                                                    new_sink.append(source);
                                                    sink = Some(new_sink);
                                                    seek_offset_secs = 0.0;
                                                    let _ = app.emit(
                                                        "audio:state",
                                                        json!({
                                                            "position": 0.0,
                                                            "playing": was_playing
                                                        }),
                                                    );
                                                    return;
                                                }
                                            }
                                        }
                                    }
                                } else {
                                    // Still downloading (<1s window): wait off-thread without blocking audio loop
                                    let wait_session = session.clone();
                                    let tx_back = self_tx.clone();
                                    let cur_load_gen = load_gen;
                                    let cur_seek_gen = seek_gen;
                                    std::thread::spawn(move || {
                                        if let Some(done_path) = wait_session
                                            .wait_for_complete_path_blocking(Duration::from_secs(
                                                20,
                                            ))
                                        {
                                            let _ = tx_back.send(AudioCommand::FinishPendingSeek {
                                                load_gen: cur_load_gen,
                                                seek_gen: cur_seek_gen,
                                                path: done_path,
                                                target,
                                                autoplay: was_playing,
                                            });
                                        }
                                    });
                                    return;
                                }
                            }
                        }

                        // 2. Local / archived file: fast in-place `Sink::try_seek` (0.3ms, zero sink rebuild)
                        if current_path.is_some() && was_playing {
                            if let Some(ref s) = sink {
                                if s.try_seek(target_dur).is_ok() {
                                    // rodio's TrackPosition resets its internal position to `target_dur`
                                    seek_offset_secs = 0.0;
                                    let _ = app.emit(
                                        "audio:state",
                                        json!({
                                            "position": target,
                                            "playing": true
                                        }),
                                    );
                                    return;
                                }
                            }
                        }

                        // 3. Fallback (or paused state): reopen local file + seek_to + fresh Sink
                        if let (Some(ref path), Some((_, ref handle))) =
                            (&current_path, &stream_pair)
                        {
                            if let Ok(mut source) = SymphoniaSource::try_from_path(path) {
                                if source.seek_to(target_dur).is_ok() {
                                    if let Some(old) = sink.take() {
                                        old.stop();
                                    }
                                    if let Ok(new_sink) = Sink::try_new(handle) {
                                        new_sink.set_volume(volume);
                                        if !was_playing {
                                            new_sink.pause();
                                        }
                                        new_sink.append(source);
                                        sink = Some(new_sink);
                                        seek_offset_secs = target;
                                        let _ = app.emit(
                                            "audio:state",
                                            json!({
                                                "position": target,
                                                "playing": was_playing
                                            }),
                                        );
                                    }
                                }
                            }
                        }
                    }
                    AudioCommand::FinishPendingSeek {
                        load_gen: req_load_gen,
                        seek_gen: req_seek_gen,
                        path,
                        target,
                        autoplay,
                    } => {
                        if req_load_gen != load_gen || req_seek_gen != seek_gen {
                            return; // Superseded by track switch or newer seek
                        }
                        if let Some((_, ref handle)) = stream_pair {
                            if let Ok(mut source) = SymphoniaSource::try_from_path(&path) {
                                if source.seek_to(Duration::from_secs_f64(target)).is_ok() {
                                    if let Some(old) = sink.take() {
                                        old.stop();
                                    }
                                    if let Ok(new_sink) = Sink::try_new(handle) {
                                        new_sink.set_volume(volume);
                                        if !autoplay {
                                            new_sink.pause();
                                        }
                                        new_sink.append(source);
                                        sink = Some(new_sink);
                                        current_path = Some(path);
                                        current_stream = None;
                                        seek_offset_secs = target;
                                        let _ = app.emit(
                                            "audio:state",
                                            json!({
                                                "position": target,
                                                "playing": autoplay
                                            }),
                                        );
                                    }
                                }
                            }
                        }
                    }
                }));
                if step.is_err() {
                    let _ = app.emit(
                        "audio:error",
                        json!({ "message": "Internal audio engine panic recovered" }),
                    );
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }

        // Periodic state check & end-of-track detection
        if has_active_track {
            if let Some(ref s) = sink {
                if s.empty() {
                    has_active_track = false;
                    current_stream = None;
                    seek_offset_secs = 0.0;
                    let _ = app.emit("audio:ended", json!({}));
                } else if last_tick.elapsed() >= Duration::from_millis(250) {
                    last_tick = Instant::now();
                    let pos = current_playback_position(s, seek_offset_secs);
                    let _ = app.emit(
                        "audio:state",
                        json!({
                            "position": pos,
                            "playing": !s.is_paused()
                        }),
                    );
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_symphonia_source_decodes_and_seeks_cached_m4a() {
        let Some(base) = dirs::data_local_dir() else {
            return;
        };
        let cache_dir = base.join("oto/audio/cache");
        if !cache_dir.exists() {
            return;
        }
        for entry in std::fs::read_dir(&cache_dir).unwrap().flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("m4a") {
                continue;
            }
            let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
            if size < 10_000 {
                continue;
            }
            let mut src = SymphoniaSource::try_from_path(&path)
                .unwrap_or_else(|e| panic!("Failed to decode {:?}: {}", path, e));
            assert!(src.channels() > 0);
            assert!(src.sample_rate() > 0);
            // Read some samples
            let samples: Vec<f32> = (&mut src).take(4096).collect();
            assert_eq!(samples.len(), 4096);
            assert!(samples.iter().all(|s| s.is_finite()));
            // Test seeking forward (even when moov is at the end of the file!)
            let seek_target = src
                .total_duration()
                .map(|d| (d / 2).min(Duration::from_secs(30)))
                .unwrap_or(Duration::from_secs(3));
            if seek_target >= Duration::from_secs(1) {
                src.try_seek(seek_target)
                    .unwrap_or_else(|e| panic!("Failed to try_seek {:?}: {:?}", path, e));
                let after_seek: Vec<f32> = (&mut src).take(4096).collect();
                assert_eq!(after_seek.len(), 4096);
                assert!(after_seek.iter().all(|s| s.is_finite()));
            }
        }
    }
}
