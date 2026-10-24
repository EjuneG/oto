<template>
  <div v-show="show" class="playlist-page">
    <!-- 形态一: 我喜欢的音乐 (LIKED TRACKS) 纯丝印字标抬头 -->
    <header v-if="isLikeSongsPage" class="masthead masthead-liked">
      <div class="liked-head-top">
        <div class="title-group">
          <span class="region-label mono-stamp">SIDE A · A1</span>
          <h1 class="page-title">{{ $t('library.likedSongs') || 'LIKED TRACKS' }}</h1>
          <div class="page-meta mono-stamp">{{ filteredTracks.length }} TRACKS</div>
        </div>

        <div class="filter-box">
          <svg-icon icon-class="search" class="search-icon" />
          <input
            ref="filterInput"
            v-model="filterKeywords"
            type="text"
            class="filter-input mono-stamp"
            placeholder="/ FILTER..."
            @keydown.esc="filterKeywords = ''"
          />
          <button
            v-show="filterKeywords"
            class="btn-clear mono-stamp"
            @click="filterKeywords = ''"
          >
            ✕
          </button>
        </div>
      </div>

      <div class="actions">
        <button class="btn-hardware btn-play" @click="playPlaylist(false)">
          <svg-icon icon-class="play" />
          <span>{{ $t('common.play') }}</span>
        </button>
        <button class="btn-hardware btn-secondary" @click="playPlaylist(true)">
          <svg-icon icon-class="shuffle" />
          <span>{{ $t('player.shuffle') }}</span>
        </button>
      </div>
    </header>

    <!-- 形态二: 普通自建歌单 (PLAYLIST) 自适应唱片拼贴 / 纯字标抬头 -->
    <header v-else class="masthead masthead-custom">
      <div
        v-if="displayCovers.length > 0"
        class="cover-frame"
        :class="{ 'cover-frame--mosaic': displayCovers.length === 4 }"
      >
        <img
          v-for="(src, idx) in displayCovers"
          :key="src"
          :src="src"
          :alt="idx === 0 ? playlist.name : ''"
          class="cover-img"
          loading="lazy"
          @error="markCoverFailed(src)"
        />
      </div>

      <div class="header-info">
        <span class="region-label mono-stamp">PLAYLIST</span>
        <div v-if="isRenaming" class="rename-bar">
          <input
            ref="renameInput"
            v-model="renameTitle"
            type="text"
            class="rename-input"
            maxlength="40"
            @keydown.enter.prevent="confirmRename"
            @keydown.esc.prevent="cancelRename"
          />
          <button
            type="button"
            class="btn-hardware btn-play btn-rename-action"
            @click="confirmRename"
          >
            <span>SAVE</span>
          </button>
          <button
            type="button"
            class="btn-hardware btn-secondary btn-rename-action"
            @click="cancelRename"
          >
            <span>CANCEL</span>
          </button>
        </div>
        <h1
          v-else
          class="page-title page-title--editable"
          :title="$t('contextMenu.renamePlaylist') || '重命名歌单'"
          @click="startRename"
        >
          {{ playlist.name }}
        </h1>
        <div class="page-meta mono-stamp">{{ filteredTracks.length }} TRACKS</div>

        <div class="actions-row">
          <div class="actions">
            <button class="btn-hardware btn-play" @click="playPlaylist(false)">
              <svg-icon icon-class="play" />
              <span>{{ $t('common.play') }}</span>
            </button>
            <button class="btn-hardware btn-secondary" @click="playPlaylist(true)">
              <svg-icon icon-class="shuffle" />
              <span>{{ $t('player.shuffle') }}</span>
            </button>
            <button
              class="btn-hardware btn-secondary"
              @click="startRename"
            >
              <span>RENAME</span>
            </button>
            <button
              class="btn-hardware btn-secondary btn-delete"
              @click="deleteCurrentPlaylist"
            >
              <span>DELETE</span>
            </button>
          </div>

          <div class="filter-box">
            <svg-icon icon-class="search" class="search-icon" />
            <input
              ref="filterInput"
              v-model="filterKeywords"
              type="text"
              class="filter-input mono-stamp"
              placeholder="/ FILTER..."
              @keydown.esc="filterKeywords = ''"
            />
            <button
              v-show="filterKeywords"
              class="btn-clear mono-stamp"
              @click="filterKeywords = ''"
            >
              ✕
            </button>
          </div>
        </div>
      </div>
    </header>

    <!-- 曲目区 -->
    <section class="tracks-container">
      <TrackList
        v-if="filteredTracks.length > 0"
        :id="playlist.id"
        :tracks="filteredTracks"
        type="playlist"
        :extra-context-menu-item="isLikeSongsPage ? [] : ['removeTrackFromPlaylist']"
        @remove-track="handleRemoveTrack"
        @remove-tracks="handleRemoveTracks"
      />
      <div v-else class="empty-block">
        <span class="region-label mono-stamp">EMPTY LOG</span>
        <p class="empty-prompt mono-stamp">
          {{ filterKeywords ? 'NO MATCHING TRACKS FOUND' : 'NO TRACKS IN THIS PLAYLIST' }}
        </p>
      </div>
    </section>
  </div>
