use crate::db::Database;
use crate::ytdlp;
use serde::Serialize;
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};
use tauri_plugin_updater::{Update, UpdaterExt};
use tokio::sync::Mutex;

pub const GITHUB_REPO: &str = "EjuneG/oto";
const SKIPPED_VERSION_KV_KEY: &str = "updater_skipped_version";

#[derive(Default)]
pub struct UpdaterState {
    pending: Mutex<Option<Update>>,
    installing: AtomicBool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppUpdateInfo {
    pub current_version: String,
    pub install_mode: String,
    pub can_auto_update: bool,
    pub is_debug_build: bool,
    pub release_page_url: String,
    pub skipped_version: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCheckResponse {
    pub status: String, // "available" | "up_to_date" | "no_release" | "error"
    pub available: bool,
    pub current_version: String,
    pub latest_version: Option<String>,
    pub notes: String,
    pub pub_date: Option<String>,
    pub install_mode: String,
    pub can_auto_update: bool,
    pub is_debug_build: bool,
    pub release_url: String,
    pub skipped_version: String,
    pub error: Option<String>,
}

pub fn current_version() -> String {
    env!("CARGO_PKG_VERSION").to_string()
}

pub fn release_page_url(version: Option<&str>) -> String {
    match version.map(|s| s.trim()).filter(|s| !s.is_empty()) {
        Some(ver) => {
            let tag = if ver.starts_with('v') || ver.starts_with('V') {
                ver.to_string()
            } else {
                format!("v{}", ver)
            };
            format!("https://github.com/{}/releases/tag/{}", GITHUB_REPO, tag)
        }
        None => format!("https://github.com/{}/releases/latest", GITHUB_REPO),
    }
}

pub fn detect_install_mode_from(os: &str, has_appimage_env: bool) -> (&'static str, bool) {
    match os {
        "windows" => ("windows_nsis", true),
        "macos" => ("macos_bundle", true),
        "linux" => {
            if has_appimage_env {
                ("linux_appimage", true)
            } else {
                ("linux_external", false)
            }
        }
        _ => ("external", false),
    }
}

pub fn detect_install_mode() -> (&'static str, bool) {
    let has_appimage = std::env::var_os("APPIMAGE")
        .map(|v| !v.is_empty())
        .unwrap_or(false);
    detect_install_mode_from(std::env::consts::OS, has_appimage)
}

pub fn get_app_info(db: &Database) -> AppUpdateInfo {
    let (mode, can_auto_update) = detect_install_mode();
    let skipped = db
        .get_kv(SKIPPED_VERSION_KV_KEY)
        .unwrap_or_default()
        .trim()
        .to_string();
    AppUpdateInfo {
        current_version: current_version(),
        install_mode: mode.to_string(),
        can_auto_update,
        is_debug_build: cfg!(debug_assertions),
        release_page_url: release_page_url(None),
        skipped_version: skipped,
    }
}

pub fn set_skipped_version(db: &Database, version: &str) {
    db.set_kv(SKIPPED_VERSION_KV_KEY, version.trim());
}

fn is_not_found_error(msg: &str) -> bool {
    let low = msg.to_lowercase();
    low.contains("404")
        || low.contains("not found")
        || low.contains("could not fetch a valid release json")
        || low.contains("release json")
}

async fn build_updater(app: &AppHandle) -> Result<tauri_plugin_updater::Updater, String> {
    let mut builder = app.updater_builder().timeout(Duration::from_secs(15));
    if let Some(proxy_str) = ytdlp::resolve_proxy(None).await {
        if let Ok(proxy_url) = tauri::Url::parse(&proxy_str) {
            builder = builder.proxy(proxy_url);
        }
    }
    builder
        .build()
        .map_err(|e| format!("Failed to initialize updater: {}", e))
}

pub async fn check_for_update(
    app: &AppHandle,
    state: &UpdaterState,
    db: &Database,
) -> UpdateCheckResponse {
    let info = get_app_info(db);
    let updater = match build_updater(app).await {
        Ok(u) => u,
        Err(err) => {
            return UpdateCheckResponse {
                status: "error".to_string(),
                available: false,
                current_version: info.current_version,
                latest_version: None,
                notes: String::new(),
                pub_date: None,
                install_mode: info.install_mode,
                can_auto_update: info.can_auto_update,
                is_debug_build: info.is_debug_build,
                release_url: info.release_page_url,
                skipped_version: info.skipped_version,
                error: Some(err),
            };
        }
    };

    match updater.check().await {
        Ok(Some(update)) => {
            let latest_version = update.version.clone();
            let notes = update.body.clone().unwrap_or_default().trim().to_string();
            let pub_date = update.date.map(|d| d.to_string());
            let rel_url = release_page_url(Some(&latest_version));

            let mut guard = state.pending.lock().await;
            *guard = Some(update);

            UpdateCheckResponse {
                status: "available".to_string(),
                available: true,
                current_version: info.current_version,
                latest_version: Some(latest_version),
                notes,
                pub_date,
                install_mode: info.install_mode,
                can_auto_update: info.can_auto_update,
                is_debug_build: info.is_debug_build,
                release_url: rel_url,
                skipped_version: info.skipped_version,
                error: None,
            }
        }
        Ok(None) => {
            let mut guard = state.pending.lock().await;
            *guard = None;

            UpdateCheckResponse {
                status: "up_to_date".to_string(),
                available: false,
                current_version: info.current_version,
                latest_version: None,
                notes: String::new(),
                pub_date: None,
                install_mode: info.install_mode,
                can_auto_update: info.can_auto_update,
                is_debug_build: info.is_debug_build,
                release_url: info.release_page_url,
                skipped_version: info.skipped_version,
                error: None,
            }
        }
        Err(err) => {
            let err_str = err.to_string();
            let status = if is_not_found_error(&err_str) {
                "no_release"
            } else {
                "error"
            };
            UpdateCheckResponse {
                status: status.to_string(),
                available: false,
                current_version: info.current_version,
                latest_version: None,
                notes: String::new(),
                pub_date: None,
                install_mode: info.install_mode,
                can_auto_update: info.can_auto_update,
                is_debug_build: info.is_debug_build,
                release_url: info.release_page_url,
                skipped_version: info.skipped_version,
                error: if status == "no_release" {
                    None
                } else {
                    Some(err_str)
                },
            }
        }
    }
}

pub async fn install_pending_update(
    app: &AppHandle,
    state: &UpdaterState,
) -> Result<(), String> {
    let (_mode, can_auto) = detect_install_mode();
    if !can_auto {
        return Err(
            "In-app auto-update requires Windows NSIS or Linux AppImage; please download from GitHub Releases."
                .to_string(),
        );
    }

    if state
        .installing
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return Err("An update is already being installed.".to_string());
    }

    struct InstallGuard<'a>(&'a AtomicBool);
    impl<'a> Drop for InstallGuard<'a> {
        fn drop(&mut self) {
            self.0.store(false, Ordering::SeqCst);
        }
    }
    let _guard = InstallGuard(&state.installing);

