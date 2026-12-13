# CLAUDE.md — Oto (Standalone Tauri + Rust Edition)

## Project Overview

**Oto** (`/home/ejune/Workspace/oto`) is an independent, zero-login, local-first desktop audio player. It combines the tactile **Studio Cassette** hardware-inspired visual system and **"The Deck"** mini-player with a high-performance native **Tauri v2 + Rust** audio & database core.

All proprietary cloud dependencies (NetEase Cloud Music, cookies, VIP tiers, UnblockNeteaseMusic, Express backend, Axios, Dexie, Howler.js) have been completely removed.

## Core Architecture

### 1. Frontend (`src/` + `index.html` + `mini.html`)
- **Stack**: Vue 3 + Vuex 4 + Vue Router 4 + Vite 8.
- **IPC Interface**: `src/tauriBridge.js` exposes `tauriInvoke(cmd, args)` and bidirectional events (`ipc_send`, `ipc_invoke`).
- **Design Tokens**: Defined in `src/assets/css/_tokens.scss` (`--housing-base`, `--housing-elev`, `--housing-hairline`, `--tape-orange`, `--ink-strong`, `--font-sans`, `--font-mono`). Pure `#000` and `#fff` are strictly forbidden; interfaces are flat mass with tactile responses.
- **Views**:
  - `library.vue`: Dual-sided cassette deck (Side A: Liked & Recent; Side B: Playlists, Albums, Artists, Local).
  - `artist.vue` / `album.vue` / `playlist.vue`: Label catalog index card & flat vinyl inner-sleeve layouts.
  - `search.vue` / `searchType.vue`: Single-pass query (`type: 1018`), instant local library match header, hardware nameplate artist cards, and square album covers.
  - `settings.vue`: 4-section hardware rack panel (01 Local Library & Storage, 02 Engine & Network, 03 Interface & Lyrics, 04 Shortcuts).

### 2. Rust Backend (`src-tauri/src/`)
- **`scanner.rs`**: Fast local directory scanner powered by `lofty`.
  - Traverses user-linked directories recursively (FLAC, MP3, M4A, AAC, OGG, OPUS, WAV).
  - Extracts embedded tags (`title`, `artist`, `album`, `track_no`, `disc_no`, `duration`).
  - Caches embedded cover artwork and adjacent `cover.jpg/png` images into `~/.local/share/oto/covers/<hash>.<ext>`.
  - Automatically loads embedded lyrics or sibling `.lrc` files into SQLite.
  - Registers custom protocol `otocover://localhost/<hash>.<ext>` to stream covers with zero base64 memory overhead.
- **`db.rs`**: Native SQLite database (`~/.local/share/oto/library.db`).
  - Supports string IDs for artists (`"ytm:UC..."`, `"itunes:..."`, `"local:artist:<Name>"`) and albums (`"ytm:MPREb_..."`, `"local:album:<Name>::<Artist>"`).
  - Multi-tier storage tiers:
    - `'local'`: Linked directly to original files on disk. Never touched, moved, or evicted by LRU.
    - `'library'`: User-saved / liked streamed tracks (`audio/library/`).
    - `'cache'`: Temporary streamed audio (`audio/cache/`) governed by a configurable LRU size limit.
- **`providers.rs`**: Zero-account dual headless catalog engines.
  - Primary: YouTube Music Innertube API (`WEB_REMIX` client) for lightning-fast catalog search, album tracklists, and artist discographies.
  - Fallback: Apple iTunes Search & Lookup API.
  - Lyrics: Synchronized and plain lyrics via native LRCLIB API with local SQLite caching.
- **`ytdlp.rs`**: Resolves streamed audio playback URLs and handles link imports (`YouTube`, `Bilibili`, `SoundCloud`) with automatic GNOME system proxy detection.
- **`audio.rs`**: Low-latency native Rust audio engine (`rodio` + `symphonia`) running on a dedicated OS thread.
- **`mpris.rs`**: Native Linux MPRIS2 D-Bus service (`org.mpris.MediaPlayer2.oto` on `/org/mpris/MediaPlayer2`) exposing live track metadata, local `file://` cover art, playback status, and media control actions (`PlayPause`, `Play`, `Pause`, `Next`, `Previous`, `Seek`, `SetPosition`, `Raise`, `Quit`) for COSMIC Media Control and `playerctl`.
- **`mini_window.rs`**: Transparent, frameless mini-player ("The Deck") with VFD lyric drawer and tray controls.
- **`cli.rs`**: Built-in dual-mode CLI & Unix domain socket bridge (`~/.local/share/oto/oto.sock`).
  - Works live against the running Oto GUI (to read player state, refresh playlists, navigate views, or control playback) and headlessly against `~/.local/share/oto/library.db` + `providers::search_all` even when the GUI is closed.
  - Subcommands (`~/.local/bin/oto`):
    - `oto taste [--json]`: Inspect personal taste profile (`owner = 'me'` playlists, liked songs, and personal desktop play history; automatically excludes `family` / Web Host playlists and web plays).
    - `oto now [--json]` / `oto history [--limit N]`: Inspect current/latest playing track and personal play history.
    - `oto search "<query>" [--limit N] [--source catalog|youtube|bilibili|local] [--json]`: Search & index tracks into SQLite.
    - `oto playlist list [--all|--family] | show <id> | owner <id> <me|family> | create "<name>" [--desc "..."] [--owner me|family] [--tracks id1,id2] [-q "<query>"...] [--open] [--play]`: Create/inspect playlists (`playlist list` shows only `owner = 'me'` playlists by default; Web Host created playlists default to `owner = 'family'`).
    - `oto playlist add <id> [track_ids...] [-q "<query>"...] | remove <id> <track_ids...> | delete <id>`
    - `oto play [track_id_or_query] [--playlist <id>] [--shuffle] | pause | toggle | next | prev | like`

## Development & Verification Commands

```bash
# Frontend build (index.html + mini.html)
npm run build

# Rust unit tests and compile verification
cd src-tauri && cargo test

# Run Tauri desktop app in dev mode
npx tauri dev

# Build standalone Linux release binary
cd src-tauri && cargo build --release

# Build, atomically update ~/.local/bin/oto, and restart oto-web.service
npm run install:local
```

> **Local Deployment Rule**: After completing and verifying any feature or optimization in Oto, always run `npm run install:local` before wrapping up so `~/.local/bin/oto` (desktop launcher + CLI) and `oto-web.service` stay updated with the latest release binary.
