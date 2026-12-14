use crate::audio::AudioCommand;
use crate::db::{to_num_id, Database};
use crate::providers;
use crate::ytdlp;
use crate::AppState;
use serde_json::{json, Value};
use std::path::PathBuf;
use tauri::{AppHandle, Emitter, Manager};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
#[cfg(unix)]
use tokio::net::{UnixListener, UnixStream};
#[cfg(windows)]
use tokio::net::{TcpListener, TcpStream};

pub const WINDOWS_IPC_PORT: u16 = 18421;

pub fn socket_path() -> PathBuf {
    Database::resolve_base_dir().join("oto.sock")
}

pub fn start_ipc_server(app: AppHandle) {
    #[cfg(unix)]
    {
        let sock = socket_path();
        if let Some(parent) = sock.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if sock.exists() {
            let _ = std::fs::remove_file(&sock);
        }

        tauri::async_runtime::spawn(async move {
            let listener = match UnixListener::bind(&sock) {
                Ok(l) => l,
                Err(e) => {
                    eprintln!("[oto-ipc] failed to bind {:?}: {}", sock, e);
                    return;
                }
            };

            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    continue;
                };
                let app_clone = app.clone();
                tokio::spawn(async move {
                    let mut reader = BufReader::new(stream);
                    let mut line = String::new();
                    if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                        return;
                    }
                    let req: Value = serde_json::from_str(line.trim()).unwrap_or(Value::Null);
                    let resp = handle_ipc_request(&app_clone, &req);
                    let mut stream = reader.into_inner();
                    if let Ok(mut payload) = serde_json::to_vec(&resp) {
                        payload.push(b'\n');
                        let _ = stream.write_all(&payload).await;
                        let _ = stream.flush().await;
                    }
                });
            }
        });
    }

    #[cfg(windows)]
    {
        tauri::async_runtime::spawn(async move {
            let listener = match TcpListener::bind(("127.0.0.1", WINDOWS_IPC_PORT)).await {
                Ok(l) => l,
                Err(e) => {
                    eprintln!("[oto-ipc] failed to bind 127.0.0.1:{}: {}", WINDOWS_IPC_PORT, e);
                    return;
                }
            };

            loop {
                let Ok((stream, _)) = listener.accept().await else {
                    continue;
                };
                let app_clone = app.clone();
                tokio::spawn(async move {
                    let mut reader = BufReader::new(stream);
                    let mut line = String::new();
                    if reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                        return;
                    }
                    let req: Value = serde_json::from_str(line.trim()).unwrap_or(Value::Null);
                    let resp = handle_ipc_request(&app_clone, &req);
                    let mut stream = reader.into_inner();
                    if let Ok(mut payload) = serde_json::to_vec(&resp) {
                        payload.push(b'\n');
                        let _ = stream.write_all(&payload).await;
                        let _ = stream.flush().await;
                    }
                });
            }
        });
    }
}

fn handle_ipc_request(app: &AppHandle, req: &Value) -> Value {
    let action = req.get("action").and_then(|v| v.as_str()).unwrap_or("");
    let Some(state) = app.try_state::<AppState>() else {
        return json!({ "ok": false, "error": "AppState unavailable" });
    };

    match action {
        "status" => {
            let live_state = state
                .mini
                .last_state
                .lock()
                .ok()
                .and_then(|g| g.clone())
                .or_else(|| {
                    state
                        .db
                        .get_kv("last_player_state")
                        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
                });
            let latest_track = state.db.get_latest_played_track();
            json!({
                "ok": true,
                "guiRunning": true,
                "playerState": live_state,
                "latestTrack": latest_track
            })
        }
        "refresh" => {
            let pid = req.get("playlistId").and_then(|v| v.as_i64());
            let open = req.get("open").and_then(|v| v.as_bool()).unwrap_or(false);
            let toast = req.get("toast").and_then(|v| v.as_str()).map(|s| s.to_string());
            let _ = app.emit(
                "library:refresh",
                json!({
                    "playlistId": pid,
                    "open": open,
                    "toast": toast
                }),
            );
            if open {
                if let Some(id) = pid {
                    let _ = app.emit("changeRouteTo", json!(format!("/playlist/{}", id)));
                }
            }
            json!({ "ok": true, "guiNotified": true })
        }
        "play_playlist" => {
            let pid = req.get("playlistId").and_then(|v| v.as_i64()).unwrap_or(1);
            let shuffle = req.get("shuffle").and_then(|v| v.as_bool()).unwrap_or(false);
            let open = req.get("open").and_then(|v| v.as_bool()).unwrap_or(true);
            let toast = req.get("toast").and_then(|v| v.as_str()).map(|s| s.to_string());
            state.db.record_playlist_play(pid);
            let _ = app.emit(
                "library:refresh",
                json!({
                    "playlistId": pid,
                    "open": open,
                    "toast": toast
                }),
            );
            let _ = app.emit(
                "playPlaylist",
                json!({
                    "playlistId": pid,
                    "shuffle": shuffle,
                    "open": open
                }),
            );
            json!({ "ok": true, "guiNotified": true })
        }
        "play_track" => {
            let tid = req.get("trackId").and_then(|v| v.as_i64()).unwrap_or(0);
            let _ = app.emit("playTrack", json!({ "trackId": tid }));
            json!({ "ok": true, "guiNotified": true })
        }
        "command" => {
            let cmd = req.get("command").and_then(|v| v.as_str()).unwrap_or("");
            match cmd {
                "play" | "toggle" => {
                    let _ = app.emit("play", Value::Null);
                }
                "pause" => {
                    let _ = state.audio.send(AudioCommand::Pause);
                    let _ = app.emit("pause", Value::Null);
                }
                "next" => {
                    let _ = app.emit("next", Value::Null);
                }
                "previous" | "prev" => {
                    let _ = app.emit("previous", Value::Null);
                }
                "like" => {
                    let _ = app.emit("like", Value::Null);
                }
                "shuffle" => {
                    let _ = app.emit("shuffle", Value::Null);
                }
                "repeat" => {
                    let _ = app.emit("repeat", Value::Null);
                }
                _ => {
                    return json!({ "ok": false, "error": format!("Unknown command: {}", cmd) });
                }
            }
            json!({ "ok": true, "guiNotified": true })
        }
        _ => json!({ "ok": false, "error": format!("Unknown action: {}", action) }),
    }
}

async fn send_ipc(req: Value) -> Option<Value> {
    #[cfg(unix)]
    let stream = {
        let sock = socket_path();
        UnixStream::connect(&sock).await.ok()?
    };
    #[cfg(windows)]
    let stream = TcpStream::connect(("127.0.0.1", WINDOWS_IPC_PORT)).await.ok()?;

    let mut reader = BufReader::new(stream);
    let mut payload = serde_json::to_vec(&req).ok()?;
    payload.push(b'\n');
    reader.get_mut().write_all(&payload).await.ok()?;
    reader.get_mut().flush().await.ok()?;

    let mut line = String::new();
    let n = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        reader.read_line(&mut line),
    )
    .await
    .ok()?
    .ok()?;
    if n == 0 {
        return None;
    }
    serde_json::from_str(line.trim()).ok()
}

