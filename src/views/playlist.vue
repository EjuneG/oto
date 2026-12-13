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
        <div class="header-eyebrow">
          <span class="region-label mono-stamp">PLAYLIST</span>
          <span v-if="playlist.pinned" class="eyebrow-pin mono-stamp">PINNED</span>
          <span
            v-for="tag in effectiveTags"
            :key="tag"
            class="eyebrow-tag mono-stamp"
            @click="openTagEditor"
          >
            {{ tag }}
          </span>
        </div>
        <div v-if="isRenaming" class="rename-bar">
          <input
            ref="renameInput"
            v-model="renameTitle"
            type="text"
            class="rename-input"
            maxlength="80"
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

        <div v-if="isEditingDesc" class="desc-edit-bar">
          <textarea
            ref="descInput"
            v-model="descDraft"
            rows="2"
            class="desc-textarea"
            maxlength="400"
            placeholder="写一点听感、代表艺人或场景备注…"
            @keydown.ctrl.enter.prevent="confirmDesc"
            @keydown.meta.enter.prevent="confirmDesc"
            @keydown.esc.prevent="cancelDesc"
          ></textarea>
          <div class="desc-edit-actions">
            <button
              type="button"
              class="btn-hardware btn-play btn-compact"
              @click="confirmDesc"
            >
              <span>SAVE</span>
            </button>
            <button
              type="button"
              class="btn-hardware btn-secondary btn-compact"
              @click="cancelDesc"
            >
              <span>CANCEL</span>
            </button>
          </div>
        </div>
        <p
          v-else-if="playlist.description"
          class="page-desc"
          title="点击编辑简介"
          @click="startEditDesc"
        >
          {{ playlist.description }}
        </p>

        <div class="page-meta mono-stamp">
          <span>{{ filteredTracks.length }} TRACKS</span>
          <span v-if="totalDurationLabel"> · {{ totalDurationLabel }}</span>
        </div>

        <div v-if="isEditingTags" class="detail-tag-editor">
          <div class="tag-presets">
            <button
              v-for="preset in presetTags"
              :key="preset"
              type="button"
              class="tag-chip mono-stamp"
              :class="{ on: tagDraftPresets.includes(preset) }"
              @click="toggleTagPreset(preset)"
            >
              {{ preset }}
            </button>
            <button
              type="button"
              class="tag-chip tag-chip--ghost mono-stamp"
              @click="resetAutoTags"
            >
              AUTO
            </button>
          </div>
          <div class="tag-input-row">
            <input
              ref="detailTagInput"
              v-model="tagDraftCustom"
              type="text"
              class="tag-input"
              :placeholder="
                $t('library.customTagPlaceholder') ||
                '自定义标签，逗号分隔 (如 DRIVE, WORKOUT)'
              "
              @keydown.enter.prevent="saveDetailTags"
              @keydown.esc.prevent="isEditingTags = false"
            />
            <button
              type="button"
              class="btn-hardware btn-play btn-compact"
              @click="saveDetailTags"
            >
              <span>SAVE</span>
            </button>
            <button
              type="button"
              class="btn-hardware btn-secondary btn-compact"
              @click="isEditingTags = false"
            >
              <span>✕</span>
            </button>
          </div>
        </div>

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
              :class="{ 'btn-active': playlist.pinned }"
              @click="togglePin"
            >
              <svg-icon :icon-class="playlist.pinned ? 'pin-filled' : 'pin'" />
              <span>{{ playlist.pinned ? 'PINNED' : 'PIN' }}</span>
            </button>
            <button
              class="btn-hardware btn-secondary"
              :class="{ 'btn-active': isEditingTags }"
              @click="openTagEditor"
            >
              <span>TAGS</span>
            </button>
            <button
              v-if="!playlist.description && !isEditingDesc"
              class="btn-hardware btn-secondary"
              @click="startEditDesc"
            >
              <span>NOTES</span>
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
  updatePlaylistMeta,
} from '@/api/playlist';
import { getTrackDetail } from '@/api/track';
import NProgress from 'nprogress';
import { resizeImage } from '@/utils/filters';
import TrackList from '@/components/TrackList.vue';

const PRESET_TAGS = ['FOCUS', 'GROOVE', 'NIGHT', 'SLEEP', 'CHILL', 'WORKOUT'];

