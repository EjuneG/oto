use crate::covers::CoverFetcher;
use crate::db::{to_num_id, Database};
#[cfg(target_os = "linux")]
use crate::mini_window;
#[cfg(target_os = "linux")]
use crate::AppState;
#[cfg(target_os = "linux")]
use serde_json::json;
use serde_json::Value;
#[cfg(target_os = "linux")]
use std::collections::HashMap;
#[cfg(target_os = "linux")]
use std::sync::mpsc;
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
#[cfg(target_os = "linux")]
use std::time::Duration;
#[cfg(target_os = "linux")]
use tauri::{Emitter, Manager};
use tauri::AppHandle;

#[cfg(target_os = "linux")]
use dbus::arg::{PropMap, RefArg, Variant};
#[cfg(target_os = "linux")]
use dbus::blocking::stdintf::org_freedesktop_dbus::PropertiesPropertiesChanged;
#[cfg(target_os = "linux")]
use dbus::channel::{BusType, Channel};
#[cfg(target_os = "linux")]
use dbus::message::{Message, MessageType, SignalArgs};
#[cfg(target_os = "linux")]
use dbus::strings::{ErrorName, Interface, Member, Path as DbusPath};

#[cfg(target_os = "linux")]
const MPRIS_OBJECT_PATH: &str = "/org/mpris/MediaPlayer2";
#[cfg(target_os = "linux")]
const MPRIS_ROOT_IFACE: &str = "org.mpris.MediaPlayer2";
#[cfg(target_os = "linux")]
const MPRIS_PLAYER_IFACE: &str = "org.mpris.MediaPlayer2.Player";
#[cfg(target_os = "linux")]
const DBUS_PROPS_IFACE: &str = "org.freedesktop.DBus.Properties";
#[cfg(target_os = "linux")]
const DBUS_INTROSPECT_IFACE: &str = "org.freedesktop.DBus.Introspectable";

#[cfg(target_os = "linux")]
const MPRIS_INTROSPECT_XML: &str = r#"<!DOCTYPE node PUBLIC "-//freedesktop//DTD D-BUS Object Introspection 1.0//EN"
"http://www.freedesktop.org/standards/dbus/1.0/introspect.dtd">
<node>
  <interface name="org.freedesktop.DBus.Introspectable">
    <method name="Introspect">
      <arg name="data" direction="out" type="s"/>
    </method>
  </interface>
  <interface name="org.freedesktop.DBus.Peer">
    <method name="Ping"/>
    <method name="GetMachineId">
      <arg name="machine_uuid" direction="out" type="s"/>
    </method>
  </interface>
  <interface name="org.freedesktop.DBus.Properties">
    <method name="Get">
      <arg name="interface_name" direction="in" type="s"/>
      <arg name="property_name" direction="in" type="s"/>
      <arg name="value" direction="out" type="v"/>
    </method>
    <method name="Set">
      <arg name="interface_name" direction="in" type="s"/>
      <arg name="property_name" direction="in" type="s"/>
      <arg name="value" direction="in" type="v"/>
    </method>
    <method name="GetAll">
      <arg name="interface_name" direction="in" type="s"/>
      <arg name="props" direction="out" type="a{sv}"/>
    </method>
    <signal name="PropertiesChanged">
      <arg name="interface_name" type="s"/>
      <arg name="changed_properties" type="a{sv}"/>
      <arg name="invalidated_properties" type="as"/>
    </signal>
  </interface>
  <interface name="org.mpris.MediaPlayer2">
    <method name="Raise"/>
    <method name="Quit"/>
    <property name="CanQuit" type="b" access="read"/>
    <property name="Fullscreen" type="b" access="readwrite"/>
    <property name="CanSetFullscreen" type="b" access="read"/>
    <property name="CanRaise" type="b" access="read"/>
    <property name="HasTrackList" type="b" access="read"/>
    <property name="Identity" type="s" access="read"/>
    <property name="DesktopEntry" type="s" access="read"/>
    <property name="SupportedUriSchemes" type="as" access="read"/>
    <property name="SupportedMimeTypes" type="as" access="read"/>
  </interface>
  <interface name="org.mpris.MediaPlayer2.Player">
    <method name="Next"/>
    <method name="Previous"/>
    <method name="Pause"/>
    <method name="PlayPause"/>
    <method name="Stop"/>
    <method name="Play"/>
    <method name="Seek">
      <arg name="Offset" direction="in" type="x"/>
    </method>
    <method name="SetPosition">
      <arg name="TrackId" direction="in" type="o"/>
      <arg name="Position" direction="in" type="x"/>
    </method>
    <method name="OpenUri">
      <arg name="Uri" direction="in" type="s"/>
    </method>
    <signal name="Seeked">
      <arg name="Position" type="x"/>
    </signal>
    <property name="PlaybackStatus" type="s" access="read"/>
    <property name="LoopStatus" type="s" access="readwrite"/>
    <property name="Rate" type="d" access="readwrite"/>
    <property name="Shuffle" type="b" access="readwrite"/>
    <property name="Metadata" type="a{sv}" access="read"/>
    <property name="Volume" type="d" access="readwrite"/>
    <property name="Position" type="x" access="read"/>
    <property name="MinimumRate" type="d" access="read"/>
    <property name="MaximumRate" type="d" access="read"/>
    <property name="CanGoNext" type="b" access="read"/>
    <property name="CanGoPrevious" type="b" access="read"/>
    <property name="CanPlay" type="b" access="read"/>
    <property name="CanPause" type="b" access="read"/>
    <property name="CanSeek" type="b" access="read"/>
    <property name="CanControl" type="b" access="read"/>
  </interface>