pub fn maybe_run_cli() -> bool {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(first) = args.first().map(|s| s.as_str()) else {
        return false;
    };

    let is_cli = matches!(
        first,
        "now"
            | "status"
            | "history"
            | "taste"
            | "profile"
            | "search"
            | "playlist"
            | "playlists"
            | "play"
            | "pause"
            | "toggle"
            | "next"
            | "prev"
            | "previous"
            | "like"
            | "serve"
            | "web"
            | "vault"
            | "sync"
            | "help"
            | "--help"
            | "-h"
            | "--version"
            | "-V"
    );

    if !is_cli {
        return false;
    }

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("Failed to build Tokio runtime for Oto CLI");

    let code = rt.block_on(run_cli(args));
    std::process::exit(code);
}

fn init_headless_db() -> Result<Database, String> {
    let db = Database::init()?;
    if let Some(saved_proxy) = db.get_kv("proxy_uri").filter(|s| !s.trim().is_empty()) {
        ytdlp::set_configured_proxy(Some(saved_proxy));
    }
    Ok(db)
}

fn format_duration_ms(ms: i64) -> String {
    let total_secs = (ms.max(0) / 1000) as u64;
    let mins = total_secs / 60;
    let secs = total_secs % 60;
    format!("{}:{:02}", mins, secs)
}

fn extract_artists_str(track: &Value) -> String {
    track
        .get("ar")
        .or_else(|| track.get("artists"))
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|a| a.get("name").and_then(|n| n.as_str()))
                .collect::<Vec<_>>()
                .join(", ")
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Unknown Artist".to_string())
}

fn extract_album_str(track: &Value) -> String {
    track
        .get("al")
        .or_else(|| track.get("album"))
        .and_then(|v| v.get("name"))
        .and_then(|n| n.as_str())
        .unwrap_or("Single")
        .to_string()
}

fn print_help() {
    println!(
        "Oto CLI — Studio Cassette Companion & Headless Music Engine

USAGE:
  oto                                      Launch Oto desktop application
  oto now [--json]                         Show currently playing / latest track & recent history
  oto history [--limit N] [--json]         Show recently played tracks (personal desktop profile)
  oto taste [--json]                       Show personal taste profile (liked songs, personal playlists & top history)
  oto search <query> [--limit N] [--source catalog|youtube|bilibili|local] [--json]
                                           Search tracks and index them into local SQLite database
  oto playlist list [--all|--family] [--json]
                                           List personal playlists (use --all to include family/web playlists)
  oto playlist show <id> [--json]          Show tracks inside a playlist
  oto playlist rename <id> <new_name>      Rename a playlist
  oto playlist owner <id> <me|family>      Set playlist ownership ('me' for personal, 'family' to isolate from CLI taste)
  oto playlist create <name> [OPTIONS]     Create a new playlist and populate tracks
      --desc <text>                        Optional playlist description
      --owner <me|family>                  Playlist owner (default: me)
      --tracks, -t <id1,id2,...>           Comma-separated track IDs or raw IDs (e.g. yt:...)
      --query, -q <query>                  Search and add best-matching track (can be repeated)
      --open                               Navigate Oto GUI to the new playlist (does not interrupt playback)
      --play                               Start playing the new playlist immediately in Oto GUI
      --shuffle                            Used with --play to shuffle playback
      --json                               Output JSON result
  oto playlist add <playlist_id> [id...] [--tracks <ids>] [-q <query>...] [--open] [--play] [--json]
                                           Add tracks to an existing playlist
  oto playlist remove <playlist_id> <id...> Remove track(s) from a playlist
  oto playlist delete <playlist_id>        Delete a playlist
  oto play [track_id_or_query] [--playlist <id>] [--shuffle]
                                           Resume playback, play a specific track, or play a playlist
  oto pause | toggle | next | prev | like  Control active Oto desktop player
  oto serve [start|stop|status] [--port N] Manage background LAN / Mobile Web Host daemon (persists after closing terminal)
  oto vault [status|sync|cache] [--dir <path>] [--remote <rclone_remote>]
                                           Sync playlists, liked songs, covers & audio with Cloud Vault (e.g. 20TB Google Drive)"
    );
}

fn web_host_pid_path() -> PathBuf {
    Database::resolve_base_dir().join("web-host.pid")
}

fn web_host_log_path() -> PathBuf {
    Database::resolve_base_dir().join("web-host.log")
}

fn read_running_daemon_pid() -> Option<u32> {
    let pid_path = web_host_pid_path();
    let content = std::fs::read_to_string(&pid_path).ok()?;
    let pid: u32 = content.trim().parse().ok()?;
    if pid == 0 {
        return None;
    }
    if PathBuf::from(format!("/proc/{}", pid)).exists() {
        Some(pid)
    } else {
        let _ = std::fs::remove_file(&pid_path);
        None
    }
}

fn has_systemd_user_service() -> bool {
    if let Some(home) = dirs::home_dir() {
        if home
            .join(".config/systemd/user/oto-web.service")
            .is_file()
        {
            return true;
        }
    }
    false
}

