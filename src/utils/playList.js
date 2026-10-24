import router from '../router';
import state from '../store/state';

const NON_NAVIGABLE_ALBUM_IDS = new Set([
  '',
  '0',
  'ytm:album',
  'yt:album',
  'bili:album',
  'ytm:unknown',
  'undefined',
  'null',
]);

const NON_NAVIGABLE_ARTIST_IDS = new Set([
  '',
  '0',
  'ytm:unknown',
  'undefined',
  'null',
]);

export function isNavigableAlbumId(id) {
  if (id === undefined || id === null || id === 0) return false;
  return !NON_NAVIGABLE_ALBUM_IDS.has(String(id).trim());
}

export function isNavigableArtistId(id) {
  if (id === undefined || id === null || id === 0) return false;
  return !NON_NAVIGABLE_ARTIST_IDS.has(String(id).trim());
}

export function hasListSource() {
  const { type, id } = state.player.playlistSource || {};
  if (!id || id === 0 || id === '0') return false;
  if (type === 'album') return isNavigableAlbumId(id);
  if (type === 'artist') return isNavigableArtistId(id);
  return true;
}

export function getListSourceRoute() {
  const { type, id } = state.player.playlistSource || {};
  if (id === state.data.likedSongPlaylistID || type === 'liked') {
    return { name: 'likedSongs' };
  }
  if ((type === 'tracklist' && id === 'history') || type === 'history') {
    return { name: 'playHistory' };
  }
  if (type === 'url') {
    return { path: String(id) };
  }
  if (type === 'cloudDisk') {
    return { name: 'library' };
  }
  if (['playlist', 'album', 'artist'].includes(type) && id) {
    return { name: type, params: { id: String(id) } };
  }
  return { name: 'library' };
}

export function goToListSource() {
  router.push(getListSourceRoute());
}

export function getListSourcePath() {
  return getListSourceRoute();
}