</node>
"#;

#[derive(Clone, Debug, PartialEq)]
pub struct MprisTrackMeta {
    pub id: String,
    pub title: String,
    pub artists: Vec<String>,
    pub album: String,
    pub duration_us: i64,
    pub art_url: String,
    pub url: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct MprisStateSnapshot {
    pub playback_status: String,
    pub loop_status: String,
    pub shuffle: bool,
    pub volume: f64,
    pub position_us: i64,
    pub track: Option<MprisTrackMeta>,
}

impl Default for MprisStateSnapshot {
    fn default() -> Self {
        Self {
            playback_status: "Stopped".to_string(),
            loop_status: "None".to_string(),
            shuffle: false,
            volume: 1.0,
            position_us: 0,
            track: None,
        }
    }
}

pub enum MprisUpdate {
    Snapshot(MprisStateSnapshot),
    Playing(bool),
    PositionUs(i64),
    SeekedUs(i64),
    LoopStatus(String),
    Shuffle(bool),
    ArtResolved { track_id: String, art_url: String },
}

#[derive(Default)]
struct CachedDbTrack {
    id: String,
    artists: Vec<String>,
    album: String,
    pic_url: String,
    duration_us: i64,
    url: String,
    art_url: String,
}

pub struct MprisManager {
    tx: Mutex<Option<Sender<MprisUpdate>>>,
    cached_track: Mutex<Option<CachedDbTrack>>,
}

impl MprisManager {
    pub fn new(app: AppHandle, db: &Database, covers: &Arc<CoverFetcher>) -> Self {
        #[cfg(target_os = "linux")]
        let tx = {
            let (tx, rx) = mpsc::channel::<MprisUpdate>();
            let app_clone = app.clone();
            std::thread::Builder::new()
                .name("oto-mpris-dbus".into())
                .spawn(move || {
                    run_mpris_dbus_loop(app_clone, rx);
                })
                .ok();
            Some(tx)
        };

        #[cfg(not(target_os = "linux"))]
        let tx = {
            let _ = (app, db, covers);
            None
        };

        let mgr = Self {
            tx: Mutex::new(tx),
            cached_track: Mutex::new(None),
        };

        if let Some(saved) = db
            .get_kv("last_player_state")
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        {
            let mut init_state = saved;
            if let Some(obj) = init_state.as_object_mut() {
                obj.insert("playing".to_string(), Value::Bool(false));
            }
            mgr.update_from_player_state(db, covers, &init_state);
        }

        mgr
    }

    pub fn send(&self, upd: MprisUpdate) {
        if let Ok(guard) = self.tx.lock() {
            if let Some(ref tx) = *guard {
                let _ = tx.send(upd);
            }
        }
    }

    pub fn notify_playing(&self, playing: bool) {
        self.send(MprisUpdate::Playing(playing));
    }

    pub fn notify_position_secs(&self, secs: f64) {
        if secs.is_finite() && secs >= 0.0 {
            self.send(MprisUpdate::PositionUs((secs * 1_000_000.0) as i64));
        }
    }

    pub fn notify_seeked_secs(&self, secs: f64) {
        if secs.is_finite() && secs >= 0.0 {
            self.send(MprisUpdate::SeekedUs((secs * 1_000_000.0) as i64));
        }
    }

    pub fn notify_repeat_mode(&self, mode: &str) {
        let loop_status = match mode {
            "one" => "Track",
            "on" => "Playlist",
            _ => "None",
        };
        self.send(MprisUpdate::LoopStatus(loop_status.to_string()));
    }