fn is_systemd_service_active() -> bool {
    if !has_systemd_user_service() {
        return false;
    }
    std::process::Command::new("systemctl")
        .args(["--user", "is-active", "--quiet", "oto-web.service"])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn stop_existing_daemon() -> bool {
    let mut stopped_any = false;
    if is_systemd_service_active() {
        let _ = std::process::Command::new("systemctl")
            .args(["--user", "stop", "oto-web.service"])
            .status();
        stopped_any = true;
    }
    if let Some(pid) = read_running_daemon_pid() {
        let _ = std::process::Command::new("kill")
            .arg(pid.to_string())
            .status();
        for _ in 0..20 {
            if !PathBuf::from(format!("/proc/{}", pid)).exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        let _ = std::fs::remove_file(web_host_pid_path());
        stopped_any = true;
    }
    stopped_any
}

async fn cmd_serve(args: &[String], json_flag: bool) -> i32 {
    let db = match init_headless_db() {
        Ok(d) => std::sync::Arc::new(d),
        Err(e) => {
            eprintln!("Error initializing database: {}", e);
            return 1;
        }
    };

    let mut subcmd = "start";
    let mut foreground = false;
    let mut port = db
        .get_kv("web_host_port")
        .and_then(|s| s.parse::<u16>().ok())
        .filter(|&p| p >= 1024)
        .unwrap_or(crate::web_server::DEFAULT_WEB_PORT);

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "start" | "stop" | "status" | "restart" => {
                subcmd = args[i].as_str();
                i += 1;
            }
            "--foreground" | "-f" => {
                foreground = true;
                i += 1;
            }
            "--port" | "-p" if i + 1 < args.len() => {
                if let Ok(p) = args[i + 1].parse::<u16>() {
                    if p >= 1024 {
                        port = p;
                    }
                }
                i += 2;
            }
            _ => {
                i += 1;
            }
        }
    }

    if subcmd == "stop" {
        let stopped = stop_existing_daemon();
        if json_flag {
            println!("{}", json!({ "ok": true, "stopped": stopped }));
        } else if stopped {
            println!("OK · Oto background Web Host stopped.");
        } else {
            println!("Oto background Web Host is not running.");
        }
        return 0;
    }

    if subcmd == "status" {
        let pid = read_running_daemon_pid();
        let ips = crate::web_server::discover_lan_ips().await;
        let mut urls: Vec<String> = ips
            .into_iter()
            .map(|ip| format!("http://{}:{}", ip, port))
            .collect();
        urls.push(format!("http://127.0.0.1:{}", port));
        urls.dedup();

        let port_open = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .is_ok();

        if json_flag {
            println!(
                "{}",
                serde_json::to_string_pretty(&json!({
                    "running": port_open,
                    "systemdActive": is_systemd_service_active(),
                    "daemonPid": pid,
                    "port": port,
                    "urls": urls
                }))
                .unwrap_or_default()
            );
        } else if port_open {
            if is_systemd_service_active() {
                println!(
                    "Oto Web Host is ONLINE (systemd auto-start service `oto-web.service`, port {}):",
                    port
                );
            } else if let Some(p) = pid {
                println!("Oto Web Host is ONLINE (background daemon PID {}, port {}):", p, port);
            } else {
                println!("Oto Web Host is ONLINE (hosted by Oto desktop app, port {}):", port);
            }
            for u in &urls {
                println!("  -> {}", u);
            }
        } else {
            println!("Oto Web Host is OFFLINE (port {}). Run `oto serve` to start in background.", port);
        }
        return 0;
    }

    // Default (`oto serve` or `oto serve start` without `--foreground`): spawn detached daemon
    if !foreground {
        if has_systemd_user_service() && port == crate::web_server::DEFAULT_WEB_PORT {
            stop_existing_daemon();
            let status = std::process::Command::new("systemctl")
                .args(["--user", "start", "oto-web.service"])
                .status();
            if status.map(|s| s.success()).unwrap_or(false) {
                for _ in 0..30 {
                    if tokio::net::TcpStream::connect(("127.0.0.1", port))
                        .await
                        .is_ok()
                    {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                }
                let ips = crate::web_server::discover_lan_ips().await;
                println!(
                    "OK · Oto Web Host started via systemd (`oto-web.service`, port {}).",
                    port
                );
                for ip in ips {
                    println!("  -> http://{}:{}", ip, port);
                }
                println!("  -> http://127.0.0.1:{}", port);
                return 0;
            }
        }
        stop_existing_daemon();

        // Check if desktop app is already serving the port
        if tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .is_ok()
        {
            let ips = crate::web_server::discover_lan_ips().await;
            println!("Oto Web Host is already active on port {}:", port);
            for ip in ips {
                println!("  -> http://{}:{}", ip, port);
            }
            println!("  -> http://127.0.0.1:{}", port);
            return 0;
        }

        let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("oto"));
        let log_path = web_host_log_path();
        if let Some(parent) = log_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let log_file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)
            .ok();
        let err_file = log_file.as_ref().and_then(|f| f.try_clone().ok());

        let mut cmd = std::process::Command::new(exe);
        cmd.args(["serve", "--foreground", "--port", &port.to_string()])
            .stdin( std::process::Stdio::null());

        if let Some(f) = log_file {
            cmd.stdout(std::process::Stdio::from(f));
        } else {
            cmd.stdout(std::process::Stdio::null());
        }
        if let Some(f) = err_file {
            cmd.stderr(std::process::Stdio::from(f));
        } else {
            cmd.stderr(std::process::Stdio::null());
        }

        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            cmd.process_group(0);
        }

        match cmd.spawn() {
            Ok(child) => {
                let pid = child.id();
                let _ = std::fs::write(web_host_pid_path(), pid.to_string());

                // Wait up to 1.5s for port to become ready
                for _ in 0..30 {
                    if tokio::net::TcpStream::connect(("127.0.0.1", port))
                        .await
                        .is_ok()
                    {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                }

                let ips = crate::web_server::discover_lan_ips().await;
                let mut urls: Vec<String> = ips
                    .into_iter()
                    .map(|ip| format!("http://{}:{}", ip, port))
                    .collect();
                urls.push(format!("http://127.0.0.1:{}", port));
                urls.dedup();

                if json_flag {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&json!({
                            "ok": true,
                            "daemonPid": pid,
                            "port": port,
                            "urls": urls
                        }))
                        .unwrap_or_default()
                    );
                } else {
                    println!(
                        "OK · Oto Web Host started in background (PID {}, port {}).",
                        pid, port
                    );
                    for u in &urls {
                        println!("  -> {}", u);
                    }
                    println!("You can safely close this terminal. Run `oto serve stop` to stop.");
                }
                return 0;
            }
            Err(e) => {
                eprintln!("Failed to spawn background daemon: {}", e);
                return 1;
            }
        }
    }

    // Foreground daemon loop (`--foreground`)
    let covers = std::sync::Arc::new(crate::covers::CoverFetcher::new());
    let jobs = std::sync::Arc::new(crate::ytdlp::ImportJobs::default());
    let manager = std::sync::Arc::new(crate::web_server::WebHostManager::new(true, port));
    let ctx = crate::web_server::WebContext {
        db,
        covers,
        jobs,
        app: None,
        manager: std::sync::Arc::clone(&manager),
    };

    let status = manager.start_or_restart(ctx, true, port).await;
    if !status.get("running").and_then(|v| v.as_bool()).unwrap_or(false) {
        let err = status
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("Failed to bind port");
        eprintln!("Failed to start Oto Web Host: {}", err);
        return 1;
    }

    if json_flag {
        println!("{}", serde_json::to_string_pretty(&status).unwrap_or_default());
    } else {
        println!("Oto LAN & Mobile Web Host is running on port {}:", port);
        if let Some(urls) = status.get("urls").and_then(|v| v.as_array()) {
            for u in urls {
                if let Some(s) = u.as_str() {
                    println!("  -> {}", s);
                }
            }
        }
    }

    // Wait forever until terminated
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
    }
}

async fn run_cli(args: Vec<String>) -> i32 {
    let cmd = args.first().map(|s| s.as_str()).unwrap_or("help");
    let json_flag = args.iter().any(|a| a == "--json");

    match cmd {
        "help" | "--help" | "-h" => {
            print_help();
            0
        }
        "--version" | "-V" => {
            println!("oto {}", env!("CARGO_PKG_VERSION"));
            0
        }
        "now" | "status" => cmd_now(json_flag).await,
        "taste" | "profile" => cmd_taste(json_flag),
        "history" => {
            let mut limit = 15usize;
            let mut i = 1;
            while i < args.len() {
                if (args[i] == "--limit" || args[i] == "-n") && i + 1 < args.len() {
                    limit = args[i + 1].parse().unwrap_or(15);
                    i += 2;
                } else {
                    i += 1;
                }
            }
            cmd_history(limit, json_flag)
        }
        "search" => cmd_search(&args[1..], json_flag).await,
        "playlist" | "playlists" => cmd_playlist(&args[1..], json_flag).await,
        "play" => cmd_play(&args[1..], json_flag).await,
        "serve" | "web" => cmd_serve(&args[1..], json_flag).await,
        "vault" | "sync" => cmd_vault(&args[1..], json_flag).await,
        "pause" | "toggle" | "next" | "prev" | "previous" | "like" => {
            let mapped = if cmd == "prev" { "previous" } else { cmd };
            if let Some(resp) = send_ipc(json!({ "action": "command", "command": mapped })).await {
                if json_flag {
                    println!("{}", serde_json::to_string_pretty(&resp).unwrap_or_default());
                } else {
                    println!("OK · sent '{}' to running Oto instance.", mapped);
                }
                0
            } else if mapped == "like" {
                // Fallback: like the latest played track in SQLite
                if let Ok(db) = init_headless_db() {
                    if let Some(latest) = db.get_latest_played_track() {
                        if let Some(tid) = latest.get("id").and_then(|v| v.as_i64()) {
                            let _ = db.like_track(tid, true);
                            println!(
                                "OK · liked '{}' (ID {}) in database.",
                                latest.get("name").and_then(|v| v.as_str()).unwrap_or(""),
                                tid
                            );
                            return 0;
                        }
                    }
                }
                eprintln!("Error: Oto GUI is not running on socket.");
                1
            } else {
                eprintln!("Error: Oto desktop player is not reachable via IPC socket (if it was started before this update, restart Oto once to enable live remote control).");
                1
            }
        }
        _ => {
            print_help();
            1
        }
    }
}

