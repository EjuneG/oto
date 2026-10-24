<template>
  <div v-show="show" ref="library" class="library-page">
    <!-- ========== SIDE A — fast entries ========== -->
    <header class="region-header">
      <span class="region-label">Side A</span>
    </header>

    <section class="side-a">
      <!-- Liked Songs entry — the headline tape -->
      <button class="entry entry-liked" @click="goToLikedSongsList">
        <div class="entry-top">
          <span class="entry-tag mono-stamp">A1</span>
          <span class="entry-count mono-stamp"
            >{{ liked.songs.length }} TRACKS</span
          >
        </div>
        <div class="entry-title">{{ $t('library.likedSongs') }}</div>
        <div class="entry-foot">
          <span class="entry-cta mono-stamp">PLAY</span>
          <span
            class="play-icon"
            :title="$t('common.play')"
            @click.stop="playLikedSongs"
          >
            <svg-icon icon-class="play" />
          </span>
        </div>
      </button>

      <!-- Recently Played entry — links to dedicated page -->
      <button class="entry entry-recent" @click="goToPlayHistory">
        <div class="entry-top">
          <span class="entry-tag mono-stamp">A2</span>
          <span class="entry-count mono-stamp">{{ recentCount }} TRACKS</span>
        </div>
        <div class="entry-title">{{ $t('library.playHistory.title') }}</div>
        <div class="entry-foot">
          <span class="entry-cta mono-stamp">VIEW LOG</span>
          <span class="chevron">→</span>
        </div>
      </button>
    </section>

    <!-- ========== SIDE B — the library proper ========== -->
    <header class="region-header region-header--side-b">
      <span class="region-label">Side B</span>
    </header>

    <section class="side-b">
      <div class="drawer-tabs">
        <button
          class="drawer-tab"
          :class="{ on: currentTab === 'playlists' }"
          @click="updateCurrentTab('playlists')"
        >
          <span class="drawer-tab-text">{{ $t('library.playlists') }}</span>
        </button>
        <button
          class="drawer-tab"
          :class="{ on: currentTab === 'albums' }"
          @click="updateCurrentTab('albums')"
        >
          <span class="drawer-tab-text">{{ $t('library.albums') }}</span>
        </button>
        <button
          class="drawer-tab"
          :class="{ on: currentTab === 'artists' }"
          @click="updateCurrentTab('artists')"
        >
          <span class="drawer-tab-text">{{ $t('library.artists') }}</span>
        </button>
        <button
          class="drawer-tab"
          :class="{ on: currentTab === 'local' }"
          @click="updateCurrentTab('local')"
        >
          <span class="drawer-tab-text">LOCAL</span>
        </button>

        <div class="drawer-tabs-spacer"></div>

        <!-- PLAYLISTS actions -->
        <button
          v-show="currentTab === 'playlists'"
          class="drawer-action"
          @click="openAddPlaylistModal"
        >
          <svg-icon icon-class="plus" />
          <span>{{ $t('library.newPlayList') }}</span>
        </button>

        <!-- LOCAL actions -->
        <template v-if="currentTab === 'local'">
          <button
            class="drawer-action"
            title="Scan folders again"
            @click="rescanLocalFolders"
          >
            <svg-icon icon-class="repeat" />
            <span>RESCAN</span>
          </button>
          <button
            v-if="isTauri"
            class="drawer-action"
            title="Add local music directory"
            @click="addLocalFolder"
          >
            <svg-icon icon-class="plus" />
            <span>+ ADD FOLDER</span>
          </button>
        </template>
      </div>

      <!-- Drawer Body: PLAYLISTS -->
      <div v-show="currentTab === 'playlists'" class="drawer-body">
        <LibraryCatalog
          v-if="userPlaylists.length > 0"
          :items="userPlaylists"
          type="playlist"
        />
        <div v-else class="empty-block">
          <span class="mono-stamp">No playlists.</span>
        </div>
      </div>

      <!-- Drawer Body: ALBUMS -->
      <div v-show="currentTab === 'albums'" class="drawer-body">
        <LibraryCatalog
          v-if="liked.albums && liked.albums.length > 0"
          :items="liked.albums"
          type="album"
        />
        <div v-else class="empty-block">
          <span class="mono-stamp">No albums.</span>
        </div>
      </div>

      <!-- Drawer Body: ARTISTS -->
      <div v-show="currentTab === 'artists'" class="drawer-body">
        <LibraryCatalog
          v-if="liked.artists && liked.artists.length > 0"
          :items="liked.artists"
          type="artist"
        />
        <div v-else class="empty-block">
          <span class="mono-stamp">No artists.</span>
        </div>
      </div>

      <!-- Drawer Body: LOCAL -->
      <div v-show="currentTab === 'local'" class="drawer-body">
        <div v-if="localMusic.tracks && localMusic.tracks.length > 0" class="local-tracks-view">
          <div class="local-meta-bar mono-stamp">
            <span>{{ localMusic.tracks.length }} LOCAL TRACKS</span>
            <span v-if="localMusic.folders && localMusic.folders.length > 0" class="folder-count">
              · {{ localMusic.folders.length }} LINKED FOLDERS
            </span>
          </div>
          <TrackList :tracks="localMusic.tracks" type="tracklist" />
        </div>
        <div v-else class="empty-block local-empty">
          <div class="mono-stamp empty-title">NO LOCAL FOLDERS LINKED</div>
          <div class="empty-desc">
            {{
              isTauri
                ? 'Link local audio folders to index and play tracks offline.'
                : 'Link local audio folders on the desktop host to stream them here.'
            }}
          </div>
          <button
            v-if="isTauri"
            class="empty-btn mono-stamp"
            @click="addLocalFolder"
          >
            <svg-icon icon-class="plus" />
            <span>+ LINK MUSIC FOLDER</span>
          </button>
        </div>
      </div>
    </section>
  </div>