</template>

<script>
import { mapState, mapActions } from 'vuex';
import {
  getPlaylistDetail,
  deletePlaylist,
  renamePlaylist,
} from '@/api/playlist';
import { getTrackDetail } from '@/api/track';
import NProgress from 'nprogress';
import { resizeImage } from '@/utils/filters';
import TrackList from '@/components/TrackList.vue';

export default {
  name: 'Playlist',
  components: {
    TrackList,
  },
  inject: ['scrollToMain', 'restoreScrollPosition'],
  data() {
    return {
      show: false,
      playlist: {
        id: 0,
        name: '',
        coverImgUrl: '',
        trackCount: 0,
        trackIds: [],
      },
      tracks: [],
      filterKeywords: '',
      failedCoverUrls: [],
      isRenaming: false,
      renameTitle: '',
    };
  },
  computed: {
    ...mapState(['player', 'data']),
    isLikeSongsPage() {
      return (
        this.$route.name === 'likedSongs' ||
        Number(this.$route.params.id) === 1 ||
        Number(this.$route.params.id) === Number(this.data?.likedSongPlaylistID)
      );
    },
    playlistId() {
      if (this.isLikeSongsPage) {
        return this.data?.likedSongPlaylistID || 1;
      }
      return this.$route.params.id;
    },
    displayCovers() {
      const isValidRawCover = url => {
        if (!url || typeof url !== 'string') return false;
        const trimmed = url.trim();
        return (
          Boolean(trimmed) &&
          !trimmed.endsWith('/img/cover-blank.svg') &&
          !trimmed.includes('126.net')
        );
      };

      if (isValidRawCover(this.playlist.coverImgUrl)) {
        const customUrl = resizeImage(this.playlist.coverImgUrl, 384);
        if (
          customUrl &&
          !customUrl.endsWith('/img/cover-blank.svg') &&
          !this.failedCoverUrls.includes(customUrl)
        ) {
          return [customUrl];
        }
      }

      const uniqueCovers = [];
      const seen = new Set();
      for (const track of this.tracks) {
        const raw = track?.al?.picUrl || track?.album?.picUrl || '';
        if (!isValidRawCover(raw)) continue;
        const resolved = resizeImage(raw, 384);
        if (
          !resolved ||
          resolved.endsWith('/img/cover-blank.svg') ||
          this.failedCoverUrls.includes(resolved) ||
          seen.has(resolved)
        ) {
          continue;
        }
        seen.add(resolved);
        uniqueCovers.push(resolved);
        if (uniqueCovers.length === 4) break;
      }

      if (uniqueCovers.length >= 4) {
        return uniqueCovers;
      }
      if (uniqueCovers.length >= 1) {
        return [uniqueCovers[0]];
      }
      return [];
    },
    filteredTracks() {
      if (!this.filterKeywords.trim()) return this.tracks;
      const kw = this.filterKeywords.trim().toLowerCase();
      return this.tracks.filter(track => {
        const titleMatch = track.name && track.name.toLowerCase().includes(kw);
        const albumMatch =
          track.al?.name && track.al.name.toLowerCase().includes(kw);
        const artistMatch = track.ar?.some(
          a => a.name && a.name.toLowerCase().includes(kw)
        );
        return titleMatch || albumMatch || artistMatch;
      });
    },
  },
  watch: {
    '$route.params.id'(newId) {
      if (newId && (this.$route.name === 'playlist' || this.isLikeSongsPage)) {
        this.loadData(this.playlistId);
      }
    },
    '$route.name'(newName) {
      if (newName === 'likedSongs' || newName === 'playlist') {
        this.loadData(this.playlistId);
      }
    },
  },
  activated() {
    this.loadData(this.playlistId);
  },
  created() {
    this.loadData(this.playlistId);
  },
  mounted() {
    window.addEventListener('keydown', this.handleGlobalKeydown);
    window.addEventListener('oto-library-refresh', this.handleExternalRefresh);
  },
  beforeUnmount() {
    window.removeEventListener('keydown', this.handleGlobalKeydown);
    window.removeEventListener('oto-library-refresh', this.handleExternalRefresh);
  },
  methods: {
    ...mapActions(['showToast']),
    markCoverFailed(url) {
      if (url && !this.failedCoverUrls.includes(url)) {
        this.failedCoverUrls.push(url);
      }
    },
    handleExternalRefresh(e) {
      const targetPid = e?.detail?.playlistId;
      if (!targetPid || Number(targetPid) === Number(this.playlistId)) {
        this.loadData(this.playlistId);
      }
    },
    handleGlobalKeydown(e) {
      if (
        e.key === '/' &&
        document.activeElement.tagName !== 'INPUT' &&
        document.activeElement.tagName !== 'TEXTAREA'
      ) {
        e.preventDefault();
        this.$refs.filterInput?.focus();
      }
    },
    loadData(id) {
      setTimeout(() => {
        if (!this.show) NProgress.start();
      }, 800);
      this.show = false;
      this.isRenaming = false;
      this.scrollToMain({ top: 0 });

      getPlaylistDetail(id, true)
        .then(async data => {
          this.playlist = data.playlist || { id, name: '', trackIds: [] };
          let loadedTracks = data.playlist?.tracks || [];

          // 若还有未加载全的曲目 ID，批量补充拉取
          const trackIds = data.playlist?.trackIds || [];
          if (trackIds.length > loadedTracks.length) {
            const missingIds = trackIds
              .slice(loadedTracks.length)
              .map(t => t.id)
              .filter(Boolean);
            if (missingIds.length > 0) {
              try {
                const chunkSize = 400;
                for (let i = 0; i < missingIds.length; i += chunkSize) {
                  const chunk = missingIds.slice(i, i + chunkSize);
                  const detailRes = await getTrackDetail(chunk.join(','));
                  if (detailRes?.songs) {
                    loadedTracks = loadedTracks.concat(detailRes.songs);
                  }
                }
              } catch (e) {
                console.warn('Failed to fetch full track details:', e);
              }
            }
          }

          this.failedCoverUrls = [];
          this.tracks = loadedTracks;
          NProgress.done();
          this.show = true;
        })
        .catch(err => {
          console.error('Failed to load playlist:', err);
          NProgress.done();
          this.show = true;
        });
    },
    playPlaylist(shuffle = false) {
      const list = this.filteredTracks.length ? this.filteredTracks : this.tracks;
      if (!list.length) return;
      const trackIDs = list.map(t => t.id);

      if (shuffle) {
        this.$store.state.player.shuffle = true;
        const randomTrack = list[Math.floor(Math.random() * list.length)];
        this.$store.state.player.replacePlaylist(
          trackIDs,
          this.playlist.id,
          this.isLikeSongsPage ? 'liked' : 'playlist',
          randomTrack.id
        );
      } else {
        this.$store.state.player.replacePlaylist(
          trackIDs,
          this.playlist.id,
          this.isLikeSongsPage ? 'liked' : 'playlist',
          'first'
        );
      }
    },
    startRename() {
      if (this.isLikeSongsPage) return;
      this.renameTitle = this.playlist.name || '';
      this.isRenaming = true;
      this.$nextTick(() => {
        this.$refs.renameInput?.focus();
        this.$refs.renameInput?.select();
      });
    },
    cancelRename() {
      this.isRenaming = false;
      this.renameTitle = '';
    },
    confirmRename() {
      if (!this.isRenaming) return;
      const trimmed = (this.renameTitle || '').trim();
      if (!trimmed) {
        this.cancelRename();
        return;
      }
      if (trimmed === this.playlist.name) {
        this.isRenaming = false;
        return;
      }
      renamePlaylist({ id: this.playlist.id, name: trimmed })
        .then(res => {
          if (res.code === 200 || res.ok) {
            this.playlist.name = trimmed;
            this.isRenaming = false;
            this.$store.dispatch('fetchLikedPlaylist');
            this.showToast(this.$t('toast.renamed') || '已重命名歌单');
          } else {
            this.showToast('Failed to rename');
          }
        })
        .catch(() => {
          this.showToast('Failed to rename');
        });
    },
    deleteCurrentPlaylist() {
      if (confirm(`确定要删除歌单「${this.playlist.name}」？`)) {
        deletePlaylist(this.playlist.id).then(res => {
          if (res.code === 200 || res.ok) {
            this.$store.dispatch('fetchLikedPlaylist');
            this.showToast(this.$t('toast.deleted') || 'Playlist deleted');
            this.$router.push({ name: 'library' });
          } else {
            this.showToast('Failed to delete');
          }
        });
      }
    },
    handleRemoveTrack(trackID) {
      this.tracks = this.tracks.filter(t => t.id !== trackID);
      if (this.playlist.trackCount) {
        this.playlist.trackCount = Math.max(0, this.playlist.trackCount - 1);
      }
    },
    handleRemoveTracks(trackIDs) {
      const removedSet = new Set(Array.isArray(trackIDs) ? trackIDs : [trackIDs]);
      this.tracks = this.tracks.filter(t => !removedSet.has(t.id));
      if (this.playlist.trackCount) {
        this.playlist.trackCount = Math.max(
          0,
          this.playlist.trackCount - removedSet.size
        );
      }
    },
  },
};
</script>

