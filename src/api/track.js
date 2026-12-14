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
const inFlightTranslateRequests = new Map();

/**
 * 获取歌词（带并发请求去重，避免主界面与迷你磁带机切歌时双发）
 * @param {number|string} id
 * @param {string} [lang] 可选目标翻译语言（如 'zh-CN'）；传入时会一并命中后端译文缓存或返回 needsTranslation 标记
 */
export function getLyric(id, lang = '') {
  const normLang = typeof lang === 'string' ? lang.trim() : '';
  const key = normLang ? `${id}::${normLang}` : String(id);
  const fetchLatest = () => {
    if (inFlightLyricRequests.has(key)) {
      return inFlightLyricRequests.get(key);
    }
    const params = normLang ? { id, lang: normLang } : { id };
    const req = request({
      url: '/lyric',
      method: 'get',
      params,
    })
      .then(result => {
        if (!result?.needsTranslation) {
          cacheLyric(id, result, normLang);
        }
        return result;
      })
      .finally(() => {
        inFlightLyricRequests.delete(key);
      });
    inFlightLyricRequests.set(key, req);
    return req;
  };

  return getLyricFromCache(id, normLang).then(result => {
    return result ?? fetchLatest();
  });
}

/**
 * 按需翻译歌词并写入后端 SQLite 持久化缓存
 * @param {number|string} id
 * @param {string} [lang='zh-CN']
 */
export function translateLyric(id, lang = 'zh-CN') {
  const normLang = (typeof lang === 'string' && lang.trim()) || 'zh-CN';
  const key = `${id}::${normLang}`;
  if (inFlightTranslateRequests.has(key)) {
    return inFlightTranslateRequests.get(key);
  }
  const req = request({
    url: '/lyric/translate',
    method: 'get',
    params: { id, lang: normLang },
  })
    .then(result => {
      if (result && !result.translationError) {
        cacheLyric(id, result, normLang);
      }
      return result;
    })
    .finally(() => {
      inFlightTranslateRequests.delete(key);
    });
  inFlightTranslateRequests.set(key, req);
  return req;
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
