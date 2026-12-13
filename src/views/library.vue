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
        <template v-if="userPlaylists.length > 0">
          <!-- Studio Cassette Hardware Filter & Sort Bar -->
          <div class="playlist-toolbar">
            <div class="scene-pills" role="tablist" aria-label="Scene filters">
              <button
                type="button"
                class="scene-pill mono-stamp"
                :class="{ on: selectedTag === 'ALL' }"
                @click="selectSceneTag('ALL')"
              >
                <span>ALL</span>
                <span class="pill-count">{{ myPlaylists.length }}</span>
              </button>
              <button
                v-for="item in sceneTagStats"
                :key="item.tag"
                type="button"
                class="scene-pill mono-stamp"
                :class="{ on: selectedTag === item.tag }"
                @click="selectSceneTag(item.tag)"
              >
                <span>{{ item.tag }}</span>
                <span class="pill-count">{{ item.count }}</span>
              </button>
            </div>

            <div class="toolbar-right">
              <div
                class="sort-toggle"
                role="group"
                aria-label="Playlist sort order"
              >
                <button
                  type="button"
                  class="sort-btn mono-stamp"
                  :class="{ on: playlistSort === 'fixed' }"
                  @click="setPlaylistSort('fixed')"
                >
                  {{ $t('library.sortFixed') || 'FIXED' }}
                </button>
                <button
                  type="button"
                  class="sort-btn mono-stamp"
                  :class="{ on: playlistSort === 'recent' }"
                  @click="setPlaylistSort('recent')"
                >
                  {{ $t('library.sortRecent') || 'RECENT' }}
                </button>
              </div>

              <div class="playlist-filter-box">
                <svg-icon icon-class="search" class="search-icon" />
                <input
                  ref="playlistFilterInput"
                  v-model="playlistQuery"
                  type="text"
                  class="filter-input"
                  :placeholder="
                    $t('library.filterPlaylistsPlaceholder') ||
                    '/ FILTER ARTIST, TRACK...'
                  "
                  @keydown.esc="playlistQuery = ''"
                />
                <button
                  v-show="playlistQuery"
                  type="button"
                  class="btn-clear mono-stamp"
                  @click="playlistQuery = ''"
                >
                  ✕
                </button>
              </div>
            </div>
          </div>

          <PlaylistRack
            v-if="filteredMyPlaylists.length > 0"
            :items="filteredMyPlaylists"
            :search-query="playlistQuery"
            :sortable="canReorderPlaylists"
            @filter-tag="selectSceneTag"
            @reorder="handleReorderPlaylists"
          />

          <div
            v-else-if="filteredFamilyPlaylists.length === 0"
            class="empty-block empty-filtered"
          >
            <span class="mono-stamp">{{
              $t('library.noMatchingPlaylists') || 'NO MATCHING PLAYLISTS'
            }}</span>
            <button
              type="button"
              class="reset-filter-btn mono-stamp"
              @click="resetPlaylistFilters"
            >
              {{ $t('library.clearFilters') || 'RESET' }}
            </button>
          </div>

          <!-- Shared / Family playlists separated cleanly -->
          <div v-if="familyPlaylists.length > 0 && (selectedTag === 'ALL' || filteredFamilyPlaylists.length > 0)" class="family-section">
            <button
              type="button"
              class="family-header"
              @click="toggleFamilySection"
            >
              <span class="family-label mono-stamp">
                {{ $t('library.familySection') || 'SHARED · FAMILY' }}
                · {{ filteredFamilyPlaylists.length }}
              </span>
              <span class="family-line"></span>
              <span class="family-chevron mono-stamp">
                {{ isFamilyExpanded ? '−' : '+' }}
              </span>
            </button>
            <PlaylistRack
              v-if="isFamilyExpanded && filteredFamilyPlaylists.length > 0"
              :items="filteredFamilyPlaylists"
              :search-query="playlistQuery"
              :show-index="false"
              :sortable="canReorderPlaylists"
              compact
              @filter-tag="selectSceneTag"
              @reorder="handleReorderPlaylists"
            />
          </div>
        </template>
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
import PlaylistRack from '@/components/PlaylistRack.vue';
import TrackList from '@/components/TrackList.vue';
import SvgIcon from '@/components/SvgIcon.vue';
import { reorderPlaylists } from '@/api/playlist';