    pub fn notify_shuffle(&self, shuffle: bool) {
        self.send(MprisUpdate::Shuffle(shuffle));
    }

    pub fn update_from_player_state(
        &self,
        db: &Database,
        covers: &Arc<CoverFetcher>,
        payload: &Value,
    ) {
        let playing = payload
            .get("playing")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let progress_secs = payload
            .get("progress")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0)
            .max(0.0);
        let duration_secs = payload
            .get("duration")
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0)
            .max(0.0);
        let repeat_mode = payload
            .get("repeatMode")
            .and_then(|v| v.as_str())
            .unwrap_or("off");
        let shuffle = payload
            .get("shuffle")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let volume = payload
            .get("volume")
            .and_then(|v| v.as_f64())
            .unwrap_or(1.0)
            .clamp(0.0, 1.0);

        let loop_status = match repeat_mode {
            "one" => "Track",
            "on" => "Playlist",
            _ => "None",
        }
        .to_string();

        let track_obj = payload.get("track").filter(|v| v.is_object());
        let track_id_opt = track_obj.and_then(|t| {
            t.get("id").and_then(|v| {
                v.as_str()
                    .map(|s| s.to_string())
                    .or_else(|| v.as_i64().map(|n| n.to_string()))
            })
        });

        let track_meta = if let (Some(t_val), Some(tid)) = (track_obj, track_id_opt) {
            let title = t_val
                .get("name")
                .and_then(|v| v.as_str())
                .unwrap_or("Oto")
                .to_string();
            let payload_album = t_val
                .get("album")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let payload_artists_str = t_val
                .get("artists")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            let payload_pic_url = t_val
                .get("picUrl")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();

            let mut guard = self
                .cached_track
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());

            let reuse_cached = guard.as_ref().map(|c| c.id == tid).unwrap_or(false);
            if !reuse_cached {
                let db_track = db.get_track_json(to_num_id(&tid));
                let artists: Vec<String> = db_track
                    .as_ref()
                    .and_then(|dt| dt.get("ar").or_else(|| dt.get("artists")))
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|a| a.get("name").and_then(|n| n.as_str()))
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty())
                            .collect::<Vec<_>>()
                    })
                    .filter(|v| !v.is_empty())
                    .unwrap_or_else(|| {
                        payload_artists_str
                            .split(" / ")
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty())
                            .collect()
                    });

                let album = db_track
                    .as_ref()
                    .and_then(|dt| dt.get("al").or_else(|| dt.get("album")))
                    .and_then(|v| v.get("name"))
                    .and_then(|n| n.as_str())
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| payload_album.clone());

                let pic_url = db_track
                    .as_ref()
                    .and_then(|dt| dt.get("al").or_else(|| dt.get("album")))
                    .and_then(|v| v.get("picUrl"))
                    .and_then(|n| n.as_str())
                    .filter(|s| !s.is_empty())
                    .map(|s| s.to_string())
                    .unwrap_or_else(|| payload_pic_url.clone());

                let db_dur_us = db_track
                    .as_ref()
                    .and_then(|dt| dt.get("dt"))
                    .and_then(|v| v.as_i64())
                    .filter(|&ms| ms > 0)
                    .map(|ms| ms * 1000)
                    .unwrap_or_else(|| (duration_secs * 1_000_000.0) as i64);

                let url = db_track
                    .as_ref()
                    .and_then(|dt| {
                        dt.get("audioPath")
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.is_empty())
                            .map(|p| format!("file://{}", p))
                            .or_else(|| {
                                dt.get("sourceUrl")
                                    .and_then(|v| v.as_str())
                                    .filter(|s| !s.is_empty())
                                    .map(|s| s.to_string())
                            })
                    })
                    .unwrap_or_else(|| format!("oto://track/{}", tid));

                let initial_art_url = if let Some(cached_path) = covers.find_cached_cover_path(&pic_url) {
                    format!("file://{}", cached_path.to_string_lossy())
                } else {
                    if !pic_url.is_empty() {
                        let covers_clone = Arc::clone(covers);
                        let pic_clone = pic_url.clone();
                        let tid_clone = tid.clone();
                        let tx_opt = self.tx.lock().ok().and_then(|g| g.clone());
                        tauri::async_runtime::spawn(async move {
                            let resolved = covers_clone.ensure_local_cover_file_url(&pic_clone).await;
                            if !resolved.is_empty() {
                                if let Some(tx) = tx_opt {
                                    let _ = tx.send(MprisUpdate::ArtResolved {
                                        track_id: tid_clone,
                                        art_url: resolved,
                                    });
                                }
                            }
                        });
                    }
                    covers.default_icon_file_url()
                };

                *guard = Some(CachedDbTrack {
                    id: tid.clone(),
                    artists,
                    album,
                    pic_url,
                    duration_us: db_dur_us,
                    url,
                    art_url: initial_art_url,
                });
            } else if let Some(ref mut cached) = *guard {
                // If cover finished caching on disk in the meantime, upgrade from default icon
                if cached.art_url.ends_with("oto.png") || cached.art_url.ends_with("oto_app_icon.png") {
                    if let Some(p) = covers.find_cached_cover_path(&cached.pic_url) {
                        cached.art_url = format!("file://{}", p.to_string_lossy());
                    }
                }
                if cached.duration_us <= 0 && duration_secs > 0.0 {
                    cached.duration_us = (duration_secs * 1_000_000.0) as i64;
                }
            }

            let c = guard.as_ref().unwrap();
            let artists_vec = if c.artists.is_empty() {
                vec!["Unknown Artist".to_string()]
            } else {
                c.artists.clone()
            };

            Some(MprisTrackMeta {
                id: tid,
                title,
                artists: artists_vec,
                album: c.album.clone(),
                duration_us: c.duration_us.max((duration_secs * 1_000_000.0) as i64),
                art_url: c.art_url.clone(),
                url: c.url.clone(),
            })
        } else {
            None
        };

        let playback_status = if track_meta.is_none() {
            "Stopped".to_string()
        } else if playing {
            "Playing".to_string()
        } else {
            "Paused".to_string()
        };

        let snapshot = MprisStateSnapshot {
            playback_status,
            loop_status,
            shuffle,
            volume,
            position_us: (progress_secs * 1_000_000.0) as i64,
            track: track_meta,
        };

        self.send(MprisUpdate::Snapshot(snapshot));
    }
}