async fn cmd_now(json_flag: bool) -> i32 {
    let ipc_resp = send_ipc(json!({ "action": "status" })).await;
    let db = match init_headless_db() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("Database error: {}", e);
            return 1;
        }
    };

    let kv_state = db
        .get_kv("last_player_state")
        .and_then(|s| serde_json::from_str::<Value>(&s).ok());
    let live_state = ipc_resp
        .as_ref()
        .and_then(|r| r.get("playerState"))
        .filter(|v| !v.is_null())
        .cloned()
        .or(kv_state);

    let latest_track = db.get_latest_played_track();
    let recent_history = db.get_play_history(5);
    let gui_socket_connected = ipc_resp.is_some();

    if json_flag {
        let out = json!({
            "guiSocketConnected": gui_socket_connected,
            "playerState": live_state,
            "latestTrack": latest_track,
            "recentHistory": recent_history
        });
        println!("{}", serde_json::to_string_pretty(&out).unwrap_or_default());
        return 0;
    }

    if let Some(ref st) = live_state {
        let title = st
            .get("title")
            .or_else(|| st.pointer("/currentTrack/name"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let artist = st
            .get("artist")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let playing = st.get("playing").and_then(|v| v.as_bool()).unwrap_or(false);
        if !title.is_empty() {
            println!(
                "NOW PLAYING [{}] · {} — {}",
                if playing { "PLAYING" } else { "PAUSED" },
                artist,
                title
            );
        }
    }

    if let Some(ref tr) = latest_track {
        let id = tr.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
        let raw_id = tr.get("rawId").and_then(|v| v.as_str()).unwrap_or("");
        let name = tr.get("name").and_then(|v| v.as_str()).unwrap_or("");
        let artist = extract_artists_str(tr);
        let album = extract_album_str(tr);
        let dt = tr.get("dt").and_then(|v| v.as_i64()).unwrap_or(0);
        println!(
            "CURRENT / LATEST TRACK:\n  ID: {} ({})\n  Title: {}\n  Artist: {}\n  Album: {}\n  Duration: {}",
            id,
            raw_id,
            name,
            artist,
            album,
            format_duration_ms(dt)
        );
    } else {
        println!("No track played yet.");
    }

    if !recent_history.is_empty() {
        println!("\nRECENTLY PLAYED:");
        for (idx, item) in recent_history.iter().enumerate() {
            if let Some(song) = item.get("song") {
                let id = song.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
                let raw_id = song.get("rawId").and_then(|v| v.as_str()).unwrap_or("");
                let name = song.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let artist = extract_artists_str(song);
                let plays = item.get("playCount").and_then(|v| v.as_i64()).unwrap_or(1);
                println!(
                    "  {:02}. {} — {} [id: {} / {}, plays: {}]",
                    idx + 1,
                    artist,
                    name,
                    id,
                    raw_id,
                    plays
                );
            }
        }
    }
    0
}

fn cmd_history(limit: usize, json_flag: bool) -> i32 {
    let db = match init_headless_db() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("Database error: {}", e);
            return 1;
        }
    };
    let history = db.get_play_history(limit);
    if json_flag {
        println!("{}", serde_json::to_string_pretty(&history).unwrap_or_default());
        return 0;
    }
    if history.is_empty() {
        println!("No playback history yet.");
        return 0;
    }
    for (idx, item) in history.iter().enumerate() {
        if let Some(song) = item.get("song") {
            let id = song.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
            let raw_id = song.get("rawId").and_then(|v| v.as_str()).unwrap_or("");
            let name = song.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let artist = extract_artists_str(song);
            let plays = item.get("playCount").and_then(|v| v.as_i64()).unwrap_or(1);
            println!(
                "{:02}. {} — {}  (id: {}, raw: {}, plays: {})",
                idx + 1,
                artist,
                name,
                id,
                raw_id,
                plays
            );
        }
    }
    0
}

fn cmd_taste(json_flag: bool) -> i32 {
    let db = match init_headless_db() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("Database error: {}", e);
            return 1;
        }
    };

    let liked_detail = db.get_playlist_detail(crate::db::LIKED_PLAYLIST_ID);
    let liked_tracks = liked_detail
        .as_ref()
        .and_then(|d| d.pointer("/playlist/tracks"))
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();

    let my_playlists = db.list_playlists_filtered(Some("me"));
    let history = db.get_play_history(20);

    if json_flag {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "owner": "me",
                "likedTracks": liked_tracks,
                "playlists": my_playlists,
                "recentHistory": history
            }))
            .unwrap_or_default()
        );
        return 0;
    }

    println!("=== PERSONAL TASTE PROFILE (owner: me) ===");
    println!("\n1. LIKED SONGS ({}):", liked_tracks.len());
    for (idx, t) in liked_tracks.iter().enumerate() {
        let tid = t.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
        let tname = t.get("name").and_then(|v| v.as_str()).unwrap_or("");
        let artist = extract_artists_str(t);
        println!("  {:02}. [{}] {} — {}", idx + 1, tid, artist, tname);
    }

    println!("\n2. PERSONAL PLAYLISTS ({}):", my_playlists.len());
    for p in &my_playlists {
        let id = p.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
        let name = p.get("name").and_then(|v| v.as_str()).unwrap_or("");
        let count = p.get("trackCount").and_then(|v| v.as_i64()).unwrap_or(0);
        let desc = p.get("description").and_then(|v| v.as_str()).unwrap_or("");
        if desc.is_empty() {
            println!("  [{}] {} ({} tracks)", id, name, count);
        } else {
            println!("  [{}] {} ({} tracks) — {}", id, name, count, desc);
        }
    }

    println!("\n3. PERSONAL PLAY HISTORY (Top/Recent {}):", history.len());
    for (idx, item) in history.iter().enumerate() {
        if let Some(song) = item.get("song") {
            let id = song.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
            let name = song.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let artist = extract_artists_str(song);
            let plays = item.get("playCount").and_then(|v| v.as_i64()).unwrap_or(1);
            println!("  {:02}. {} — {} [id: {}, plays: {}]", idx + 1, artist, name, id, plays);
        }
    }
    0
}

