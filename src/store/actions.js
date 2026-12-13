// import store, { state, dispatch, commit } from "@/store";
import { isAccountLoggedIn, isLooseLoggedIn } from '@/utils/auth';
import { likeATrack } from '@/api/track';
import { getPlaylistDetail } from '@/api/playlist';
import { getTrackDetail } from '@/api/track';
import { tauriInvoke } from '@/tauriBridge';
import request from '@/utils/request';
import {
  userPlaylist,
  userPlayHistory,
  userLikedSongsIDs,
  likedAlbums,
  likedArtists,
  userAccount,
} from '@/api/user';

const PLAY_HISTORY_TTL = 60_000;
let lastPlayHistoryFetch = 0;
let playHistoryInFlight = null;

function mapPlayHistoryEntries(list) {
  if (!Array.isArray(list)) return [];
  return list
    .filter(item => item && item.song)
    .map(item => ({
      ...item.song,
      playCount: item.playCount,
    }));
}

export default {
  showToast({ state, commit }, text) {
    if (state.toast.timer !== null) {
      clearTimeout(state.toast.timer);
      commit('updateToast', { show: false, text: '', timer: null });
    }
    commit('updateToast', {
      show: true,
      text,
      timer: setTimeout(() => {
        commit('updateToast', {
          show: false,
          text: state.toast.text,
          timer: null,
        });
      }, 3200),
    });
  },
  likeATrack({ state, commit, dispatch }, id) {
    let like = true;
    if (state.liked.songs.includes(id)) like = false;
    likeATrack({ id, like })
      .then(() => {
        if (like === false) {
          commit('updateLikedXXX', {
            name: 'songs',
            data: state.liked.songs.filter(d => d !== id),
          });
        } else {
          let newLikeSongs = state.liked.songs;
          newLikeSongs.push(id);
          commit('updateLikedXXX', {
            name: 'songs',
            data: newLikeSongs,
          });
        }
        dispatch('fetchLikedSongsWithDetails');
        dispatch('fetchLikedAlbums');
        dispatch('fetchLikedArtists');
      })
      .catch(() => {
        dispatch('showToast', '操作失败');
      });
  },
  fetchLikedSongs: ({ state, commit }) => {
    if (!isLooseLoggedIn()) return;
    if (isAccountLoggedIn()) {
      return userLikedSongsIDs({ uid: state.data.user.userId }).then(result => {
        if (result.ids) {
          commit('updateLikedXXX', {
            name: 'songs',
            data: result.ids,
          });
        }
      });
    } else {
      // TODO:搜索ID登录的用户
    }
  },
  fetchLikedSongsWithDetails: ({ state, commit }) => {
    return getPlaylistDetail(state.data.likedSongPlaylistID, true).then(
      result => {
        if (!result.playlist?.trackIds?.length) {
          commit('updateLikedXXX', {
            name: 'songsWithDetails',
            data: [],
          });
          return Promise.resolve();
        }
        return getTrackDetail(
          result.playlist.trackIds
            .slice(0, 12)
            .map(t => t.id)
            .join(',')
        ).then(result => {
          commit('updateLikedXXX', {
            name: 'songsWithDetails',
            data: result.songs,
          });
        });
      }
    );
  },
  fetchLikedPlaylist: ({ state, commit }) => {
    if (!isLooseLoggedIn()) return;
    if (isAccountLoggedIn()) {
      return userPlaylist({
        uid: state.data.user?.userId,
        limit: 2000, // 最多只加载2000个歌单（等有用户反馈问题再修）
        timestamp: new Date().getTime(),
      }).then(result => {
        if (result.playlist) {
          commit('updateLikedXXX', {
            name: 'playlists',
            data: result.playlist,
          });
          // 更新用户”喜欢的歌曲“歌单ID
          commit('updateData', {
            key: 'likedSongPlaylistID',
            value: result.playlist[0].id,
          });
        }
      });
    } else {
      // TODO:搜索ID登录的用户
    }
  },
  fetchLikedAlbums: ({ commit }) => {
    if (!isAccountLoggedIn()) return;
    return likedAlbums({ limit: 2000 }).then(result => {
      if (result.data) {
        commit('updateLikedXXX', {
          name: 'albums',
          data: result.data,
        });
      }
    });
  },
  fetchLikedArtists: ({ commit }) => {
    if (!isAccountLoggedIn()) return;
    return likedArtists({ limit: 2000 }).then(result => {
      if (result.data) {
        commit('updateLikedXXX', {
          name: 'artists',
          data: result.data,
        });
      }
    });
  },
  async fetchLocalMusic({ commit }) {
    try {
      const folderRes = await tauriInvoke('local_get_folders');
      const folders = folderRes?.folders || [];
      const tracksRes = await request({
        url: '/local/tracks',
        method: 'get',
      });
      const tracks = tracksRes?.songs || [];
      commit('updateLocalMusic', { folders, tracks });
      return { folders, tracks };
    } catch (err) {
      console.warn('[actions.js] fetchLocalMusic failed:', err);
      return { folders: [], tracks: [] };
    }
  },
  fetchPlayHistory: ({ state, commit }, options = {}) => {
    if (!isAccountLoggedIn()) return Promise.resolve();
    const force = Boolean(options?.force);
    if (!force && Date.now() - lastPlayHistoryFetch < PLAY_HISTORY_TTL) {
      return Promise.resolve();
    }
    if (playHistoryInFlight) {
      return playHistoryInFlight;
    }
    // 独立版后端 `/user/record` 单次请求即同时返回 allData 与 weekData，
    // 避免重复发 type=0/type=1 两次请求；并发调用复用同一 in-flight Promise。
    const uid = state.data.user?.userId;
    playHistoryInFlight = userPlayHistory({ uid, type: 0 })
      .then(res => {
        if (!res) return;
        const allList = res.allData || [];
        const weekList = Array.isArray(res.weekData) ? res.weekData : allList;
        commit('updateLikedXXX', {
          name: 'playHistory',
          data: {
            allData: mapPlayHistoryEntries(allList),
            weekData: mapPlayHistoryEntries(weekList),
          },
        });
        lastPlayHistoryFetch = Date.now();
      })
      .finally(() => {
        playHistoryInFlight = null;
      });
    return playHistoryInFlight;
  },
  fetchUserProfile: ({ commit }) => {
    if (!isAccountLoggedIn()) return;
    return userAccount().then(result => {
      if (result.code === 200) {
        commit('updateData', { key: 'user', value: result.profile });
      }
    });
  },
};