    let maybe_update = {
        let mut lock = state.pending.lock().await;
        lock.take()
    };

    let update = match maybe_update {
        Some(u) => u,
        None => {
            let updater = build_updater(app).await?;
            updater
                .check()
                .await
                .map_err(|e| format!("Failed to re-check update: {}", e))?
                .ok_or_else(|| "No update available to install.".to_string())?
        }
    };

    let _ = app.emit(
        "updater:progress",
        json!({
            "phase": "downloading",
            "downloaded": 0u64,
            "total": 0u64,
            "percent": 0.0f64,
        }),
    );

    let app_chunk = app.clone();
    let app_finish = app.clone();
    let downloaded_acc = Arc::new(std::sync::Mutex::new((0u64, Instant::now())));
    let downloaded_ref = Arc::clone(&downloaded_acc);

    let install_res = update
        .download_and_install(
            move |chunk_len, content_len| {
                if let Ok(mut st) = downloaded_ref.lock() {
                    st.0 = st.0.saturating_add(chunk_len as u64);
                    let total = content_len.unwrap_or(0);
                    let now = Instant::now();
                    let finished_bytes = total > 0 && st.0 >= total;
                    if finished_bytes || now.duration_since(st.1) >= Duration::from_millis(80) {
                        st.1 = now;
                        let percent = if total > 0 {
                            ((st.0 as f64 / total as f64) * 100.0).clamp(0.0, 100.0)
                        } else {
                            0.0
                        };
                        let _ = app_chunk.emit(
                            "updater:progress",
                            json!({
                                "phase": "downloading",
                                "downloaded": st.0,
                                "total": total,
                                "percent": percent,
                            }),
                        );
                    }
                }
            },
            move || {
                let _ = app_finish.emit(
                    "updater:progress",
                    json!({
                        "phase": "installing",
                        "percent": 100.0f64,
                    }),
                );
            },
        )
        .await;

