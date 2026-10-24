import request from '@/utils/request';
import { LOCAL_OPERATOR } from '@/utils/auth';

export function userDetail(uid) {
  return Promise.resolve({
    code: 200,
    profile: {
      userId: uid || LOCAL_OPERATOR.userId,
      nickname: LOCAL_OPERATOR.nickname,
      avatarUrl: LOCAL_OPERATOR.avatarUrl,
    },
  });
}

export function userAccount() {
  return Promise.resolve({
    code: 200,
    profile: {
      userId: LOCAL_OPERATOR.userId,
      nickname: LOCAL_OPERATOR.nickname,
      avatarUrl: LOCAL_OPERATOR.avatarUrl,
    },
  });
}

export function userPlaylist(params) {
  return request({
    url: '/user/playlist',
    method: 'get',
    params,
  });
}

export function userPlayHistory(params) {
  return request({
    url: '/user/record',
    method: 'get',
    params,
  });
}

export function userLikedSongsIDs(uid) {
  return request({
    url: '/likelist',
    method: 'get',
    params: {
      uid,
      timestamp: new Date().getTime(),
    },
  });
}

export function dailySignin() {
  return Promise.resolve({ code: 200 });
}

export function likedAlbums(params = {}) {
  return request({
    url: '/album/sublist',
    method: 'get',
    params: {
      limit: params.limit,
      timestamp: new Date().getTime(),
    },
  });
}

export function likedArtists(params = {}) {
  return request({
    url: '/artist/sublist',
    method: 'get',
    params: {
      limit: params.limit,
      timestamp: new Date().getTime(),
    },
  });
}

export function uploadSong() {
  return Promise.resolve({ code: 200 });
}

export function cloudDisk() {
  return Promise.resolve({ data: [], count: 0 });
}

export function cloudDiskTrackDetail() {
  return Promise.resolve({ data: [] });
}

export function cloudDiskTrackDelete() {
  return Promise.resolve({ code: 200 });
}