</template>

<script>
import { mapActions, mapMutations, mapState } from 'vuex';
import NProgress from 'nprogress';
import { isTauriEnv, tauriInvoke } from '@/tauriBridge';

import LibraryCatalog from '@/components/LibraryCatalog.vue';
import TrackList from '@/components/TrackList.vue';
import SvgIcon from '@/components/SvgIcon.vue';

export default {
  name: 'Library',
  components: { SvgIcon, LibraryCatalog, TrackList },
  inject: ['scrollToMain', 'restoreScrollPosition'],
  data() {
    return {
      show: false,
      currentTab: 'playlists',
    };
  },
  computed: {
    ...mapState(['data', 'liked', 'localMusic']),
    isTauri() {
      return isTauriEnv();
    },
    userPlaylists() {
      return (this.liked.playlists || []).slice(1);
    },
    recentCount() {
      return (this.liked.playHistory?.weekData || []).length;
    },
  },
  created() {
    setTimeout(() => {
      if (!this.show) NProgress.start();
    }, 1000);
  },
  activated() {
    this.restoreScrollPosition();
    this.loadData();
  },
  methods: {
    ...mapActions(['showToast']),
    ...mapMutations(['updateModal', 'updateData']),
    loadData() {
      if (this.liked.songsWithDetails.length > 0) {
        NProgress.done();
        this.show = true;
      } else {
        this.$store.dispatch('fetchLikedSongsWithDetails').then(() => {
          NProgress.done();
          this.show = true;
        });
      }
      this.$store.dispatch('fetchLocalMusic');
      this.$store.dispatch('fetchLikedSongs');
      this.$store.dispatch('fetchLikedPlaylist');
      this.$store.dispatch('fetchLikedAlbums');
      this.$store.dispatch('fetchLikedArtists');
      this.$store.dispatch('fetchPlayHistory');
    },
    playLikedSongs() {
      const likedId = this.data.likedSongPlaylistID || 1;
      this.$store.state.player.playPlaylistByID(likedId, 'first', true);
    },
    updateCurrentTab(tab) {
      this.currentTab = tab;
    },
    goToLikedSongsList() {
      this.$router.push({ path: '/library/liked-songs' });
    },
    goToPlayHistory() {
      this.$router.push({ path: '/library/play-history' });
    },
    openAddPlaylistModal() {
      this.updateModal({
        modalName: 'newPlaylistModal',
        key: 'show',
        value: true,
      });
    },
    async addLocalFolder() {
      try {
        const picked = await tauriInvoke('local_pick_folder');
        if (!picked) return;
        const res = await tauriInvoke('local_add_folder', { path: picked });
        await this.$store.dispatch('fetchLocalMusic');
        await this.$store.dispatch('fetchLikedAlbums');
        await this.$store.dispatch('fetchLikedArtists');
        this.showToast(`已扫描本地目录，发现 ${res?.scanned ?? 0} 首曲目`);
      } catch (err) {
        console.error('[library] addLocalFolder error:', err);
        this.showToast(`添加目录失败: ${err}`);
      }
    },
    async rescanLocalFolders() {
      try {
        this.showToast('正在重新扫描本地曲库…');
        const res = await tauriInvoke('local_rescan');
        await this.$store.dispatch('fetchLocalMusic');
        await this.$store.dispatch('fetchLikedAlbums');
        await this.$store.dispatch('fetchLikedArtists');
        this.showToast(
          `重扫完成：发现 ${res?.scanned ?? 0} 首，清理失效 ${res?.removedMissing ?? 0} 首`
        );
      } catch (err) {
        console.error('[library] rescan error:', err);
        this.showToast(`重扫失败: ${err}`);
      }
    },
  },
};
</script>