export default {
  name: 'Playlist',
  components: {
    TrackList,
  },
  inject: ['scrollToMain', 'restoreScrollPosition'],
  data() {
    return {
      show: false,
      presetTags: PRESET_TAGS,
      playlist: {
        id: 0,
        name: '',
        description: '',
        pinned: false,
        tags: [],
        inferredTags: [],
        tagsCustom: false,
        totalDurationMs: 0,
        coverImgUrl: '',
        trackCount: 0,
        trackIds: [],
      },
      tracks: [],
      filterKeywords: '',
      failedCoverUrls: [],
      isRenaming: false,
      renameTitle: '',
      isEditingDesc: false,
      descDraft: '',
      isEditingTags: false,
      tagDraftPresets: [],
      tagDraftCustom: '',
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
    effectiveTags() {
      if (this.playlist?.tagsCustom) {
        return Array.isArray(this.playlist.tags) ? this.playlist.tags : [];
      }
      if (Array.isArray(this.playlist?.tags) && this.playlist.tags.length > 0) {
        return this.playlist.tags;
      }
      return Array.isArray(this.playlist?.inferredTags)
        ? this.playlist.inferredTags
        : [];
    },
    totalDurationLabel() {
      const totalMs =
        this.playlist?.totalDurationMs ||
        this.tracks.reduce((acc, t) => acc + (t?.dt || 0), 0);
      if (!totalMs || totalMs < 60_000) return '';
      return `${Math.round(totalMs / 60_000)} MIN`;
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
      this.isEditingDesc = false;
      this.isEditingTags = false;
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
    startEditDesc() {
      if (this.isLikeSongsPage) return;
      this.descDraft = this.playlist.description || '';
      this.isEditingDesc = true;
      this.$nextTick(() => {
        this.$refs.descInput?.focus();
      });
    },
    cancelDesc() {
      this.isEditingDesc = false;
      this.descDraft = '';
    },
    confirmDesc() {
      const next = (this.descDraft || '').trim();
      this.isEditingDesc = false;
      if (next === (this.playlist.description || '').trim()) return;
      updatePlaylistMeta({ id: this.playlist.id, description: next })
        .then(res => {
          if (res.code === 200 || res.ok) {
            this.playlist.description = next;
            this.$store.dispatch('fetchLikedPlaylist');
            this.showToast(
              this.$t('toast.descriptionUpdated') || '已更新歌单简介'
            );
          }
        })
        .catch(() => {
          this.showToast('Failed to update description');
        });
    },
    togglePin() {
      if (this.isLikeSongsPage) return;
      const next = !this.playlist.pinned;
      updatePlaylistMeta({ id: this.playlist.id, pinned: next })
        .then(res => {
          if (res.code === 200 || res.ok) {
            this.playlist.pinned = next;
            this.$store.dispatch('fetchLikedPlaylist');
            this.showToast(
              next
                ? this.$t('toast.pinned') || '已置顶歌单'
                : this.$t('toast.unpinned') || '已取消置顶'
            );
          }
        })
        .catch(() => {
          this.showToast('Failed to update pin');
        });
    },
    openTagEditor() {
      if (this.isLikeSongsPage) return;
      if (this.isEditingTags) {
        this.isEditingTags = false;
        return;
      }
      const cur = this.effectiveTags;
      this.tagDraftPresets = cur.filter(t => this.presetTags.includes(t));
      this.tagDraftCustom = cur
        .filter(t => !this.presetTags.includes(t))
        .join(', ');
      this.isEditingTags = true;
      this.$nextTick(() => {
        this.$refs.detailTagInput?.focus();
      });
    },
    toggleTagPreset(tag) {
      if (this.tagDraftPresets.includes(tag)) {
        this.tagDraftPresets = this.tagDraftPresets.filter(t => t !== tag);
      } else {
        this.tagDraftPresets = [...this.tagDraftPresets, tag];
      }
    },
    saveDetailTags() {
      const extras = (this.tagDraftCustom || '')
        .split(/[,，、/;]+/)
        .map(s => s.trim().replace(/^#/, '').toUpperCase())
        .filter(Boolean);
      const merged = Array.from(new Set([...this.tagDraftPresets, ...extras]));
      const payload = merged.length > 0 ? merged.join(',') : '-';
      this.isEditingTags = false;
      updatePlaylistMeta({ id: this.playlist.id, tags: payload })
        .then(res => {
          if (res.code === 200 || res.ok) {
            this.playlist.tags = merged;
            this.playlist.tagsCustom = true;
            this.playlist.inferredTags = [];
            this.$store.dispatch('fetchLikedPlaylist');
            this.showToast(this.$t('toast.tagsUpdated') || '已更新场景标签');
          }
        })
        .catch(() => {
          this.showToast('Failed to update tags');
        });
    },
    resetAutoTags() {
      this.isEditingTags = false;
      updatePlaylistMeta({ id: this.playlist.id, tags: '' })
        .then(res => {
          if (res.code === 200 || res.ok) {
            this.loadData(this.playlistId);
            this.$store.dispatch('fetchLikedPlaylist');
            this.showToast(
              this.$t('toast.tagsReset') || '已恢复自动场景识别'
            );
          }
        })
        .catch(() => {
          this.showToast('Failed to reset tags');
        });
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

    .header-eyebrow {
      display: flex;
      align-items: center;
      flex-wrap: wrap;
      gap: 6px;
      margin-bottom: 6px;

      .region-label {
        margin-bottom: 0;
      }

      .eyebrow-pin {
        font-size: 10px;
        letter-spacing: 0.1em;
        padding: 1px 6px;
        border-radius: 3px;
        background: var(--tape-orange-soft);
        color: var(--tape-orange);
      }

      .eyebrow-tag {
        font-size: 10px;
        letter-spacing: 0.08em;
        padding: 1px 6px;
        border-radius: 3px;
        border: 1px solid var(--housing-hairline);
        background: var(--housing-elev);
        color: var(--ink-mid);
        cursor: pointer;
        transition: color var(--motion-fast) var(--ease-out),
          border-color var(--motion-fast) var(--ease-out);

        &:hover {
          color: var(--ink-strong);
          border-color: var(--ink-soft);
        }
      }
    }

    .page-desc {
      margin: 2px 0 10px;
      max-width: 68ch;
      font-family: var(--font-sans);
      font-size: 0.875rem;
      line-height: 1.55;
      color: var(--ink-mid);
      cursor: pointer;
      transition: color var(--motion-fast) var(--ease-out);

      &:hover {
        color: var(--ink-strong);
      }
    }

    .desc-edit-bar {
      display: flex;
      flex-direction: column;
      gap: 8px;
      margin: 4px 0 12px;
      max-width: 560px;

      .desc-textarea {
        width: 100%;
        box-sizing: border-box;
        padding: 8px 10px;
        border-radius: 6px;
        border: 1px solid var(--tape-orange);
        background: var(--housing-elev);
        color: var(--ink-strong);
        font-family: var(--font-sans);
        font-size: 0.875rem;
        line-height: 1.5;
        resize: vertical;
        outline: none;
      }

      .desc-edit-actions {
        display: flex;
        gap: 8px;
      }
    }

    .detail-tag-editor {
      display: flex;
      flex-direction: column;
      gap: 8px;
      max-width: 480px;
      padding: 10px 12px;
      margin-bottom: 14px;
      border-radius: 6px;
      background: var(--housing-elev);
      border: 1px solid var(--housing-hairline);

      .tag-presets {
        display: flex;
        flex-wrap: wrap;
        gap: 6px;
      }

      .tag-chip {
        padding: 3px 8px;
        border-radius: 4px;
        font-size: 10.5px;
        letter-spacing: 0.08em;
        color: var(--ink-mid);
        background: var(--housing-base);
        border: 1px solid var(--housing-hairline);
        cursor: pointer;

        &:hover {
          color: var(--ink-strong);
          border-color: var(--ink-soft);
        }

        &.on {
          background: var(--tape-orange);
          color: var(--tape-orange-ink);
          border-color: var(--tape-orange);
        }

        &--ghost {
          color: var(--ink-soft);
          border-style: dashed;
        }
      }

      .tag-input-row {
        display: flex;
        align-items: center;
        gap: 6px;
      }

      .tag-input {
        flex: 1;
        min-width: 0;
        height: 30px;
        padding: 0 10px;
        border-radius: 5px;
        border: 1px solid var(--housing-hairline);
        background: var(--housing-base);
        color: var(--ink-strong);
        font-family: var(--font-sans);
        font-size: 12.5px;
        outline: none;

        &:focus {
          border-color: var(--tape-orange);
        }
      }
    }

    .btn-compact {
      height: 30px;
      padding: 0 12px;
      font-size: 11px;
    }

    .btn-active {
      color: var(--tape-orange);
      border-color: var(--tape-orange);
    }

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
      flex-wrap: wrap;
      gap: 10px;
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