#[cfg(target_os = "linux")]
fn track_object_path(track: &Option<MprisTrackMeta>) -> DbusPath<'static> {
    if let Some(ref t) = track {
        let sanitized: String = t
            .id
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        if !sanitized.is_empty() {
            if let Ok(p) = DbusPath::new(format!("/org/mpris/MediaPlayer2/Track/{}", sanitized)) {
                return p.into_static();
            }
        }
    }
    DbusPath::new("/org/mpris/MediaPlayer2/TrackList/NoTrack")
        .unwrap()
        .into_static()
}

#[cfg(target_os = "linux")]
fn build_metadata_map(track: &Option<MprisTrackMeta>) -> PropMap {
    let mut meta: PropMap = HashMap::new();
    let track_path = track_object_path(track);
    meta.insert(
        "mpris:trackid".to_string(),
        Variant(Box::new(track_path) as Box<dyn RefArg>),
    );

    if let Some(ref t) = track {
        meta.insert(
            "mpris:length".to_string(),
            Variant(Box::new(t.duration_us.max(0)) as Box<dyn RefArg>),
        );
        meta.insert(
            "xesam:title".to_string(),
            Variant(Box::new(t.title.clone()) as Box<dyn RefArg>),
        );
        meta.insert(
            "xesam:artist".to_string(),
            Variant(Box::new(t.artists.clone()) as Box<dyn RefArg>),
        );
        meta.insert(
            "xesam:albumArtist".to_string(),
            Variant(Box::new(t.artists.clone()) as Box<dyn RefArg>),
        );
        meta.insert(
            "xesam:album".to_string(),
            Variant(Box::new(t.album.clone()) as Box<dyn RefArg>),
        );
        meta.insert(
            "xesam:url".to_string(),
            Variant(Box::new(t.url.clone()) as Box<dyn RefArg>),
        );
        if !t.art_url.is_empty() {
            meta.insert(
                "mpris:artUrl".to_string(),
                Variant(Box::new(t.art_url.clone()) as Box<dyn RefArg>),
            );
        }
    } else {
        meta.insert(
            "mpris:length".to_string(),
            Variant(Box::new(0i64) as Box<dyn RefArg>),
        );
        meta.insert(
            "xesam:title".to_string(),
            Variant(Box::new(String::new()) as Box<dyn RefArg>),
        );
        meta.insert(
            "xesam:artist".to_string(),
            Variant(Box::new(Vec::<String>::new()) as Box<dyn RefArg>),
        );
        meta.insert(
            "xesam:album".to_string(),
            Variant(Box::new(String::new()) as Box<dyn RefArg>),
        );
        meta.insert(
            "xesam:url".to_string(),
            Variant(Box::new(String::new()) as Box<dyn RefArg>),
        );
    }
    meta
}