async fn search_tracks_internal(
    db: &Database,
    query: &str,
    limit: usize,
    source: &str,
) -> Vec<Value> {
    let res = providers::search_all(db, query, 1, limit as i64, 0, source).await;
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();

    if let Some(local_arr) = res.pointer("/result/localSongs").and_then(|v| v.as_array()) {
        for s in local_arr {
            if let Some(id) = s.get("id").and_then(|v| v.as_i64()) {
                if seen.insert(id) {
                    out.push(s.clone());
                }
            }
        }
    }
    if let Some(songs_arr) = res.pointer("/result/songs").and_then(|v| v.as_array()) {
        for s in songs_arr {
            if let Some(id) = s.get("id").and_then(|v| v.as_i64()) {
                if seen.insert(id) {
                    // Ensure cached search items are also persisted in `tracks` table
                    if db.get_track_json(id).is_none() {
                        if let Ok(input) = serde_json::from_value::<crate::db::TrackInput>(json!({
                            "id": s.get("rawId").and_then(|v| v.as_str()).unwrap_or(&id.to_string()),
                            "name": s.get("name").and_then(|v| v.as_str()).unwrap_or("Unknown"),
                            "dt": s.get("dt").and_then(|v| v.as_i64()).unwrap_or(210_000),
                            "artists": s.get("ar").or_else(|| s.get("artists")).cloned().unwrap_or_else(|| json!([])),
                            "album": s.get("al").or_else(|| s.get("album")).cloned(),
                            "sourceUrl": s.get("sourceUrl"),
                            "sourceType": s.get("sourceType")
                        })) {
                            let _ = db.upsert_track(&input);
                        }
                    }
                    out.push(s.clone());
                }
            }
        }
    }
    out.truncate(limit);
    out
}

async fn cmd_search(args: &[String], json_flag: bool) -> i32 {
    let mut limit = 10usize;
    let mut source = "catalog".to_string();
    let mut query_parts = Vec::new();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--limit" | "-n" if i + 1 < args.len() => {
                limit = args[i + 1].parse().unwrap_or(10);
                i += 2;
            }
            "--source" | "-s" if i + 1 < args.len() => {
                source = args[i + 1].clone();
                i += 2;
            }
            "--json" => {
                i += 1;
            }
            other => {
                query_parts.push(other.to_string());
                i += 1;
            }
        }
    }

    let query = query_parts.join(" ").trim().to_string();
    if query.is_empty() {
        eprintln!("Usage: oto search <query> [--limit N] [--source catalog|youtube|bilibili|local] [--json]");
        return 1;
    }

    let db = match init_headless_db() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("Database error: {}", e);
            return 1;
        }
    };

    let songs = search_tracks_internal(&db, &query, limit, &source).await;
    if json_flag {
        println!("{}", serde_json::to_string_pretty(&songs).unwrap_or_default());
        return 0;
    }

    if songs.is_empty() {
        println!("No tracks found for '{}'.", query);
        return 0;
    }

    println!("SEARCH RESULTS FOR '{}' ({} tracks):", query, songs.len());
    for (idx, s) in songs.iter().enumerate() {
        let id = s.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
        let raw_id = s.get("rawId").and_then(|v| v.as_str()).unwrap_or("");
        let name = s.get("name").and_then(|v| v.as_str()).unwrap_or("");
        let artist = extract_artists_str(s);
        let album = extract_album_str(s);
        let dt = s.get("dt").and_then(|v| v.as_i64()).unwrap_or(0);
        println!(
            "  {:02}. [{}] ({}) {} — {} · {} [{}]",
            idx + 1,
            id,
            raw_id,
            artist,
            name,
            album,
            format_duration_ms(dt)
        );
    }
    0
}

async fn resolve_tracks_from_flags(
    db: &Database,
    raw_track_tokens: &[String],
    queries: &[String],
) -> Vec<i64> {
    let mut track_ids: Vec<i64> = Vec::new();
    for tok in raw_track_tokens {
        for part in tok.split(',') {
            let trimmed = part.trim();
            if !trimmed.is_empty() {
                let nid = to_num_id(trimmed);
                if !track_ids.contains(&nid) {
                    track_ids.push(nid);
                }
            }
        }
    }

    for q in queries {
        let q_trim = q.trim();
        if q_trim.is_empty() {
            continue;
        }
        let matches = search_tracks_internal(db, q_trim, 3, "catalog").await;
        if let Some(first) = matches.first() {
            if let Some(id) = first.get("id").and_then(|v| v.as_i64()) {
                if !track_ids.contains(&id) {
                    track_ids.push(id);
                }
            }
        }
    }

    track_ids
}