<style lang="scss" scoped>
.library-page {
  padding-top: 8px;
}

.region-header {
  display: flex;
  align-items: center;
  margin: 6px 0 18px;

  &--side-b {
    margin-top: 40px;
  }
}

/* ============================== SIDE A ============================== */

.side-a {
  display: grid;
  grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
  gap: 18px;
}

.entry {
  position: relative;
  display: flex;
  flex-direction: column;
  justify-content: space-between;
  gap: 10px;
  padding: 18px 22px 16px;
  height: 138px;
  box-sizing: border-box;
  background: var(--housing-elev);
  border: 1px solid var(--housing-hairline);
  border-radius: 8px;
  text-align: left;
  cursor: pointer;
  overflow: hidden;
  transition: border-color var(--motion-base) var(--ease-out),
    transform var(--motion-base) var(--ease-out);

  &:hover {
    border-color: var(--housing-divider);
    background: var(--housing-elev);
    transform: translateY(-1px);
  }

  > * {
    position: relative;
    z-index: 1;
  }
}

.entry-title {
  font-family: var(--font-sans);
  font-size: 1.0625rem;
  font-weight: 600;
  line-height: 1.25;
  letter-spacing: -0.01em;
  color: var(--ink-strong);
  white-space: nowrap;
  overflow: hidden;
  text-overflow: ellipsis;
}

.entry-top {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;

  .entry-tag {
    color: var(--ink-soft);
    letter-spacing: 0.18em;
  }
  .entry-count {
    color: var(--ink-soft);
  }
}

.entry-foot {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px;
}

.entry-cta {
  color: var(--ink-soft);
  letter-spacing: 0.16em;
}

.entry-liked {
  .play-icon {
    display: inline-flex;
    align-items: center;
    justify-content: center;
    width: 34px;
    height: 34px;
    border-radius: 999px;
    background: var(--tape-orange);
    color: var(--tape-orange-ink);
    transition: background-color var(--motion-fast) var(--ease-out);

    :deep(.svg-icon) {
      width: 12px;
      height: 12px;
      margin-left: 2px;
    }

    &:hover {
      background: var(--tape-orange-bright);
    }
  }
}

.entry-recent .chevron {
  color: var(--ink-soft);
  font-size: 20px;
  line-height: 1;
  transition: transform var(--motion-fast) var(--ease-out),
    color var(--motion-fast) var(--ease-out);
}

.entry-recent:hover .chevron {
  color: var(--ink-strong);
  transform: translateX(2px);
}

/* ============================== SIDE B ============================== */

.side-b {
  margin-top: 4px;
  min-height: 200px;
}

.drawer-tabs {
  display: flex;
  align-items: center;
  gap: 6px;
  margin-bottom: 22px;
  border-bottom: 1px solid var(--housing-hairline);
}

