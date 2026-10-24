/**
 * Standalone Cassette v2 — Local IPC request router.
 *
 * Replaces Axios + embedded NetEase Express server (port 10754).
 * Every `api/*.js` call (`request({ url, method, params, data })`) is routed
 * directly to the Rust Tauri command `api_request`.
 */
import { tauriInvoke } from '@/tauriBridge';
import { cacheTrackList } from '@/utils/db';

function indexTracksFromResponse(res) {
  if (!res || typeof res !== 'object') return;
  if (Array.isArray(res.songs)) {
    cacheTrackList(res.songs, res.privileges);
  }
  if (Array.isArray(res.playlist?.tracks)) {
    cacheTrackList(res.playlist.tracks, res.privileges);
  }
  if (Array.isArray(res.hotSongs)) {
    cacheTrackList(res.hotSongs);
  }
  if (Array.isArray(res.localSongs)) {
    cacheTrackList(res.localSongs);
  }
  if (Array.isArray(res.result?.songs)) {
    cacheTrackList(res.result.songs);
  }
}

export default async function request(config = {}) {
  const url = config.url || '';
  const method = (config.method || 'get').toLowerCase();
  const params = {
    ...(config.params || {}),
    ...(typeof config.data === 'object' && config.data !== null
      ? config.data
      : {}),
  };

  try {
    const res = await tauriInvoke('api_request', {
      url,
      method,
      params,
    });
    indexTracksFromResponse(res);
    return res ?? { code: 200 };
  } catch (err) {
    console.error(`[request] api_request(${url}) failed:`, err);
    throw err;
  }
}