async fn cmd_playlist(args: &[String], json_flag: bool) -> i32 {
    let sub = args.first().map(|s| s.as_str()).unwrap_or("list");
    let db = match init_headless_db() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("Database error: {}", e);
            return 1;
        }
    };

    match sub {
        "list" | "ls" | "--all" | "-a" | "--family" | "--mine" => {
            let show_all = args.iter().any(|a| a == "--all" || a == "-a");
            let show_family = args.iter().any(|a| a == "--family");
            let filter = if show_all {
                None
            } else if show_family {
                Some("family")
            } else {
                Some("me")
            };
            let playlists = db.list_playlists_filtered(filter);
            let total_all = db.list_playlists_filtered(None).len();
            if json_flag {
                println!("{}", serde_json::to_string_pretty(&playlists).unwrap_or_default());
                return 0;
            }
            println!("PLAYLISTS ({}):", playlists.len());
            for p in &playlists {
                let id = p.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
                let name = p.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let count = p.get("trackCount").and_then(|v| v.as_i64()).unwrap_or(0);
                let desc = p.get("description").and_then(|v| v.as_str()).unwrap_or("");
                let owner = p.get("owner").and_then(|v| v.as_str()).unwrap_or("me");
                let owner_badge = if owner != "me" {
                    format!(" [owner: {}]", owner)
                } else {
                    String::new()
                };
                if desc.is_empty() {
                    println!("  [{}]{} {} ({} tracks)", id, owner_badge, name, count);
                } else {
                    println!("  [{}]{} {} ({} tracks) — {}", id, owner_badge, name, count, desc);
                }
            }
            if filter == Some("me") && total_all > playlists.len() {
                println!(
                    "  ({} family/shared playlist(s) isolated · use `oto playlist list --all` to view)",
                    total_all - playlists.len()
                );
            }
            0
        }
        "owner" => {
            let Some(pid_str) = args.get(1) else {
                eprintln!("Usage: oto playlist owner <playlist_id> <me|family>");
                return 1;
            };
            let Some(new_owner) = args.get(2) else {
                eprintln!("Usage: oto playlist owner <playlist_id> <me|family>");
                return 1;
            };
            let pid: i64 = match pid_str.parse() {
                Ok(n) => n,
                Err(_) => {
                    eprintln!("Invalid playlist ID: {}", pid_str);
                    return 1;
                }
            };
            match db.set_playlist_owner(pid, new_owner) {
                Ok(()) => {
                    let _ = send_ipc(json!({ "action": "refresh", "playlistId": pid })).await;
                    if json_flag {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&json!({
                                "ok": true,
                                "playlistId": pid,
                                "owner": new_owner
                            }))
                            .unwrap_or_default()
                        );
                    } else {
                        println!("OK · playlist [{}] owner set to '{}'.", pid, new_owner);
                    }
                    0
                }
                Err(e) => {
                    eprintln!("Error: {}", e);
                    1
                }
            }
        }
        "show" | "detail" | "get" => {
            let Some(pid_str) = args.get(1) else {
                eprintln!("Usage: oto playlist show <playlist_id> [--json]");
                return 1;
            };
            let pid: i64 = pid_str.parse().unwrap_or(1);
            let Some(detail) = db.get_playlist_detail(pid) else {
                eprintln!("Playlist {} not found.", pid);
                return 1;
            };
            if json_flag {
                println!("{}", serde_json::to_string_pretty(&detail).unwrap_or_default());
                return 0;
            }
            if let Some(pl) = detail.get("playlist") {
                let name = pl.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let desc = pl.get("description").and_then(|v| v.as_str()).unwrap_or("");
                let owner = pl.get("owner").and_then(|v| v.as_str()).unwrap_or("me");
                let tracks = pl
                    .get("tracks")
                    .and_then(|v| v.as_array())
                    .cloned()
                    .unwrap_or_default();
                let owner_tag = if owner != "me" {
                    format!(" [ISOLATED FAMILY PLAYLIST · owner: {}]", owner)
                } else {
                    String::new()
                };
                println!("PLAYLIST [{}]{} · {} ({} tracks)", pid, owner_tag, name, tracks.len());
                if !desc.is_empty() {
                    println!("  Description: {}", desc);
                }
                for (idx, t) in tracks.iter().enumerate() {
                    let tid = t.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
                    let raw_id = t.get("rawId").and_then(|v| v.as_str()).unwrap_or("");
                    let tname = t.get("name").and_then(|v| v.as_str()).unwrap_or("");
                    let artist = extract_artists_str(t);
                    let dt = t.get("dt").and_then(|v| v.as_i64()).unwrap_or(0);
                    println!(
                        "  {:02}. [{}] ({}) {} — {} [{}]",
                        idx + 1,
                        tid,
                        raw_id,
                        artist,
                        tname,
                        format_duration_ms(dt)
                    );
                }
            }
            0
        }
        "create" | "new" => {
            let mut name_parts = Vec::new();
            let mut desc = String::new();
            let mut owner = "me".to_string();
            let mut raw_tracks = Vec::new();
            let mut queries = Vec::new();
            let mut open = false;
            let mut play = false;
            let mut shuffle = false;

            let mut i = 1;
            while i < args.len() {
                match args[i].as_str() {
                    "--desc" | "-d" if i + 1 < args.len() => {
                        desc = args[i + 1].clone();
                        i += 2;
                    }
                    "--owner" if i + 1 < args.len() => {
                        owner = args[i + 1].clone();
                        i += 2;
                    }
                    "--tracks" | "-t" if i + 1 < args.len() => {
                        raw_tracks.push(args[i + 1].clone());
                        i += 2;
                    }
                    "--query" | "-q" if i + 1 < args.len() => {
                        queries.push(args[i + 1].clone());
                        i += 2;
                    }
                    "--open" => {
                        open = true;
                        i += 1;
                    }
                    "--play" => {
                        play = true;
                        i += 1;
                    }
                    "--shuffle" => {
                        shuffle = true;
                        i += 1;
                    }
                    "--json" => {
                        i += 1;
                    }
                    other => {
                        name_parts.push(other.to_string());
                        i += 1;
                    }
                }
            }

            let name = name_parts.join(" ").trim().to_string();
            if name.is_empty() {
                eprintln!("Usage: oto playlist create <name> [--desc <text>] [--owner me|family] [--tracks id1,id2,...] [-q <query>...] [--open] [--play]");
                return 1;
            }

            let track_ids = resolve_tracks_from_flags(&db, &raw_tracks, &queries).await;
            let pid = match db.create_playlist_with_owner(&name, &desc, "", &owner) {
                Ok(id) => id,
                Err(e) => {
                    eprintln!("Failed to create playlist: {}", e);
                    return 1;
                }
            };

            let inserted_count = if !track_ids.is_empty() {
                db.add_tracks_to_playlist_ordered(pid, &track_ids)
                    .unwrap_or(0)
            } else {
                0
            };

            // Notify running GUI if reachable (default: refresh only, do NOT start playing unless --play)
            let ipc_payload = if play {
                json!({
                    "action": "play_playlist",
                    "playlistId": pid,
                    "shuffle": shuffle,
                    "open": open,
                    "toast": format!("PLAYING · {}", name)
                })
            } else {
                json!({
                    "action": "refresh",
                    "playlistId": pid,
                    "open": open,
                    "toast": format!("PLAYLIST CREATED · {}", name)
                })
            };
            let gui_notified = send_ipc(ipc_payload).await.is_some();

            let detail = db.get_playlist_detail(pid);
            if json_flag {
                let out = json!({
                    "ok": true,
                    "playlistId": pid,
                    "name": name,
                    "insertedCount": inserted_count,
                    "guiNotified": gui_notified,
                    "detail": detail
                });
                println!("{}", serde_json::to_string_pretty(&out).unwrap_or_default());
                return 0;
            }

            println!(
                "CREATED PLAYLIST [{}] · {} ({} tracks added{})",
                pid,
                name,
                inserted_count,
                if gui_notified { ", live GUI updated" } else { "" }
            );
            if let Some(pl) = detail.as_ref().and_then(|d| d.get("playlist")) {
                if let Some(tracks) = pl.get("tracks").and_then(|v| v.as_array()) {
                    for (idx, t) in tracks.iter().enumerate() {
                        let tid = t.get("id").and_then(|v| v.as_i64()).unwrap_or(0);
                        let tname = t.get("name").and_then(|v| v.as_str()).unwrap_or("");
                        let artist = extract_artists_str(t);
                        let dt = t.get("dt").and_then(|v| v.as_i64()).unwrap_or(0);
                        println!(
                            "  {:02}. [{}] {} — {} [{}]",
                            idx + 1,
                            tid,
                            artist,
                            tname,
                            format_duration_ms(dt)
                        );
                    }
                }
            }
            0
        }
        "add" => {
            let Some(pid_str) = args.get(1) else {
                eprintln!("Usage: oto playlist add <playlist_id> [track_ids...] [--tracks id1,id2] [-q <query>...]");
                return 1;
            };
            let pid: i64 = match pid_str.parse() {
                Ok(n) => n,
                Err(_) => {
                    eprintln!("Invalid playlist ID: {}", pid_str);
                    return 1;
                }
            };

            let mut raw_tracks = Vec::new();
            let mut queries = Vec::new();
            let mut open = false;
            let mut play = false;

            let mut i = 2;
            while i < args.len() {
                match args[i].as_str() {
                    "--tracks" | "-t" if i + 1 < args.len() => {
                        raw_tracks.push(args[i + 1].clone());
                        i += 2;
                    }
                    "--query" | "-q" if i + 1 < args.len() => {
                        queries.push(args[i + 1].clone());
                        i += 2;
                    }
                    "--open" => {
                        open = true;
                        i += 1;
                    }
                    "--play" => {
                        play = true;
                        i += 1;
                    }
                    "--json" => {
                        i += 1;
                    }
                    other => {
                        raw_tracks.push(other.to_string());
                        i += 1;
                    }
                }
            }

            let track_ids = resolve_tracks_from_flags(&db, &raw_tracks, &queries).await;
            if track_ids.is_empty() {
                eprintln!("No tracks specified to add.");
                return 1;
            }

            let inserted = db
                .add_tracks_to_playlist_ordered(pid, &track_ids)
                .unwrap_or(0);

            let ipc_payload = if play {
                json!({
                    "action": "play_playlist",
                    "playlistId": pid,
                    "shuffle": false,
                    "open": open,
                    "toast": "PLAYLIST UPDATED"
                })
            } else {
                json!({
                    "action": "refresh",
                    "playlistId": pid,
                    "open": open,
                    "toast": format!("ADDED {} TRACKS", inserted)
                })
            };
            let gui_notified = send_ipc(ipc_payload).await.is_some();

            if json_flag {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "ok": true,
                        "playlistId": pid,
                        "insertedCount": inserted,
                        "guiNotified": gui_notified
                    }))
                    .unwrap_or_default()
                );
            } else {
                println!(
                    "Added {} track(s) to playlist [{}]{}.",
                    inserted,
                    pid,
                    if gui_notified { " (GUI refreshed)" } else { "" }
                );
            }
            0
        }
        "remove" | "rm" => {
            if args.len() < 3 {
                eprintln!("Usage: oto playlist remove <playlist_id> <track_id...>");
                return 1;
            }
            let pid: i64 = args[1].parse().unwrap_or(0);
            let mut removed = 0usize;
            for tok in &args[2..] {
                for part in tok.split(',') {
                    let trimmed = part.trim();
                    if !trimmed.is_empty() {
                        if db.remove_track_from_playlist(pid, to_num_id(trimmed)).is_ok() {
                            removed += 1;
                        }
                    }
                }
            }
            let _ = send_ipc(json!({ "action": "refresh", "playlistId": pid })).await;
            println!("Removed {} track(s) from playlist [{}].", removed, pid);
            0
        }
        "rename" | "mv" => {
            let Some(pid_str) = args.get(1) else {
                eprintln!("Usage: oto playlist rename <playlist_id> <new_name>");
                return 1;
            };
            let new_name = args[2..].join(" ").trim().to_string();
            if new_name.is_empty() {
                eprintln!("Usage: oto playlist rename <playlist_id> <new_name>");
                return 1;
            }
            let pid: i64 = match pid_str.parse() {
                Ok(n) => n,
                Err(_) => {
                    eprintln!("Invalid playlist ID: {}", pid_str);
                    return 1;
                }
            };
            match db.rename_playlist(pid, &new_name) {
                Ok(()) => {
                    let _ = send_ipc(json!({ "action": "refresh", "playlistId": pid })).await;
                    if json_flag {
                        println!(
                            "{}",
                            serde_json::to_string_pretty(&json!({
                                "ok": true,
                                "playlistId": pid,
                                "name": new_name
                            }))
                            .unwrap_or_default()
                        );
                    } else {
                        println!("OK · playlist [{}] renamed to '{}'.", pid, new_name);
                    }
                    0
                }
                Err(e) => {
                    eprintln!("Error: {}", e);
                    1
                }
            }
        }
        "delete" | "del" => {
            let Some(pid_str) = args.get(1) else {
                eprintln!("Usage: oto playlist delete <playlist_id>");
                return 1;
            };
            let pid: i64 = pid_str.parse().unwrap_or(0);
            match db.delete_playlist(pid) {
                Ok(()) => {
                    let _ = send_ipc(json!({ "action": "refresh", "toast": "PLAYLIST DELETED" })).await;
                    println!("Deleted playlist [{}].", pid);
                    0
                }
                Err(e) => {
                    eprintln!("Error deleting playlist {}: {}", pid, e);
                    1
                }
            }
        }
        _ => {
            eprintln!("Unknown playlist command '{}'. Try: list, show, create, add, remove, delete", sub);
            1
        }
    }
}