<style lang="scss" scoped>
.playlist-page {
  padding-top: 8px;
  padding-bottom: 64px;
}

/* --- 顶部字标抬头 (LIKED TRACKS) --- */
.masthead {
  padding: 16px 0 32px;
  border-bottom: 1px solid var(--housing-hairline);
}

.masthead-liked {
  .liked-head-top {
    display: flex;
    align-items: flex-end;
    justify-content: space-between;
    gap: 24px;
    margin-bottom: 24px;
  }

  .title-group {
    flex: 1;
    min-width: 0;

    .region-label {
      margin-bottom: 6px;
    }

    .page-title {
      font-family: var(--font-sans);
      font-size: 2.25rem;
      font-weight: 700;
      line-height: 1.1;
      letter-spacing: -0.015em;
      color: var(--ink-strong);
      margin: 0 0 6px;
    }

    .page-meta {
      font-size: 0.8125rem;
      color: var(--ink-soft);
      font-variant-numeric: tabular-nums;
    }
  }

  .actions {
    display: flex;
    align-items: center;
    gap: 12px;
  }
}

/* --- 顶部方封面抬头 (自建歌单) --- */
.masthead-custom {
  display: flex;
  align-items: flex-start;
  gap: 28px;

  .cover-frame {
    width: 140px;
    height: 140px;
    flex-shrink: 0;
    border-radius: 6px;
    border: 1px solid var(--housing-hairline);
    background: var(--housing-elev);
    box-sizing: border-box;
    overflow: hidden;

    .cover-img {
      width: 100%;
      height: 100%;
      min-width: 0;
      min-height: 0;
      object-fit: cover;
      display: block;
      user-select: none;
      background: var(--housing-elev);
    }

    &--mosaic {
      display: grid;
      grid-template-columns: repeat(2, minmax(0, 1fr));
      grid-template-rows: repeat(2, minmax(0, 1fr));
      gap: 1px;
      background: var(--housing-divider);
    }
  }

  .header-info {
    flex: 1;
    min-width: 0;
    display: flex;
    flex-direction: column;

    .region-label {
      align-self: flex-start;
      margin-bottom: 6px;
    }

    .page-title {
      font-family: var(--font-sans);
      font-size: 2rem;
      font-weight: 700;
      line-height: 1.15;
      letter-spacing: -0.015em;
      color: var(--ink-strong);
      margin: 0 0 6px;
      word-break: break-word;

      &--editable {
        cursor: pointer;
        align-self: flex-start;
        border-radius: 4px;
        transition: color var(--motion-fast) var(--ease-out);

        &:hover {
          color: var(--tape-orange);
        }
      }
    }

    .rename-bar {
      display: flex;
      align-items: center;
      gap: 10px;
      margin: 0 0 8px;
      flex-wrap: wrap;

      .rename-input {
        flex: 1;
        min-width: 180px;
        max-width: 380px;
        height: 38px;
        padding: 0 12px;
        box-sizing: border-box;
        font-family: var(--font-sans);
        font-size: 1.125rem;
        font-weight: 600;
        color: var(--ink-strong);
        background: var(--housing-elev);
        border: 1px solid var(--tape-orange);
        border-radius: 6px;
        outline: none;
      }

      .btn-rename-action {
        height: 38px;
        padding: 0 14px;
      }
    }

    .page-meta {
      font-size: 0.8125rem;
      color: var(--ink-soft);
      margin-bottom: 20px;
      font-variant-numeric: tabular-nums;
    }

    .actions-row {
      display: flex;
      align-items: center;
      justify-content: space-between;
      gap: 16px;
      flex-wrap: wrap;
    }

    .actions {
      display: flex;
      align-items: center;
      gap: 12px;
    }
  }
}

