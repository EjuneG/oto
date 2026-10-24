# Oto

Local-first desktop audio player built with **Tauri v2** and **Rust**.

## Overview

Oto pairs a tactile, hardware-inspired interface (**Studio Cassette** & **The Deck** mini-player) with a native Rust audio and database core—requiring zero accounts, cookies, or proprietary cloud backends.

- **Audio Engine**: Native Rust playback (`rodio` + `symphonia`) on a dedicated audio thread
- **Local Library**: Fast recursive directory scanner (`lofty`) for FLAC, MP3, M4A, AAC, OGG, OPUS, and WAV with non-destructive indexing, cached cover artwork (`otocover://`), and `.lrc` lyrics
- **Headless Discovery**: Zero-login catalog search via YouTube Music Innertube + Apple iTunes Search API, synced lyrics via LRCLIB, and stream resolution via `yt-dlp`
- **Desktop Integration**: Frameless mini-player ("The Deck") with synchronized VFD lyric drawer, Linux MPRIS2 D-Bus service (`org.mpris.MediaPlayer2.oto`), LAN Web Host, and dual-mode CLI (`oto`)
- **Storage**: Native SQLite (`~/.local/share/oto/library.db`) with separated `'local'`, `'library'`, and LRU `'cache'` tiers

## Development

```bash
# Install frontend dependencies
npm install

# Run in development mode
npx tauri dev

# Build frontend assets
npm run build

# Run Rust tests / build release binary
cd src-tauri && cargo test
cd src-tauri && cargo build --release
```

## License

MIT