#[cfg(target_os = "linux")]
fn build_root_properties() -> PropMap {
    let mut map: PropMap = HashMap::new();
    map.insert("CanQuit".into(), Variant(Box::new(true) as Box<dyn RefArg>));
    map.insert(
        "Fullscreen".into(),
        Variant(Box::new(false) as Box<dyn RefArg>),
    );
    map.insert(
        "CanSetFullscreen".into(),
        Variant(Box::new(false) as Box<dyn RefArg>),
    );
    map.insert(
        "CanRaise".into(),
        Variant(Box::new(true) as Box<dyn RefArg>),
    );
    map.insert(
        "HasTrackList".into(),
        Variant(Box::new(false) as Box<dyn RefArg>),
    );
    map.insert(
        "Identity".into(),
        Variant(Box::new("Oto".to_string()) as Box<dyn RefArg>),
    );
    map.insert(
        "DesktopEntry".into(),
        Variant(Box::new("oto".to_string()) as Box<dyn RefArg>),
    );
    map.insert(
        "SupportedUriSchemes".into(),
        Variant(Box::new(Vec::<String>::new()) as Box<dyn RefArg>),
    );
    map.insert(
        "SupportedMimeTypes".into(),
        Variant(Box::new(Vec::<String>::new()) as Box<dyn RefArg>),
    );
    map
}

#[cfg(target_os = "linux")]
fn build_player_properties(state: &MprisStateSnapshot) -> PropMap {
    let has_track = state.track.is_some();
    let mut map: PropMap = HashMap::new();
    map.insert(
        "PlaybackStatus".into(),
        Variant(Box::new(state.playback_status.clone()) as Box<dyn RefArg>),
    );
    map.insert(
        "LoopStatus".into(),
        Variant(Box::new(state.loop_status.clone()) as Box<dyn RefArg>),
    );
    map.insert("Rate".into(), Variant(Box::new(1.0f64) as Box<dyn RefArg>));
    map.insert(
        "Shuffle".into(),
        Variant(Box::new(state.shuffle) as Box<dyn RefArg>),
    );
    map.insert(
        "Metadata".into(),
        Variant(Box::new(build_metadata_map(&state.track)) as Box<dyn RefArg>),
    );
    map.insert(
        "Volume".into(),
        Variant(Box::new(state.volume) as Box<dyn RefArg>),
    );
    map.insert(
        "Position".into(),
        Variant(Box::new(state.position_us) as Box<dyn RefArg>),
    );
    map.insert(
        "MinimumRate".into(),
        Variant(Box::new(1.0f64) as Box<dyn RefArg>),
    );
    map.insert(
        "MaximumRate".into(),
        Variant(Box::new(1.0f64) as Box<dyn RefArg>),
    );
    map.insert(
        "CanGoNext".into(),
        Variant(Box::new(has_track) as Box<dyn RefArg>),
    );
    map.insert(
        "CanGoPrevious".into(),
        Variant(Box::new(has_track) as Box<dyn RefArg>),
    );
    map.insert(
        "CanPlay".into(),
        Variant(Box::new(true) as Box<dyn RefArg>),
    );
    map.insert(
        "CanPause".into(),
        Variant(Box::new(has_track) as Box<dyn RefArg>),
    );
    map.insert(
        "CanSeek".into(),
        Variant(Box::new(has_track) as Box<dyn RefArg>),
    );
    map.insert(
        "CanControl".into(),
        Variant(Box::new(true) as Box<dyn RefArg>),
    );
    map
}

#[cfg(target_os = "linux")]
fn emit_properties_changed(channel: &Channel, changed: PropMap) {
    if changed.is_empty() {
        return;
    }
    let sig = PropertiesPropertiesChanged {
        interface_name: MPRIS_PLAYER_IFACE.to_string(),
        changed_properties: changed,
        invalidated_properties: Vec::new(),
    };
    let path = DbusPath::new(MPRIS_OBJECT_PATH).unwrap();
    let msg = sig.to_emit_message(&path);
    let _ = channel.send(msg);
}

#[cfg(target_os = "linux")]
fn emit_seeked_signal(channel: &Channel, position_us: i64) {
    let path = DbusPath::new(MPRIS_OBJECT_PATH).unwrap();
    let iface = Interface::new(MPRIS_PLAYER_IFACE).unwrap();
    let member = Member::new("Seeked").unwrap();
    let msg = Message::signal(&path, &iface, &member).append1(position_us);
    let _ = channel.send(msg);
}

