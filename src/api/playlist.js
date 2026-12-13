import request from '@/utils/request';
import { mapTrackPlayableStatus } from '@/utils/common';

/**
 * 获取歌单详情
 * @param {number|string} id
 * @param {boolean=} noCache
 */
export function getPlaylistDetail(id, noCache = false) {
  let params = { id };
  if (noCache) params.timestamp = new Date().getTime();
  return request({
    url: '/playlist/detail',
    method: 'get',
    params,
  }).then(data => {
    if (data?.playlist?.tracks) {
      data.playlist.tracks = mapTrackPlayableStatus(
        data.playlist.tracks,
        data.privileges || []
      );
    }
    return data;
  });
}

/**
 * 收藏/取消收藏歌单
 * @param {Object} params
 * @param {number} params.t
 * @param {number|string} params.id
 */
export function subscribePlaylist(params) {
  const p = { ...params, timestamp: new Date().getTime() };
  return request({
    url: '/playlist/subscribe',
    method: 'post',
    params: p,
  });
}

/**
 * 删除歌单
 * @param {number|string} id
 */
export function deletePlaylist(id) {
  return request({
    url: '/playlist/delete',
    method: 'post',
    params: { id },
  });
}

/**
 * 重命名或更新歌单元数据（名称、简介、置顶、场景标签）
 * @param {Object} params
 * @param {number|string} params.id
 * @param {string=} params.name
 * @param {string=} params.description
 * @param {boolean=} params.pinned
 * @param {string=} params.tags
 */
export function updatePlaylistMeta(params) {
  const p = { ...params, timestamp: new Date().getTime() };
  return request({
    url: '/playlist/update',
    method: 'post',
    params: p,
  });
}

export function renamePlaylist(params) {
  return updatePlaylistMeta(params);
}

/**
 * 批量保存固定歌单排序（可选同步置顶状态）
 * @param {Array<{id: number|string, pinned?: boolean}>} items
 */
export function reorderPlaylists(items) {
  return request({
    url: '/playlist/reorder',
    method: 'post',
    params: {
      items,
      timestamp: new Date().getTime(),
    },
  });
}

/**
 * 新建歌单
 * @param {Object} params
 * @param {string} params.name
 */
export function createPlaylist(params) {
  const p = { ...params, timestamp: new Date().getTime() };
  return request({
    url: '/playlist/create',
    method: 'post',
    params: p,
  });
}

/**
 * 对歌单添加或删除歌曲
 * @param {Object} params
 * @param {string} params.op
 * @param {string|number} params.pid
 * @param {string|number} params.tracks
 */
export function addOrRemoveTrackFromPlaylist(params) {
  const p = { ...params, timestamp: new Date().getTime() };
  return request({
    url: '/playlist/tracks',
    method: 'post',
    params: p,
  });
}

export function dailyRecommendTracks() {
  return Promise.resolve({ data: { dailySongs: [] } });
}

export function intelligencePlaylist() {
  return Promise.resolve({ data: [] });
}
