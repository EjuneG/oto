import request from '@/utils/request';
import { mapTrackPlayableStatus } from '@/utils/common';
import {
  cacheTrackDetail,
  getTrackDetailFromCache,
  cacheLyric,
  getLyricFromCache,
} from '@/utils/db';

export function getMP3() {
  return Promise.resolve({ data: [{ url: null }] });
}

/**
 * 获取歌曲详情
 * @param {string|number} ids
 */
export function getTrackDetail(ids) {
  const fetchLatest = () => {
    return request({
      url: '/song/detail',
      method: 'get',
      params: {
        ids: String(ids),
      },
    }).then(data => {
      if (data?.songs) {
        data.songs.forEach(song => {
          const privileges = data.privileges?.find(t => t.id === song.id);
          cacheTrackDetail(song, privileges);
        });
        data.songs = mapTrackPlayableStatus(data.songs, data.privileges);
      }
      return data;
    });
  };

  let idsInArray = [String(ids)];
  if (typeof ids === 'string') {
    idsInArray = ids.split(',');
  }

  return getTrackDetailFromCache(idsInArray).then(result => {
    if (result?.songs) {
      result.songs = mapTrackPlayableStatus(result.songs, result.privileges);
    }
    return result ?? fetchLatest();
  });
}

const inFlightLyricRequests = new Map();

/**
 * 获取歌词（带并发请求去重，避免主界面与迷你磁带机切歌时双发）
 * @param {number|string} id
 */
export function getLyric(id) {
  const key = String(id);
  const fetchLatest = () => {
    if (inFlightLyricRequests.has(key)) {
      return inFlightLyricRequests.get(key);
    }
    const req = request({
      url: '/lyric',
      method: 'get',
      params: {
        id,
      },
    })
      .then(result => {
        cacheLyric(id, result);
        return result;
      })
      .finally(() => {
        inFlightLyricRequests.delete(key);
      });
    inFlightLyricRequests.set(key, req);
    return req;
  };

  return getLyricFromCache(id).then(result => {
    return result ?? fetchLatest();
  });
}

export function topSong() {
  return Promise.resolve({ data: [] });
}

/**
 * 喜欢/取消喜欢音乐
 * @param {Object} params
 * @param {number|string} params.id
 * @param {boolean=} [params.like]
 */
export function likeATrack(params) {
  const p = { ...params, timestamp: new Date().getTime() };
  return request({
    url: '/like',
    method: 'get',
    params: p,
  });
}

/**
 * 听歌打卡
 * @param {Object} params
 * @param {number|string} params.id
 * @param {number|string} params.sourceid
 * @param {number=} params.time
 */
export function scrobble(params) {
  const p = { ...params, timestamp: new Date().getTime() };
  return request({
    url: '/scrobble',
    method: 'get',
    params: p,
  });
}
