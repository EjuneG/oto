use crate::db::Database;
use serde_json::{json, Value};
use std::sync::Mutex;
#[cfg(not(target_os = "linux"))]
use tauri::LogicalSize;
use tauri::{
    AppHandle, Emitter, LogicalPosition, Manager, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
};

pub const MINI_WIDTH: f64 = 320.0;
pub const MINI_HEIGHT: f64 = 148.0;
pub const MINI_HEIGHT_LYRICS: f64 = 178.0;

fn value_id_str(v: &Value) -> Option<String> {
    match v {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// Apply exact logical dimensions to the mini window.
///
/// On Linux (GTK3), `GtkWindow` defaults to a `(200, 200)` natural size when no
/// explicit widget `size_request` is set, causing non-resizable windows shorter
/// than 200px (`148px` / `178px`) to be clamped to `320×200`. Setting
/// `gtk_win.set_size_request` on the GTK main thread overrides that fallback.
/// When `initial_show` is true, we avoid calling `set_resizable(false)` before
/// `show()` so `tao`'s first `configure-event` hook can lock resizability
/// cleanly without triggering a Wayland `xdg_surface` buffer mismatch.
fn apply_mini_size(win: &WebviewWindow, height: f64, initial_show: bool) {
    #[cfg(target_os = "linux")]
    {
        use gtk::prelude::{GtkWindowExt, WidgetExt};
        let win_clone = win.clone();
        let w = MINI_WIDTH as i32;
        let h = height as i32;
        let _ = win.run_on_main_thread(move || {
            if let Ok(gtk_win) = win_clone.gtk_window() {
                gtk_win.set_size_request(w, h);
                gtk_win.set_default_size(w, h);
                if !initial_show {
                    if gtk_win.is_resizable() {
                        gtk_win.resize(w, h);
                    } else {
                        gtk_win.set_resizable(true);
                        gtk_win.resize(w, h);
                        gtk_win.set_resizable(false);
                    }
                }
            }
            if initial_show {
                let _ = win_clone.show();
                let _ = win_clone.set_always_on_top(true);
                let _ = win_clone.set_focus();
            }
        });
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = win.set_resizable(true);
        let _ = win.set_size(LogicalSize::new(MINI_WIDTH, height));
        let _ = win.set_resizable(false);
        if initial_show {
            let _ = win.show();
            let _ = win.set_always_on_top(true);
            let _ = win.set_focus();
        }
    }
}

pub struct MiniPlayerState {
    pub last_state: Mutex<Option<Value>>,
    pub last_lyrics: Mutex<Option<Value>>,
    pub lyrics_on: Mutex<bool>,
}

impl Default for MiniPlayerState {
    fn default() -> Self {
        Self {
            last_state: Mutex::new(None),
            last_lyrics: Mutex::new(None),
            lyrics_on: Mutex::new(false),
        }
    }
}

impl MiniPlayerState {
    pub fn load_from_db(&self, db: &Database) {
        if let Some(val) = db.get_kv("miniPlayer.lyricsOn") {
            if let Ok(mut on) = self.lyrics_on.lock() {
                *on = val == "true";
            }
        }
    }

    pub fn is_lyrics_on(&self) -> bool {
        self.lyrics_on.lock().map(|g| *g).unwrap_or(false)
    }

    pub fn deck_height(&self) -> f64 {
        if self.is_lyrics_on() {
            MINI_HEIGHT_LYRICS
        } else {
            MINI_HEIGHT
        }
    }

    pub fn snapshot_json(&self) -> Value {
        let state = self.last_state.lock().ok().and_then(|g| g.clone());
        let lyrics = self.last_lyrics.lock().ok().and_then(|g| g.clone());
        json!({
            "lyricsOn": self.is_lyrics_on(),
            "state": state,
            "lyrics": lyrics,
        })
    }

    pub fn needs_lyrics_refresh(&self) -> bool {
        let track_id = self.last_state.lock().ok().and_then(|g| {
            g.as_ref()
                .and_then(|s| s.pointer("/track/id"))
                .and_then(value_id_str)
        });
        let Some(tid) = track_id else {
            return false;
        };
        let lyric_id = self.last_lyrics.lock().ok().and_then(|g| {
            g.as_ref().and_then(|l| l.get("id")).and_then(value_id_str)
        });
        lyric_id.as_deref() != Some(tid.as_str())
    }
}

pub fn toggle_mini(app: &AppHandle, db: &Database, mini_state: &MiniPlayerState) {
    if let Some(win) = app.get_webview_window("mini") {
        if win.is_visible().unwrap_or(false) {
            exit_mini(app, db);
            return;
        }
    }
    enter_mini(app, db, mini_state);
}

pub fn enter_mini(app: &AppHandle, db: &Database, mini_state: &MiniPlayerState) {
    let height = mini_state.deck_height();
    let saved_x = db
        .get_kv("miniPlayer.x")
        .and_then(|s| s.parse::<f64>().ok());
    let saved_y = db
        .get_kv("miniPlayer.y")
        .and_then(|s| s.parse::<f64>().ok());

    if let Some(win) = app.get_webview_window("mini") {
        apply_mini_size(&win, height, false);
        if let (Some(x), Some(y)) = (saved_x, saved_y) {
            let _ = win.set_position(LogicalPosition::new(x, y));
        }
        let _ = win.set_always_on_top(true);
        let _ = win.show();
        let _ = win.set_focus();
        if let Some(main_win) = app.get_webview_window("main") {
            let _ = main_win.hide();
        }
        push_cached_state(app, mini_state);
        return;
    }

    let mut builder = WebviewWindowBuilder::new(
        app,
        "mini",
        WebviewUrl::App("mini.html".into()),
    )
    .title("Oto Mini")
    .inner_size(MINI_WIDTH, height)
    .resizable(false)
    .maximizable(false)
    .minimizable(false)
    .decorations(false)
    .transparent(true)
    .always_on_top(true)
    .skip_taskbar(true)
    .visible(false);

    if let (Some(x), Some(y)) = (saved_x, saved_y) {
        builder = builder.position(x, y);
    }

    if let Ok(win) = builder.build() {
        apply_mini_size(&win, height, true);
        if let Some(main_win) = app.get_webview_window("main") {
            let _ = main_win.hide();
        }
    }
}

pub fn push_cached_state(app: &AppHandle, mini_state: &MiniPlayerState) {
    let _ = app.emit(
        "mini:lyrics-mode",
        json!({
            "on": mini_state.is_lyrics_on(),
            "animate": false
        }),
    );
    if let Ok(guard) = mini_state.last_state.lock() {
        if let Some(ref st) = *guard {
            let _ = app.emit("mini:state", st.clone());
        }
    }
    if let Ok(guard) = mini_state.last_lyrics.lock() {
        if let Some(ref lrc) = *guard {
            let _ = app.emit("mini:lyrics", lrc.clone());
        }
    }
    if mini_state.needs_lyrics_refresh() {
        let _ = app.emit("mini:request-lyrics", Value::Null);
    }
}

pub fn exit_mini(app: &AppHandle, db: &Database) {
    if let Some(mini_win) = app.get_webview_window("mini") {
        if let Ok(pos) = mini_win.outer_position() {
            let scale = mini_win.scale_factor().unwrap_or(1.0);
            let lx = pos.x as f64 / scale;
            let ly = pos.y as f64 / scale;
            db.set_kv("miniPlayer.x", &lx.to_string());
            db.set_kv("miniPlayer.y", &ly.to_string());
        }
        let _ = mini_win.hide();
    }
    if let Some(main_win) = app.get_webview_window("main") {
        let _ = main_win.show();
        let _ = main_win.set_focus();
    }
}

pub fn set_lyrics_mode(app: &AppHandle, db: &Database, mini_state: &MiniPlayerState, on: bool) {
    let current = mini_state.is_lyrics_on();
    if current == on {
        return;
    }
    if let Ok(mut guard) = mini_state.lyrics_on.lock() {
        *guard = on;
    }
    db.set_kv("miniPlayer.lyricsOn", if on { "true" } else { "false" });

    if let Some(mini_win) = app.get_webview_window("mini") {
        if on {
            apply_mini_size(&mini_win, MINI_HEIGHT_LYRICS, false);
            let _ = app.emit("mini:lyrics-mode", json!({ "on": true, "animate": true }));
            if let Ok(guard) = mini_state.last_lyrics.lock() {
                if let Some(ref lrc) = *guard {
                    let _ = app.emit("mini:lyrics", lrc.clone());
                }
            }
            if mini_state.needs_lyrics_refresh() {
                let _ = app.emit("mini:request-lyrics", Value::Null);
            }
        } else {
            let _ = app.emit("mini:lyrics-mode", json!({ "on": false, "animate": true }));
        }
    }
}

pub fn shrink_mini_window(app: &AppHandle, mini_state: &MiniPlayerState) {
    if mini_state.is_lyrics_on() {
        return;
    }
    if let Some(mini_win) = app.get_webview_window("mini") {
        apply_mini_size(&mini_win, MINI_HEIGHT, false);
    }
}

pub fn handle_mini_command(
    app: &AppHandle,
    db: &Database,
    mini_state: &MiniPlayerState,
    payload: &Value,
) {
    let action = payload
        .get("action")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let value = payload.get("value").cloned().unwrap_or(Value::Null);

    match action {
        "ready" => push_cached_state(app, mini_state),
        "expand" => exit_mini(app, db),
        "toggleLyrics" => {
            let next = !mini_state.is_lyrics_on();
            set_lyrics_mode(app, db, mini_state, next);
        }
        "lyricsCollapsed" => shrink_mini_window(app, mini_state),
        "seek" => {
            if let Some(secs) = value.as_f64() {
                let _ = app.emit("setPosition", secs);
            }
        }
        "play" => {
            let _ = app.emit("play", Value::Null);
        }
        "next" => {
            let _ = app.emit("next", Value::Null);
        }
        "previous" => {
            let _ = app.emit("previous", Value::Null);
        }
        "like" => {
            let _ = app.emit("like", Value::Null);
        }
        "volumeUp" => {
            let _ = app.emit("increaseVolume", Value::Null);
        }
        "volumeDown" => {
            let _ = app.emit("decreaseVolume", Value::Null);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_and_lyrics_refresh_detection() {
        let st = MiniPlayerState::default();
        assert!(!st.needs_lyrics_refresh());

        *st.last_state.lock().unwrap() = Some(json!({
            "playing": true,
            "track": { "id": 42, "name": "Horsey" }
        }));
        assert!(st.needs_lyrics_refresh());

        *st.last_lyrics.lock().unwrap() = Some(json!({
            "id": "42",
            "lines": [{ "time": 12.5, "content": "Hello" }]
        }));
        assert!(!st.needs_lyrics_refresh());

        *st.last_state.lock().unwrap() = Some(json!({
            "playing": true,
            "track": { "id": 99, "name": "Next Song" }
        }));
        assert!(st.needs_lyrics_refresh());

        let snap = st.snapshot_json();
        assert_eq!(snap["lyricsOn"], json!(false));
        assert_eq!(snap["state"]["track"]["id"], json!(99));
        assert_eq!(snap["lyrics"]["id"], json!("42"));
    }
}