async fn cmd_play(args: &[String], json_flag: bool) -> i32 {
    let mut playlist_id: Option<i64> = None;
    let mut shuffle = false;
    let mut target_tokens = Vec::new();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--playlist" | "-p" if i + 1 < args.len() => {
                playlist_id = args[i + 1].parse().ok();
                i += 2;
            }
            "--shuffle" | "-s" => {
                shuffle = true;
                i += 1;
            }
            "--json" => {
                i += 1;
            }
            other => {
                target_tokens.push(other.to_string());
                i += 1;
            }
        }
    }

    if let Some(pid) = playlist_id {
        if let Some(resp) = send_ipc(json!({
            "action": "play_playlist",
            "playlistId": pid,
            "shuffle": shuffle,
            "open": true
        }))
        .await
        {
            if json_flag {
                println!("{}", serde_json::to_string_pretty(&resp).unwrap_or_default());
            } else {
                println!("OK · playing playlist [{}] in Oto.", pid);
            }
            return 0;
        }
        eprintln!("Error: Oto GUI is not reachable over IPC socket.");
        return 1;
    }

    if target_tokens.is_empty() {
        if let Some(resp) = send_ipc(json!({ "action": "command", "command": "play" })).await {
            if json_flag {
                println!("{}", serde_json::to_string_pretty(&resp).unwrap_or_default());
            } else {
                println!("OK · toggled play in Oto.");
            }
            return 0;
        }
        eprintln!("Error: Oto GUI is not reachable over IPC socket.");
        return 1;
    }

    let raw_target = target_tokens.join(" ").trim().to_string();
    let db = match init_headless_db() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("Database error: {}", e);
            return 1;
        }
    };

    // Check if raw_target is already a known track ID or rawId in DB, otherwise search
    let candidate_id = to_num_id(&raw_target);
    let resolved_id = if db.get_track_json(candidate_id).is_some() {
        candidate_id
    } else {
        let matches = search_tracks_internal(&db, &raw_target, 1, "catalog").await;
        match matches.first().and_then(|t| t.get("id")).and_then(|v| v.as_i64()) {
            Some(id) => id,
            None => {
                eprintln!("No track found matching '{}'.", raw_target);
                return 1;
            }
        }
    };

    if let Some(resp) = send_ipc(json!({
        "action": "play_track",
        "trackId": resolved_id
    }))
    .await
    {
        if json_flag {
            println!("{}", serde_json::to_string_pretty(&resp).unwrap_or_default());
        } else {
            println!("OK · playing track [{}] in Oto.", resolved_id);
        }
        0
    } else {
        eprintln!("Error: Oto GUI is not reachable over IPC socket.");
        1
    }
}

