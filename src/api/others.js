import request from '@/utils/request';
import { mapTrackPlayableStatus } from '@/utils/common';

/**
 * 搜索
 * @param {Object} params
 * @param {string} params.keywords
 * @param {string=} params.source - "catalog" | "youtube" | "bilibili"
 * @param {number=} params.type - 1018 | 1 | 10 | 100
 * @param {number=} params.limit
 * @param {number=} params.offset
 */
export function search(params) {
  return request({
    url: '/cloudsearch',
    method: 'get',
    params,
  }).then(data => {
    if (data.result?.song?.songs) {
      data.result.song.songs = mapTrackPlayableStatus(data.result.song.songs);
    }
    if (data.result?.songs) {
      data.result.songs = mapTrackPlayableStatus(data.result.songs);
    }
    if (data.result?.localSongs) {
      data.result.localSongs = mapTrackPlayableStatus(data.result.localSongs);
    }
    return data;
  });
}