const SORT_STORAGE_KEY = 'oto_playlist_sort_v1';
const FAMILY_COLLAPSE_KEY = 'oto_playlist_family_collapsed_v1';
const TAG_PRIORITY = ['FOCUS', 'GROOVE', 'NIGHT', 'SLEEP', 'CHILL', 'WORKOUT'];

export default {
  name: 'Library',
  components: { SvgIcon, LibraryCatalog, PlaylistRack, TrackList },
  inject: ['scrollToMain', 'restoreScrollPosition'],
  data() {
    let savedSort = 'fixed';
    let savedFamilyCollapsed = false;
    try {
      const s = localStorage.getItem(SORT_STORAGE_KEY);
      if (s === 'fixed' || s === 'recent') savedSort = s;
      savedFamilyCollapsed = localStorage.getItem(FAMILY_COLLAPSE_KEY) === '1';
    } catch (e) {
      // ignore storage errors
    }
    return {
      show: false,
      currentTab: 'playlists',
      playlistSort: savedSort,
      selectedTag: 'ALL',
      playlistQuery: '',
      familyCollapsed: savedFamilyCollapsed,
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
    myPlaylists() {
      return this.userPlaylists.filter(p => (p.owner || 'me') === 'me');
    },
    familyPlaylists() {
      return this.userPlaylists.filter(p => (p.owner || 'me') !== 'me');
    },
    sceneTagStats() {
      const counts = new Map();
      for (const pl of this.myPlaylists) {
        for (const tag of this.effectiveTags(pl)) {
          counts.set(tag, (counts.get(tag) || 0) + 1);
        }
      }
      return Array.from(counts.entries())
        .sort(([a], [b]) => {
          const ia = TAG_PRIORITY.indexOf(a);
          const ib = TAG_PRIORITY.indexOf(b);
          if (ia !== -1 && ib !== -1) return ia - ib;
          if (ia !== -1) return -1;
          if (ib !== -1) return 1;
          return a.localeCompare(b);
        })
        .map(([tag, count]) => ({ tag, count }));
    },
    filteredMyPlaylists() {
      const filtered = this.myPlaylists.filter(pl => {
        if (
          this.selectedTag !== 'ALL' &&
          !this.effectiveTags(pl).includes(this.selectedTag)
        ) {
          return false;
        }
        return this.matchesPlaylistQuery(pl, this.playlistQuery);
      });
      return this.sortPlaylists(filtered);
    },
    filteredFamilyPlaylists() {
      const filtered = this.familyPlaylists.filter(pl => {
        if (
          this.selectedTag !== 'ALL' &&
          !this.effectiveTags(pl).includes(this.selectedTag)
        ) {
          return false;
        }
        return this.matchesPlaylistQuery(pl, this.playlistQuery);
      });
      return this.sortPlaylists(filtered);
    },
    isFamilyExpanded() {
      if (this.playlistQuery.trim()) return true;
      return !this.familyCollapsed;
    },
    canReorderPlaylists() {
      return (
        this.playlistSort === 'fixed' &&
        this.selectedTag === 'ALL' &&
        !this.playlistQuery.trim()
      );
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
    window.addEventListener('keydown', this.handleLibraryKeydown);
  },
  deactivated() {
    window.removeEventListener('keydown', this.handleLibraryKeydown);
  },
  beforeUnmount() {
    window.removeEventListener('keydown', this.handleLibraryKeydown);
  },
  methods: {
    ...mapActions(['showToast']),
    ...mapMutations(['updateModal', 'updateData', 'updateLikedXXX']),
    effectiveTags(pl) {
      if (!pl) return [];
      if (pl.tagsCustom) {
        return Array.isArray(pl.tags) ? pl.tags : [];
      }
      if (Array.isArray(pl.tags) && pl.tags.length > 0) {
        return pl.tags;
      }
      return Array.isArray(pl.inferredTags) ? pl.inferredTags : [];
    },
    matchesPlaylistQuery(pl, rawQuery) {
      const q = (rawQuery || '').trim().toLowerCase();
      if (!q) return true;
      const tokens = q.split(/\s+/).filter(Boolean);
      const hay = [
        pl.name || '',
        pl.description || '',
        this.effectiveTags(pl).join(' '),
        Array.isArray(pl.previewArtists) ? pl.previewArtists.join(' ') : '',
        pl.searchIndex || '',
      ]
        .join(' ')
        .toLowerCase();
      return tokens.every(tok => hay.includes(tok));
    },
    sortPlaylists(list) {
      const copy = [...list];
      if (this.playlistSort === 'recent') {
        return copy.sort((a, b) => {
          const playDiff = (b.lastPlayedAt || 0) - (a.lastPlayedAt || 0);
          if (playDiff !== 0) return playDiff;
          const updDiff = (b.updateTime || 0) - (a.updateTime || 0);
          if (updDiff !== 0) return updDiff;
          return (b.id || 0) - (a.id || 0);
        });
      }
      // Fixed slot order: pinned first, then custom sortOrder, then stable creation order (never shuffles on play)
      return copy.sort((a, b) => {
        const pinDiff = Number(Boolean(b.pinned)) - Number(Boolean(a.pinned));
        if (pinDiff !== 0) return pinDiff;
        const orderDiff = (a.sortOrder ?? 0) - (b.sortOrder ?? 0);
        if (orderDiff !== 0) return orderDiff;
        const createDiff = (a.createTime || 0) - (b.createTime || 0);
        if (createDiff !== 0) return createDiff;
        return (a.id || 0) - (b.id || 0);
      });
    },
    handleReorderPlaylists({ items, pinChanged, nextPinned }) {
      if (!Array.isArray(items) || items.length === 0) return;

      // Optimistic local update for instant zero-flicker slot settlement
      const patchMap = new Map();
      items.forEach((entry, idx) => {
        patchMap.set(entry.id, {
          sortOrder: idx + 1,
          pinned: Boolean(entry.pinned),
        });
      });
      const currentList = Array.isArray(this.liked.playlists)
        ? this.liked.playlists
        : [];
      const nextList = currentList.map(pl => {
        const patch = patchMap.get(pl.id);
        if (!patch) return pl;
        return {
          ...pl,
          sortOrder: patch.sortOrder,
          pinned: patch.pinned,
        };
      });
      this.updateLikedXXX({ name: 'playlists', data: nextList });

      reorderPlaylists(items)
        .then(res => {
          if (res.code === 200 || res.ok) {
            if (pinChanged) {
              this.showToast(
                nextPinned
                  ? this.$t('toast.pinnedAndReordered') || '已置顶并调整顺序'
                  : this.$t('toast.unpinnedAndReordered') || '已取消置顶并调整顺序'
              );
            }
          } else {
            this.$store.dispatch('fetchLikedPlaylist');
            this.showToast(this.$t('toast.reorderFailed') || '保存排序失败');
          }
        })
        .catch(() => {
          this.$store.dispatch('fetchLikedPlaylist');
          this.showToast(this.$t('toast.reorderFailed') || '保存排序失败');
        });
    },
    setPlaylistSort(mode) {
      this.playlistSort = mode;
      try {
        localStorage.setItem(SORT_STORAGE_KEY, mode);
      } catch (e) {
        // ignore
      }
    },
    selectSceneTag(tag) {
      this.selectedTag = this.selectedTag === tag && tag !== 'ALL' ? 'ALL' : tag;
    },
    resetPlaylistFilters() {
      this.selectedTag = 'ALL';
      this.playlistQuery = '';
    },
    toggleFamilySection() {
      this.familyCollapsed = !this.familyCollapsed;
      try {
        localStorage.setItem(
          FAMILY_COLLAPSE_KEY,
          this.familyCollapsed ? '1' : '0'
        );
      } catch (e) {
        // ignore
      }
    },
    handleLibraryKeydown(e) {
      if (
        this.currentTab === 'playlists' &&
        e.key === '/' &&
        document.activeElement?.tagName !== 'INPUT' &&
        document.activeElement?.tagName !== 'TEXTAREA'
      ) {
        e.preventDefault();
        this.$refs.playlistFilterInput?.focus();
      }
    },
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

/* ============================== PLAYLIST TOOLBAR ============================== */

.playlist-toolbar {
  display: flex;
  align-items: center;
  justify-content: space-between;
  gap: 12px 16px;
  flex-wrap: wrap;
  margin-bottom: 16px;
}

.scene-pills {
  display: flex;
  align-items: center;
  gap: 6px;
  flex-wrap: wrap;
}

.scene-pill {
  display: inline-flex;
  align-items: center;
  gap: 6px;
  height: 28px;
  padding: 0 10px;
  border-radius: 5px;
  font-size: 11px;
  font-weight: 500;
  letter-spacing: 0.08em;
  color: var(--ink-soft);
  background: transparent;
  border: 1px solid var(--housing-hairline);
  cursor: pointer;
  transition: color var(--motion-fast) var(--ease-out),
    background-color var(--motion-fast) var(--ease-out),
    border-color var(--motion-fast) var(--ease-out);

  .pill-count {
    font-size: 10px;
    color: var(--ink-faint);
    font-variant-numeric: tabular-nums;
  }

  &:hover {
    color: var(--ink-strong);
    border-color: var(--ink-soft);
    background: var(--housing-elev);
  }

  &.on {
    color: var(--ink-strong);
    background: var(--housing-divider);
    border-color: var(--ink-soft);

    .pill-count {
      color: var(--tape-orange);
    }
  }
}

.toolbar-right {
  display: flex;
  align-items: center;
  gap: 8px;
  margin-left: auto;
}

.sort-toggle {
  display: inline-flex;
  align-items: center;
  padding: 2px;
  border-radius: 6px;
  background: var(--housing-elev);
  border: 1px solid var(--housing-hairline);
}

.sort-btn {
  height: 24px;
  padding: 0 9px;
  border-radius: 4px;
  border: none;
  background: transparent;
  font-size: 10.5px;
  font-weight: 500;
  letter-spacing: 0.08em;
  color: var(--ink-soft);
  cursor: pointer;
  transition: color var(--motion-fast) var(--ease-out),
    background-color var(--motion-fast) var(--ease-out);

  &:hover {
    color: var(--ink-strong);
  }

  &.on {
    background: var(--housing-divider);
    color: var(--ink-strong);
  }
}

.playlist-filter-box {
  display: flex;
  align-items: center;
  background: var(--housing-elev);
  border: 1px solid var(--housing-hairline);
  border-radius: 6px;
  height: 30px;
  padding: 0 9px;
  width: 210px;
  box-sizing: border-box;
  transition: border-color var(--motion-fast) var(--ease-out),
    background-color var(--motion-fast) var(--ease-out);

  &:focus-within {
    border-color: var(--ink-soft);
    background: var(--housing-divider);
  }

  .search-icon {
    width: 12px;
    height: 12px;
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
    font-family: var(--font-sans);
    font-size: 12px;
    outline: none;

    &::placeholder {
      font-family: var(--font-mono);
      color: var(--ink-soft);
      font-size: 10.5px;
      letter-spacing: 0.05em;
    }
  }

  .btn-clear {
    background: transparent;
    border: none;
    color: var(--ink-soft);
    font-size: 11px;
    cursor: pointer;
    padding: 2px 3px;
    line-height: 1;

    &:hover {
      color: var(--ink-strong);
    }
  }
}

.family-section {
  margin-top: 26px;
}

.family-header {
  display: flex;
  align-items: center;
  gap: 12px;
  width: 100%;
  padding: 4px 2px 10px;
  background: transparent;
  border: none;
  cursor: pointer;
  color: var(--ink-soft);
  transition: color var(--motion-fast) var(--ease-out);

  &:hover {
    color: var(--ink-strong);
  }

  .family-label {
    font-size: 11px;
    letter-spacing: 0.14em;
    flex: none;
  }

  .family-line {
    flex: 1;
    height: 1px;
    background: var(--housing-hairline);
  }

  .family-chevron {
    flex: none;
    font-size: 13px;
    width: 18px;
    text-align: center;
  }
}

.empty-filtered {
  display: flex;
  flex-direction: column;
  align-items: center;
  gap: 10px;
}

.reset-filter-btn {
  padding: 5px 12px;
  border-radius: 5px;
  font-size: 11px;
  letter-spacing: 0.08em;
  color: var(--ink-mid);
  background: var(--housing-elev);
  border: 1px solid var(--housing-hairline);
  cursor: pointer;

  &:hover {
    color: var(--ink-strong);
    border-color: var(--ink-soft);
  }
}

@media (max-width: 640px) {
  .toolbar-right {
    width: 100%;
    margin-left: 0;
  }

  .playlist-filter-box {
    flex: 1;
    width: auto;
  }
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