#[cfg(target_os = "linux")]
fn diff_and_emit(channel: &Channel, prev: &MprisStateSnapshot, next: &MprisStateSnapshot) {
    let mut changed: PropMap = HashMap::new();
    if prev.playback_status != next.playback_status {
        changed.insert(
            "PlaybackStatus".into(),
            Variant(Box::new(next.playback_status.clone()) as Box<dyn RefArg>),
        );
    }
    if prev.track != next.track {
        let has_track = next.track.is_some();
        changed.insert(
            "Metadata".into(),
            Variant(Box::new(build_metadata_map(&next.track)) as Box<dyn RefArg>),
        );
        changed.insert(
            "CanGoNext".into(),
            Variant(Box::new(has_track) as Box<dyn RefArg>),
        );
        changed.insert(
            "CanGoPrevious".into(),
            Variant(Box::new(has_track) as Box<dyn RefArg>),
        );
        changed.insert(
            "CanPause".into(),
            Variant(Box::new(has_track) as Box<dyn RefArg>),
        );
        changed.insert(
            "CanSeek".into(),
            Variant(Box::new(has_track) as Box<dyn RefArg>),
        );
    }
    if prev.loop_status != next.loop_status {
        changed.insert(
            "LoopStatus".into(),
            Variant(Box::new(next.loop_status.clone()) as Box<dyn RefArg>),
        );
    }
    if prev.shuffle != next.shuffle {
        changed.insert(
            "Shuffle".into(),
            Variant(Box::new(next.shuffle) as Box<dyn RefArg>),
        );
    }
    if (prev.volume - next.volume).abs() > 0.001 {
        changed.insert(
            "Volume".into(),
            Variant(Box::new(next.volume) as Box<dyn RefArg>),
        );
    }
    emit_properties_changed(channel, changed);
}

#[cfg(target_os = "linux")]
fn request_mpris_bus_name(channel: &Channel) -> bool {
    let primary = "org.mpris.MediaPlayer2.oto";
    let fallback = format!("org.mpris.MediaPlayer2.oto.instance{}", std::process::id());
    for candidate in [primary, fallback.as_str()] {
        if let Ok(mut m) = Message::new_method_call(
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "RequestName",
        ) {
            // DBUS_NAME_FLAG_REPLACE_EXISTING (2) | DBUS_NAME_FLAG_DO_NOT_QUEUE (4) = 6
            m = m.append2(candidate, 6u32);
            if let Ok(reply) = channel.send_with_reply_and_block(m, Duration::from_secs(2)) {
                if let Ok(code) = reply.read1::<u32>() {
                    // 1 = PrimaryOwner, 4 = AlreadyOwner
                    if code == 1 || code == 4 {
                        return true;
                    }
                }
            }
        }
    }
    false
}