async fn cmd_vault(args: &[String], json_flag: bool) -> i32 {
    let db = match init_headless_db() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("Database error: {}", e);
            return 1;
        }
    };

    let mut sub = "sync";
    let mut dir_arg: Option<String> = None;
    let mut remote_arg: Option<String> = None;
    let mut cache_first = false;
    let mut audio_override: Option<bool> = None;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "status" | "sync" | "cache" => {
                sub = args[i].as_str();
                i += 1;
            }
            "--dir" | "-d" if i + 1 < args.len() => {
                dir_arg = Some(args[i + 1].clone());
                i += 2;
            }
            "--remote" | "-r" if i + 1 < args.len() => {
                remote_arg = Some(args[i + 1].clone());
                i += 2;
            }
            "--cache" | "-c" => {
                cache_first = true;
                i += 1;
            }
            "--audio" => {
                audio_override = Some(true);
                i += 1;
            }
            "--metadata-only" | "--no-audio" => {
                audio_override = Some(false);
                i += 1;
            }
            "--json" => {
                i += 1;
            }
            other if !other.starts_with('-') && dir_arg.is_none() => {
                dir_arg = Some(other.to_string());
                i += 1;
            }
            _ => {
                i += 1;
            }
        }
    }

    if let Some(ref d) = dir_arg {
        db.set_kv("vault_dir", d);
    }
    if let Some(ref r) = remote_arg {
        db.set_kv("vault_rclone_remote", r);
    }
    if let Some(sync_audio) = audio_override {
        db.set_vault_sync_audio(sync_audio);
    }

    if sub == "status" {
        let st = db.get_vault_status();
        if json_flag {
            println!("{}", serde_json::to_string_pretty(&st).unwrap_or_default());
        } else {
            println!("Oto Cloud Vault Status:");
            println!("  Base Data Dir:  {}", st.get("baseDir").and_then(|v| v.as_str()).unwrap_or("-"));
            println!("  Vault Dir:      {}", st.get("vaultDir").and_then(|v| v.as_str()).unwrap_or("(not configured)"));
            println!("  Sync Format:    {}", st.get("syncFormat").and_then(|v| v.as_str()).unwrap_or("(empty)"));
            println!(
                "  Sync Mode:      {}",
                if st.get("syncAudio").and_then(|v| v.as_bool()).unwrap_or(false) {
                    "Metadata + offline audio/covers"
                } else {
                    "Metadata only (playlists, likes, albums, lyrics)"
                }
            );
            println!("  Rclone Remote:  {}", st.get("rcloneRemote").and_then(|v| v.as_str()).unwrap_or("(none)"));
            println!("  Uncached Songs: {} playlist/liked tracks need downloading", st.get("uncachedPlaylistTracks").and_then(|v| v.as_u64()).unwrap_or(0));
        }
        return 0;
    }

    if sub == "cache" || cache_first {
        let missing = db.list_uncached_playlist_tracks();
        if !missing.is_empty() {
            if !json_flag {
                println!("Caching {} playlist/liked tracks into permanent library storage...", missing.len());
            }
            let total = missing.len();
            let mut ok_count = 0usize;
            for (idx, track) in missing.into_iter().enumerate() {
                let name = track.name.clone();
                if !json_flag {
                    print!("  [{}/{}] {} ... ", idx + 1, total, name);
                    let _ = std::io::Write::flush(&mut std::io::stdout());
                }
                match ytdlp::resolve_track_audio(&db, track, None, None, true).await {
                    Ok(_) => {
                        ok_count += 1;
                        if !json_flag {
                            println!("OK");
                        }
                    }
                    Err(e) => {
                        if !json_flag {
                            println!("SKIP ({})", e);
                        }
                    }
                }
            }
            if !json_flag {
                println!("Cached {}/{} playlist tracks into permanent library.", ok_count, total);
            }
        } else if !json_flag {
            println!("All playlist & liked tracks are already 100% cached in permanent library storage.");
        }
        if sub == "cache" {
            return 0;
        }
    }

    let vault_dir = dir_arg
        .map(PathBuf::from)
        .or_else(|| db.resolve_vault_dir())
        .unwrap_or_else(|| {
            dirs::home_dir()
                .unwrap_or_else(|| PathBuf::from("/tmp"))
                .join("OtoVault")
        });

    let remote = remote_arg.or_else(|| db.get_kv("vault_rclone_remote")).unwrap_or_default();

    // If an rclone remote is configured (e.g. `gdrive:OtoVault`), pull snapshot & new files first
    if !remote.is_empty() {
        let rclone_bin = find_rclone_bin();
        if let Some(ref bin) = rclone_bin {
            if !json_flag {
                println!("Pulling latest snapshot from rclone remote '{}'...", remote);
            }
            let _ = std::fs::create_dir_all(&vault_dir);
            let _ = std::process::Command::new(bin)
                .args([
                    "copy",
                    &remote,
                    &vault_dir.to_string_lossy(),
                    "--update",
                    "--transfers=8",
                ])
                .status();
        }
    }

    match db.sync_with_vault_dir(&vault_dir) {
        Ok(res) => {
            if !remote.is_empty() {
                if let Some(bin) = find_rclone_bin() {
                    if !json_flag {
                        println!("Pushing updated Vault to 20TB cloud remote '{}'...", remote);
                    }
                    let _ = std::process::Command::new(bin)
                        .args([
                            "copy",
                            &vault_dir.to_string_lossy(),
                            &remote,
                            "--update",
                            "--transfers=8",
                        ])
                        .status();
                }
            }
            let _ = send_ipc(json!({ "action": "refresh", "toast": "VAULT SYNCED" })).await;
            if json_flag {
                println!("{}", serde_json::to_string_pretty(&res).unwrap_or_default());
            } else {
                let playlists_n = res.get("playlistsSynced").and_then(|v| v.as_u64()).unwrap_or(0);
                let tracks_n = res.get("tracksSynced").and_then(|v| v.as_u64()).unwrap_or(0);
                let liked_n = res.get("likedCount").and_then(|v| v.as_u64()).unwrap_or(0);
                let kb = (res.get("manifestBytes").and_then(|v| v.as_u64()).unwrap_or(0) + 512) / 1024;
                if res.get("syncAudio").and_then(|v| v.as_bool()).unwrap_or(false) {
                    println!(
                        "OK · Oto Vault synced with '{}' ({} playlists · {} tracks · {} liked · {} KB; audio +{} / -{}, covers +{} / -{}).",
                        vault_dir.display(),
                        playlists_n,
                        tracks_n,
                        liked_n,
                        kb,
                        res.get("audioPushed").and_then(|v| v.as_u64()).unwrap_or(0),
                        res.get("audioPulled").and_then(|v| v.as_u64()).unwrap_or(0),
                        res.get("coversPushed").and_then(|v| v.as_u64()).unwrap_or(0),
                        res.get("coversPulled").and_then(|v| v.as_u64()).unwrap_or(0),
                    );
                } else {
                    println!(
                        "OK · Oto Vault synced metadata with '{}' ({} playlists · {} tracks · {} liked · {} KB).",
                        vault_dir.display(),
                        playlists_n,
                        tracks_n,
                        liked_n,
                        kb,
                    );
                }
            }
            0
        }
        Err(e) => {
            eprintln!("Vault sync failed: {}", e);
            1
        }
    }
}

fn find_rclone_bin() -> Option<String> {
    let mut candidates = Vec::new();
    if let Some(home) = dirs::home_dir() {
        candidates.push(home.join(".local/bin/rclone").to_string_lossy().to_string());
        candidates.push(home.join("scoop/shims/rclone.exe").to_string_lossy().to_string());
    }
    candidates.push("rclone".to_string());
    candidates.push("/usr/bin/rclone".to_string());
    for c in candidates {
        if std::process::Command::new(&c)
            .arg("version")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false)
        {
            return Some(c);
        }
    }
    None
}
