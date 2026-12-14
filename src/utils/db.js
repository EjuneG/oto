/**
 * Standalone Cassette v2 — Database & Cache bridge.
 *
 * Replaces Dexie (IndexedDB) + Axios with native Rust SQLite (`library.db`)
 * and two-tier filesystem storage (`audio/library/` + `audio/cache/`).
 */
import { tauriInvoke } from '@/tauriBridge';

const trackDetailMemoryCache = new Map();
const lyricMemoryCache = new Map();
const albumMemoryCache = new Map();

export function cacheTrackSource() {
  return Promise.resolve(null);
}

export function getTrackSource() {
  return Promise.resolve(null);
}

export function cacheTrackDetail(track, privilege) {
  if (!track || track.id === undefined || track.id === null) return;
  const key = String(track.id);
  const existing = trackDetailMemoryCache.get(key);
  const mergedPrivilege =
    privilege ||
    track.privilege ||
    existing?.privilege || {
      id: track.id,
      pl: 320000,
      dl: 320000,
      subp: 1,
      fl: 320000,
    };
  trackDetailMemoryCache.set(key, {
    track: { ...existing?.track, ...track },
    privilege: mergedPrivilege,
  });
}

export function cacheTrackList(tracks, privileges = []) {
  if (!Array.isArray(tracks)) return;
  const privMap = new Map();
  if (Array.isArray(privileges)) {
    for (const p of privileges) {
      if (p && p.id !== undefined) {
        privMap.set(String(p.id), p);
      }
    }
  }
  for (const t of tracks) {
    if (t && t.id !== undefined) {
      cacheTrackDetail(t, privMap.get(String(t.id)));
    }
  }
}

export function getTrackDetailSync(id) {
  if (id === undefined || id === null) return null;
  const entry = trackDetailMemoryCache.get(String(id));
  return entry ? { ...entry.track } : null;
}

export function getTrackDetailFromCache(ids) {
  if (!Array.isArray(ids) || ids.length === 0) {
    return Promise.resolve(undefined);
  }
  const songs = [];
  const privileges = [];
  for (const rawId of ids) {
    const entry = trackDetailMemoryCache.get(String(rawId));
    if (!entry) {
      return Promise.resolve(undefined);
    }
    songs.push({ ...entry.track });
    privileges.push({ ...entry.privilege });
  }
  return Promise.resolve({ songs, privileges });
}

function lyricCacheKey(id, lang = '') {
  const norm = typeof lang === 'string' ? lang.trim() : '';
  return norm ? `${id}::${norm}` : String(id);
}

export function cacheLyric(id, lyrics, lang = '') {
  if (id === undefined || id === null || !lyrics) return;
  lyricMemoryCache.set(lyricCacheKey(id, lang), lyrics);
}

export function getLyricFromCache(id, lang = '') {
  if (id === undefined || id === null) return Promise.resolve(undefined);
  return Promise.resolve(lyricMemoryCache.get(lyricCacheKey(id, lang)));
}

export function clearLyricCache() {
  lyricMemoryCache.clear();
}

export function cacheAlbum(id, album) {
  if (id === undefined || id === null || !album) return;
  albumMemoryCache.set(String(id), album);
}

export function getAlbumFromCache(id) {
  if (id && String(id).startsWith('local:')) {
    return Promise.resolve(undefined);
  }
  if (id === undefined || id === null) return Promise.resolve(undefined);
  return Promise.resolve(albumMemoryCache.get(String(id)));
}

export async function countDBSize() {
  try {
    const res = await tauriInvoke('get_cache_stats');
    return {
      bytes: res?.cacheBytes ?? 0,
      length: res?.cacheCount ?? 0,
      libraryBytes: res?.libraryBytes ?? 0,
      libraryCount: res?.libraryCount ?? 0,
      localBytes: res?.localBytes ?? 0,
      localCount: res?.localCount ?? 0,
    };
  } catch {
    return { bytes: 0, length: 0, libraryBytes: 0, libraryCount: 0, localBytes: 0, localCount: 0 };
  }
}

export async function clearDB() {
  try {
    await tauriInvoke('clear_lru_cache');
  } catch (e) {
    console.warn('[db.js] clear_lru_cache error:', e);
  }
}
