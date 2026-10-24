<template>
  <div v-show="show" class="artist-page">
    <!-- Masthead: 厂牌目录索引卡抬头 -->
    <header class="masthead">
      <span class="region-label mono-stamp">ARTIST INDEX</span>
      <h1 class="artist-name">{{ artist.name }}</h1>
      <div class="artist-meta mono-stamp">
        <span v-if="localSongs.length > 0">{{ localSongs.length }} IN LIBRARY · </span>
        <span>{{ popularTracks.length }} TOP TRACKS</span>
        <span v-if="albumsData.length > 0"> · {{ albumsData.length }} RELEASES</span>
      </div>
      <div class="actions">
        <button class="btn-hardware btn-play" @click="playPopularSongs(false)">
          <svg-icon icon-class="play" />
          <span>{{ $t('common.play') }}</span>
        </button>
        <button class="btn-hardware btn-secondary" @click="playPopularSongs(true)">
          <svg-icon icon-class="shuffle" />
          <span>{{ $t('player.shuffle') }}</span>
        </button>
      </div>
    </header>

    <!-- 区块 1: 本地已有曲目 (IN YOUR LIBRARY) -->
    <section v-if="localSongs.length > 0" class="section-block">
      <div class="section-header">
        <span class="region-label mono-stamp">IN YOUR LIBRARY</span>
      </div>
      <TrackList :tracks="localSongs" type="tracklist" />
    </section>

    <!-- 区块 2: 热门单曲 (TOP TRACKS) -->
    <section v-if="popularTracks.length > 0" class="section-block">
      <div class="section-header">
        <span class="region-label mono-stamp">TOP TRACKS</span>
        <button
          v-if="popularTracks.length > 10"
          class="btn-toggle mono-stamp"
          @click="showAllPopTracks = !showAllPopTracks"
        >
          {{ showAllPopTracks ? 'SHOW LESS' : `SHOW ALL ${popularTracks.length}` }}
        </button>
      </div>
      <TrackList :tracks="displayedPopularTracks" type="tracklist" />
    </section>

    <!-- 区块 3: 唱片目录 (DISCOGRAPHY) -->
    <section v-if="albumsData.length > 0" class="section-block">
      <div class="section-header">
        <span class="region-label mono-stamp">DISCOGRAPHY</span>
        <div class="filter-capsules mono-stamp">
          <button
            :class="{ active: albumFilter === 'ALL' }"
            @click="albumFilter = 'ALL'"
          >
            ALL
          </button>
          <button
            :class="{ active: albumFilter === 'ALBUMS' }"
            @click="albumFilter = 'ALBUMS'"
          >
            ALBUMS
          </button>
          <button
            :class="{ active: albumFilter === 'SINGLES' }"
            @click="albumFilter = 'SINGLES'"
          >
            SINGLES
          </button>
        </div>
      </div>
      <CoverRow
        type="album"
        :items="filteredAlbums"
        sub-text="albumType+releaseYear"
        :column-number="5"
        gap="32px 22px"
      />
    </section>
  </div>
</template>

<script>
import { mapMutations, mapActions, mapState } from 'vuex';
import { getArtist, getArtistAlbum } from '@/api/artist';
import NProgress from 'nprogress';
import TrackList from '@/components/TrackList.vue';
import CoverRow from '@/components/CoverRow.vue';