.drawer-tab {
  position: relative;
  display: inline-flex;
  align-items: center;
  gap: 8px;
  padding: 10px 6px;
  margin-right: 18px;
  font-size: 14px;
  font-weight: 600;
  letter-spacing: 0.02em;
  color: var(--ink-soft);
  background: transparent;
  border-radius: 0;
  cursor: pointer;
  white-space: nowrap;
  flex-shrink: 0;
  transition: color var(--motion-fast) var(--ease-out);

  .drawer-tab-text {
    text-transform: uppercase;
    letter-spacing: 0.1em;
    font-size: 13px;
  }

  &::after {
    content: '';
    position: absolute;
    left: 0;
    right: 0;
    bottom: -1px;
    height: 1px;
    background: var(--ink-strong);
    transform: scaleX(0);
    transform-origin: left;
    transition: transform var(--motion-base) var(--ease-out);
  }

  &:hover {
    color: var(--ink-strong);
  }

  &.on {
    color: var(--ink-strong);

    &::after {
      transform: scaleX(1);
    }
  }
}

.drawer-tabs-spacer {
  flex: 1;
}

.drawer-action {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  padding: 6px 12px;
  border-radius: 6px;
  font-size: 12px;
  font-weight: 500;
  font-family: var(--font-mono);
  color: var(--ink-mid);
  background: var(--housing-elev);
  border: 1px solid var(--housing-hairline);
  white-space: nowrap;
  flex-shrink: 0;
  transition: background-color var(--motion-fast) var(--ease-out),
    color var(--motion-fast) var(--ease-out),
    border-color var(--motion-fast) var(--ease-out);

  :deep(.svg-icon) {
    width: 12px;
    height: 12px;
    flex-shrink: 0;
  }

  &:hover {
    background: var(--housing-divider);
    color: var(--ink-strong);
    border-color: var(--housing-divider);
  }
}

@media (max-width: 640px) {
  .region-header {
    margin: 4px 0 12px;

    &--side-b {
      margin-top: 26px;
    }
  }

  .side-a {
    grid-template-columns: minmax(0, 1fr) minmax(0, 1fr);
    gap: 10px;
  }

  .entry {
    height: 112px;
    padding: 12px 14px 11px;
    gap: 6px;
  }

  .entry-top {
    gap: 6px;

    .entry-tag {
      letter-spacing: 0.12em;
    }
  }

  .entry-title {
    font-size: 0.9375rem;
  }

  .entry-liked .play-icon {
    width: 30px;
    height: 30px;
  }

  .drawer-tabs {
    gap: 8px;
    margin-bottom: 16px;
    overflow-x: auto;
    scrollbar-width: none;
    -webkit-overflow-scrolling: touch;

    &::-webkit-scrollbar {
      display: none;
    }
  }

  .drawer-tab {
    margin-right: 0;
    padding: 10px 1px;

    .drawer-tab-text {
      font-size: 11.5px;
      letter-spacing: 0.04em;
    }
  }

  .drawer-action {
    padding: 5px 7px;
    gap: 3px;
    font-size: 10.5px;
  }
}

@media (max-width: 340px) {
  .side-a {
    grid-template-columns: 1fr;
  }
}

.drawer-body {
  padding-top: 4px;
}

.local-meta-bar {
  font-size: 11px;
  color: var(--ink-soft);
  margin-bottom: 12px;
  padding: 0 4px;
  letter-spacing: 0.06em;
}

.empty-block {
  padding: 36px 16px;
  text-align: center;
  color: var(--ink-soft);
  border: 1px dashed var(--housing-hairline);
  border-radius: 8px;
  background: var(--housing-base);

  &.local-empty {
    display: flex;
    flex-direction: column;
    align-items: center;
    gap: 8px;
    padding: 48px 16px;

    .empty-title {
      font-size: 12px;
      letter-spacing: 0.12em;
      color: var(--ink-mid);
    }

    .empty-desc {
      font-size: 13px;
      color: var(--ink-soft);
      margin: 0;
    }

    .empty-btn {
      margin-top: 12px;
      display: inline-flex;
      align-items: center;
      gap: 6px;
      padding: 8px 16px;
      border-radius: 6px;
      background: var(--housing-elev);
      border: 1px solid var(--housing-hairline);
      color: var(--ink-strong);
      font-size: 12px;
      cursor: pointer;
      transition: background var(--motion-fast) var(--ease-out),
        border-color var(--motion-fast) var(--ease-out);

      &:hover {
        background: var(--tape-orange);
        color: var(--tape-orange-ink);
        border-color: var(--tape-orange);
      }
    }
  }
}
</style>
