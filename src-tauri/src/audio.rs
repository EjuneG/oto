use rodio::{OutputStream, Sink, Source};
use serde_json::json;
use std::fs::File;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Sender};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use symphonia::core::audio::{SampleBuffer, SignalSpec};
use symphonia::core::codecs::{Decoder, DecoderOptions, CODEC_TYPE_NULL};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::Time;
use symphonia::default::{get_codecs, get_probe};
use tauri::{AppHandle, Emitter};

const MAX_DECODE_RETRIES: usize = 8;

/// Direct Symphonia-backed `rodio::Source` built over `std::fs::File`.
///
/// Unlike `rodio::Decoder`, which wraps readers in `ReadSeekSource` with `byte_len() -> None`
/// and panics with `unreachable!("Seek errors should not occur during initialization")` on
/// `.m4a` (ISOMP4) files whose `moov` atom is at the end of the file, passing `File` directly
/// preserves `MediaSource::byte_len() -> Some(file_len)` so forward seeking to `moov` and
/// scrubbing work reliably without ever panicking.
pub struct SymphoniaSource {
    decoder: Box<dyn Decoder>,
    format: Box<dyn FormatReader>,
    track_id: u32,
    total_duration: Option<Duration>,
    buffer: SampleBuffer<f32>,
    current_frame_offset: usize,
    spec: SignalSpec,
}

impl SymphoniaSource {
    pub fn try_from_path(path: &Path) -> Result<Self, String> {
        let file = File::open(path).map_err(|e| format!("Failed to open {:?}: {}", path, e))?;
        let mss = MediaSourceStream::new(Box::new(file), Default::default());

        let mut hint = Hint::new();
        if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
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
        let total_duration = codec_params
            .time_base
            .zip(codec_params.n_frames)
            .map(|(base, frames)| {
                let t = base.calc_time(frames);
                Duration::from_secs(t.seconds) + Duration::from_secs_f64(t.frac)
            });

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
        })
    }

    pub fn seek_to(&mut self, target: Duration) -> Result<(), String> {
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
        let remaining = self.buffer.samples().len().saturating_sub(self.current_frame_offset);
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
}

pub struct AudioEngine {
    tx: Mutex<Sender<AudioCommand>>,
}

impl AudioEngine {
    pub fn new(app: AppHandle) -> Self {
        let (tx, rx) = mpsc::channel::<AudioCommand>();

        std::thread::Builder::new()
            .name("oto-audio-engine".into())
            .spawn(move || {
                audio_worker_loop(app, rx);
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
        match reply_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(res) => res,
            Err(e) => Err(format!("Audio engine load timeout: {}", e)),
        }
    }
}

fn audio_worker_loop(app: AppHandle, rx: mpsc::Receiver<AudioCommand>) {
    let mut stream_pair = OutputStream::try_default().ok();
    let mut sink: Option<Sink> = None;
    let mut current_path: Option<PathBuf> = None;
    let mut volume: f32 = 1.0;

    // Position tracking
    let mut base_pos_secs: f64 = 0.0;
    let mut play_started_at: Option<Instant> = None;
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

                        match SymphoniaSource::try_from_path(&path) {
                            Ok(source) => match Sink::try_new(handle) {
                                Ok(new_sink) => {
                                    new_sink.set_volume(volume);
                                    if !autoplay {
                                        new_sink.pause();
                                    }
                                    new_sink.append(source);
                                    current_path = Some(path);
                                    base_pos_secs = 0.0;
                                    play_started_at =
                                        if autoplay { Some(Instant::now()) } else { None };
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
                                if play_started_at.is_none() {
                                    play_started_at = Some(Instant::now());
                                }
                            }
                            let pos = base_pos_secs
                                + play_started_at
                                    .map(|t| t.elapsed().as_secs_f64())
                                    .unwrap_or(0.0);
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
                                if let Some(started) = play_started_at.take() {
                                    base_pos_secs += started.elapsed().as_secs_f64();
                                }
                            }
                            let _ = app.emit(
                                "audio:state",
                                json!({
                                    "position": base_pos_secs,
                                    "playing": false
                                }),
                            );
                        }
                    }
                    AudioCommand::Stop => {
                        if let Some(old) = sink.take() {
                            old.stop();
                        }
                        has_active_track = false;
                        play_started_at = None;
                        base_pos_secs = 0.0;
                    }
                    AudioCommand::SetVolume(vol) => {
                        volume = vol.clamp(0.0, 1.0);
                        if let Some(ref s) = sink {
                            s.set_volume(volume);
                        }
                    }
                    AudioCommand::Seek(target_secs) => {
                        let target = target_secs.max(0.0);
                        let was_playing = sink.as_ref().map(|s| !s.is_paused()).unwrap_or(false);

                        if let (Some(ref path), Some((_, ref handle))) =
                            (&current_path, &stream_pair)
                        {
                            if let Ok(mut source) = SymphoniaSource::try_from_path(path) {
                                let target_dur = Duration::from_secs_f64(target);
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
                                        base_pos_secs = target;
                                        play_started_at = if was_playing {
                                            Some(Instant::now())
                                        } else {
                                            None
                                        };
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
                    play_started_at = None;
                    base_pos_secs = 0.0;
                    let _ = app.emit("audio:ended", json!({}));
                } else if last_tick.elapsed() >= Duration::from_millis(250) {
                    last_tick = Instant::now();
                    let pos = base_pos_secs
                        + play_started_at
                            .map(|t| t.elapsed().as_secs_f64())
                            .unwrap_or(0.0);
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
                src.seek_to(seek_target)
                    .unwrap_or_else(|e| panic!("Failed to seek {:?}: {}", path, e));
                let after_seek: Vec<f32> = (&mut src).take(4096).collect();
                assert_eq!(after_seek.len(), 4096);
                assert!(after_seek.iter().all(|s| s.is_finite()));
            }
        }
    }
}
