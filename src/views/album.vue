<template>
  <div v-show="show" class="album-page">
    <!-- 顶部平面头部 -->
    <header class="album-header">
      <div class="cover-frame">
        <img
          :src="resizeImage(album.picUrl, 512)"
          :alt="album.name"
          class="cover-img"
          loading="lazy"
          @error="handleCoverError"
        />
      </div>

      <div class="header-info">
        <span class="region-label mono-stamp">{{ albumTypeLabel }}</span>
        <h1 class="album-title">{{ album.name }}</h1>

        <div v-if="album.artist" class="artist-line">
          <router-link
            :to="{ name: 'artist', params: { id: String(album.artist.id) } }"
            class="artist-link"
          >
            {{ album.artist.name }}
          </router-link>
        </div>

        <div class="album-meta mono-stamp">
          <span v-if="releaseYear">{{ releaseYear }} · </span>
          <span>{{ tracks.length }} TRACKS</span>
          <span v-if="totalDurationText"> · {{ totalDurationText }}</span>
        </div>

        <div class="actions">
          <button class="btn-hardware btn-play" @click="playAlbum(false)">
            <svg-icon icon-class="play" />
            <span>{{ $t('common.play') }}</span>
          </button>
          <button class="btn-hardware btn-secondary" @click="playAlbum(true)">
            <svg-icon icon-class="shuffle" />
            <span>{{ $t('player.shuffle') }}</span>
          </button>
          <button
            class="btn-hardware btn-icon"
            :class="{ active: isSubscribed }"
            :title="isSubscribed ? $t('contextMenu.removeFromLibrary') : $t('contextMenu.saveToLibrary')"
            @click="toggleLikeAlbum"
          >
            <svg-icon :icon-class="isSubscribed ? 'heart-solid' : 'heart'" />
          </button>
        </div>
      </div>
    </header>

    <!-- 下方曲目区: 支持多碟分栏与单碟 -->
    <section class="album-tracks">
      <div v-if="tracksByDisc.length > 1" class="multi-disc-container">
        <div
          v-for="item in tracksByDisc"
          :key="item.disc"
          class="disc-section"
        >
          <div class="disc-label mono-stamp">
            DISC {{ String(item.disc).padStart(2, '0') }}
          </div>
          <TrackList
            :id="album.id"
            :tracks="item.tracks"
            type="album"
            :album-object="album"
          />
        </div>
      </div>

      <div v-else class="single-disc-container">
        <TrackList
          :id="album.id"
          :tracks="tracks"
          type="album"
          :album-object="album"
        />
      </div>
    </section>
  </div>
</template>

<script>
import { mapMutations, mapActions, mapState } from 'vuex';
import { getAlbum, albumDynamicDetail, likeAAlbum } from '@/api/album';
import { groupBy, toPairs, sortBy } from 'lodash';
import NProgress from 'nprogress';
import { resizeImage, formatTime, handleCoverError } from '@/utils/filters';
import TrackList from '@/components/TrackList.vue';

export default {
  name: 'Album',
  components: {
    TrackList,
  },
  inject: ['scrollToMain', 'restoreScrollPosition'],
  data() {
    return {
      show: false,
      album: {
        id: '',
        name: '',
        picUrl: '',
        type: 'Album',
        publishTime: 0,
        releaseYear: '',
        artist: {
          id: '',
          name: '',
        },
      },
      tracks: [],
      dynamicDetail: {
        isSub: false,
      },
    };
  },
  computed: {
    ...mapState(['player']),
    isSubscribed() {
      return Boolean(this.dynamicDetail?.isSub);
    },
    albumTypeLabel() {
      const type = (this.album.type || 'ALBUM').toUpperCase();
      if (type.includes('SINGLE')) return 'SINGLE';
      if (type.includes('EP')) return 'EP';
      return 'ALBUM';
    },
    releaseYear() {
      if (this.album.releaseYear) return this.album.releaseYear;
      if (this.album.publishTime) {
        return new Date(this.album.publishTime).getFullYear();
      }
      return '';
    },
    totalDurationText() {
      if (!this.tracks.length) return '';
      let totalMs = 0;
      for (const t of this.tracks) {
        totalMs += t.dt || 0;
      }
      return formatTime(totalMs, 'Human');
    },
    tracksByDisc() {
      if (this.tracks.length <= 1) return [];
      const pairs = toPairs(groupBy(this.tracks, 'cd'));
      if (pairs.length <= 1) return [];
      return sortBy(pairs, p => p[0]).map(items => ({
        disc: items[0],
        tracks: items[1],
      }));
    },
  },
  watch: {
    '$route.params.id'(newId) {
      if (newId && this.$route.name === 'album') {
        this.loadData(String(newId));
      }
    },
  },
  activated() {
    const routeId = String(this.$route.params.id || '');
    if (this.album?.id?.toString() !== routeId) {
      this.loadData(routeId);
    } else {
      this.restoreScrollPosition();
    }
  },
  created() {
    const routeId = String(this.$route.params.id || '');
    if (routeId) {
      this.loadData(routeId);
    }
  },
  methods: {
    resizeImage,
    handleCoverError,
    ...mapMutations(['appendTrackToPlayerList']),
    ...mapActions(['showToast']),
    loadData(id) {
      setTimeout(() => {
        if (!this.show) NProgress.start();
      }, 800);
      this.show = false;
      this.scrollToMain({ top: 0 });

      getAlbum(id)
        .then(data => {
          this.album = data.album || { id, name: '', artist: {} };
          this.tracks = data.songs || [];
          NProgress.done();
          this.show = true;
        })
        .catch(err => {
          console.error('Failed to load album:', err);
          NProgress.done();
          this.show = true;
        });

      // 动态收藏状态尝试获取（若是本地/离线则静默兜底）
      albumDynamicDetail(id)
        .then(data => {
          this.dynamicDetail = data || { isSub: false };
        })
        .catch(() => {
          this.dynamicDetail = { isSub: false };
        });
    },
    playAlbum(shuffle = false) {
      if (!this.tracks.length) return;
      const trackIDs = this.tracks.map(t => t.id);

      if (shuffle) {
        this.$store.state.player.shuffle = true;
        const randomTrack =
          this.tracks[Math.floor(Math.random() * this.tracks.length)];
        this.$store.state.player.replacePlaylist(
          trackIDs,
          this.album.id,
          'album',
          randomTrack.id
        );
      } else {
        this.$store.state.player.playAlbumByID(this.album.id);
      }
    },
    toggleLikeAlbum() {
      const nextSub = !this.isSubscribed;
      likeAAlbum({
        id: this.album.id,
        t: nextSub ? 1 : 0,
      })
        .then(data => {
          if (data.code === 200 || data.ok) {
            this.dynamicDetail.isSub = nextSub;
            this.$store.dispatch('fetchLikedAlbums');
            this.showToast(
              nextSub
                ? this.$t('toast.savedToLibrary')
                : this.$t('toast.removedFromLibrary')
            );
          }
        })
        .catch(() => {
          this.dynamicDetail.isSub = nextSub;
        });
    },
  },
};
</script>