    if let Err(err) = install_res {
        let msg = format!("Update download/install failed: {}", err);
        let _ = app.emit(
            "updater:progress",
            json!({
                "phase": "error",
                "error": msg,
            }),
        );
        return Err(msg);
    }

    let _ = app.emit(
        "updater:progress",
        json!({
            "phase": "restarting",
            "percent": 100.0f64,
        }),
    );

    // Give the UI a brief moment to paint the restarting state before process relaunch.
    tokio::time::sleep(Duration::from_millis(250)).await;
    app.restart();
}

pub fn validate_external_url(url: &str) -> Result<String, String> {
    let trimmed = url.trim();
    let parsed = tauri::Url::parse(trimmed).map_err(|e| format!("Invalid URL: {}", e))?;
    match parsed.scheme() {
        "https" | "http" => Ok(parsed.to_string()),
        other => Err(format!("Unsupported URL scheme: {}", other)),
    }
}

pub fn open_external_url(url: &str) -> Result<(), String> {
    let safe_url = validate_external_url(url)?;

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        std::process::Command::new("cmd")
            .args(["/C", "start", "", &safe_url])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .map_err(|e| format!("Failed to open browser: {}", e))?;
        return Ok(());
    }

    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(&safe_url)
            .spawn()
            .map_err(|e| format!("Failed to open browser: {}", e))?;
        return Ok(());
    }

    #[cfg(target_os = "linux")]
    {
        std::process::Command::new("xdg-open")
            .arg(&safe_url)
            .spawn()
            .map_err(|e| format!("Failed to open browser: {}", e))?;
        return Ok(());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_detect_install_mode() {
        assert_eq!(detect_install_mode_from("windows", false), ("windows_nsis", true));
        assert_eq!(detect_install_mode_from("linux", true), ("linux_appimage", true));
        assert_eq!(detect_install_mode_from("linux", false), ("linux_external", false));
        assert_eq!(detect_install_mode_from("macos", false), ("macos_bundle", true));
    }

    #[test]
    fn test_release_page_url() {
        assert_eq!(
            release_page_url(None),
            "https://github.com/EjuneG/oto/releases/latest"
        );
        assert_eq!(
            release_page_url(Some("2.1.0")),
            "https://github.com/EjuneG/oto/releases/tag/v2.1.0"
        );
        assert_eq!(
            release_page_url(Some("v2.1.0")),
            "https://github.com/EjuneG/oto/releases/tag/v2.1.0"
        );
    }

    #[test]
    fn test_validate_external_url() {
        assert!(validate_external_url("https://github.com/EjuneG/oto/releases").is_ok());
        assert!(validate_external_url("http://example.com").is_ok());
        assert!(validate_external_url("javascript:alert(1)").is_err());
        assert!(validate_external_url("file:///etc/passwd").is_err());
        assert!(validate_external_url("not a url").is_err());
    }

    #[test]
    fn test_is_not_found_error() {
        assert!(is_not_found_error("HTTP status client error (404 Not Found)"));
        assert!(is_not_found_error("Could not fetch a valid release JSON from the remote"));
        assert!(!is_not_found_error("connection timed out"));
    }
}