/* --- 内联过滤搜索框 --- */
.filter-box {
  display: flex;
  align-items: center;
  background: var(--housing-elev);
  border: 1px solid var(--housing-hairline);
  border-radius: 6px;
  height: 36px;
  padding: 0 10px;
  width: 200px;
  transition: border-color var(--motion-fast) var(--ease-out),
    background-color var(--motion-fast) var(--ease-out);

  &:focus-within {
    border-color: var(--ink-soft);
    background: var(--housing-divider);
  }

  .search-icon {
    width: 13px;
    height: 13px;
    color: var(--ink-soft);
    margin-right: 6px;
    flex-shrink: 0;
  }

  .filter-input {
    flex: 1;
    min-width: 0;
    border: none;
    background: transparent;
    color: var(--ink-strong);
    font-size: 0.75rem;
    font-weight: 500;
    letter-spacing: 0.04em;
    outline: none;

    &::placeholder {
      color: var(--ink-soft);
      font-size: 0.6875rem;
      letter-spacing: 0.08em;
    }
  }

  .btn-clear {
    background: transparent;
    border: none;
    color: var(--ink-soft);
    font-size: 11px;
    cursor: pointer;
    padding: 2px 4px;
    border-radius: 2px;
    line-height: 1;

    &:hover {
      color: var(--ink-strong);
    }
  }
}