export default {
  name: 'Artist',
  components: {
    TrackList,
    CoverRow,
  },
  inject: ['scrollToMain', 'restoreScrollPosition'],
  data() {
    return {
      show: false,
      artist: {
        id: '',
        name: '',
      },
      localSongs: [],
      popularTracks: [],
      albumsData: [],
      showAllPopTracks: false,
      albumFilter: 'ALL', // 'ALL' | 'ALBUMS' | 'SINGLES'
    };
  },
  computed: {
    ...mapState(['player']),
    displayedPopularTracks() {
      return this.showAllPopTracks
        ? this.popularTracks
        : this.popularTracks.slice(0, 10);
    },
    filteredAlbums() {
      if (this.albumFilter === 'ALBUMS') {
        return this.albumsData.filter(a => {
          const type = (a.type || '').toLowerCase();
          return type === 'album' || type === '专辑' || type === '精选集';
        });
      }
      if (this.albumFilter === 'SINGLES') {
        return this.albumsData.filter(a => {
          const type = (a.type || '').toLowerCase();
          return ['ep/single', 'ep', 'single', '单曲'].includes(type);
        });
      }
      return this.albumsData;
    },
  },
  watch: {
    '$route.params.id'(newId) {
      if (newId && this.$route.name === 'artist') {
        this.loadData(String(newId));
      }
    },
  },
  activated() {
    const routeId = String(this.$route.params.id || '');
    if (this.artist?.id?.toString() !== routeId) {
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
    ...mapMutations(['appendTrackToPlayerList']),
    ...mapActions(['showToast']),
    loadData(id, next = undefined) {
      setTimeout(() => {
        if (!this.show) NProgress.start();
      }, 800);
      this.show = false;
      this.scrollToMain({ top: 0 });

      getArtist(id)
        .then(data => {
          this.artist = data.artist || { id, name: '' };
          this.localSongs = data.localSongs || [];
          this.popularTracks = data.hotSongs || [];

          if (data.hotAlbums && data.hotAlbums.length > 0) {
            this.albumsData = data.hotAlbums;
          } else {
            // 回退请求歌手全部专辑
            getArtistAlbum({ id, limit: 100 })
              .then(albumData => {
                this.albumsData = albumData.hotAlbums || [];
              })
              .catch(() => {
                this.albumsData = [];
              });
          }

          if (next !== undefined) next();
          NProgress.done();
          this.show = true;
        })
        .catch(err => {
          console.error('Failed to load artist data:', err);
          NProgress.done();
          this.show = true;
        });
    },
    playPopularSongs(shuffle = false) {
      const tracks =
        this.popularTracks.length > 0 ? this.popularTracks : this.localSongs;
      if (!tracks.length) return;
      const trackIDs = tracks.map(t => t.id);

      if (shuffle) {
        this.$store.state.player.shuffle = true;
        const randomTrack = tracks[Math.floor(Math.random() * tracks.length)];
        this.$store.state.player.replacePlaylist(
          trackIDs,
          this.artist.id,
          'artist',
          randomTrack.id
        );
      } else {
        this.$store.state.player.replacePlaylist(
          trackIDs,
          this.artist.id,
          'artist',
          'first'
        );
      }
    },
  },
};
</script>

<style lang="scss" scoped>
.artist-page {
  padding-top: 8px;
  padding-bottom: 64px;
}

/* --- Masthead --- */
.masthead {
  padding: 16px 0 32px;
  border-bottom: 1px solid var(--housing-hairline);

  .region-label {
    margin-bottom: 8px;
    display: inline-block;
  }

  .artist-name {
    font-family: var(--font-sans);
    font-size: 2.25rem;
    font-weight: 700;
    line-height: 1.1;
    letter-spacing: -0.015em;
    color: var(--ink-strong);
    margin: 0 0 10px;
  }

  .artist-meta {
    font-size: 0.8125rem;
    color: var(--ink-soft);
    margin-bottom: 24px;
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
}

/* --- 区块与标题栏 --- */
.section-block {
  margin-top: 44px;

  .section-header {
    display: flex;
    align-items: center;
    justify-content: space-between;
    margin-bottom: 18px;
  }
}

/* --- 展开/收起按钮 --- */
.btn-toggle {
  background: transparent;
  border: 1px solid var(--housing-hairline);
  border-radius: 4px;
  padding: 4px 10px;
  font-size: 0.6875rem;
  color: var(--ink-soft);
  cursor: pointer;
  transition: color var(--motion-fast) var(--ease-out),
    border-color var(--motion-fast) var(--ease-out);

  &:hover {
    color: var(--ink-strong);
    border-color: var(--ink-soft);
  }
}

/* --- 胶囊筛选器 --- */
.filter-capsules {
  display: flex;
  gap: 2px;
  background: var(--housing-elev);
  border-radius: 6px;
  padding: 2px;

  button {
    padding: 4px 12px;
    border-radius: 4px;
    font-size: 0.6875rem;
    font-weight: 500;
    letter-spacing: 0.08em;
    color: var(--ink-soft);
    background: transparent;
    border: none;
    cursor: pointer;
    transition: background-color var(--motion-fast) var(--ease-out),
      color var(--motion-fast) var(--ease-out);

    &:hover {
      color: var(--ink-strong);
    }

    &.active {
      background: var(--housing-base);
      color: var(--ink-strong);
    }
  }
}

@media (max-width: 640px) {
  .artist-page {
    padding-bottom: 28px;
  }

  .masthead {
    padding: 10px 0 20px;

    .artist-name {
      font-size: 1.625rem;
    }

    .artist-meta {
      margin-bottom: 16px;
    }

    .actions {
      gap: 10px;
      flex-wrap: wrap;
    }
  }

  .btn-hardware {
    height: 36px;
    padding: 0 14px;
  }

  .section-block {
    margin-top: 28px;

    .section-header {
      flex-wrap: wrap;
      gap: 10px;
      margin-bottom: 14px;
    }
  }
}
</style>