<style lang="scss" scoped>
.album-page {
  padding-top: 8px;
  padding-bottom: 64px;
}

/* --- 顶部平面头部 --- */
.album-header {
  display: flex;
  align-items: flex-start;
  gap: 28px;
  padding: 16px 0 32px;
  border-bottom: 1px solid var(--housing-hairline);
}

.cover-frame {
  width: 156px;
  height: 156px;
  flex-shrink: 0;
  border-radius: 6px;
  border: 1px solid var(--housing-hairline);
  background: var(--housing-elev);
  overflow: hidden;

  .cover-img {
    width: 100%;
    height: 100%;
    object-fit: cover;
    display: block;
  }
}

.header-info {
  flex: 1;
  min-width: 0;
  display: flex;
  flex-direction: column;

  .region-label {
    margin-bottom: 6px;
  }

  .album-title {
    font-family: var(--font-sans);
    font-size: 2rem;
    font-weight: 700;
    line-height: 1.15;
    letter-spacing: -0.015em;
    color: var(--ink-strong);
    margin: 0 0 6px;
    word-break: break-word;
  }

  .artist-line {
    margin-bottom: 10px;

    .artist-link {
      font-size: 0.9375rem;
      font-weight: 500;
      color: var(--ink-mid);
      text-decoration: none;
      transition: color var(--motion-fast) var(--ease-out);

      &:hover {
        color: var(--ink-strong);
      }
    }
  }

  .album-meta {
    font-size: 0.8125rem;
    color: var(--ink-soft);
    margin-bottom: 22px;
    font-variant-numeric: tabular-nums;
  }

  .actions {
    display: flex;
    align-items: center;
    gap: 12px;
  }
}

/* --- 硬件按键 --- */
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

  &.btn-icon {
    padding: 0;
    width: 38px;
    justify-content: center;
    background: var(--housing-elev);
    color: var(--ink-soft);
    border: 1px solid var(--housing-hairline);

    &:hover {
      color: var(--ink-strong);
      background: var(--housing-divider);
    }

    &.active {
      color: var(--tape-orange);
    }
  }
}

/* --- 曲目区 --- */
.album-tracks {
  margin-top: 24px;
}

.disc-section {
  margin-bottom: 32px;

  .disc-label {
    font-size: 0.75rem;
    font-weight: 600;
    letter-spacing: 0.1em;
    color: var(--ink-soft);
    margin-bottom: 12px;
    padding-left: 12px;
  }
}

@media (max-width: 640px) {
  .album-page {
    padding-bottom: 28px;
  }

  .album-header {
    gap: 14px;
    padding: 10px 0 20px;
  }

  .cover-frame {
    width: 96px;
    height: 96px;
  }

  .header-info {
    .album-title {
      font-size: 1.375rem;
    }

    .artist-line {
      margin-bottom: 6px;
    }

    .album-meta {
      margin-bottom: 14px;
      font-size: 0.75rem;
    }

    .actions {
      gap: 8px;
      flex-wrap: wrap;
    }
  }

  .btn-hardware {
    height: 36px;
    padding: 0 13px;

    &.btn-icon {
      width: 36px;
    }
  }

  .album-tracks {
    margin-top: 16px;
  }
}
</style>
