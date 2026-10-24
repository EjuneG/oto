import request from '@/utils/request';
import { mapTrackPlayableStatus } from '@/utils/common';
import { cacheAlbum, getAlbumFromCache } from '@/utils/db';

/**
 * 获取专辑内容
 * @param {string|number} id
 */
export function getAlbum(id) {
  const strId = String(id);
  const fetchLatest = () => {
    return request({
      url: '/album',
      method: 'get',
      params: {
        id: strId,
      },
    }).then(data => {
      if (!strId.startsWith('local:')) {
        cacheAlbum(strId, data);
      }
      if (data?.songs) {
        data.songs = mapTrackPlayableStatus(data.songs);
      }
      return data;
    });
  };

  return getAlbumFromCache(strId).then(result => {
    return result ?? fetchLatest();
  });
}

export function newAlbums() {
  return Promise.resolve({ albums: [] });
}

export function albumDynamicDetail(id) {
  return request({
    url: '/album/detail/dynamic',
    method: 'get',
    params: {
      id: String(id),
    },
  });
}

/**
 * 收藏/取消收藏专辑
 * @param {Object} params
 * @param {string|number} params.id
 * @param {number} params.t
 */
export function likeAAlbum(params) {
  return request({
    url: '/album/sub',
    method: 'post',
    params: {
      ...params,
      id: String(params.id),
    },
  });
}