#[cfg(target_os = "linux")]
fn handle_dbus_message(app: &AppHandle, channel: &Channel, state: &mut MprisStateSnapshot, msg: Message) {
    if msg.msg_type() != MessageType::MethodCall {
        return;
    }

    let path_str = msg.path().map(|p| p.to_string()).unwrap_or_default();
    if path_str != MPRIS_OBJECT_PATH && path_str != "/" {
        if let Some(reply) = dbus::channel::default_reply(&msg) {
            let _ = channel.send(reply);
        }
        return;
    }

    let iface = msg.interface().map(|i| i.to_string()).unwrap_or_default();
    let member = msg.member().map(|m| m.to_string()).unwrap_or_default();

    match (iface.as_str(), member.as_str()) {
        (DBUS_INTROSPECT_IFACE, "Introspect") => {
            let reply = msg.method_return().append1(MPRIS_INTROSPECT_XML);
            let _ = channel.send(reply);
        }
        (DBUS_PROPS_IFACE, "GetAll") => {
            let req_iface: String = msg.read1().unwrap_or_default();
            let props = match req_iface.as_str() {
                MPRIS_ROOT_IFACE => build_root_properties(),
                MPRIS_PLAYER_IFACE => build_player_properties(state),
                _ => HashMap::new(),
            };
            let reply = msg.method_return().append1(props);
            let _ = channel.send(reply);
        }
        (DBUS_PROPS_IFACE, "Get") => {
            let (req_iface, prop_name): (String, String) = msg.read2().unwrap_or_default();
            let props = match req_iface.as_str() {
                MPRIS_ROOT_IFACE => build_root_properties(),
                MPRIS_PLAYER_IFACE => build_player_properties(state),
                _ => HashMap::new(),
            };
            if let Some(val) = props.get(&prop_name) {
                let reply = msg.method_return().append1(val);
                let _ = channel.send(reply);
            } else {
                let err_name =
                    ErrorName::new("org.freedesktop.DBus.Error.InvalidArgs").unwrap();
                let reply = msg.error(
                    &err_name,
                    &std::ffi::CString::new(format!("Unknown property {}", prop_name)).unwrap(),
                );
                let _ = channel.send(reply);
            }
        }
        (DBUS_PROPS_IFACE, "Set") => {
            let mut iter = msg.iter_init();
            let req_iface: String = iter.read().unwrap_or_default();
            let prop_name: String = iter.read().unwrap_or_default();
            if req_iface == MPRIS_PLAYER_IFACE {
                match prop_name.as_str() {
                    "Volume" => {
                        if let Ok(Variant(vol)) = iter.read::<Variant<f64>>() {
                            let clamped = vol.clamp(0.0, 1.0);
                            state.volume = clamped;
                            let _ = app.emit("setVolume", json!(clamped));
                        }
                    }
                    "LoopStatus" => {
                        if let Ok(Variant(_loop_str)) = iter.read::<Variant<String>>() {
                            let _ = app.emit("repeat", Value::Null);
                        }
                    }
                    "Shuffle" => {
                        if let Ok(Variant(shuf)) = iter.read::<Variant<bool>>() {
                            if shuf != state.shuffle {
                                let _ = app.emit("shuffle", Value::Null);
                            }
                        }
                    }
                    _ => {}
                }
            }
            let _ = channel.send(msg.method_return());
        }
        (MPRIS_ROOT_IFACE, "Raise") => {
            if let Some(st) = app.try_state::<AppState>() {
                mini_window::exit_mini(app, &st.db);
            }
            let _ = channel.send(msg.method_return());
        }
        (MPRIS_ROOT_IFACE, "Quit") => {
            let _ = channel.send(msg.method_return());
            let _ = channel.flush();
            app.exit(0);
        }
        (MPRIS_PLAYER_IFACE, "PlayPause") => {
            let _ = app.emit("play", Value::Null);
            let _ = channel.send(msg.method_return());
        }
        (MPRIS_PLAYER_IFACE, "Play") => {
            if state.playback_status != "Playing" {
                let _ = app.emit("play", Value::Null);
            }
            let _ = channel.send(msg.method_return());
        }
        (MPRIS_PLAYER_IFACE, "Pause") => {
            if state.playback_status == "Playing" {
                let _ = app.emit("pause", Value::Null);
            }
            let _ = channel.send(msg.method_return());
        }
        (MPRIS_PLAYER_IFACE, "Stop") => {
            let _ = app.emit("pause", Value::Null);
            let _ = channel.send(msg.method_return());
        }
        (MPRIS_PLAYER_IFACE, "Next") => {
            let _ = app.emit("next", Value::Null);
            let _ = channel.send(msg.method_return());
        }
        (MPRIS_PLAYER_IFACE, "Previous") => {
            let _ = app.emit("previous", Value::Null);
            let _ = channel.send(msg.method_return());
        }
        (MPRIS_PLAYER_IFACE, "Seek") => {
            if let Ok(offset_us) = msg.read1::<i64>() {
                let target_us = (state.position_us + offset_us).max(0);
                state.position_us = target_us;
                let target_secs = (target_us as f64) / 1_000_000.0;
                let _ = app.emit("setPosition", json!(target_secs));
                emit_seeked_signal(channel, target_us);
            }
            let _ = channel.send(msg.method_return());
        }
        (MPRIS_PLAYER_IFACE, "SetPosition") => {
            if let Ok((_track_id, pos_us)) = msg.read2::<DbusPath<'static>, i64>() {
                let target_us = pos_us.max(0);
                state.position_us = target_us;
                let target_secs = (target_us as f64) / 1_000_000.0;
                let _ = app.emit("setPosition", json!(target_secs));
                emit_seeked_signal(channel, target_us);
            }
            let _ = channel.send(msg.method_return());
        }
        (MPRIS_PLAYER_IFACE, "OpenUri") => {
            let _ = channel.send(msg.method_return());
        }
        _ => {
            if let Some(reply) = dbus::channel::default_reply(&msg) {
                let _ = channel.send(reply);
            }
        }
    }
}

