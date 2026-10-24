import request from '@/utils/request';
import { mapTrackPlayableStatus } from '@/utils/common';

/**
 * 获取歌手详情及热门歌曲、专辑
 * 后端直接返回已组装好的 artist, localSongs, hotSongs, hotAlbums
 * @param {string|number} id
 */
export function getArtist(id) {
  return request({
    url: '/artists',
    method: 'get',
    params: {
      id: String(id),
      timestamp: new Date().getTime(),
    },
  }).then(data => {
    if (data.hotSongs) {
      data.hotSongs = mapTrackPlayableStatus(data.hotSongs);
    }
    if (data.localSongs) {
      data.localSongs = mapTrackPlayableStatus(data.localSongs);
    }
    return data;
  });
}

/**
 * 获取歌手专辑
 * @param {Object} params
 * @param {string|number} params.id
 */
export function getArtistAlbum(params) {
  const normalizedParams = typeof params === 'object' ? { ...params } : { id: params };
  if (normalizedParams.id !== undefined) {
    normalizedParams.id = String(normalizedParams.id);
  }
  return request({
    url: '/artist/album',
    method: 'get',
    params: normalizedParams,
  });
}

export function toplistOfArtists() {
  return Promise.resolve({ list: { artists: [] } });
}

export function artistMv() {
  return Promise.resolve({ mvs: [] });
}

export function followAArtist() {
  return Promise.resolve({ code: 200 });
}

export function similarArtists() {
  return Promise.resolve({ artists: [] });
}