/* --- 硬件风按钮 --- */
.btn-hardware {
  display: inline-flex;
  align-items: center;
  gap: 8px;
  height: 38px;
  padding: 0 18px;
  border-radius: 6px;
  font-family: var(--font-mono);
  font-size: 0.75rem;
  font-weight: 600;
  letter-spacing: 0.06em;
  text-transform: uppercase;
  user-select: none;
  cursor: pointer;
  transition: background-color var(--motion-fast) var(--ease-out),
    color var(--motion-fast) var(--ease-out),
    transform var(--motion-fast) var(--ease-out);

  .svg-icon {
    width: 14px;
    height: 14px;
  }

  &:active {
    transform: scale(0.97);
  }

  &.btn-play {
    background: var(--tape-orange);
    color: var(--tape-orange-ink);
    border: none;
    &:hover {
      background: var(--tape-orange-bright);
    }
  }

  &.btn-secondary {
    background: var(--housing-elev);
    color: var(--ink-mid);
    border: 1px solid var(--housing-hairline);
    &:hover {
      color: var(--ink-strong);
      background: var(--housing-divider);
    }
  }

  &.btn-delete {
    color: var(--ink-soft);
    &:hover {
      color: oklch(65% 0.22 25);
      border-color: oklch(65% 0.22 25 / 0.4);
    }
  }
}

/* --- 曲目区 --- */
.tracks-container {
  margin-top: 24px;
}

.empty-block {
  margin-top: 64px;
  text-align: center;
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 12px;

  .empty-prompt {
    font-size: 0.75rem;
    color: var(--ink-soft);
    letter-spacing: 0.08em;
  }
}

@media (max-width: 640px) {
  .playlist-page {
    padding-bottom: 28px;
  }

  .masthead {
    padding: 10px 0 20px;
  }

  .masthead-liked {
    .liked-head-top {
      flex-direction: column;
      align-items: stretch;
      gap: 14px;
      margin-bottom: 14px;
    }

    .title-group .page-title {
      font-size: 1.625rem;
    }

    .actions {
      gap: 10px;
      flex-wrap: wrap;
    }
  }

  .masthead-custom {
    flex-direction: column;
    gap: 14px;

    .cover-frame {
      width: 96px;
      height: 96px;
    }

    .header-info {
      width: 100%;

      .page-title {
        font-size: 1.5rem;
      }

      .page-meta {
        margin-bottom: 14px;
      }

      .actions-row {
        flex-direction: column;
        align-items: stretch;
        gap: 12px;
      }

      .actions {
        gap: 8px;
        flex-wrap: wrap;
      }
    }
  }

  .filter-box {
    width: 100%;
    box-sizing: border-box;

    .filter-input {
      font-size: 16px;
    }
  }

  .btn-hardware {
    height: 36px;
    padding: 0 14px;
  }

  .tracks-container {
    margin-top: 16px;
  }
}
</style>