#[cfg(target_os = "linux")]
fn run_mpris_dbus_loop(app: AppHandle, rx: mpsc::Receiver<MprisUpdate>) {
    let Ok(mut channel) = Channel::get_private(BusType::Session) else {
        eprintln!("[oto-mpris] failed to connect to session D-Bus");
        return;
    };
    channel.set_watch_enabled(true);

    let mut state = MprisStateSnapshot::default();
    while let Ok(upd) = rx.try_recv() {
        apply_update_no_emit(&mut state, upd);
    }

    if !request_mpris_bus_name(&channel) {
        eprintln!("[oto-mpris] failed to acquire org.mpris.MediaPlayer2.oto bus name");
        return;
    }

    // Emit initial PropertiesChanged so applets watching NameOwnerChanged immediately pick up metadata
    let initial_props = build_player_properties(&state);
    emit_properties_changed(&channel, initial_props);
    let _ = channel.flush();

    loop {
        let _ = channel.read_write(Some(Duration::from_millis(40)));

        while let Some(msg) = channel.pop_message() {
            handle_dbus_message(&app, &channel, &mut state, msg);
        }

        let prev = state.clone();
        let mut seeked_to: Option<i64> = None;
        let mut any_update = false;

        while let Ok(upd) = rx.try_recv() {
            any_update = true;
            if let MprisUpdate::SeekedUs(pos_us) = upd {
                state.position_us = pos_us;
                seeked_to = Some(pos_us);
            } else {
                apply_update_no_emit(&mut state, upd);
            }
        }

        if any_update {
            diff_and_emit(&channel, &prev, &state);
            if let Some(pos_us) = seeked_to {
                emit_seeked_signal(&channel, pos_us);
            }
        }

        let _ = channel.flush();
    }
}

#[cfg(target_os = "linux")]
fn apply_update_no_emit(state: &mut MprisStateSnapshot, upd: MprisUpdate) {
    match upd {
        MprisUpdate::Snapshot(snap) => {
            *state = snap;
        }
        MprisUpdate::Playing(playing) => {
            state.playback_status = if state.track.is_none() {
                "Stopped".to_string()
            } else if playing {
                "Playing".to_string()
            } else {
                "Paused".to_string()
            };
        }
        MprisUpdate::PositionUs(pos_us) => {
            state.position_us = pos_us;
        }
        MprisUpdate::SeekedUs(pos_us) => {
            state.position_us = pos_us;
        }
        MprisUpdate::LoopStatus(loop_status) => {
            state.loop_status = loop_status;
        }
        MprisUpdate::Shuffle(shuffle) => {
            state.shuffle = shuffle;
        }
        MprisUpdate::ArtResolved { track_id, art_url } => {
            if let Some(ref mut track) = state.track {
                if track.id == track_id && track.art_url != art_url {
                    track.art_url = art_url;
                }
            }
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn test_mpris_properties_and_metadata_signatures() {
        let root_props = build_root_properties();
        assert_eq!(
            root_props.get("Identity").and_then(|v| v.0.as_str()),
            Some("Oto")
        );
        assert_eq!(
            root_props.get("DesktopEntry").and_then(|v| v.0.as_str()),
            Some("oto")
        );

        let snap = MprisStateSnapshot {
            playback_status: "Playing".to_string(),
            loop_status: "Playlist".to_string(),
            shuffle: false,
            volume: 0.75,
            position_us: 12_500_000,
            track: Some(MprisTrackMeta {
                id: "1818812696".to_string(),
                title: "Milli Shake".to_string(),
                artists: vec!["Macross 82-99".to_string()],
                album: "Banger, Automatic".to_string(),
                duration_us: 140_000_000,
                art_url: "file:///tmp/cover.jpg".to_string(),
                url: "https://music.youtube.com/watch?v=to0q9TwKs7Y".to_string(),
            }),
        };

        let player_props = build_player_properties(&snap);
        assert_eq!(
            player_props.get("PlaybackStatus").and_then(|v| v.0.as_str()),
            Some("Playing")
        );
        assert_eq!(
            player_props.get("Position").and_then(|v| v.0.as_i64()),
            Some(12_500_000)
        );

        let meta = build_metadata_map(&snap.track);
        assert_eq!(
            meta.get("mpris:trackid").map(|v| v.0.signature().to_string()),
            Some("o".to_string())
        );
        assert_eq!(
            meta.get("mpris:length").map(|v| v.0.signature().to_string()),
            Some("x".to_string())
        );
        assert_eq!(
            meta.get("xesam:artist").map(|v| v.0.signature().to_string()),
            Some("as".to_string())
        );
        assert_eq!(
            meta.get("mpris:artUrl").and_then(|v| v.0.as_str()),
            Some("file:///tmp/cover.jpg")
        );

        // Ensure marshalling into a D-Bus Signal message succeeds without panicking
        let sig = PropertiesPropertiesChanged {
            interface_name: MPRIS_PLAYER_IFACE.to_string(),
            changed_properties: player_props,
            invalidated_properties: Vec::new(),
        };
        let path = DbusPath::new(MPRIS_OBJECT_PATH).unwrap();
        let _msg = sig.to_emit_message(&path);
    }
}

